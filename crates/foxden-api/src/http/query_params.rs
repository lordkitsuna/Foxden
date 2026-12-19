//! `QueryParams`: query-string binding with ASP.NET Core MVC semantics.
//!
//! Keys match case-insensitively (MVC's query value provider). Each method
//! mirrors one server binder; see docs/wire-format.md, "Query strings".

use core::convert::Infallible;
use core::str::FromStr;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use chrono::NaiveDateTime;
use foxden_model::JfDateTime;
use thiserror::Error;

/// A query value the server would reject with 400.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("The value '{value}' is not valid for {name}.")]
pub struct QueryError {
    /// The parameter name as the endpoint declares it.
    pub name: String,
    /// The value received.
    pub value: String,
}

/// One decoded `key=value` pair.
#[derive(Debug, Clone)]
struct Pair {
    key: String,
    value: String,
}

/// The decoded query string of a request, in order.
#[derive(Debug, Clone, Default)]
pub struct QueryParams {
    pairs: Vec<Pair>,
}

/// The separator of a delimited list parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Delimiter {
    Comma,
    Pipe,
}

impl QueryParams {
    /// Decodes a raw query string (without `?`); `+` is a space.
    pub fn from_query(raw: &str) -> Self {
        let mut pairs = Vec::new();
        for (key, value) in form_urlencoded::parse(raw.as_bytes()) {
            pairs.push(Pair {
                key: key.into_owned(),
                value: value.into_owned(),
            });
        }
        Self { pairs }
    }

