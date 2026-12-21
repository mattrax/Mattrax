/**
 * The Worker's own emails (vendor renewal reminders and alerts), recorded as
 * audit events so the daily quota check can count them. Services login codes
 * are counted from `account_login_codes` instead, so they are not recorded
 * here.
 */
import { Clock, Effect } from "effect";
import { Mailer, ServicesConfig } from './platform';
import type { Mail } from './platform';
import { AuditStore } from "./store";
import { randomToken } from "./vendor";

const DAY = 24 * 60 * 60;

/**
 * Our assumed Cloudflare Email daily sending quota. Cloudflare does not
 * publish it; set this to the number Cloudflare confirms for our account.
 */
export const EMAIL_DAILY_QUOTA = 5000;
/** The operator is alerted once a day's sends pass this share of the quota. */
export const EMAIL_QUOTA_ALERT_RATIO = 0.7;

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

/**
 * Daily: email the operator when the last 24 hours' sends pass 70% of the
 * quota. The quota is shared by every tenant, so running out is an outage.
 */
export const checkEmailQuota = Effect.fn("email.checkQuota")(function* () {
  const audit = yield* AuditStore;
  const config = yield* ServicesConfig;
  const now = yield* nowSeconds;
  const sent = yield* audit.emailsSentSince(now - DAY);
  if (sent <= EMAIL_DAILY_QUOTA * EMAIL_QUOTA_ALERT_RATIO) return;
  yield* sendWorkerEmail("email_quota_alert", {
    to: config.operatorEmail,
    subject: "Mattrax Services is close to its daily email quota",
    text: [
      `Mattrax Services sent ${sent} emails in the last 24 hours. The assumed Cloudflare Email quota is ${EMAIL_DAILY_QUOTA} a day.`,
      "",
      "Once the quota runs out, tenant email and Services sign-in codes fail until midnight UTC. Ask Cloudflare to raise it.",
      "",
    ].join("\n"),
  }).pipe(Effect.catchTag("MailError", (error) => Effect.logError("Sending the email quota alert failed", error.cause)));
});

