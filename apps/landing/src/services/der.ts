/**
 * A minimal DER reader and writer for the few ASN.1 structures the services
 * Worker handles: PKCS#10 CSRs, X.509 certificates and RSA keys. It accepts only
 * definite lengths and rejects trailing bytes, so malformed input fails
 * instead of being partially read.
 */

export interface Tlv {
  /** Tag class: 0 universal, 1 application, 2 context-specific, 3 private. */
  readonly tagClass: number;
  readonly constructed: boolean;
  readonly tagNumber: number;
  /** The whole element, header included. */
  readonly raw: Uint8Array<ArrayBuffer>;
  readonly content: Uint8Array<ArrayBuffer>;
}

export class DerError extends Error {}

const MAX_DEPTH_BYTES = 4;

/** Read one element at `offset` and return it with the offset after it. */
function readTlv(input: Uint8Array<ArrayBuffer>, offset: number): { tlv: Tlv; next: number } {
  const start = offset;
  if (offset >= input.length) throw new DerError("unexpected end of input");
  const first = input[offset++]!;
  const tagNumber = first & 0x1f;
  if (tagNumber === 0x1f) throw new DerError("high tag numbers are not supported");
  if (offset >= input.length) throw new DerError("missing length");
  let length = input[offset++]!;
  if (length & 0x80) {
    const count = length & 0x7f;
    if (count === 0) throw new DerError("indefinite lengths are not allowed in DER");
    if (count > MAX_DEPTH_BYTES) throw new DerError("length is too large");
    length = 0;
    for (let i = 0; i < count; i++) {
      if (offset >= input.length) throw new DerError("truncated length");
      length = length * 256 + input[offset++]!;
    }
  }
  const end = offset + length;
  if (end > input.length) throw new DerError("element runs past the end of input");
  return {
    tlv: {
      tagClass: first >> 6,
      constructed: (first & 0x20) !== 0,
      tagNumber,
      raw: input.subarray(start, end),
      content: input.subarray(offset, end),
    },
    next: end,
  };
}

/** Parse `input` as exactly one element. */
export function parseExact(input: Uint8Array<ArrayBuffer>): Tlv {
  const { tlv, next } = readTlv(input, 0);
  if (next !== input.length) throw new DerError("trailing bytes after element");
  return tlv;
}

/** Parse the children of a constructed element. */
export function children(tlv: Tlv): Tlv[] {
  if (!tlv.constructed) throw new DerError("expected a constructed element");
  const out: Tlv[] = [];
  let offset = 0;
  while (offset < tlv.content.length) {
    const { tlv: child, next } = readTlv(tlv.content, offset);
    out.push(child);
    offset = next;
  }
  return out;
}

export const TAG_INTEGER = 2;
export const TAG_BIT_STRING = 3;
export const TAG_OCTET_STRING = 4;
export const TAG_NULL = 5;
export const TAG_OID = 6;
export const TAG_SEQUENCE = 16;

export function expectUniversal(tlv: Tlv, tagNumber: number, constructed: boolean): Tlv {
  if (tlv.tagClass !== 0 || tlv.tagNumber !== tagNumber || tlv.constructed !== constructed) {
    throw new DerError(`expected universal tag ${tagNumber}`);
  }
  return tlv;
}

export function sequence(tlv: Tlv): Tlv[] {
  return children(expectUniversal(tlv, TAG_SEQUENCE, true));
}

/** Decode an OBJECT IDENTIFIER into dotted form. */
export function oid(tlv: Tlv): string {
  const bytes = expectUniversal(tlv, TAG_OID, false).content;
  if (bytes.length === 0) throw new DerError("empty object identifier");
  const arcs: number[] = [];
  let value = 0;
  for (const byte of bytes) {
    value = value * 128 + (byte & 0x7f);
    if (value > Number.MAX_SAFE_INTEGER) throw new DerError("object identifier arc is too large");
    if ((byte & 0x80) === 0) {
      if (arcs.length === 0) {
        const head = value < 80 ? Math.floor(value / 40) : 2;
        arcs.push(head, value - head * 40);
      } else {
        arcs.push(value);
      }
      value = 0;
    }
  }
  if (bytes[bytes.length - 1]! & 0x80) throw new DerError("truncated object identifier");
  return arcs.join(".");
}

/** The bytes of a BIT STRING with no unused bits. */
export function bitString(tlv: Tlv): Uint8Array<ArrayBuffer> {
  const content = expectUniversal(tlv, TAG_BIT_STRING, false).content;
  if (content.length === 0 || content[0] !== 0) throw new DerError("bit string has unused bits");
  return content.subarray(1);
}

/** The magnitude of a non-negative INTEGER, without leading zero bytes. */
export function unsignedInteger(tlv: Tlv): Uint8Array<ArrayBuffer> {
  let bytes = expectUniversal(tlv, TAG_INTEGER, false).content;
  if (bytes.length === 0) throw new DerError("empty integer");
  if (bytes[0]! & 0x80) throw new DerError("negative integer");
  while (bytes.length > 1 && bytes[0] === 0) bytes = bytes.subarray(1);
  return bytes;
}

