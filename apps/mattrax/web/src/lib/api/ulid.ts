const ALPHABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/** A ULID (Crockford base32): 48 bits of time, then 80 random bits. */
export function newUlid(now = Date.now()): string {
  const chars: string[] = [];
  let time = BigInt(now);
  for (let i = 0; i < 10; i++) {
    chars.unshift(ALPHABET.charAt(Number(time % 32n)));
    time /= 32n;
  }
  let random = 0n;
  for (const byte of crypto.getRandomValues(new Uint8Array(10)))
    random = (random << 8n) | BigInt(byte);
  for (let i = 15; i >= 0; i--)
    chars.push(ALPHABET.charAt(Number((random >> BigInt(5 * i)) & 31n)));
  return chars.join("");
}
