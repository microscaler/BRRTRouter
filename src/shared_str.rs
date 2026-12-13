//! [`SharedStr`]: a string value that is a range of a shared, immutable buffer.
//!
//! Story 17.4 (allocation-free request path) holds header, cookie, query and path values as ranges
//! of one buffer per request instead of one `String` each, and response header values that are the
//! same for every request (a CORS policy's lists) as one buffer shared by every response. Both
//! need a value that derefs to `str`, clones without allocating and is no bigger than the `String`
//! it replaces. This is that type. Sub-story 17.4.1 added it; since 17.4.2 it is the value type of
//! `HeaderVec` and `ParamVec` and the type of a request's `path`, `handler_name` and `raw_query`.
//!
//! Layout: an `Arc<str>` (16 bytes) and a `u32` start and length (8 bytes): 24 bytes on a 64-bit
//! target, the size of a `String`, so `(Arc<str>, SharedStr)` is 40 bytes like `(Arc<str>, String)`.
//! There is no variant for `&'static str`: a constant value is put in a `SharedStr` once (a
//! `LazyLock`, or a field built at start-up) and cloned from there.
//!
//! A `SharedStr` keeps its whole buffer alive. A value taken from a request and stored for longer
//! than the request (a cache, a session) should be stored as a `String` (`to_string()`), or it
//! pins that request's buffer.

use smallvec::SmallVec;
use std::borrow::Borrow;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::{Deref, Range};
use std::sync::{Arc, LazyLock};

/// `len` of a value that is its whole buffer: lets a buffer of any size be held whole, while a
/// proper range is limited to offsets and lengths below `u32::MAX`.
const WHOLE: u32 = u32::MAX;

static EMPTY: LazyLock<Arc<str>> = LazyLock::new(|| Arc::from(""));

/// Bytes [`SharedStr::from_fmt`] formats on the stack before it would spill to the heap.
pub const FORMAT_INLINE: usize = 128;

/// Where [`SharedStr::from_fmt`] formats: on the stack up to [`FORMAT_INLINE`] bytes.
struct FormatScratch(SmallVec<[u8; FORMAT_INLINE]>);

impl fmt::Write for FormatScratch {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

/// A string that is a range of a shared buffer. Cloning is a reference-count increment.
///
/// ```
/// use brrtrouter::SharedStr;
/// use std::sync::Arc;
///
/// let head: Arc<str> = Arc::from("application/json; charset=utf-8");
/// let media = SharedStr::slice(&head, 0..16).unwrap();
/// assert_eq!(media, "application/json");
/// assert_eq!(media.len(), 16); // derefs to str
/// let same = media.clone(); // no allocation
/// assert_eq!(same.as_str(), "application/json");
/// ```
#[derive(Clone)]
pub struct SharedStr {
    buf: Arc<str>,
    start: u32,
    len: u32,
}

impl SharedStr {
    /// The whole of `buf`.
    #[must_use]
    pub fn new(buf: Arc<str>) -> Self {
        Self {
            buf,
            start: 0,
            len: WHOLE,
        }
    }

    /// `buf[range]`, sharing `buf`. `None` if the range is out of bounds, not on character
    /// boundaries, or does not fit the 32-bit offsets (a buffer range past 4 GiB).
    #[must_use]
    pub fn slice(buf: &Arc<str>, range: Range<usize>) -> Option<Self> {
        buf.get(range.clone())?;
        let start = u32::try_from(range.start).ok()?;
        let len = u32::try_from(range.end - range.start).ok()?;
        if len == WHOLE {
            return None;
        }
        Some(Self {
            buf: Arc::clone(buf),
            start,
            len,
        })
    }

