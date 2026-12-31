//! `Dev/typescript/core/shared/format.ts` must match these base-1024 units and rounding rules,
//! including ties at one decimal place.

/// Dry-run summaries must name `--apply` so users know how to authorize writes.
pub const DRY_RUN_HINT: &str = "dry-run (rerun with --apply)";

/// Byte count → `1.5 MiB`. Under 1 KiB there are no decimals, just `938 B`.
pub fn human_bytes(n: u64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_use_binary_units_and_drop_decimals_under_1k() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(938), "938 B");
        assert_eq!(human_bytes(1024), "1.0 KiB");
        assert_eq!(human_bytes(1024 * 1024 * 3 / 2), "1.5 MiB");
        assert_eq!(human_bytes(1024u64.pow(4)), "1.0 TiB");
        assert_eq!(human_bytes(1024u64.pow(5)), "1024.0 TiB");
    }

    /// `.25` and `.75` are the only exact one-decimal ties for binary fractions. Keep GUI rounding
    /// to even in sync.
    #[test]
    fn an_exact_tenth_tie_rounds_to_the_even_tenth() {
        assert_eq!(human_bytes(1280), "1.2 KiB");
        assert_eq!(human_bytes(1792), "1.8 KiB");
        assert_eq!(human_bytes(1024 * 1024 * 5 / 4), "1.2 MiB");
    }
}
