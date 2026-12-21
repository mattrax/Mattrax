/**
 * The Worker's own emails (vendor renewal reminders and key alerts), recorded
 * as audit events. Services login codes are counted from `account_login_codes`
 * instead, so they are not recorded here.
 */
import { Clock, Effect } from "effect";
import { Mailer } from './platform';
import type { Mail } from './platform';
import { AuditStore } from "./store";
import { randomToken } from "./vendor";

const nowSeconds = Effect.map(Clock.currentTimeMillis, (millis) => Math.floor(millis / 1000));

/**
 * Send one of the Worker's own emails and record it. `template` names the
 * fixed template; the audit event never holds the body, which may carry tokens.
 */
export const sendWorkerEmail = Effect.fn("email.sendWorkerEmail")(function* (template: string, mail: Mail) {
  const mailer = yield* Mailer;
  const audit = yield* AuditStore;
  const messageId = yield* mailer.send(mail);
  yield* audit.recordEmail(
    {
      id: `ae_${randomToken(16)}`,
      actor: "system",
      event: "email_sent",
      recipient: mail.to,
      outcome: messageId,
      metadata: { template },
    },
    yield* nowSeconds,
  );
});
