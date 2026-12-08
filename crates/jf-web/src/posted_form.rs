//! `PostedForm`: a posted form's fields in order, repeated names kept
//! (the settings pages' checkboxes, the selection's item ids).

/// A posted form's fields.
pub struct PostedForm {
    fields: Vec<(String, String)>,
}

impl PostedForm {
    /// Reads an `application/x-www-form-urlencoded` body.
    pub fn parse(body: &str) -> Self {
        Self {
            fields: form_urlencoded::parse(body.as_bytes())
                .map(|(name, value)| (name.into_owned(), value.into_owned()))
                .collect(),
        }
    }

    /// The first value of `name`.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.values(name).next()
    }

    /// Every value of `name`, in order.
    pub fn values<'form, 'name>(
        &'form self,
        name: &'name str,
    ) -> impl Iterator<Item = &'form str> + use<'form, 'name> {
        self.fields
            .iter()
            .filter(move |(field, _)| field == name)
            .map(|(_, value)| value.as_str())
    }

    /// A ticked checkbox.
    pub fn has(&self, name: &str) -> bool {
        self.value(name).is_some()
    }

    /// A text value, none when empty.
    pub fn text(&self, name: &str) -> Option<String> {
        self.value(name)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_names_are_kept_in_order() {
        let form = PostedForm::parse("id=a&value=true&id=b&note=+x+&empty=");
        assert_eq!(form.values("id").collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(form.value("value"), Some("true"));
        assert_eq!(form.text("note").as_deref(), Some("x"));
        assert!(form.has("empty") && form.text("empty").is_none());
    }
}
