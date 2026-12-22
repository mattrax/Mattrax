import { encode } from "uqr";

export type QrPath = {
  /** Width/height of the module grid, including the quiet-zone border. */
  readonly size: number;
  /** SVG path covering every dark module. */
  readonly path: string;
};

/** Error-correction level M with the spec's four-module quiet zone, as one SVG path. */
export const qrPath = (value: string): QrPath => {
  const qr = encode(value, { ecc: "M", border: 4 });
  let path = "";

  for (let y = 0; y < qr.size; y++) {
    for (let x = 0; x < qr.size; x++) {
      if (qr.data[y]?.[x]) path += `M${x} ${y}h1v1h-1z`;
    }
  }

  return { size: qr.size, path };
};
