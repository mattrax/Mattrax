import type {
  DeviceCertificateInfo,
  DeviceHealthResponse,
} from "@mattrax/enterprise-domain/client";

type DeviceDeclarationInfo = DeviceHealthResponse["declarations"][number];
import { Option, Schema } from "effect";
import type { ChipTone } from "./device-detail-ui";

const isString = Schema.is(Schema.String);
const decodeJson = Schema.decodeUnknownOption(Schema.Json);

/** Declarations that are not valid, or inactive where that matters. */
export function declarationIssues(
  declarations: ReadonlyArray<DeviceDeclarationInfo> | undefined,
): DeviceDeclarationInfo[] {
  return (declarations ?? []).filter((declaration) => {
    const valid = declaration.valid.trim().toLowerCase();

    return (
      valid !== "valid" ||
      ((declaration.declarationType === "configurations" ||
        declaration.declarationType === "activations") &&
        !declaration.active)
    );
  });
}

/** Human-readable reasons from a declaration's opaque JSON payload. */
export function declarationReasons(reasons: unknown): string[] {
  if (reasons === null || reasons === undefined) return [];
  const values = Array.isArray(reasons) ? reasons : [reasons];

  return values
    .map((value) => {
      if (isString(value)) return value;

      if (typeof value === "object" && value !== null) {
        const object = value as { code?: unknown; description?: unknown };

        return [object.code, object.description].filter(isString).join(": ");
      }

      return "";
    })
    .filter(Boolean);
}

/** Decode the schema's Json reasons before formatting them. */
export function decodedDeclarationReasons(reasons: unknown): string[] {
  return declarationReasons(Option.getOrUndefined(decodeJson(reasons)));
}

export function healthCertificates(
  health: DeviceHealthResponse | undefined,
): ReadonlyArray<DeviceCertificateInfo> {
  return health?.certificates ?? [];
}

export function hasActiveCertificate(certificates: ReadonlyArray<DeviceCertificateInfo>): boolean {
  return certificates.some((certificate) => !certificate.revokedAt);
}

export type HealthBadge = { readonly label: string; readonly tone: ChipTone };

export function pushBadge(health: DeviceHealthResponse | undefined): HealthBadge {
  const push = health?.push;

  if (!push) return { label: "Unknown", tone: "muted" };

  if (push.invalidToken) return { label: "Re-enroll required", tone: "danger" };

  if (push.consecutiveFailures > 0) return { label: "Failing", tone: "warning" };

  if (push.lastSuccessAt) return { label: "Delivering", tone: "success" };

  return { label: "Not attempted", tone: "muted" };
}

export function certificateDays(notAfter: string): number | null {
  const expires = new Date(notAfter);

  if (Number.isNaN(expires.getTime())) return null;

  return Math.ceil((expires.getTime() - Date.now()) / (24 * 60 * 60 * 1000));
}

export function certificateTone(notAfter: string, revoked: boolean): ChipTone {
  if (revoked) return "danger";
  const days = certificateDays(notAfter);

  if (days === null) return "muted";

  if (days <= 7) return "danger";

  if (days <= 30) return "warning";

  return "success";
}

export function certificateDaysLabel(notAfter: string): string {
  const expires = new Date(notAfter);

  if (Number.isNaN(expires.getTime())) return "expiry unknown";
  const remaining = expires.getTime() - Date.now();

  if (remaining <= 0) {
    const elapsed = Math.abs(remaining);

    if (elapsed < 60 * 60 * 1000) return "expired";

    if (elapsed < 24 * 60 * 60 * 1000)
      return `expired ${Math.ceil(elapsed / (60 * 60 * 1000))}h ago`;

    return `expired ${Math.ceil(elapsed / (24 * 60 * 60 * 1000))}d ago`;
  }

  const days = Math.ceil(remaining / (24 * 60 * 60 * 1000));

  return `${days}d left`;
}

export function deliveryTone(state: string): ChipTone {
  switch (state) {
    case "delivered":
      return "success";
    case "failed":
      return "danger";
    case "inactive":
    case "pending":
      return "warning";
    default:
      return "muted";
  }
}
