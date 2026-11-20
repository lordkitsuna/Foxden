//! `Metadata`: tags as ffmpeg's `AVDictionary` keeps them, in order, keys
//! matched ignoring ASCII case, so conversions and repeated keys come out
//! as in ffprobe.

use std::collections::BTreeMap;

/// An ordered tag dictionary.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Metadata {
    entries: Vec<(String, String)>,
}

impl Metadata {
    /// `av_dict_set`: an existing key (ignoring case) is removed, the last
    /// entry takes its place, and the new one is appended; no value only
    /// removes.
    pub fn set(&mut self, key: &str, value: Option<&str>) {
        if let Some(index) = self.position(key) {
            self.entries.swap_remove(index);
        }
        if let Some(value) = value {
            self.entries.push((key.to_owned(), value.to_owned()));
        }
    }

    /// `av_dict_set(..., AV_DICT_APPEND)`: the value is added to an
    /// existing one.
    pub fn append(&mut self, key: &str, value: &str) {
        let joined = match self.get(key) {
            Some(old) => format!("{old}{value}"),
            None => value.to_owned(),
        };
        self.set(key, Some(&joined));
    }

    /// The value for `key`, ignoring case.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.position(key)
            .map(|index| self.entries[index].1.as_str())
    }

    /// The value for exactly `key` (`AV_DICT_MATCH_CASE`).
    #[must_use]
    pub fn get_exact(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(existing, _)| existing == key)
            .map(|(_, value)| value.as_str())
    }

    /// Whether there are no tags.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `ff_metadata_conv`: native key names (ignoring case) become generic
    /// ones, rebuilding the dictionary in order.
    pub fn convert(&mut self, table: &[(&str, &str)]) {
        let old = std::mem::take(&mut self.entries);
        for (key, value) in old {
            let key = table
                .iter()
                .find(|(native, _)| native.eq_ignore_ascii_case(&key))
                .map_or(key, |(_, generic)| (*generic).to_owned());
            self.set(&key, Some(&value));
        }
    }

    /// The tags as ffprobe prints them (ordering is not kept in JSON
    /// comparisons).
    #[must_use]
    pub fn into_map(self) -> BTreeMap<String, String> {
        self.entries.into_iter().collect()
    }

    fn position(&self, key: &str) -> Option<usize> {
        self.entries
            .iter()
            .position(|(existing, _)| existing.eq_ignore_ascii_case(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_append_and_convert() {
        let mut metadata = Metadata::default();
        metadata.set("IPRT", Some("1"));
        metadata.set("ITRK", Some("2"));
        metadata.append("artist", "A");
        metadata.append("ARTIST", ";B");
        metadata.convert(&[("IPRT", "track"), ("ITRK", "track")]);
        let map = metadata.into_map();
        assert_eq!(
            map.get("track").map(String::as_str),
            Some("2"),
            "the later entry wins"
        );
        assert_eq!(
            map.get("ARTIST").map(String::as_str),
            Some("A;B"),
            "new spelling, joined value"
        );
        assert_eq!(map.len(), 2);
    }
}
