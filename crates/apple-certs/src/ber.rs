use crate::Result;
const MAX_DEPTH: u32 = 64;
fn der<T>(message: &str) -> Result<T> {
    Err(crate::Error::Der(message.to_owned()))
}
struct Tag {
    class: u8,
    constructed: bool,
    number: u32,
}
fn parse_tag(input: &[u8]) -> Result<(Tag, usize)> {
    let (&first, mut rest) = input
        .split_first()
        .ok_or_else(|| crate::Error::Der("unexpected end of input".into()))?;
    let class = first >> 6;
    let constructed = first & 0x20 != 0;
    let mut number = u32::from(first & 0x1f);
    let mut pos = 1;
    if number == 0x1f {
        number = 0;
        let mut count = 0;
        loop {
            let (&byte, tail) = rest
                .split_first()
                .ok_or_else(|| crate::Error::Der("truncated tag number".into()))?;
            rest = tail;
            pos += 1;
            count += 1;
            if count > 5 {
                return der("tag number too large");
            }
            number = number
                .checked_shl(7)
                .ok_or_else(|| crate::Error::Der("tag number overflow".into()))?
                | u32::from(byte & 0x7f);
            if byte & 0x80 == 0 {
                break;
            }
        }
    }
    Ok((
        Tag {
            class,
            constructed,
            number,
        },
        pos,
    ))
}
enum Length {
    Definite(usize),
    Indefinite,
}
fn parse_length(input: &[u8]) -> Result<(Length, usize)> {
    let (&first, rest) = input
        .split_first()
        .ok_or_else(|| crate::Error::Der("missing length".into()))?;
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
    let len = rest[..count]
        .iter()
        .try_fold(0usize, |len, &b| {
            len.checked_shl(8).map(|v| v | usize::from(b))
        })
        .ok_or_else(|| crate::Error::Der("length overflow".into()))?;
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
    loop {
        buf[count] = (value & 0x7f) as u8;
        count += 1;
        value >>= 7;
        if value == 0 {
            break;
        }
    }
    while count > 0 {
        count -= 1;
        out.push(buf[count] | if count > 0 { 0x80 } else { 0 });
    }
}
fn encode_length(len: usize, out: &mut Vec<u8>) {
    let bytes = len.to_be_bytes();
    let first = bytes
        .iter()
        .position(|&b| b != 0)
        .unwrap_or(bytes.len() - 1);
    if first == bytes.len() - 1 && bytes[first] < 0x80 {
        out.push(bytes[first]);
    } else {
        out.push(0x80 | (bytes.len() - first) as u8);
        out.extend_from_slice(&bytes[first..]);
    }
}
pub(crate) fn normalize_ber(input: &[u8]) -> Result<Vec<u8>> {
    let (out, rest) = normalize_one(input, 0)?;
    if !rest.is_empty() {
        return der("trailing data after ASN.1 value");
    }
    Ok(out)
}
fn normalize_one(input: &[u8], depth: u32) -> Result<(Vec<u8>, &[u8])> {
    if depth > MAX_DEPTH {
        return der("ASN.1 nesting too deep");
    }
    let (tag, tag_width) = parse_tag(input)?;
    let after_tag = input
        .get(tag_width..)
        .ok_or_else(|| crate::Error::Der("truncated tag".into()))?;
    let (length, len_len) = parse_length(after_tag)?;
    let start = tag_width
        .checked_add(len_len)
        .ok_or_else(|| crate::Error::Der("length overflow".into()))?;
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
                .ok_or_else(|| crate::Error::Der("length overflow".into()))?;
            if end > input.len() {
                return der("truncated ASN.1 value");
            }
            let body = &input[start..end];
            let rest = &input[end..];
            if !tag.constructed {
                return Ok((rebuild(body), rest));
            }
            let mut content = Vec::new();
            let mut remaining = body;
            while !remaining.is_empty() {
                let (child, next) = normalize_one(remaining, depth + 1)?;
                if next.len() == remaining.len() {
                    return der("no progress parsing ASN.1");
                }
                content.extend_from_slice(&child);
                remaining = next;
            }
            Ok((rebuild(&content), rest))
        }
        Length::Indefinite => {
            if !tag.constructed {
                return der("indefinite length on primitive value");
            }
            let mut content = Vec::new();
            let mut pos = start;
            loop {
                if pos + 2 > input.len() {
                    return der("unterminated indefinite length value");
                }
                if input[pos] == 0 && input[pos + 1] == 0 {
                    return Ok((rebuild(&content), &input[pos + 2..]));
                }
                let tail = &input[pos..];
                let (child, next) = normalize_one(tail, depth + 1)?;
                if next.len() == tail.len() {
                    return der("no progress parsing ASN.1");
                }
                content.extend_from_slice(&child);
                pos = input.len() - next.len();
            }
        }
    }
}
