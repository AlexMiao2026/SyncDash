//! Path text normalization: the repo's one and only comparison-key implementation.
//!
//! Folding = NFC plus (optionally) case. NFC cannot be skipped: macOS/APFS writes NFD by default, and
//! without that step the same name is not the same name to compare and to filter — an NFD path slips
//! out from under the exclude mask.

use unicode_normalization::{is_nfc_quick, IsNormalized, UnicodeNormalization};

/// Comparison key: NFC normalization plus (optionally) case-folding. **Matching only, never I/O** —
/// always write the original string to disk, or you create a renamed file on the far side.
pub fn norm_key(p: &str, case_insensitive: bool) -> String {
    let mut key = String::with_capacity(p.len());
    append_norm_key(&mut key, p, case_insensitive);
    key
}

/// An index can pack keys together without allocating a temporary string per path.
pub(crate) fn append_norm_key(keys: &mut String, p: &str, case_insensitive: bool) {
    let start = keys.len();
    if p.is_ascii() {
        keys.push_str(p);
        if case_insensitive {
            keys[start..].make_ascii_uppercase();
        }
    } else if is_nfc_quick(p.chars()) == IsNormalized::Yes {
        if case_insensitive {
            keys.push_str(&p.to_uppercase());
        } else {
            keys.push_str(p);
        }
    } else if case_insensitive {
        keys.extend(p.nfc().flat_map(char::to_uppercase));
    } else {
        keys.extend(p.nfc());
    }
}

/// Folding for the case-insensitive case (equivalent to `norm_key(p, true)`).
pub fn fold(p: &str) -> String {
    norm_key(p, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two spellings of "é": NFC is the single code point U+00E9, NFD is "e" + the combining accent U+0301.
    const NFC_E: &str = "caf\u{00e9}.txt";
    const NFD_E: &str = "cafe\u{0301}.txt";

    #[test]
    fn nfd_and_nfc_spellings_fold_together() {
        // This is the heart of the divergence: without NFC the two strings are unequal,
        // so filter fails to recognize the very file compare recognizes
        assert_ne!(
            NFC_E, NFD_E,
            "premise: the two spellings really do differ byte-wise"
        );
        assert_eq!(norm_key(NFC_E, false), norm_key(NFD_E, false));
        assert_eq!(norm_key(NFC_E, true), norm_key(NFD_E, true));
    }

    #[test]
    fn case_folding_is_opt_in() {
        assert_eq!(norm_key("A/b.TXT", false), "A/b.TXT");
        assert_eq!(norm_key("A/b.TXT", true), "A/B.TXT");
    }

    #[test]
    fn packed_keys_preserve_nfc_then_uppercase_across_path_boundaries() {
        let paths = [
            "a/B",
            NFC_E,
            NFD_E,
            "ß/straße",
            "Ελληνικά",
            "混合Case",
            "i\u{0307}",
        ];
        for insensitive in [true, false] {
            let mut keys = String::new();
            for path in paths {
                let start = keys.len();
                append_norm_key(&mut keys, path, insensitive);
                let nfc: String = path.nfc().collect();
                let expected = if insensitive { nfc.to_uppercase() } else { nfc };
                assert_eq!(&keys[start..], expected);
            }
        }
    }

    #[test]
    fn fold_matches_case_insensitive_norm_key() {
        // The CJK entry is fixture data, not prose: it covers folding a mixed
        // non-ASCII/ASCII string. Anglicizing it would delete the coverage.
        for s in ["A/b.TXT", NFC_E, NFD_E, "", "混合Case"] {
            assert_eq!(fold(s), norm_key(s, true));
        }
    }
}