    /// Every value of `name`, in order.
    fn values<'query>(&'query self, name: &str) -> impl Iterator<Item = &'query str> {
        self.pairs
            .iter()
            .filter(move |pair| pair.key.eq_ignore_ascii_case(name))
            .map(|pair| pair.value.as_str())
    }

    /// Every key, in order, as written (repeats included).
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.pairs.iter().map(|pair| pair.key.as_str())
    }

    /// The first value of `name`, untouched.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&str> {
        self.values(name).next()
    }

    /// A `[Required]` string parameter: the first value; missing, empty or
    /// white space fails validation ("The {name} field is required.").
    ///
    /// # Errors
    /// The value is missing or blank.
    pub fn required(&self, name: &str) -> Result<&str, crate::ApiError> {
        match self.get(name) {
            Some(value) if !value.trim().is_empty() => Ok(value),
            _ => Err(crate::ApiError::Validation(vec![(
                name.to_owned(),
                vec![format!("The {name} field is required.")],
            )])),
        }
    }

    /// Every value of `name` joined with `,` (.NET `StringValues.ToString`,
    /// as `Request.Query[name]` read as a string); `None` when absent.
    #[must_use]
    pub fn joined(&self, name: &str) -> Option<String> {
        let values: Vec<&str> = self.values(name).collect();
        (!values.is_empty()).then(|| values.join(","))
    }

    /// A scalar parameter (MVC `SimpleTypeModelBinder`): absent or blank is
    /// `None`; otherwise the trimmed first value must parse. Numbers, GUIDs
    /// and non-nullable enums bind this way. Use [`Self::optional_bool`]
    /// for bools and [`Self::optional_enum`] for nullable enums.
    ///
    /// # Errors
    /// The first value is not blank and does not parse as `T`.
    pub fn optional<T: FromStr>(&self, name: &str) -> Result<Option<T>, QueryError> {
        let Some(value) = self.get(name) else {
            return Ok(None);
        };
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        trimmed
            .parse::<T>()
            .map(Some)
            .map_err(|_| invalid(name, value))
    }

    /// A bool parameter: `bool.Parse` accepts `true`/`false` in any case;
    /// absent or blank is `None`.
    ///
    /// # Errors
    /// The first value is not blank and is neither `true` nor `false`.
    pub fn optional_bool(&self, name: &str) -> Result<Option<bool>, QueryError> {
        let Some(value) = self.get(name) else {
            return Ok(None);
        };
        let trimmed = value.trim();
        if trimmed.is_empty() {
            Ok(None)
        } else if trimmed.eq_ignore_ascii_case("true") {
            Ok(Some(true))
        } else if trimmed.eq_ignore_ascii_case("false") {
            Ok(Some(false))
        } else {
            Err(invalid(name, value))
        }
    }

    /// A nullable enum (`NullableEnumModelBinder`): an invalid or empty
    /// value is `None`, never an error.
    #[must_use]
    pub fn optional_enum<T: FromStr>(&self, name: &str) -> Option<T> {
        self.get(name)?.trim().parse::<T>().ok()
    }

    /// A comma-delimited list (`CommaDelimitedCollectionModelBinder`).
    /// See [`Self::delimited`] for the rules.
    #[must_use]
    pub fn comma_list<T: FromStr>(&self, name: &str) -> Vec<T> {
        self.delimited(name, Delimiter::Comma)
    }

    /// A pipe-delimited list (`PipeDelimitedCollectionModelBinder`).
    #[must_use]
    pub fn pipe_list<T: FromStr>(&self, name: &str) -> Vec<T> {
        self.delimited(name, Delimiter::Pipe)
    }

    /// Delimited-list rules: a repeated key takes each value whole (no
    /// splitting); a single value is split, dropping empty pieces. Each item
    /// is trimmed and parsed; items that don't parse are skipped. Absent
    /// is an empty list.
    fn delimited<T: FromStr>(&self, name: &str, delimiter: Delimiter) -> Vec<T> {
        let values: Vec<&str> = self.values(name).collect();
        let separator = match delimiter {
            Delimiter::Comma => ',',
            Delimiter::Pipe => '|',
        };
        let items: Vec<&str> = match values.as_slice() {
            [] => Vec::new(),
            [single] => single
                .split(separator)
                .filter(|item| !item.is_empty())
                .collect(),
            many => many.to_vec(),
        };
        let mut parsed = Vec::with_capacity(items.len());
        for item in items {
            if let Ok(value) = item.trim().parse::<T>() {
                parsed.push(value);
            }
        }
        parsed
    }

    /// A date (`LegacyDateTimeModelBinder`): `yyyyMMddHHmmss` as UTC,
    /// otherwise a normal date-time. Bound only when the key appears
    /// exactly once; blank is `None`.
    ///
    /// # Errors
    /// The value is neither form.
    pub fn legacy_date_time(&self, name: &str) -> Result<Option<JfDateTime>, QueryError> {
        let values: Vec<&str> = self.values(name).collect();
        let [value] = values.as_slice() else {
            return Ok(None);
        };
        let is_compact = value.len() == 14 && value.bytes().all(|byte| byte.is_ascii_digit());
        if is_compact && let Ok(naive) = NaiveDateTime::parse_from_str(value, "%Y%m%d%H%M%S") {
            return Ok(Some(JfDateTime::from_datetime(naive.and_utc())));
        }
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        trimmed
            .parse::<JfDateTime>()
            .map(Some)
            .map_err(|_| invalid(name, value))
    }
}

fn invalid(name: &str, value: &str) -> QueryError {
    QueryError {
        name: name.to_owned(),
        value: value.to_owned(),
    }
}

