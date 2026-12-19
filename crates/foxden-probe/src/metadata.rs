//! `Metadata`: tags as ffmpeg's `AVDictionary` keeps them, in order, keys
//! matched ignoring ASCII case, so conversions and repeated keys come out
//! as in ffprobe.

use std::collections::BTreeMap;
use std::collections::HashMap;

/// An ordered tag dictionary.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Metadata {
    entries: Vec<(String, String)>,
    /// Each entry's position by its key in ASCII lower case: files can
    /// hold millions of tags, and a scan per tag would be quadratic.
    positions: HashMap<String, usize>,
}

impl Metadata {
    /// `av_dict_set`: an existing key (ignoring case) is removed, the last
    /// entry takes its place, and the new one is appended; no value only
    /// removes.
    pub fn set(&mut self, key: &str, value: Option<&str>) {
        self.remove(key);
        if let Some(value) = value {
            self.push(key.to_owned(), value.to_owned());
        }
    }

    /// `av_dict_set(..., AV_DICT_APPEND)`: the value is added to an
    /// existing one (which moves to the end, as `set` moves it).
    pub fn append(&mut self, key: &str, value: &str) {
        let mut joined = self.remove(key).unwrap_or_default();
        joined.push_str(value);
        self.push(key.to_owned(), joined);
    }

    /// Removes `key` (ignoring case), the last entry taking its place;
    /// its value.
    fn remove(&mut self, key: &str) -> Option<String> {
        let index = self.positions.remove(&key.to_ascii_lowercase())?;
        let (_, value) = self.entries.swap_remove(index);
        if let Some((moved, _)) = self.entries.get(index) {
            self.positions.insert(moved.to_ascii_lowercase(), index);
        }
        Some(value)
    }

    fn push(&mut self, key: String, value: String) {
        self.positions
            .insert(key.to_ascii_lowercase(), self.entries.len());
        self.entries.push((key, value));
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
        self.positions.clear();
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
        self.positions.get(&key.to_ascii_lowercase()).copied()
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

    #[test]
    fn many_tags_stay_in_ffmpegs_order() {
        let mut tags = Metadata::default();
        for index in 0..200_000 {
            tags.set(&format!("KEY{index}"), Some("v"));
        }
        for _ in 0..100_000 {
            tags.append("key0", "x");
        }
        assert_eq!(tags.get("Key0").map(str::len), Some(100_001));
        assert_eq!(
            tags.entries.last().map(|(key, _)| key.as_str()),
            Some("key0")
        );
        assert_eq!(
            tags.entries[0].0, "KEY199999",
            "the last took the first's place"
        );
        for (index, (key, _)) in tags.entries.iter().enumerate() {
            assert_eq!(tags.position(key), Some(index), "{key}");
        }
    }
}
