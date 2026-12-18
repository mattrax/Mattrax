use crate::{Error, Result};
const MAX_DEPTH: u32 = 64;
fn der<T>(message: &str) -> Result<T> {
    Err(Error::Der(message.to_owned()))
}
struct Tag {
    class: u8,
    constructed: bool,
    number: u32,
}
fn parse_tag(input: &[u8]) -> Result<(Tag, usize)> {
    let (&first, rest) = input
        .split_first()
        .ok_or_else(|| Error::Der("unexpected end of input".into()))?;
    let mut number = u32::from(first & 0x1f);
    let mut pos = 1;
    if number == 0x1f {
        number = 0;
        let mut done = false;
        for (index, &byte) in rest.iter().enumerate() {
            if index >= 5 {
                return der("tag number too large");
            }
            number = number
                .checked_shl(7)
                .ok_or_else(|| Error::Der("tag number overflow".into()))?
                | u32::from(byte & 0x7f);
            pos += 1;
            if byte & 0x80 == 0 {
                done = true;
                break;
            }
        }
        if !done {
            return der("truncated tag number");
        }
    }
    let tag = Tag {
        class: first >> 6,
        constructed: first & 0x20 != 0,
        number,
    };
    Ok((tag, pos))
}
enum Length {
    Definite(usize),
    Indefinite,
}
fn parse_length(input: &[u8]) -> Result<(Length, usize)> {
    let (&first, rest) = input
        .split_first()
        .ok_or_else(|| Error::Der("missing length".into()))?;
    if first < 0x80 {
        return Ok((Length::Definite(usize::from(first)), 1));
    }
    if first == 0x80 {
        return Ok((Length::Indefinite, 1));
    }
    let count = usize::from(first & 0x7f);
    if count == 0 || count > 8 || rest.len() < count {
        return der("invalid length encoding");
    }
    let mut len = 0usize;
    for &byte in &rest[..count] {
        len = len
            .checked_shl(8)
            .map(|value| value | usize::from(byte))
            .ok_or_else(|| Error::Der("length overflow".into()))?;
    }
    Ok((Length::Definite(len), 1 + count))
}
fn encode_tag(tag: &Tag, out: &mut Vec<u8>) {
    let prefix = (tag.class << 6) | if tag.constructed { 0x20 } else { 0 };
    if tag.number < 31 {
        out.push(prefix | tag.number as u8);
        return;
    }
    out.push(prefix | 0x1f);
    let mut buf = [0u8; 5];
    let mut value = tag.number;
    let mut count = 0;
    while value != 0 {
        buf[count] = (value & 0x7f) as u8;
        count += 1;
        value >>= 7;
    }
    for index in (0..count).rev() {
        out.push(buf[index] | if index > 0 { 0x80 } else { 0 });
    }
}
fn encode_length(len: usize, out: &mut Vec<u8>) {
    let bytes = len.to_be_bytes();
    let first = bytes.iter().position(|&b| b != 0);
    let first = first.unwrap_or(bytes.len() - 1);
    let bytes = &bytes[first..];
    if bytes.len() == 1 && bytes[0] < 0x80 {
        out.push(bytes[0]);
    } else {
        out.push(0x80 | bytes.len() as u8);
        out.extend_from_slice(bytes);
    }
}
pub(crate) fn normalize_ber(input: &[u8]) -> Result<Vec<u8>> {
    let (out, rest) = normalize_one(input, 0)?;
    if !rest.is_empty() {
        return der("trailing data after ASN.1 value");
    }
    Ok(out)
}
fn normalize_children(mut input: &[u8], depth: u32, indefinite: bool) -> Result<(Vec<u8>, &[u8])> {
    let mut content = Vec::new();
    loop {
        if indefinite {
            match input {
                [0, 0, ..] => return Ok((content, &input[2..])),
                [_, _, ..] => {}
                [] | [_] => return der("unterminated indefinite length value"),
            }
        } else if input.is_empty() {
            return Ok((content, input));
        }
        let (child, next) = normalize_one(input, depth + 1)?;
        if next.len() == input.len() {
            return der("no progress parsing ASN.1");
        }
        content.extend_from_slice(&child);
        input = next;
    }
}
fn normalize_one(input: &[u8], depth: u32) -> Result<(Vec<u8>, &[u8])> {
    if depth > MAX_DEPTH {
        return der("ASN.1 nesting too deep");
    }
    let (tag, tag_width) = parse_tag(input)?;
    let after_tag = &input[tag_width..];
    let (length, len_len) = parse_length(after_tag)?;
    let start = tag_width + len_len;
    let rebuild = |content: &[u8]| {
        let mut out = Vec::with_capacity(content.len() + 8);
        encode_tag(&tag, &mut out);
        encode_length(content.len(), &mut out);
        out.extend_from_slice(content);
        out
    };
    match length {
        Length::Definite(len) => {
            let end = start
                .checked_add(len)
                .ok_or_else(|| Error::Der("length overflow".into()))?;
            if end > input.len() {
                return der("truncated ASN.1 value");
            }
            let body = &input[start..end];
            let rest = &input[end..];
            if !tag.constructed {
                return Ok((rebuild(body), rest));
            }
            let (content, _) = normalize_children(body, depth, false)?;
            Ok((rebuild(&content), rest))
        }
        Length::Indefinite => {
            if !tag.constructed {
                return der("indefinite length on primitive value");
            }
            let (content, rest) = normalize_children(&input[start..], depth, true)?;
            Ok((rebuild(&content), rest))
        }
    }
}
