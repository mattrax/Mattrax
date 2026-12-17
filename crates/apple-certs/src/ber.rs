use crate::{Error, Result};

pub(crate) const CLASS_UNIVERSAL: u8 = 0;
pub(crate) const CLASS_CONTEXT: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tag {
    pub class: u8,
    pub constructed: bool,
    pub number: u32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Tlv<'a> {
    pub tag: Tag,
    pub content: &'a [u8],
    pub raw: &'a [u8],
}

impl Tlv<'_> {
    #[cfg(test)]
    pub(crate) fn is_universal(&self, number: u32) -> bool {
        self.tag.class == CLASS_UNIVERSAL && self.tag.number == number
    }

    pub(crate) fn is_context(&self, number: u32) -> bool {
        self.tag.class == CLASS_CONTEXT && self.tag.number == number
    }
}

const MAX_DEPTH: u32 = 64;

fn parse_tag(input: &[u8]) -> Result<(Tag, usize)> {
    let first = *input
        .first()
        .ok_or_else(|| Error::Der("unexpected end of input".into()))?;
    let class = first >> 6;
    let constructed = (first & 0x20) != 0;
    let mut number = u32::from(first & 0x1f);
    let mut pos = 1;
    if number == 0x1f {
        number = 0;
        let mut count = 0;
        loop {
            let byte = *input
                .get(pos)
                .ok_or_else(|| Error::Der("truncated tag number".into()))?;
            pos += 1;
            count += 1;
            if count > 5 {
                return Err(Error::Der("tag number too large".into()));
            }
            number = number
                .checked_shl(7)
                .ok_or_else(|| Error::Der("tag number overflow".into()))?
                | u32::from(byte & 0x7f);
            if (byte & 0x80) == 0 {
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
    let first = *input
        .first()
        .ok_or_else(|| Error::Der("missing length".into()))?;
    if first < 0x80 {
        return Ok((Length::Definite(usize::from(first)), 1));
    }
    if first == 0x80 {
        return Ok((Length::Indefinite, 1));
    }
    let count = usize::from(first & 0x7f);
    if count == 0 || count > 8 || input.len() < 1 + count {
        return Err(Error::Der("invalid length encoding".into()));
    }
    let mut len = 0usize;
    for &byte in &input[1..1 + count] {
        len = len
            .checked_shl(8)
            .ok_or_else(|| Error::Der("length overflow".into()))?
            | usize::from(byte);
    }
    Ok((Length::Definite(len), 1 + count))
}

fn parse_tlv_inner<'a>(input: &'a [u8], depth: u32) -> Result<(Tlv<'a>, &'a [u8])> {
    if depth > MAX_DEPTH {
        return Err(Error::Der("ASN.1 nesting too deep".into()));
    }
    let (tag, tag_len) = parse_tag(input)?;
    let rest = input
        .get(tag_len..)
        .ok_or_else(|| Error::Der("truncated tag".into()))?;
    let (length, len_len) = parse_length(rest)?;
    let content_start = tag_len
        .checked_add(len_len)
        .ok_or_else(|| Error::Der("length overflow".into()))?;
    match length {
        Length::Definite(len) => {
            let end = content_start
                .checked_add(len)
                .ok_or_else(|| Error::Der("length overflow".into()))?;
            if end > input.len() {
                return Err(Error::Der("truncated ASN.1 value".into()));
            }
            let tlv = Tlv {
                tag,
                content: &input[content_start..end],
                raw: &input[..end],
            };
            Ok((tlv, &input[end..]))
        }
        Length::Indefinite => {
            if !tag.constructed {
                return Err(Error::Der("indefinite length on primitive value".into()));
            }
            let mut pos = content_start;
            loop {
                if pos + 2 > input.len() {
                    return Err(Error::Der("unterminated indefinite length value".into()));
                }
                if input[pos] == 0 && input[pos + 1] == 0 {
                    let tlv = Tlv {
                        tag,
                        content: &input[content_start..pos],
                        raw: &input[..pos + 2],
                    };
                    return Ok((tlv, &input[pos + 2..]));
                }
                let (_, remaining) = parse_tlv_inner(&input[pos..], depth + 1)?;
                let consumed = input.len() - pos - remaining.len();
                if consumed == 0 {
                    return Err(Error::Der("no progress parsing ASN.1".into()));
                }
                pos += consumed;
            }
        }
    }
}

pub(crate) fn parse_tlv(input: &[u8]) -> Result<(Tlv<'_>, &[u8])> {
    parse_tlv_inner(input, 0)
}

pub(crate) fn parse_exact_tlv(input: &[u8]) -> Result<Tlv<'_>> {
    let (tlv, rest) = parse_tlv(input)?;
    if !rest.is_empty() {
        return Err(Error::Der("trailing data after ASN.1 value".into()));
    }
    Ok(tlv)
}

pub(crate) fn parse_children<'a>(tlv: &Tlv<'a>) -> Result<Vec<Tlv<'a>>> {
    if !tlv.tag.constructed {
        return Err(Error::Der("expected constructed ASN.1 value".into()));
    }
    parse_all(tlv.content)
}

