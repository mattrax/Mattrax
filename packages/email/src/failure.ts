import { Schema } from "effect";

/**
 * The delivery stage that failed. Callers use it to distinguish a transient
 * connect or timeout failure (retry) from a misconfigured authentication or
 * envelope failure (do not retry blindly).
 */
export const EMAIL_FAILURE_STAGES = [
  "message",
  "connect",
  "greeting",
  "ehlo",
  "starttls",
  "auth",
  "mail",
  "recipient",
  "data",
  "quit",
  "protocol",
] as const;

export type EmailFailureStage = (typeof EMAIL_FAILURE_STAGES)[number];

/**
 * A delivery failure with a provider name and a secret-free reason. The
 * message is safe to persist in the outbox and show in readiness output.
 */
export class EmailFailure extends Schema.TaggedError<EmailFailure>()("EmailFailure", {
  provider: Schema.String,
  message: Schema.String,
  /** SMTP (or another protocol) stage that produced the failure. */
  stage: Schema.optional(Schema.Literals(EMAIL_FAILURE_STAGES)),
  /** Whether another attempt can reasonably succeed without operator action. */
  retryable: Schema.optional(Schema.Boolean),
  /** SMTP reply code when the failure came from a server response. */
  code: Schema.optional(Schema.Finite),
}) {}

/** Safe, one-line failure text for logs and the outbox. */
export const describeEmailFailure = (cause: unknown): string => {
  if (cause instanceof EmailFailure) return cause.message;

  const message = cause instanceof Error ? cause.message : "delivery failed";

  return message.replaceAll(/\s+/g, " ").trim().slice(0, 300) || "delivery failed";
};
