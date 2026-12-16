#[derive(Debug)]
pub enum Fragment<'a, V> {
    Text(&'a str),

    Value(&'a V),
}

impl<V> Clone for Fragment<'_, V> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<V> Copy for Fragment<'_, V> {}

impl<'a, V> Fragment<'a, V> {
    pub fn as_text(&self) -> Option<&'a str> {
        match self {
            Fragment::Text(t) => Some(t),
            Fragment::Value(_) => None,
        }
    }

    pub fn as_value(&self) -> Option<&'a V> {
        match self {
            Fragment::Value(v) => Some(v),
            Fragment::Text(_) => None,
        }
    }
}

impl<'a, V> From<&'a str> for Fragment<'a, V> {
    fn from(t: &'a str) -> Self {
        Fragment::Text(t)
    }
}

impl<'a, V> From<&'a String> for Fragment<'a, V> {
    fn from(t: &'a String) -> Self {
        Fragment::Text(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct V;

    #[test]
    fn accessors() {
        let f: Fragment<'_, V> = "x".into();
        assert_eq!(f.as_text(), Some("x"));
        assert!(f.as_value().is_none());
        let g = f;
        let _ = (f, g);
        let v = V;
        assert!(Fragment::Value(&v).as_text().is_none());
    }
}
