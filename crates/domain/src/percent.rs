//! Percent encoding for URL query strings and userinfo.

use std::fmt;

/// Why [`percent_decode`] rejected its input.
#[derive(Debug)]
pub enum PercentDecodeError {
    /// A `%` was not followed by two hex digits.
    InvalidEscape,
    /// The decoded bytes are not UTF-8.
    NotUtf8(std::string::FromUtf8Error),
}

impl fmt::Display for PercentDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidEscape => f.write_str("invalid percent escape"),
            Self::NotUtf8(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for PercentDecodeError {}

/// Decode percent-encoded text. When `plus_as_space` is set, `+` decodes to a
/// space as in `application/x-www-form-urlencoded` query strings.
pub fn percent_decode(input: &str, plus_as_space: bool) -> Result<String, PercentDecodeError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                let digit = |offset: usize| {
                    bytes
                        .get(index + offset)
                        .and_then(|byte| (*byte as char).to_digit(16))
                        .ok_or(PercentDecodeError::InvalidEscape)
                };
                out.push(((digit(1)? << 4) | digit(2)?) as u8);
                index += 3;
            }
            b'+' if plus_as_space => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out).map_err(PercentDecodeError::NotUtf8)
}

/// Percent-encode everything except the RFC 3986 unreserved characters.
pub fn percent_encode(input: &str) -> String {
    let mut out = String::new();
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plus_is_a_space_only_when_asked() {
        assert_eq!(
            percent_decode("a+b%2Bc", true).ok().as_deref(),
            Some("a b+c")
        );
        assert_eq!(
            percent_decode("a+b%2Bc", false).ok().as_deref(),
            Some("a+b+c")
        );
    }

    #[test]
    fn rejects_truncated_or_non_hex_escapes() {
        for input in ["%", "%4", "abc%", "%zz", "%+5"] {
            assert!(
                matches!(
                    percent_decode(input, true),
                    Err(PercentDecodeError::InvalidEscape)
                ),
                "{input}"
            );
        }
        assert!(matches!(
            percent_decode("%ff", true),
            Err(PercentDecodeError::NotUtf8(_))
        ));
    }

    #[test]
    fn encoding_round_trips() {
        let text = "a b+c/é~";
        assert_eq!(percent_encode(text), "a%20b%2Bc%2F%C3%A9~");
        assert_eq!(
            percent_decode(&percent_encode(text), false).ok().as_deref(),
            Some(text)
        );
    }
}