impl<S: Send + Sync> FromRequestParts<S> for QueryParams {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(Self::from_query(parts.uri.query().unwrap_or("")))
    }
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::Request;
    use foxden_model::JfGuid;
    use foxden_model::generated::enums::ItemFields;
    use foxden_model::generated::enums::SortOrder;

    use super::*;

    fn query(raw: &str) -> QueryParams {
        QueryParams::from_query(raw)
    }

    #[test]
    fn keys_match_case_insensitively_and_values_are_decoded() {
        let params = query("UserId=abc&searchTerm=star+wars&ids=a%2Cb");
        assert_eq!(params.get("userId"), Some("abc"));
        assert_eq!(params.get("SEARCHTERM"), Some("star wars"));
        assert_eq!(params.comma_list::<String>("Ids"), ["a", "b"]);
        assert_eq!(params.get("missing"), None);
    }

    #[test]
    fn optional_scalars_trim_and_treat_blank_as_absent() {
        let params =
            query("limit=%205%20&start=&bad=x&id=d972f042-618c-452d-a60e-8b0e04b4b4a2&limit=9");
        assert_eq!(params.optional::<i32>("limit"), Ok(Some(5)));
        assert_eq!(params.optional::<i32>("start"), Ok(None));
        assert_eq!(params.optional::<i32>("absent"), Ok(None));
        let error = params.optional::<i32>("bad").unwrap_err();
        assert_eq!(error.to_string(), "The value 'x' is not valid for bad.");
        assert_eq!(
            params
                .optional::<JfGuid>("id")
                .unwrap()
                .map(|id| id.to_string()),
            Some("d972f042618c452da60e8b0e04b4b4a2".to_owned())
        );
    }

    #[test]
    fn bools_parse_like_dotnet() {
        let params = query("a=TRUE&b=%20false&c=1&d=");
        assert_eq!(params.optional_bool("a"), Ok(Some(true)));
        assert_eq!(params.optional_bool("b"), Ok(Some(false)));
        assert!(params.optional_bool("c").is_err());
        assert_eq!(params.optional_bool("d"), Ok(None));
    }

    #[test]
    fn nullable_enums_ignore_invalid_values() {
        let params = query("sortOrder=descending&other=bogus&empty=");
        assert_eq!(
            params.optional_enum::<SortOrder>("SortOrder"),
            Some(SortOrder::Descending)
        );
        assert_eq!(params.optional_enum::<SortOrder>("other"), None);
        assert_eq!(params.optional_enum::<SortOrder>("empty"), None);
        assert_eq!(params.optional_enum::<SortOrder>("absent"), None);
    }

    #[test]
    fn comma_lists_split_trim_and_skip_unparsable_items() {
        let params = query("fields=Overview,%20genres,,Bogus&names=%20a%20,%20,b");
        assert_eq!(
            params.comma_list::<ItemFields>("fields"),
            [ItemFields::Overview, ItemFields::Genres]
        );
        // " " is not an empty piece, so it survives the split as "".
        assert_eq!(params.comma_list::<String>("names"), ["a", "", "b"]);
        assert!(params.comma_list::<ItemFields>("absent").is_empty());
    }

    #[test]
    fn repeated_keys_are_taken_whole() {
        let params = query("fields=Overview,Genres&fields=People");
        // "Overview,Genres" is one item that does not parse.
        assert_eq!(
            params.comma_list::<ItemFields>("fields"),
            [ItemFields::People]
        );
    }

    #[test]
    fn pipe_lists_split_on_pipes() {
        let params = query("tags=a|b||c,d");
        assert_eq!(params.pipe_list::<String>("tags"), ["a", "b", "c,d"]);
    }

    #[test]
    fn legacy_dates_accept_compact_and_normal_forms() {
        let params = query("a=20240102030405&b=2024-01-02T03:04:05Z&c=nope&d=x&d=y&e=");
        let expected = "2024-01-02T03:04:05Z".parse::<JfDateTime>().ok();
        assert_eq!(params.legacy_date_time("a"), Ok(expected));
        assert_eq!(params.legacy_date_time("b"), Ok(expected));
        assert!(params.legacy_date_time("c").is_err());
        assert_eq!(params.legacy_date_time("d"), Ok(None));
        assert_eq!(params.legacy_date_time("e"), Ok(None));
    }

    #[tokio::test]
    async fn extracts_from_the_request_uri() {
        let request = Request::builder()
            .uri("/Items?ParentId=abc")
            .body(Body::empty())
            .unwrap();
        let (mut parts, _) = request.into_parts();
        let params = QueryParams::from_request_parts(&mut parts, &())
            .await
            .unwrap();
        assert_eq!(params.get("parentId"), Some("abc"));

        let request = Request::builder()
            .uri("/Items")
            .body(Body::empty())
            .unwrap();
        let (mut parts, _) = request.into_parts();
        let params = QueryParams::from_request_parts(&mut parts, &())
            .await
            .unwrap();
        assert_eq!(params.get("parentId"), None);
    }
}