pub(crate) fn parse_all(input: &[u8]) -> Result<Vec<Tlv<'_>>> {
    let mut out = Vec::new();
    let mut rest = input;
    while !rest.is_empty() {
        let (item, next) = parse_tlv(rest)?;
        if next.len() == rest.len() {
            return Err(Error::Der("no progress parsing ASN.1".into()));
        }
        out.push(item);
        rest = next;
    }
    Ok(out)
}

pub(crate) fn expect_tag(tlv: &Tlv<'_>, class: u8, constructed: bool, number: u32) -> Result<()> {
    if tlv.tag.class != class || tlv.tag.constructed != constructed || tlv.tag.number != number {
        return Err(Error::Der(format!(
            "unexpected ASN.1 tag (class={}, constructed={}, number={})",
            tlv.tag.class, tlv.tag.constructed, tlv.tag.number
        )));
    }
    Ok(())
}

pub(crate) fn expect_universal(tlv: &Tlv<'_>, constructed: bool, number: u32) -> Result<()> {
    expect_tag(tlv, CLASS_UNIVERSAL, constructed, number)
}

pub(crate) fn expect_context(tlv: &Tlv<'_>, constructed: bool, number: u32) -> Result<()> {
    expect_tag(tlv, CLASS_CONTEXT, constructed, number)
}

pub(crate) fn tag_len(class: u8, constructed: bool, number: u32, out: &mut Vec<u8>) {
    let prefix = (class << 6) | if constructed { 0x20 } else { 0 };
    if number < 31 {
        out.push(prefix | number as u8);
    } else {
        out.push(prefix | 0x1f);
        let mut digits = [0u8; 10];
        let mut count = 0;
        let mut value = number;
        loop {
            digits[count] = (value & 0x7f) as u8;
            count += 1;
            value >>= 7;
            if value == 0 {
                break;
            }
        }
        while count > 0 {
            count -= 1;
            let mut byte = digits[count];
            if count > 0 {
                byte |= 0x80;
            }
            out.push(byte);
        }
    }
}

pub(crate) fn encode_len(len: usize, out: &mut Vec<u8>) {
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes = len.to_be_bytes();
        let first = bytes
            .iter()
            .position(|&b| b != 0)
            .unwrap_or(bytes.len() - 1);
        let count = bytes.len() - first;
        out.push(0x80 | count as u8);
        out.extend_from_slice(&bytes[first..]);
    }
}

pub(crate) fn encode_tlv(class: u8, constructed: bool, number: u32, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(content.len() + 8);
    tag_len(class, constructed, number, &mut out);
    encode_len(content.len(), &mut out);
    out.extend_from_slice(content);
    out
}

pub(crate) fn sequence(parts: &[Vec<u8>]) -> Vec<u8> {
    let total: usize = parts.iter().map(Vec::len).sum();
    let mut content = Vec::with_capacity(total);
    for part in parts {
        content.extend_from_slice(part);
    }
    encode_tlv(CLASS_UNIVERSAL, true, 16, &content)
}

pub(crate) fn set_sorted(mut parts: Vec<Vec<u8>>) -> Vec<u8> {
    parts.sort();
    let total: usize = parts.iter().map(Vec::len).sum();
    let mut content = Vec::with_capacity(total);
    for part in parts {
        content.extend_from_slice(&part);
    }
    encode_tlv(CLASS_UNIVERSAL, true, 17, &content)
}