/** Encode a DER element from its tag byte and content. */
export function encode(tag: number, content: Uint8Array<ArrayBuffer>): Uint8Array<ArrayBuffer> {
  const length = content.length;
  let header: number[];
  if (length < 0x80) {
    header = [tag, length];
  } else {
    const lengthBytes: number[] = [];
    for (let rest = length; rest > 0; rest = Math.floor(rest / 256)) lengthBytes.unshift(rest & 0xff);
    header = [tag, 0x80 | lengthBytes.length, ...lengthBytes];
  }
  const out = new Uint8Array(header.length + length);
  out.set(header, 0);
  out.set(content, header.length);
  return out;
}

export const TAG_UTF8_STRING = 12;
export const TAG_PRINTABLE_STRING = 19;
export const TAG_IA5_STRING = 22;
export const TAG_UTC_TIME = 23;
export const TAG_GENERALIZED_TIME = 24;

/** Encode a dotted OBJECT IDENTIFIER. */
export function encodeOid(dotted: string): Uint8Array<ArrayBuffer> {
  const arcs = dotted.split(".").map(Number);
  if (arcs.length < 2 || arcs.some((arc) => !Number.isSafeInteger(arc) || arc < 0)) {
    throw new DerError(`invalid object identifier ${dotted}`);
  }
  const bytes: number[] = [];
  const push = (value: number) => {
    const chunk = [value & 0x7f];
    for (let rest = Math.floor(value / 128); rest > 0; rest = Math.floor(rest / 128)) chunk.unshift((rest & 0x7f) | 0x80);
    bytes.push(...chunk);
  };
  push(arcs[0]! * 40 + arcs[1]!);
  for (const arc of arcs.slice(2)) push(arc);
  return encode(TAG_OID, new Uint8Array(bytes));
}

export const encodeSequence = (...parts: Uint8Array[]) => encode(0x20 | TAG_SEQUENCE, concat(...parts));
export const encodeSet = (...parts: Uint8Array[]) => encode(0x31, concat(...parts));
export const encodeUtf8 = (value: string) => encode(TAG_UTF8_STRING, new TextEncoder().encode(value));
export const encodeNull = () => encode(TAG_NULL, new Uint8Array());
/** A BIT STRING with no unused bits. */
export const encodeBitString = (bytes: Uint8Array) => encode(TAG_BIT_STRING, concat(new Uint8Array([0]), bytes));

/** Decode the string types X.509 names use. */
export function decodeString(tlv: Tlv): string {
  if (tlv.tagClass !== 0 || tlv.constructed) throw new DerError("expected a string");
  switch (tlv.tagNumber) {
    case TAG_UTF8_STRING:
      return new TextDecoder("utf-8", { fatal: true }).decode(tlv.content);
    case TAG_PRINTABLE_STRING:
    case TAG_IA5_STRING:
    case 20: // TeletexString, read as Latin-1 like most libraries do.
      return String.fromCharCode(...tlv.content);
    case 30: {
      // BMPString is UTF-16BE.
      let out = "";
      for (let i = 0; i + 1 < tlv.content.length; i += 2) out += String.fromCharCode((tlv.content[i]! << 8) | tlv.content[i + 1]!);
      return out;
    }
    default:
      throw new DerError(`unsupported string tag ${tlv.tagNumber}`);
  }
}

/** Decode a UTCTime or GeneralizedTime in Zulu form to Unix seconds. */
export function decodeTime(tlv: Tlv): number {
  const text = String.fromCharCode(...expectPrimitive(tlv).content);
  let match: RegExpExecArray | null;
  let year: number;
  if (tlv.tagNumber === TAG_UTC_TIME && (match = /^(\d{2})(\d{2})(\d{2})(\d{2})(\d{2})(\d{2})Z$/.exec(text))) {
    // RFC 5280: two-digit years 50-99 are 19xx.
    const short = Number(match[1]);
    year = short >= 50 ? 1900 + short : 2000 + short;
  } else if (
    tlv.tagNumber === TAG_GENERALIZED_TIME &&
    (match = /^(\d{4})(\d{2})(\d{2})(\d{2})(\d{2})(\d{2})Z$/.exec(text))
  ) {
    year = Number(match[1]);
  } else {
    throw new DerError("invalid time");
  }
  const [, , month, day, hour, minute, second] = match.map(Number) as number[];
  return Date.UTC(year, month! - 1, day!, hour!, minute!, second!) / 1000;
}

function expectPrimitive(tlv: Tlv): Tlv {
  if (tlv.tagClass !== 0 || tlv.constructed) throw new DerError("expected a primitive element");
  return tlv;
}

export function concat(...parts: Uint8Array[]): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}
