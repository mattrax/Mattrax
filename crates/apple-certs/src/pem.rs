use crate::{Error, Result};
use base64::Engine;
#[derive(Clone, Debug)]
pub(crate) struct PemBlock {
    pub label: String,
    pub der: Vec<u8>,
}
pub(crate) fn decode_base64(input: &str) -> Result<Vec<u8>> {
    let cleaned: String = input.split_ascii_whitespace().collect();
    let decoded = base64::engine::general_purpose::STANDARD.decode(cleaned.as_bytes());
    decoded.map_err(|err| Error::Pem(format!("invalid base64: {err}")))
}
pub(crate) fn parse_blocks(input: &str) -> Result<Vec<PemBlock>> {
    let mut blocks = Vec::new();
    let mut rest = input;
    while let Some(begin) = rest.find("-----BEGIN ") {
        rest = &rest[begin..];
        let line_end = rest.find('\n').unwrap_or(rest.len());
        let header = rest[..line_end].trim_end_matches('\r');
        let label = header
            .strip_prefix("-----BEGIN ")
            .and_then(|line| line.strip_suffix("-----"));
        let label = label.ok_or_else(|| Error::Pem("malformed PEM header".into()))?;
        let label = label.trim();
        if label.is_empty() {
            return Err(Error::Pem("empty PEM label".into()));
        }
        let body_start = (line_end + 1).min(rest.len());
        let end_marker = format!("-----END {label}-----");
        let after_begin = &rest[body_start..];
        let end = after_begin.find(&end_marker);
        let end = end.ok_or_else(|| Error::Pem(format!("missing PEM end marker for {label}")))?;
        let der = decode_base64(&after_begin[..end])?;
        let label = label.to_string();
        blocks.push(PemBlock { label, der });
        rest = &after_begin[end + end_marker.len()..];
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
