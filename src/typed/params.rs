//! [`Params`]: the path or query parameters of a typed request.
//!
//! A typed handler used to be handed two `HashMap<String, String>`s, built for every request from
//! the request's own parameter vectors: a map allocation, and a `String` for each name and each
//! value, whether or not the handler looked at them (a generated handler reads its parameters from
//! the typed `data`). `Params` is those vectors themselves, read like a map: handing it over
//! copies nothing and allocates nothing.

use crate::router::ParamVec;
use crate::shared_str::SharedStr;
use std::collections::HashMap;

/// Request parameters by name, in the order they were sent.
///
/// It reads like the `HashMap<String, String>` it replaces ([`get`](Self::get),
/// [`contains_key`](Self::contains_key), [`iter`](Self::iter), [`len`](Self::len)), with three
/// differences:
///
/// - a value is a [`SharedStr`], which reads as a `&str`; `value.to_string()` gives a `String`;
/// - a name that was sent twice (`?tag=a&tag=b`) is there twice. [`get`](Self::get) returns the
///   last one, as the map did; [`get_all`](Self::get_all) returns every one, and
///   [`len`](Self::len) and [`iter`](Self::iter) count and visit every one;
/// - there is no `params["id"]`, which panics on a name that was not sent: use
///   [`get`](Self::get).
///
/// ```
/// use brrtrouter::typed::Params;
/// use brrtrouter::router::ParamVec;
/// use std::sync::Arc;
///
/// let mut sent = ParamVec::new();
/// sent.push((Arc::from("tag"), "a".into()));
/// sent.push((Arc::from("limit"), "10".into()));
/// sent.push((Arc::from("tag"), "b".into()));
/// let query = Params::from(sent);
///
/// assert_eq!(query.get("limit").map(|v| v.as_str()), Some("10"));
/// assert_eq!(query.get("tag").map(|v| v.as_str()), Some("b"));
/// assert_eq!(query.get_all("tag").map(|v| v.as_str()).collect::<Vec<_>>(), ["a", "b"]);
/// assert!(query.get("offset").is_none());
/// assert_eq!(query.len(), 3);
/// if let Some(limit) = query.get("limit") {
///     assert_eq!(limit.parse::<u32>(), Ok(10));
/// }
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Params(ParamVec);

impl Params {
    /// No parameters. Allocates nothing.
    #[must_use]
    pub fn new() -> Self {
        Self(ParamVec::new())
    }

    /// The value sent for `name`; the last one if the name was sent more than once.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&SharedStr> {
        self.0
            .iter()
            .rfind(|(k, _)| k.as_ref() == name)
            .map(|(_, v)| v)
    }

    /// Every value sent for `name`, in the order sent.
    pub fn get_all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a SharedStr> + 'a {
        self.0
            .iter()
            .filter(move |(k, _)| k.as_ref() == name)
            .map(|(_, v)| v)
    }

    /// Whether `name` was sent.
    #[must_use]
    pub fn contains_key(&self, name: &str) -> bool {
        self.0.iter().any(|(k, _)| k.as_ref() == name)
    }

    /// Names and values in the order sent; a repeated name appears once for each value.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (&str, &SharedStr)> + ExactSizeIterator {
        self.0.iter().map(|(k, v)| (k.as_ref(), v))
    }

    /// The names, in the order sent (a repeated name more than once).
    pub fn keys(&self) -> impl DoubleEndedIterator<Item = &str> + ExactSizeIterator {
        self.0.iter().map(|(k, _)| k.as_ref())
    }

    /// The values, in the order sent.
    pub fn values(&self) -> impl DoubleEndedIterator<Item = &SharedStr> + ExactSizeIterator {
        self.0.iter().map(|(_, v)| v)
    }

    /// How many were sent (a repeated name counts each time).
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether none was sent.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The map this type replaced: one `String` for each name and value, the last value for a
    /// repeated name. For code that needs an owned map; it allocates.
    #[must_use]
    pub fn to_map(&self) -> HashMap<String, String> {
        self.0
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// The parameter vector underneath.
    #[must_use]
    pub fn as_vec(&self) -> &ParamVec {
        &self.0
    }

    /// The parameter vector underneath, by value.
    #[must_use]
    pub fn into_vec(self) -> ParamVec {
        self.0
    }
}

impl From<ParamVec> for Params {
    fn from(params: ParamVec) -> Self {
        Self(params)
    }
}

impl From<Params> for ParamVec {
    fn from(params: Params) -> Self {
        params.0
    }
}

impl From<HashMap<String, String>> for Params {
    /// The parameters of a map, in the map's (arbitrary) order: for code that already builds a
    /// `HashMap`, such as a test written against the old field type.
    fn from(map: HashMap<String, String>) -> Self {
        map.into_iter().collect()
    }
}

impl<K: AsRef<str>, V: Into<SharedStr>, const N: usize> From<[(K, V); N]> for Params {
    /// `Params::from([("id", "42")])`, as `HashMap::from` reads.
    fn from(pairs: [(K, V); N]) -> Self {
        pairs.into_iter().collect()
    }
}

