//! Small text and clock primitives shared across crates.
//!
//! UTF-8 truncation used to be copied as an eight-line `is_char_boundary` loop
//! in eight places. Each copy was correct; the risk was the ninth one, and a
//! truncation that cuts a CJK character in half reads as corrupted data rather
//! than as a display cap.

/// The longest prefix of `value` no longer than `max_bytes` that still ends on a
/// UTF-8 boundary. Returns the whole value when it already fits.
pub fn truncate_utf8(value: &str, max_bytes: usize) -> &str {
    if value.len() <= max_bytes {
        return value;
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

/// Unix milliseconds, or 0 when the clock is before the epoch.
///
/// A clock before 1970 is a broken clock, not a reason to refuse to write a
/// timestamp. Callers that need a hard error (the session store's seq fence)
/// still check it themselves.
pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncation_never_splits_a_character() {
        let value = "a界b";
        assert_eq!(truncate_utf8(value, 5), "a界b", "the value fits exactly");
        assert_eq!(truncate_utf8(value, 4), "a界", "the rune ends exactly at 4");
        assert_eq!(truncate_utf8(value, 3), "a");
        assert_eq!(
            truncate_utf8(value, 2),
            "a",
            "a cut inside the rune walks back to 1"
        );
        assert_eq!(truncate_utf8(value, 1), "a");
        assert_eq!(truncate_utf8(value, 0), "");
        assert_eq!(truncate_utf8("short", 99), "short");
    }
}
