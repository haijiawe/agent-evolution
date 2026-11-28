//! Base64 in the two shapes this tree actually uses.
//!
//! There used to be five hand-written implementations (four in `server`, one in
//! `llm`) with different padding and error behaviour. A padding difference is
//! invisible until a WebSocket handshake or an attachment body fails in the
//! field, so the algorithms live here and callers choose the shape by name.

use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use base64::Engine as _;

/// Standard base64 **with** padding, as RFC 6455 §4.2.2 requires for
/// `Sec-WebSocket-Accept`.
pub fn base64_encode_padded(data: &[u8]) -> String {
    STANDARD.encode(data)
}

/// Strict standard base64, for an attachment body a client sent.
///
/// `None` for anything that is not exactly base64: a wrong character, a bad
/// length, padding in the middle, or whitespace. Being lenient here would mean
/// storing bytes that are not the ones the client thought it sent.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    STANDARD.decode(text).ok()
}

/// Unpadded base64, standard or URL-safe. The token and cursor want URL-safe;
/// every other caller here wants standard.
pub fn base64_encode(data: &[u8], url_safe: bool) -> String {
    if url_safe {
        URL_SAFE_NO_PAD.encode(data)
    } else {
        STANDARD_NO_PAD.encode(data)
    }
}

/// Unpadded base64url decoding. Padding is accepted when present because old
/// cursors in a resumed browser page may still carry it.
pub fn base64_url_decode(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text.trim_end_matches('=')).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_padding_and_url_safety_do_not_drift() {
        assert_eq!(base64_encode_padded(b"hi"), "aGk=");
        assert_eq!(base64_encode_padded(b"hello"), "aGVsbG8=");
        assert_eq!(base64_encode(b"hi", false), "aGk");
        assert_eq!(base64_encode(b"hi", true), "aGk");
        assert_eq!(base64_decode("aGk=").as_deref(), Some(&b"hi"[..]));
        assert_eq!(base64_decode("aGk"), None, "unpadded is not standard input");
        assert_eq!(base64_decode("a G k ="), None, "whitespace is not accepted");
        assert_eq!(
            base64_decode("aG=k"),
            None,
            "padding in the middle is not accepted"
        );
        assert_eq!(
            base64_url_decode("aGk").as_deref(),
            Some(&b"hi"[..]),
            "url-safe decoder accepts unpadded input"
        );
    }
}