    /// The same buffer, narrowed to `part`, which must be a sub-slice of [`Self::as_str`] (what
    /// `split`, `trim` and `strip_prefix` return). `None` if `part` is not inside this value.
    ///
    /// ```
    /// use brrtrouter::SharedStr;
    /// let cookie = SharedStr::from("theme=dark; locale=en-GB");
    /// let second = cookie.as_str().split("; ").nth(1).unwrap();
    /// let value = cookie.narrow(second.split_once('=').unwrap().1).unwrap();
    /// assert_eq!(value, "en-GB");
    /// assert!(cookie.narrow("en-GB").is_none()); // equal text, but not a part of `cookie`
    /// ```
    #[must_use]
    pub fn narrow(&self, part: &str) -> Option<Self> {
        let whole = self.as_str();
        let offset = (part.as_ptr() as usize).checked_sub(whole.as_ptr() as usize)?;
        if offset.checked_add(part.len())? > whole.len() {
            return None;
        }
        let base = self.start as usize;
        Self::slice(&self.buf, base + offset..base + offset + part.len())
    }

    /// The value.
    #[must_use]
    pub fn as_str(&self) -> &str {
        if self.len == WHOLE {
            return &self.buf;
        }
        let start = self.start as usize;
        // The range was checked when the value was made (`slice`), and the buffer is immutable.
        self.buf.get(start..start + self.len as usize).unwrap_or("")
    }

    /// The text `args` formats to, in a new buffer: one allocation for a text of up to
    /// [`FORMAT_INLINE`] bytes (it is formatted on the stack first), where
    /// `SharedStr::from(format!(..))` costs two, the `String` and then the buffer.
    ///
    /// ```
    /// use brrtrouter::SharedStr;
    /// let retry_after = SharedStr::from_fmt(format_args!("{}", 30));
    /// assert_eq!(retry_after, "30");
    /// ```
    #[must_use]
    pub fn from_fmt(args: fmt::Arguments<'_>) -> Self {
        if let Some(text) = args.as_str() {
            return Self::from(text);
        }
        let mut scratch = FormatScratch(SmallVec::new());
        // Writing to the scratch cannot fail; a `Display` that reports an error gives what it
        // wrote before the error, as `format!` would panic instead.
        let _ = fmt::Write::write_fmt(&mut scratch, args);
        // Only whole `&str`s were appended, so the bytes are UTF-8.
        Self::from(std::str::from_utf8(&scratch.0).unwrap_or_default())
    }

    /// Whether two values share one buffer (not whether their text is equal).
    #[must_use]
    pub fn shares_buffer_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.buf, &other.buf)
    }
}

impl Default for SharedStr {
    /// The empty string; no allocation.
    fn default() -> Self {
        Self::new(Arc::clone(&EMPTY))
    }
}

impl Deref for SharedStr {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for SharedStr {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<[u8]> for SharedStr {
    fn as_ref(&self) -> &[u8] {
        self.as_str().as_bytes()
    }
}

impl Borrow<str> for SharedStr {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl From<Arc<str>> for SharedStr {
    fn from(buf: Arc<str>) -> Self {
        Self::new(buf)
    }
}

impl From<&Arc<str>> for SharedStr {
    fn from(buf: &Arc<str>) -> Self {
        Self::new(Arc::clone(buf))
    }
}

impl From<&str> for SharedStr {
    /// Copies `s` into a new buffer (one allocation).
    fn from(s: &str) -> Self {
        if s.is_empty() {
            return Self::default();
        }
        Self::new(Arc::from(s))
    }
}

impl From<String> for SharedStr {
    /// Copies `s` into a new buffer (one allocation; the `String`'s own is freed).
    fn from(s: String) -> Self {
        Self::from(s.as_str())
    }
}

impl From<&String> for SharedStr {
    fn from(s: &String) -> Self {
        Self::from(s.as_str())
    }
}

impl From<Box<str>> for SharedStr {
    fn from(s: Box<str>) -> Self {
        Self::new(Arc::from(s))
    }
}

impl From<SharedStr> for String {
    fn from(s: SharedStr) -> Self {
        s.as_str().to_owned()
    }
}

impl fmt::Debug for SharedStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl fmt::Display for SharedStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.as_str(), f)
    }
}

