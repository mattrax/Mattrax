/** Daily check of CloudTrail for unexpected use or changes to the vendor key. */
import { Clock, Effect } from "effect";
import { AWS_REGION, VENDOR_ROLE_NAME } from "../base/constants";
import { sendWorkerEmail } from "./email";
import { KeyAudit, ServicesConfig } from "../platform/platform";
import type { KeyAuditEvent } from "../platform/platform";

const DAY = 24 * 60 * 60;
const CHECK_WINDOW = DAY + 60 * 60;
const KEY_MANAGEMENT_EVENTS = new Set(["PutKeyPolicy", "ReplicateKey", "CreateGrant", "ScheduleKeyDeletion", "DisableKey"]);

const nowSeconds = Effect.map(Clock.currentTimeMillis, (millis) => Math.floor(millis / 1000));

/** The vendor key's account ID, from its ARN. */
function accountOf(keyArn: string): string | null {
  const parts = keyArn.split(":");
  return parts.length >= 5 && parts[2] === "kms" ? parts[4] : null;
}

export function suspiciousKeyEvents(events: readonly KeyAuditEvent[], keyArn: string): readonly KeyAuditEvent[] {
  const account = accountOf(keyArn);
  const workerPrefix = account ? `arn:aws:sts::${account}:assumed-role/${VENDOR_ROLE_NAME}/` : "";
  return events.filter((event) => {
    if (KEY_MANAGEMENT_EVENTS.has(event.name)) return true;
    if (event.name === "Sign") return !workerPrefix || !event.actorArn.startsWith(workerPrefix);
    return false;
  });
}

/**
 * Polls CloudTrail over the last 25 hours, so consecutive daily checks
 * overlap, and emails the operator about any unexpected signer or
 * key-management change.
 */
export const checkVendorKeyActivity = Effect.fn("alerts.checkVendorKey")(function* () {
  const keyAudit = yield* KeyAudit;
  const config = yield* ServicesConfig;
  const now = yield* nowSeconds;
  const since = now - CHECK_WINDOW;

  const events = yield* keyAudit.lookup(since);
  const suspicious = suspiciousKeyEvents(events, config.vendorKeyArn);
  if (suspicious.length > 0) {
    const lines = suspicious.map((event) => `- ${event.name} by ${event.actorArn} (event ${event.id})`);
    yield* sendWorkerEmail("vendor_key_alert", {
      to: config.operatorEmail,
      subject: "Mattrax Services vendor key alert",
      text: [
        "Unexpected activity on the Apple vendor signing key was found in CloudTrail:",
        "",
        ...lines,
        "",
        "Check CloudTrail in " + AWS_REGION + ". If you did not expect this, treat the key as misused and replace it.",
        "",
      ].join("\n"),
    }).pipe(Effect.catchTag("MailError", (error) => Effect.logError("Sending the vendor key alert failed", error.cause)));
  }
});
