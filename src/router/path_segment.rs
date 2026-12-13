//! Path segment percent-decoding (RFC 3986).
//!
//! Story 10.3 — inbound path params are decoded here before handlers see them.
//! This is **not** form-urlencoded: `+` is a literal plus, never a space.

use crate::shared_str::SharedStr;
use smallvec::SmallVec;

/// Decode a single path segment with RFC 3986 percent-decoding.
///
/// # Policy (aligned with Story 10.2 “no panic”, path-specific for `+`)
///
/// - `%20` → space; UTF-8 multi-byte sequences decode to Unicode
/// - `+` is **not** converted to space (unlike query form-urlencoded)
/// - Truncated / illegal `%` sequences: left as literal text when
///   `urlencoding::decode` succeeds with pass-through; on UTF-8 errors,
///   fall back to lossy decode (`U+FFFD`)
/// - Decode **once** — `%2520` becomes `%20`, not a space
///
/// Never panics.
#[must_use]
pub fn decode_path_segment(segment: &str) -> String {
    match urlencoding::decode(segment) {
        Ok(decoded) => decoded.into_owned(),
        Err(_) => {
            // Invalid UTF-8 after percent-decoding: lossy replacement.
            percent_decode_lossy(segment)
        }
    }
}

/// [`decode_path_segment`] into a [`SharedStr`], for the router: one allocation whatever the
/// segment holds (a segment with a `%` is decoded on the stack first, up to
/// [`DECODE_INLINE`] bytes), where decoding to a `String` and converting would cost two.
///
/// Same result as [`decode_path_segment`] for every input (a unit test compares them).
#[must_use]
pub(crate) fn decode_path_segment_shared(segment: &str) -> SharedStr {
    if !segment.as_bytes().contains(&b'%') {
        return SharedStr::from(segment);
    }
    let mut out: SmallVec<[u8; DECODE_INLINE]> = SmallVec::new();
    percent_decode_into(segment, &mut out);
    SharedStr::from(String::from_utf8_lossy(&out).as_ref())
}

/// Bytes of a decoded segment held on the stack by [`decode_path_segment_shared`].
const DECODE_INLINE: usize = 128;

fn percent_decode_lossy(input: &str) -> String {
    let mut out: SmallVec<[u8; DECODE_INLINE]> = SmallVec::new();
    percent_decode_into(input, &mut out);
    String::from_utf8_lossy(&out).into_owned()
}

/// Percent-decodes `input` onto `out`; an illegal or truncated `%` sequence stays as it is.
fn percent_decode_into(input: &str, out: &mut SmallVec<[u8; DECODE_INLINE]>) {
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (from_hex(bytes[i + 1]), from_hex(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
}

fn from_hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_path_segment_positive_p1_space() {
        assert_eq!(decode_path_segment("Western%20Cape"), "Western Cape");
    }

    #[test]
    fn decode_path_segment_positive_p2_accented() {
        assert_eq!(decode_path_segment("C%C3%B4te"), "Côte");
    }

    #[test]
    fn decode_path_segment_positive_p3_unreserved() {
        assert_eq!(decode_path_segment("simple-id._~"), "simple-id._~");
    }

    #[test]
    fn decode_path_segment_positive_p4_encoded_slash() {
        assert_eq!(decode_path_segment("a%2Fb"), "a/b");
    }

    #[test]
    fn decode_path_segment_positive_p5_cjk() {
        assert_eq!(decode_path_segment("%E6%9D%B1%E4%BA%AC"), "東京");
    }

    #[test]
    fn decode_path_segment_negative_n1_plus_not_space() {
        assert_eq!(decode_path_segment("Western+Cape"), "Western+Cape");
    }

    #[test]
    fn decode_path_segment_negative_n2_truncated_percent() {
        assert_eq!(decode_path_segment("%"), "%");
        assert_eq!(decode_path_segment("%2"), "%2");
    }

    #[test]
    fn decode_path_segment_negative_n3_illegal_hex() {
        assert_eq!(decode_path_segment("%GG"), "%GG");
    }

    #[test]
    fn decode_path_segment_negative_n4_encoded_dotdot() {
        assert_eq!(decode_path_segment("%2E%2E"), "..");
    }

    #[test]
    fn decode_path_segment_negative_n5_decode_once() {
        assert_eq!(decode_path_segment("%2520"), "%20");
    }

    #[test]
    fn decode_path_segment_negative_n6_nul() {
        assert_eq!(decode_path_segment("a%00b"), "a\0b");
    }

    #[test]
    fn decode_path_segment_negative_n7_overlong_or_invalid_utf8() {
        // Lone %FF is not valid UTF-8 → lossy U+FFFD, no panic
        assert_eq!(decode_path_segment("%FF"), "\u{FFFD}");
    }

    #[test]
    fn decode_path_segment_negative_n8_control_tab() {
        assert_eq!(decode_path_segment("a%09b"), "a\tb");
    }

    /// Every string of up to `len` symbols over `alphabet`.
    fn strings(alphabet: &[&str], len: usize) -> Vec<String> {
        let mut all = vec![String::new()];
        let mut last = all.clone();
        for _ in 0..len {
            let mut next = Vec::new();
            for s in &last {
                for a in alphabet {
                    next.push(format!("{s}{a}"));
                }
            }
            all.extend(next.iter().cloned());
            last = next;
        }
        all
    }

    #[test]
    fn decode_path_segment_shared_positive_same_as_decode_path_segment() {
        // The router's one-allocation decoder against the documented one, over every string of
        // up to 5 symbols that can start, continue, truncate or break a `%` sequence or a UTF-8
        // character, and over the cases of the tests above.
        let alphabet = ["%", "4", "1", "F", "g", "C3", "B4", "+", "/", "a"];
        let mut n = 0;
        for s in strings(&alphabet, 5) {
            assert_eq!(
                decode_path_segment_shared(&s).as_str(),
                decode_path_segment(&s),
                "segment {s:?}"
            );
            n += 1;
        }
        assert!(n > 100_000, "{n} segments compared");
        for s in [
            "Western%20Cape",
            "C%C3%B4te",
            "simple-id._~",
            "a%2Fb",
            "%E6%9D%B1%E4%BA%AC",
            "Western+Cape",
            "%",
            "%2",
            "%GG",
            "%2E%2E",
            "%2520",
            "a%00b",
            "%FF",
            "",
            "caf\u{e9}%",
            "%C3",
            "%C3%",
            "%C3%B",
            "\u{6771}%E4%BA%AC%",
        ] {
            assert_eq!(
                decode_path_segment_shared(s).as_str(),
                decode_path_segment(s),
                "{s:?}"
            );
        }
    }

    #[test]
    fn decode_path_segment_shared_negative_longer_than_the_stack_scratch() {
        let long = format!(
            "{}%20{}",
            "a".repeat(DECODE_INLINE * 2),
            "%C3%B4".repeat(DECODE_INLINE)
        );
        assert_eq!(
            decode_path_segment_shared(&long).as_str(),
            decode_path_segment(&long)
        );
        let bad = format!("{}%FF", "b".repeat(DECODE_INLINE * 2));
        assert_eq!(
            decode_path_segment_shared(&bad).as_str(),
            decode_path_segment(&bad)
        );
    }
}