impl<'a> IntoIterator for &'a Params {
    type Item = (&'a str, &'a SharedStr);
    type IntoIter = std::iter::Map<
        std::slice::Iter<'a, (std::sync::Arc<str>, SharedStr)>,
        fn(&'a (std::sync::Arc<str>, SharedStr)) -> (&'a str, &'a SharedStr),
    >;

    fn into_iter(self) -> Self::IntoIter {
        fn pair(entry: &(std::sync::Arc<str>, SharedStr)) -> (&str, &SharedStr) {
            (entry.0.as_ref(), &entry.1)
        }
        self.0.iter().map(pair)
    }
}

impl<K: AsRef<str>, V: Into<SharedStr>> FromIterator<(K, V)> for Params {
    /// From names and values, in order: `[("id", "42")].into_iter().collect()`.
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        Self(
            iter.into_iter()
                .map(|(k, v)| (std::sync::Arc::from(k.as_ref()), v.into()))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    //! `Params` read as the `HashMap<String, String>` it replaces, and where it differs: repeated
    //! names are kept, and it shares the request's values instead of copying them.
    //!
    //! Plain unit tests on values built here; no runtime and no I/O.

    use super::*;
    use std::sync::Arc;

    fn sent(pairs: &[(&str, &str)]) -> Params {
        pairs.iter().copied().collect()
    }

    #[test]
    fn params_positive_p1_reads_like_the_map_it_replaces() {
        let p = sent(&[("id", "42"), ("slug", "blue-pen")]);
        assert_eq!(p.get("id").map(SharedStr::as_str), Some("42"));
        assert!(p.contains_key("slug"));
        assert_eq!(p.len(), 2);
        assert!(!p.is_empty());
        assert_eq!(p.keys().collect::<Vec<_>>(), ["id", "slug"]);
        assert_eq!(
            p.values().map(SharedStr::as_str).collect::<Vec<_>>(),
            ["42", "blue-pen"]
        );
        assert_eq!(
            p.iter().map(|(k, v)| (k, v.as_str())).collect::<Vec<_>>(),
            [("id", "42"), ("slug", "blue-pen")]
        );
        // What consumer code does with a value: it reads as a `&str`.
        let id = p.get("id").unwrap();
        assert_eq!(id.parse::<u32>(), Ok(42));
        assert_eq!(id.to_string(), "42".to_string());
        assert_eq!(id, "42");
    }

    #[test]
    fn params_positive_p2_repeated_name_last_wins_and_all_are_kept() {
        let p = sent(&[("tag", "a"), ("limit", "10"), ("tag", "b")]);
        // `get` answers as the map did: the later value replaced the earlier one.
        assert_eq!(p.get("tag").map(SharedStr::as_str), Some("b"));
        assert_eq!(
            p.get_all("tag").map(SharedStr::as_str).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(p.len(), 3);
        assert_eq!(p.to_map().len(), 2);
        assert_eq!(p.to_map()["tag"], "b");
    }

    #[test]
    fn params_positive_p3_shares_the_request_values() {
        let mut vec = ParamVec::new();
        let value = SharedStr::from("42");
        vec.push((Arc::from("id"), value.clone()));
        let p = Params::from(vec.clone());
        // Same buffer as the request's own value: nothing was copied.
        assert!(p.get("id").unwrap().shares_buffer_with(&value));
        assert_eq!(p.as_vec(), &vec);
        assert_eq!(ParamVec::from(p.clone()), vec);
        assert_eq!(p.into_vec(), vec);
    }

    #[test]
    fn params_positive_p4_built_from_what_old_code_has() {
        // `HashMap::new()` / `HashMap::from([...])` in a test's request literal become these.
        assert!(Params::new().is_empty());
        assert!(Params::default().is_empty());
        let from_array = Params::from([("id".to_string(), "42".to_string())]);
        assert_eq!(from_array.get("id").map(SharedStr::as_str), Some("42"));
        let from_strs = Params::from([("id", "42")]);
        assert_eq!(from_strs, from_array);
        let mut map = HashMap::new();
        map.insert("id".to_string(), "42".to_string());
        assert_eq!(Params::from(map), from_array);
        let by_ref: Vec<(&str, &SharedStr)> = (&from_array).into_iter().collect();
        assert_eq!(by_ref.len(), 1);
    }

    #[test]
    fn params_negative_n1_missing_name() {
        let p = sent(&[("id", "42")]);
        assert!(p.get("ID").is_none(), "names are case-sensitive");
        assert!(p.get("").is_none());
        assert!(!p.contains_key("slug"));
        assert_eq!(p.get_all("slug").count(), 0);
        let empty = Params::new();
        assert!(empty.get("id").is_none());
        assert_eq!(empty.len(), 0);
        assert!(empty.to_map().is_empty());
    }

    #[test]
    fn params_negative_n2_empty_name_and_empty_value_are_kept() {
        let p = sent(&[("", "v"), ("k", "")]);
        assert_eq!(p.get("").map(SharedStr::as_str), Some("v"));
        assert_eq!(p.get("k").map(SharedStr::as_str), Some(""));
        assert_eq!(p.len(), 2);
    }
}