pub(crate) fn context_explicit(number: u32, inner: &[u8]) -> Vec<u8> {
    encode_tlv(CLASS_CONTEXT, true, number, inner)
}

pub(crate) fn context_constructed(number: u32, content: &[u8]) -> Vec<u8> {
    encode_tlv(CLASS_CONTEXT, true, number, content)
}

pub(crate) fn context_primitive(number: u32, content: &[u8]) -> Vec<u8> {
    encode_tlv(CLASS_CONTEXT, false, number, content)
}

pub(crate) fn utf8_string(value: &str) -> Vec<u8> {
    encode_tlv(CLASS_UNIVERSAL, false, 12, value.as_bytes())
}

#[cfg(test)]
pub(crate) fn printable_string_bytes(value: &str) -> Vec<u8> {
    encode_tlv(CLASS_UNIVERSAL, false, 19, value.as_bytes())
}

pub(crate) fn null() -> Vec<u8> {
    encode_tlv(CLASS_UNIVERSAL, false, 5, &[])
}

pub(crate) fn boolean(value: bool) -> Vec<u8> {
    encode_tlv(
        CLASS_UNIVERSAL,
        false,
        1,
        &[if value { 0xff } else { 0x00 }],
    )
}

pub(crate) fn octet_string(content: &[u8]) -> Vec<u8> {
    encode_tlv(CLASS_UNIVERSAL, false, 4, content)
}

pub(crate) fn bit_string(unused_bits: u8, data: &[u8]) -> Vec<u8> {
    let mut content = Vec::with_capacity(data.len() + 1);
    content.push(unused_bits);
    content.extend_from_slice(data);
    encode_tlv(CLASS_UNIVERSAL, false, 3, &content)
}

pub(crate) fn integer_u64(value: u64) -> Vec<u8> {
    let bytes = value.to_be_bytes();
    let first = bytes
        .iter()
        .position(|&b| b != 0)
        .unwrap_or(bytes.len() - 1);
    let bytes = &bytes[first..];
    if bytes[0] & 0x80 != 0 {
        let mut content = Vec::with_capacity(bytes.len() + 1);
        content.push(0);
        content.extend_from_slice(bytes);
        encode_tlv(CLASS_UNIVERSAL, false, 2, &content)
    } else {
        encode_tlv(CLASS_UNIVERSAL, false, 2, bytes)
    }
}

pub(crate) fn integer_from_content(content: &[u8]) -> Vec<u8> {
    encode_tlv(CLASS_UNIVERSAL, false, 2, content)
}

fn encode_base128(mut value: u64, out: &mut Vec<u8>) {
    let mut buf = [0u8; 10];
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
        let mut byte = buf[count];
        if count > 0 {
            byte |= 0x80;
        }
        out.push(byte);
    }
}

pub(crate) fn oid_arcs(arcs: &[u64]) -> Result<Vec<u8>> {
    if arcs.len() < 2 {
        return Err(Error::Der("OID needs at least two arcs".into()));
    }
    if arcs[0] > 2 || (arcs[0] < 2 && arcs[1] >= 40) {
        return Err(Error::Der("invalid OID arcs".into()));
    }
    let mut content = Vec::new();
    let first = arcs[0]
        .checked_mul(40)
        .and_then(|v| v.checked_add(arcs[1]))
        .ok_or_else(|| Error::Der("OID arc overflow".into()))?;
    encode_base128(first, &mut content);
    for &arc in &arcs[2..] {
        encode_base128(arc, &mut content);
    }
    Ok(encode_tlv(CLASS_UNIVERSAL, false, 6, &content))
}

pub(crate) fn oid_from_str(value: &str) -> Result<Vec<u8>> {
    let arcs = parse_oid_str(value)?;
    oid_arcs(&arcs)
}

pub(crate) fn parse_oid_str(value: &str) -> Result<Vec<u64>> {
    let mut arcs = Vec::new();
    for part in value.split('.') {
        let arc = part
            .parse::<u64>()
            .map_err(|_| Error::Der(format!("invalid OID: {value}")))?;
        arcs.push(arc);
    }
    if arcs.len() < 2 {
        return Err(Error::Der(format!("invalid OID: {value}")));
    }
    Ok(arcs)
}

