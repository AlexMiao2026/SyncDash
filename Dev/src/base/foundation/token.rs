//! Ledger, owner, stage, run and job IDs share one canonical encoding of 128 random bits as 32
//! lowercase hex characters.

/// Random bytes behind a 128-bit opaque identifier.
pub const TOKEN_BYTES: usize = 16;

/// Characters in the lowercase-hex spelling of a 128-bit identifier.
pub const TOKEN_HEX_LEN: usize = TOKEN_BYTES * 2;

/// Lowercase hexadecimal, two characters per byte.
pub fn hex_lower(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut spelled = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(spelled, "{byte:02x}").expect("writing into a String cannot fail");
    }
    spelled
}

/// Generate 128 random bits in lowercase hex. Callers classify entropy failures.
pub fn random_token_128() -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; TOKEN_BYTES];
    getrandom::fill(&mut bytes)?;
    Ok(hex_lower(&bytes))
}

/// Whether `value` is exactly `expected_len` lowercase hexadecimal characters. Uppercase is
/// refused because two spellings of one identifier would compare unequal as strings.
pub fn is_lower_hex(value: &str, expected_len: usize) -> bool {
    value.len() == expected_len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_generated_token_satisfies_the_validator() {
        let token = random_token_128().unwrap();
        assert_eq!(token.len(), TOKEN_HEX_LEN);
        assert!(is_lower_hex(&token, TOKEN_HEX_LEN));
        assert_ne!(token, random_token_128().unwrap());
    }

    #[test]
    fn uppercase_and_wrong_length_are_refused() {
        assert!(is_lower_hex("00ff", 4));
        assert!(!is_lower_hex("00FF", 4));
        assert!(!is_lower_hex("00ff", 5));
        assert!(!is_lower_hex("00fg", 4));
    }
}
