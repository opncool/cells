/// Ordered HTTP header collection supporting case-insensitive lookup and multi-valued headers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Headers {
    entries: Vec<(String, Vec<u8>)>,
}

impl Headers {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn from_entries(entries: Vec<(String, Vec<u8>)>) -> Self {
        Self { entries }
    }

    /// Replace all existing values matching `name` (case-insensitive) with a single value.
    pub fn set(&mut self, name: impl Into<String>, value: impl Into<Vec<u8>>) {
        let name = name.into();
        self.entries
            .retain(|(existing, _)| !existing.eq_ignore_ascii_case(&name));
        self.entries.push((name, value.into()));
    }

    /// Append a header entry without removing existing values with the same name.
    pub fn append(&mut self, name: impl Into<String>, value: impl Into<Vec<u8>>) {
        self.entries.push((name.into(), value.into()));
    }

    /// Return the first UTF-8 value matching `name` (case-insensitive).
    pub fn get(&self, name: &str) -> Option<&str> {
        self.get_bytes(name)
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
    }

    /// Return the first raw byte value matching `name` (case-insensitive).
    pub fn get_bytes(&self, name: &str) -> Option<&[u8]> {
        self.entries
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_slice())
    }

    /// Return all UTF-8 values matching `name` (case-insensitive).
    pub fn get_all(&self, name: &str) -> Vec<&str> {
        self.entries
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .filter_map(|(_, v)| std::str::from_utf8(v).ok())
            .collect()
    }

    /// Return all raw `(name, value)` header pairs.
    pub fn entries(&self) -> &[(String, Vec<u8>)] {
        &self.entries
    }

    /// Iterate over all headers whose values are valid UTF-8.
    pub fn iter_utf8(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries
            .iter()
            .filter_map(|(k, v)| std::str::from_utf8(v).ok().map(|val| (k.as_str(), val)))
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::Headers;

    #[test]
    fn headers_lookup_is_case_insensitive_and_supports_multi_values() {
        let mut headers = Headers::new();
        headers.append("X-Custom", b"first".to_vec());
        headers.append("x-custom", b"second".to_vec());

        assert_eq!(headers.get("x-custom"), Some("first"));
        assert_eq!(headers.get_all("X-CUSTOM"), vec!["first", "second"]);

        headers.set("X-CUSTOM", b"only".to_vec());
        assert_eq!(headers.get_all("x-custom"), vec!["only"]);
    }
}
