//! BLAKE3 digests use 64 lowercase hexadecimal characters. A `~` prefix marks sampled evidence,
//! which can detect changes but cannot verify a whole file. Compare `result_id` is an unrelated
//! 128-bit token identifying evidence.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

/// The number of hex characters in a BLAKE3-256 digest.
const BLAKE3_HEX_LENGTH: usize = 64;

/// Require 64 lowercase hex characters so equal digests always compare byte-for-byte.
pub fn is_blake3_hex(value: &str) -> bool {
    value.len() == BLAKE3_HEX_LENGTH
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The marker a plan puts in front of a digest taken from samples rather than the whole file.
pub const SAMPLED_PREFIX: char = '~';

/// Whether a recorded plan hash is sampled, and therefore **not** something to verify a copy
/// against.
pub fn is_sampled_digest(recorded: &str) -> bool {
    recorded.starts_with(SAMPLED_PREFIX)
}

/// Return `None` for sampled digests. Only whole-file hashes can verify a copy.
pub fn verifiable_digest(recorded: &str) -> Option<&str> {
    (!is_sampled_digest(recorded)).then_some(recorded)
}

/// The digest body with any sampled marker removed.
pub fn digest_body(recorded: &str) -> &str {
    recorded.strip_prefix(SAMPLED_PREFIX).unwrap_or(recorded)
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(transparent)]
pub struct Blake3Digest(String);

impl Blake3Digest {
    pub fn parse(value: impl Into<String>) -> Result<Self, DigestError> {
        let value = value.into();
        if !is_blake3_hex(&value) {
            return Err(DigestError(value));
        }
        Ok(Self(value))
    }

    pub fn hash_bytes(bytes: &[u8]) -> Self {
        Self(blake3::hash(bytes).to_hex().to_string())
    }

    pub fn from_hash(hash: blake3::Hash) -> Self {
        Self(hash.to_hex().to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

impl fmt::Display for Blake3Digest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Blake3Digest {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::parse(value).map_err(serde::de::Error::custom)
    }
}

impl TryFrom<String> for Blake3Digest {
    type Error = DigestError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl TryFrom<&str> for Blake3Digest {
    type Error = DigestError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DigestError(String);

impl fmt::Display for DigestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "invalid BLAKE3 digest {:?}: expected exactly {BLAKE3_HEX_LENGTH} lowercase hexadecimal characters",
            self.0
        )
    }
}

impl std::error::Error for DigestError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_sixty_four_lowercase_hex_characters_are_a_digest() {
        let valid = "a".repeat(64);
        assert!(is_blake3_hex(&valid));
        assert!(Blake3Digest::parse(valid).is_ok());

        assert!(!is_blake3_hex(&"a".repeat(63)), "too short");
        assert!(!is_blake3_hex(&"a".repeat(65)), "too long");
        assert!(
            !is_blake3_hex(&"A".repeat(64)),
            "uppercase is a different string"
        );
        assert!(!is_blake3_hex(&"g".repeat(64)), "not hexadecimal");
        assert!(!is_blake3_hex(""), "empty");

        // The 32-character Compare result_id is not a digest and must not read as one.
        assert!(!is_blake3_hex(&"a".repeat(32)));
    }

    #[test]
    fn a_sampled_digest_is_never_verifiable() {
        let full = "b".repeat(64);
        let sampled = format!("~{full}");

        assert!(!is_sampled_digest(&full));
        assert_eq!(verifiable_digest(&full), Some(full.as_str()));
        assert_eq!(digest_body(&full), full);

        assert!(is_sampled_digest(&sampled));
        assert_eq!(
            verifiable_digest(&sampled),
            None,
            "a sampled digest describes windows, not the whole stream; verifying against it would \
             fail every copy"
        );
        assert_eq!(digest_body(&sampled), full);
    }
}
