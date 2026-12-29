use base64::Engine;

use crate::{Error, Result};

#[derive(Clone, Debug)]
pub(crate) struct PemBlock {
    pub label: String,
    pub der: Vec<u8>,
}

pub(crate) fn decode_base64(input: &str) -> Result<Vec<u8>> {
    let cleaned: String = input.split_ascii_whitespace().collect();
    base64::engine::general_purpose::STANDARD
        .decode(cleaned.as_bytes())
        .map_err(|err| Error::Pem(format!("invalid base64: {err}")))
}

pub(crate) fn parse_blocks(input: &str) -> Result<Vec<PemBlock>> {
    let mut blocks = Vec::new();
    let mut rest = input;
    while let Some(begin) = rest.find("-----BEGIN ") {
        rest = &rest[begin..];
        let line_end = rest.find('\n').unwrap_or(rest.len());
        let label = rest[..line_end]
            .trim_end_matches('\r')
            .strip_prefix("-----BEGIN ")
            .and_then(|line| line.strip_suffix("-----"))
            .ok_or_else(|| Error::Pem("malformed PEM header".into()))?
            .trim();
        if label.is_empty() {
            return Err(Error::Pem("empty PEM label".into()));
        }
        let body = &rest[(line_end + 1).min(rest.len())..];
        let end_marker = format!("-----END {label}-----");
        let end = body
            .find(&end_marker)
            .ok_or_else(|| Error::Pem(format!("missing PEM end marker for {label}")))?;
        blocks.push(PemBlock {
            label: label.to_string(),
            der: decode_base64(&body[..end])?,
        });
        rest = &body[end + end_marker.len()..];
    }
    Ok(blocks)
}

pub(crate) fn encode_block(label: &str, der: &[u8]) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for pos in (0..encoded.len()).step_by(64) {
        out.push_str(&encoded[pos..(pos + 64).min(encoded.len())]);
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}
