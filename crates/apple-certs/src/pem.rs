use base64::Engine;

use crate::{Error, Result};

#[derive(Clone, Debug)]
pub(crate) struct PemBlock {
    pub label: String,
    pub der: Vec<u8>,
}

pub(crate) fn decode_base64(input: &str) -> Result<Vec<u8>> {
    let mut cleaned = String::with_capacity(input.len());
    for ch in input.chars() {
        if !ch.is_ascii_whitespace() {
            cleaned.push(ch);
        }
    }
    base64::engine::general_purpose::STANDARD
        .decode(cleaned.as_bytes())
        .map_err(|err| Error::Pem(format!("invalid base64: {err}")))
}

pub(crate) fn parse_blocks(input: &str) -> Result<Vec<PemBlock>> {
    let mut blocks = Vec::new();
    let mut cursor = 0usize;
    while let Some(rel_start) = input[cursor..].find("-----BEGIN ") {
        let begin_idx = cursor + rel_start;
        let after_begin = begin_idx + "-----BEGIN ".len();
        let line_end = input[after_begin..]
            .find('\n')
            .map(|offset| after_begin + offset)
            .unwrap_or(input.len());
        let header_line = input[begin_idx..line_end].trim_end_matches('\r');
        let label = header_line
            .strip_prefix("-----BEGIN ")
            .and_then(|line| line.strip_suffix("-----"))
            .ok_or_else(|| Error::Pem("malformed PEM header".into()))?
            .trim();
        if label.is_empty() {
            return Err(Error::Pem("empty PEM label".into()));
        }
        let content_start = if line_end < input.len() {
            line_end + 1
        } else {
            line_end
        };
        let end_marker = format!("-----END {label}-----");
        let end_rel = input[content_start..]
            .find(&end_marker)
            .ok_or_else(|| Error::Pem(format!("missing PEM end marker for {label}")))?;
        let end_start = content_start + end_rel;
        let der = decode_base64(&input[content_start..end_start])?;
        blocks.push(PemBlock {
            label: label.to_string(),
            der,
        });
        cursor = end_start + end_marker.len();
    }
    Ok(blocks)
}

pub(crate) fn encode_block(label: &str, der: &[u8]) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = String::new();
    out.push_str("-----BEGIN ");
    out.push_str(label);
    out.push_str("-----\n");
    let bytes = encoded.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let end = (pos + 64).min(bytes.len());
        out.push_str(&encoded[pos..end]);
        out.push('\n');
        pos = end;
    }
    out.push_str("-----END ");
    out.push_str(label);
    out.push_str("-----\n");
    out
}
