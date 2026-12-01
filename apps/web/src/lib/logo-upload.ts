import { TENANT_LOGO_MAX_LENGTH } from "@mattrax/enterprise-domain/client";

/** Matches the image types the tenant branding validator accepts as data URLs. */
export const LOGO_UPLOAD_TYPES: ReadonlyArray<string> = [
  "image/png",
  "image/jpeg",
  "image/gif",
  "image/webp",
  "image/svg+xml",
];

/**
 * The stored value is the encoded data URL, not the file on disk, so this is
 * also the budget the shared validator and API request schema enforce.
 */
export const LOGO_UPLOAD_MAX_BYTES = TENANT_LOGO_MAX_LENGTH;

const LOGO_TOO_LARGE =
  "The encoded logo is too large. Choose a smaller image; the stored limit is " +
  TENANT_LOGO_MAX_LENGTH / 1024 +
  " KB.";

export type LogoFile = {
  readonly type: string;
  readonly size: number;
};

/** A short operator-facing reason the file cannot be used as a tenant logo. */
export function logoUploadProblem(file: LogoFile): string | null {
  if (!LOGO_UPLOAD_TYPES.includes(file.type)) return "Choose a PNG, JPEG, GIF, WebP or SVG image.";

  if (file.size <= 0) return "That image is empty.";

  // A file larger than the encoded budget can never fit once base64 inflates it.
  if (file.size > TENANT_LOGO_MAX_LENGTH) return LOGO_TOO_LARGE;

  return null;
}

/** Reject an encoded data URL that would overflow the organization.logo column. */
export function logoDataUrlProblem(value: string): string | null {
  return value.length > TENANT_LOGO_MAX_LENGTH ? LOGO_TOO_LARGE : null;
}

/** Read an accepted image into the data URL the tenant branding field stores. */
export async function readLogoDataUrl(file: File): Promise<string> {
  const problem = logoUploadProblem(file);

  if (problem) throw new Error(problem);

  const dataUrl = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();

    reader.onload = () => {
      if (typeof reader.result === "string") resolve(reader.result);
      else reject(new Error("Could not read that image."));
    };
    reader.onerror = () => reject(new Error("Could not read that image."));
    reader.readAsDataURL(file);
  });
  const encodedProblem = logoDataUrlProblem(dataUrl);

  if (encodedProblem) throw new Error(encodedProblem);

  return dataUrl;
}
