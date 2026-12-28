//! Decoder for FILE_NOTIFY_INFORMATION. Both halves of a rename are dirty.
//! A truncated offset or an invalid UTF-16 name invalidates the entire buffer.

pub(super) fn decode(mut bytes: &[u8]) -> Option<Vec<String>> {
    let mut paths = Vec::new();
    loop {
        let word =
            |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize);
        let next = word(0)?;
        let action = word(4)?;
        let len = word(8)?;
        if !(1..=5).contains(&action) || len == 0 || !len.is_multiple_of(2) {
            return None;
        }
        let end = len.checked_add(12)?;
        let chars: Vec<u16> = bytes
            .get(12..end)?
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect();
        let path = String::from_utf16(&chars).ok()?.replace('\\', "/");
        crate::foundation::path::RootRelativePath::try_from(path.as_str()).ok()?;
        paths.push(path);
        if next == 0 {
            return Some(paths);
        }
        if next < end || !next.is_multiple_of(4) {
            return None;
        }
        bytes = bytes.get(next..)?;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn malformed_names_or_offsets_drop_the_whole_batch() {
        let mut bytes = vec![0, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, b'a', 0];
        assert_eq!(super::decode(&bytes).unwrap(), ["a"]);
        bytes[0] = 4;
        assert!(super::decode(&bytes).is_none());
        bytes[0] = 0;
        bytes[13] = 0xd8;
        assert!(super::decode(&bytes).is_none());
    }
}