pub(crate) fn decode_oid_content(content: &[u8]) -> Result<Vec<u64>> {
    if content.is_empty() {
        return Err(Error::Der("empty OID".into()));
    }
    let mut subids = Vec::new();
    let mut value = 0u64;
    let mut in_arc = false;
    for &byte in content {
        value = value
            .checked_shl(7)
            .and_then(|v| v.checked_add(u64::from(byte & 0x7f)))
            .ok_or_else(|| Error::Der("OID arc overflow".into()))?;
        in_arc = true;
        if (byte & 0x80) == 0 {
            subids.push(value);
            value = 0;
            in_arc = false;
        }
    }
    if in_arc {
        return Err(Error::Der("truncated OID".into()));
    }
    let first = *subids
        .first()
        .ok_or_else(|| Error::Der("empty OID".into()))?;
    let mut arcs = Vec::with_capacity(subids.len() + 1);
    if first < 40 {
        arcs.push(0);
        arcs.push(first);
    } else if first < 80 {
        arcs.push(1);
        arcs.push(first - 40);
    } else {
        arcs.push(2);
        arcs.push(first - 80);
    }
    arcs.extend_from_slice(&subids[1..]);
    Ok(arcs)
}

pub(crate) fn oid_string(arcs: &[u64]) -> String {
    arcs.iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(".")
}

pub(crate) fn decode_oid(tlv: &Tlv<'_>) -> Result<Vec<u64>> {
    expect_universal(tlv, false, 6)?;
    decode_oid_content(tlv.content)
}

pub(crate) fn integer_content<'a>(tlv: &Tlv<'a>) -> Result<&'a [u8]> {
    expect_universal(tlv, false, 2)?;
    if tlv.content.is_empty() {
        return Err(Error::Der("empty INTEGER".into()));
    }
    Ok(tlv.content)
}

pub(crate) fn octet_string_content(tlv: &Tlv<'_>) -> Result<Vec<u8>> {
    if tlv.tag.class != CLASS_UNIVERSAL || tlv.tag.number != 4 {
        return Err(Error::Der("expected OCTET STRING".into()));
    }
    if !tlv.tag.constructed {
        return Ok(tlv.content.to_vec());
    }
    let mut out = Vec::new();
    collect_octet_string(tlv, &mut out, 0)?;
    Ok(out)
}

fn collect_octet_string(tlv: &Tlv<'_>, out: &mut Vec<u8>, depth: u32) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(Error::Der("constructed OCTET STRING too deep".into()));
    }
    if tlv.tag.class != CLASS_UNIVERSAL || tlv.tag.number != 4 {
        return Err(Error::Der("expected OCTET STRING".into()));
    }
    if !tlv.tag.constructed {
        out.extend_from_slice(tlv.content);
        return Ok(());
    }
    for child in parse_children(tlv)? {
        collect_octet_string(&child, out, depth + 1)?;
    }
    Ok(())
}

pub(crate) fn bit_string_content<'a>(tlv: &Tlv<'a>) -> Result<(u8, &'a [u8])> {
    expect_universal(tlv, false, 3)?;
    let (&unused, data) = tlv
        .content
        .split_first()
        .ok_or_else(|| Error::Der("empty BIT STRING".into()))?;
    if unused > 7 {
        return Err(Error::Der("invalid BIT STRING padding".into()));
    }
    Ok((unused, data))
}

pub(crate) fn integer_to_u64(tlv: &Tlv<'_>) -> Result<u64> {
    let content = integer_content(tlv)?;
    if content.len() > 9 {
        return Err(Error::Der("INTEGER too large".into()));
    }
    if content[0] & 0x80 != 0 {
        return Err(Error::Der("negative INTEGER".into()));
    }
    let mut value = 0u64;
    for &byte in content {
        value = value
            .checked_shl(8)
            .and_then(|v| v.checked_add(u64::from(byte)))
            .ok_or_else(|| Error::Der("INTEGER overflow".into()))?;
    }
    Ok(value)
}