impl PartialEq for SharedStr {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for SharedStr {}

impl PartialOrd for SharedStr {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SharedStr {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl Hash for SharedStr {
    /// Hashes as `str` does, so a `SharedStr` key can be looked up by `&str` ([`Borrow<str>`]).
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl PartialEq<str> for SharedStr {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for SharedStr {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for SharedStr {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl PartialEq<SharedStr> for str {
    fn eq(&self, other: &SharedStr) -> bool {
        self == other.as_str()
    }
}

impl PartialEq<SharedStr> for &str {
    fn eq(&self, other: &SharedStr) -> bool {
        *self == other.as_str()
    }
}

impl PartialEq<SharedStr> for String {
    fn eq(&self, other: &SharedStr) -> bool {
        self.as_str() == other.as_str()
    }
}

impl serde::Serialize for SharedStr {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> serde::Deserialize<'de> for SharedStr {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = <std::borrow::Cow<'de, str> as serde::Deserialize>::deserialize(deserializer)?;
        Ok(Self::from(s.as_ref()))
    }
}

#[cfg(test)]
mod tests {
    //! What 17.4.2 relies on when it puts `SharedStr` in place of `String`:
    //!
    //! - layout: 24 bytes, and a `(Arc<str>, SharedStr)` entry of 40, the sizes of what it replaces;
    //! - shared ownership: slices and clones of one buffer count references and copy nothing;
    //! - ranges: `slice` and `narrow` refuse a range that is out of bounds, reversed, inside a
    //!   character, or (for `narrow`) text that is not part of the value;
    //! - conversions and comparisons with `str`, `String` and `Arc<str>`, the empty value, `str`
    //!   methods through `Deref`;
    //! - use as a map key looked up by `&str`, ordering, and JSON in both directions.
    //!
    //! Plain unit tests on values built here; no runtime and no I/O.

    use super::*;
    use std::collections::HashMap;

    #[test]
    fn shared_str_positive_layout_is_the_size_of_a_string() {
        // What keeps a header entry at 40 bytes when the value type changes (story 17.4.2).
        assert_eq!(
            std::mem::size_of::<SharedStr>(),
            2 * std::mem::size_of::<usize>() + 8
        );
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(std::mem::size_of::<SharedStr>(), 24);
            assert_eq!(
                std::mem::size_of::<SharedStr>(),
                std::mem::size_of::<String>()
            );
            assert_eq!(std::mem::size_of::<(Arc<str>, SharedStr)>(), 40);
            assert_eq!(
                std::mem::size_of::<(Arc<str>, SharedStr)>(),
                std::mem::size_of::<(Arc<str>, String)>()
            );
            assert_eq!(std::mem::size_of::<(SharedStr, SharedStr)>(), 48);
        }
    }

    #[test]
    fn shared_str_positive_slices_share_one_buffer() {
        let head: Arc<str> = Arc::from("host=api.example; accept=*/*");
        let host = SharedStr::slice(&head, 5..16).unwrap();
        let accept = SharedStr::slice(&head, 25..28).unwrap();
        assert_eq!(host, "api.example");
        assert_eq!(accept, "*/*");
        assert!(host.shares_buffer_with(&accept));
        // the buffer, the two values
        assert_eq!(Arc::strong_count(&head), 3);
        let copy = host.clone();
        assert_eq!(Arc::strong_count(&head), 4);
        assert_eq!(copy, host);
        drop((host, accept, copy));
        assert_eq!(Arc::strong_count(&head), 1);
    }

    #[test]
    fn shared_str_positive_whole_empty_and_conversions() {
        let whole = SharedStr::new(Arc::from("abc"));
        assert_eq!(whole.as_str(), "abc");
        assert_eq!(SharedStr::default(), "");
        assert_eq!(SharedStr::from(""), "");
        assert!(SharedStr::default().shares_buffer_with(&SharedStr::from(String::new())));
        let s = SharedStr::from(String::from("värde"));
        assert_eq!(s, "värde");
        assert_eq!(s, String::from("värde"));
        assert_eq!("värde", s);
        assert_eq!(String::from(s.clone()), "värde");
        assert_eq!(s.to_string(), "värde");
        assert_eq!(format!("{s:?}"), "\"värde\"");
        assert_eq!(s.len(), 6); // str methods through Deref
        assert!(s.eq_ignore_ascii_case("VäRDE"));
        let empty_range = SharedStr::slice(&Arc::from("abc"), 1..1).unwrap();
        assert_eq!(empty_range, "");
    }

    #[test]
    fn shared_str_positive_narrow_keeps_the_buffer() {
        let cookie = SharedStr::from("  pw_theme=dark ; pw_locale=en-GB ");
        let mut seen = Vec::new();
        for pair in cookie.as_str().split(';') {
            let (name, value) = pair.trim().split_once('=').unwrap();
            let value = cookie.narrow(value.trim()).unwrap();
            assert!(value.shares_buffer_with(&cookie));
            seen.push((name.to_owned(), value));
        }
        assert_eq!(seen[0].1, "dark");
        assert_eq!(seen[1].1, "en-GB");
        // narrowing a narrowed value stays relative to the buffer
        let locale = seen[1].1.clone();
        assert_eq!(locale.narrow(&locale[3..]).unwrap(), "GB");
        assert_eq!(cookie.narrow("").map(|s| s.to_string()), None);
        assert_eq!(cookie.narrow(&cookie[..0]).unwrap(), "");
    }

    #[test]
    fn shared_str_positive_map_key_and_json() {
        let mut m: HashMap<SharedStr, u32> = HashMap::new();
        m.insert(SharedStr::from("x-tenant-id"), 7);
        assert_eq!(m.get("x-tenant-id"), Some(&7)); // Borrow<str> and the str hash
        let mut v = vec![SharedStr::from("b"), SharedStr::from("a")];
        v.sort();
        assert_eq!(v, ["a", "b"]);
        let json = serde_json::to_string(&SharedStr::from("a\"b")).unwrap();
        assert_eq!(json, "\"a\\\"b\"");
        let back: SharedStr = serde_json::from_str(&json).unwrap();
        assert_eq!(back, "a\"b");
    }

    #[test]
    fn shared_str_negative_bad_ranges_are_refused() {
        let buf: Arc<str> = Arc::from("aé");
        assert!(SharedStr::slice(&buf, 0..4).is_none(), "past the end");
        assert!(SharedStr::slice(&buf, 2..1).is_none(), "reversed");
        assert!(SharedStr::slice(&buf, 0..2).is_none(), "inside a character");
        assert!(SharedStr::slice(&buf, 0..3).is_some());
    }

    #[test]
    fn shared_str_negative_narrow_refuses_text_from_elsewhere() {
        let a = SharedStr::from("alpha beta");
        let other = String::from("beta");
        assert!(a.narrow(&other).is_none(), "equal text in another buffer");
        let part = SharedStr::slice(&Arc::from("alpha beta"), 0..5).unwrap();
        assert!(part.narrow(" beta").is_none());
        // a slice that starts inside but runs past the end of a narrowed value
        let whole = SharedStr::from("alpha beta");
        let first = whole.narrow(&whole[..5]).unwrap();
        assert!(first.narrow(&whole[3..8]).is_none());
    }

    #[test]
    fn shared_str_positive_from_fmt_formats_like_format() {
        let n = 30_u64;
        assert_eq!(SharedStr::from_fmt(format_args!("{n}")), "30");
        assert_eq!(
            SharedStr::from_fmt(format_args!("{};dur={:.3}", "app", 12.3456)),
            format!("{};dur={:.3}", "app", 12.3456)
        );
        // no arguments: the literal itself
        assert_eq!(SharedStr::from_fmt(format_args!("no-store")), "no-store");
        assert_eq!(SharedStr::from_fmt(format_args!("")), "");
        // non-ASCII text
        assert_eq!(
            SharedStr::from_fmt(format_args!("{}", "Côte 東京")),
            "Côte 東京"
        );
    }

    #[test]
    fn shared_str_negative_from_fmt_text_longer_than_the_stack_scratch() {
        // Past FORMAT_INLINE bytes the scratch spills to the heap; the text is still whole.
        let long = "x".repeat(FORMAT_INLINE * 3 + 1);
        let v = SharedStr::from_fmt(format_args!("{long}-{}", 7));
        assert_eq!(v.len(), FORMAT_INLINE * 3 + 3);
        assert!(v.ends_with("x-7"));
        // exactly at the boundary
        let edge = "é".repeat(FORMAT_INLINE / 2);
        assert_eq!(SharedStr::from_fmt(format_args!("{edge}")), edge);
    }
}
