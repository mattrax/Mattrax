import { Match, Option, Schema } from "effect";

export type ErrorVariant =
  | "auth"
  | "permission"
  | "not-found"
  | "validation"
  | "rate-limit"
  | "server"
  | "network"
  | "configuration";

/** The record that won a 412, so the UI can name what changed. */
export type PreconditionCurrent = {
  readonly id: string;
  readonly name: string;
  readonly updatedAt: string;
};

export type ErrorPresentation = {
  readonly title: string;
  readonly message: string;
  readonly variant: ErrorVariant;
  readonly tag?: string;
  /** Backend correlation value safe to quote to support. */
  readonly reference?: string;
  /** Extra recovery context for surfaces that can show more than one line. */
  readonly details?: readonly string[];
  /** The winning record from a failed optimistic-concurrency check. */
  readonly current?: PreconditionCurrent;
  /** The teardown step that could not finish. */
  readonly step?: string;
};

/**
 * A failure after it has crossed an I/O boundary: either a thrown `Error` or a
 * JSON envelope/message decoded from a response body.
 */
export type RaisedFailure = Error | Schema.Json;

const isError = Schema.is(Schema.instanceOf(Error));

const isJson = Schema.is(Schema.Json);

const isRaisedFailure = (cause: unknown): cause is RaisedFailure => isError(cause) || isJson(cause);

/** Decode an arbitrary catch binding into the failure domain. */
export const raisedFailure = (cause: unknown): RaisedFailure | undefined =>
  isRaisedFailure(cause) ? cause : undefined;

const TAG_PATTERN =
  /^(?:Enterprise|Platform|Password|Passkey|Session|StaleAuthentication|PendingAuthentication|Email|Sso|NewPassword|Proof|Hook|Auth|R2|Stripe|StepUp|Approval|Recovery|Cutover)[A-Za-z0-9_]*$/;

const TITLES: Record<ErrorVariant, string> = {
  auth: "Sign in required",
  permission: "Not allowed",
  "not-found": "Not found",
  validation: "Check your details",
  "rate-limit": "Too many attempts",
  server: "Something went wrong",
  network: "Connection problem",
  configuration: "Not configured",
};

type Mapping = {
  readonly message: string;
  readonly variant: ErrorVariant;
};

const TAGS = {
  EnterpriseUnauthorized: {
    message: "Your session has expired. Sign in again to continue.",
    variant: "auth",
  },
  EnterpriseForbidden: {
    message: "You don't have permission to do that.",
    variant: "permission",
  },
  ApprovalRequired: {
    message: "Another administrator must approve this action first.",
    variant: "permission",
  },
  EnterprisePermissionDenied: {
    message: "Your role does not allow that action.",
    variant: "permission",
  },
  EnterpriseNotFound: {
    message: "We couldn't find that. It may have been deleted or moved.",
    variant: "not-found",
  },
  EnterpriseBadRequest: { message: "That request couldn't be completed.", variant: "validation" },
  EnterpriseConflict: {
    message: "That change conflicts with something that already exists.",
    variant: "validation",
  },
  EnterprisePreconditionFailed: {
    message: "Someone else changed this. Reload the latest version and try again.",
    variant: "validation",
  },
  EnterpriseTenantHasMembers: {
    message: "This tenant still has other members. Remove them before deleting it.",
    variant: "validation",
  },
  EnterpriseLastTenantAccount: {
    message: "You can't remove the last owner of a tenant.",
    variant: "validation",
  },
  EnterpriseStripeError: {
    message: "Billing is temporarily unavailable. Try again shortly.",
    variant: "server",
  },
  EnterpriseNotConfigured: {
    message: "This feature is not configured for this deployment.",
    variant: "configuration",
  },
  EnterpriseTenantTeardownFailed: {
    message: "The tenant could not be fully deleted. Some data may remain; try again.",
    variant: "server",
  },
  EnterpriseUpstreamError: {
    message: "The provider is temporarily unavailable. Try again shortly.",
    variant: "server",
  },
  EnterpriseR2FileNotFound: {
    message: "That file is no longer available.",
    variant: "not-found",
  },
  EnterpriseR2InternalError: {
    message: "File storage is temporarily unavailable. Try again shortly.",
    variant: "server",
  },
  EnterpriseDbError: {
    message: "Something went wrong on our side. Try again shortly.",
    variant: "server",
  },
  EnterpriseInternal: {
    message: "Something went wrong on our side. Try again shortly.",
    variant: "server",
  },
  PlatformUnauthorized: { message: "Your session has expired. Sign in again.", variant: "auth" },
  PlatformBadRequest: { message: "That request couldn't be completed.", variant: "validation" },
  PlatformNotFound: { message: "We couldn't find that instance.", variant: "not-found" },
  PasswordRejected: {
    message: "Incorrect email or password. Check your details and try again.",
    variant: "auth",
  },
  PasswordUnavailable: {
    message:
      "We couldn't sign you in with those details. Check your email and password, or use an email sign-in code.",
    variant: "auth",
  },
  PasswordActionRequired: {
    message: "Additional verification is required. Check your email to continue.",
    variant: "auth",
  },
  PasswordMethodUnsupported: {
    message: "Password sign-in isn't available for this account. Use email sign-in instead.",
    variant: "auth",
  },
  PasswordCheckUnavailable: {
    message: "We couldn't check that password right now. Try again shortly.",
    variant: "server",
  },
  NewPasswordRejected: {
    message: "Choose a stronger password and try again.",
    variant: "validation",
  },
  EmailRejected: {
    message: "That code is invalid or has expired. Request a new one.",
    variant: "validation",
  },
  EmailUnavailable: {
    message: "We couldn't send that email right now. Try again shortly.",
    variant: "server",
  },
  EmailMethodUnsupported: {
    message: "Email sign-in isn't available for this account.",
    variant: "auth",
  },
  EmailActionRequired: {
    message: "Check your email to continue.",
    variant: "auth",
  },
  SessionInvalid: {
    message: "Your session has expired. Sign in again to continue.",
    variant: "auth",
  },
  SessionUnavailable: {
    message: "Your session has expired. Sign in again to continue.",
    variant: "auth",
  },
  StaleAuthentication: {
    message: "Your session changed. Sign in again to continue.",
    variant: "auth",
  },
  SessionConflict: {
    message: "This session was replaced by another sign-in.",
    variant: "auth",
  },
  SessionStepUpInvalid: {
    message: "Confirm your identity and try again.",
    variant: "auth",
  },
  SessionSignOutUnavailable: {
    message: "You were signed out here, but other sessions may still be active.",
    variant: "auth",
  },
  PendingAuthenticationInvalid: {
    message: "That sign-in attempt has expired. Start again.",
    variant: "auth",
  },
  ProofInvalid: {
    message: "This link is invalid or has expired. Request a new one.",
    variant: "validation",
  },
  ProofIngressDenied: {
    message: "This link is invalid or has expired. Request a new one.",
    variant: "validation",
  },
  ProofCapabilityUnsupported: {
    message: "This link can't be used on this device.",
    variant: "validation",
  },
  HookDenied: {
    message: "Sign-in was blocked by a security policy.",
    variant: "permission",
  },
  StepUpRequired: {
    message: "Confirm your identity to continue.",
    variant: "auth",
  },
  StepUpUnavailable: {
    message: "Identity confirmation is temporarily unavailable. Try again shortly.",
    variant: "server",
  },
  SsoRejected: {
    message: "Single sign-on was rejected. Try again or contact your administrator.",
    variant: "auth",
  },
  RecoveryRejected: {
    message: "That recovery link is invalid or has expired. Request a new one.",
    variant: "validation",
  },
  CutoverArchiveError: {
    message: "That cutover archive could not be read. Check the file and try again.",
    variant: "validation",
  },
} satisfies Record<string, Mapping>;

const tagsByName = new Map<string, Mapping>(Object.entries(TAGS));

const GENERIC_SERVER_MESSAGES = new Set([
  "Forbidden",
  "Unauthenticated",
  "Internal Server Error",
  "Request failed",
  "Something went wrong",
]);

const PreconditionCurrentEnvelope = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  updatedAt: Schema.String,
});

const ErrorEnvelope = Schema.Struct({
  _tag: Schema.optional(Schema.String),
  message: Schema.optional(Schema.String),
  reason: Schema.optional(Schema.String),
  action: Schema.optional(Schema.Json),
  methods: Schema.optional(Schema.Json),
  requestId: Schema.optional(Schema.String),
  status: Schema.optional(Schema.String),
  retryable: Schema.optional(Schema.Boolean),
  expectedUpdatedAt: Schema.optional(Schema.String),
  step: Schema.optional(Schema.String),
  reference: Schema.optional(Schema.String),
  current: Schema.optional(PreconditionCurrentEnvelope),
  error: Schema.optional(Schema.Unknown),
});

type ErrorEnvelope = typeof ErrorEnvelope.Type;

const isEnvelope = Schema.is(ErrorEnvelope);

const envelopeOf = (value: RaisedFailure | undefined): ErrorEnvelope | undefined =>
  isEnvelope(value) ? value : undefined;

const isString = Schema.is(Schema.String);

const messageOf = (error: RaisedFailure): string | undefined => {
  if (isString(error)) return error.trim() || undefined;

  const envelope = envelopeOf(error);

  if (envelope === undefined) return undefined;
  const message = envelope.message;

  if (isString(message) && message.trim()) return message.trim();
  const nested = envelope.error;

  if (isString(nested) && nested.trim()) return nested.trim();

  const nestedEnvelope = envelopeOf(isRaisedFailure(nested) ? nested : undefined);
  const nestedMessage = nestedEnvelope?.message;

  if (isString(nestedMessage) && nestedMessage.trim()) return nestedMessage.trim();

  return undefined;
};

const decodeJson = Schema.decodeUnknownOption(Schema.Json);

const parseJson = (value: string): Schema.Json | undefined => {
  const text = value.trim();

  if (!text.startsWith("{") && !text.startsWith("[")) return undefined;

  try {
    return Option.getOrUndefined(decodeJson(JSON.parse(text)));
  } catch {
    return undefined;
  }
};

/**
 * Every envelope that could describe this failure. Effect's HTTP client wraps
 * the decoded body in `error`, and some transports only carry a serialized
 * message, so a field may live several levels down. The depth cap stops a
 * pathological message that embeds itself from looping.
 */
const failureEnvelopes = (error: RaisedFailure | undefined): ReadonlyArray<ErrorEnvelope> => {
  const envelopes: Array<ErrorEnvelope> = [];

  const visit = (value: unknown, depth: number): void => {
    if (value === undefined || value === null || depth > 4) return;

    if (isString(value)) {
      const parsed = parseJson(value);

      if (parsed !== undefined) visit(parsed, depth + 1);

      return;
    }

    const envelope = envelopeOf(value as RaisedFailure);

    if (envelope === undefined) return;

    envelopes.push(envelope);

    if (envelope.error !== undefined) visit(envelope.error, depth + 1);

    if (isString(envelope.message)) {
      const parsed = parseJson(envelope.message);

      if (parsed !== undefined) visit(parsed, depth + 1);
    }
  };

  visit(error, 0);

  return envelopes;
};

const firstField = <T>(
  envelopes: ReadonlyArray<ErrorEnvelope>,
  read: (envelope: ErrorEnvelope) => T | undefined,
): T | undefined => {
  for (const envelope of envelopes) {
    const value = read(envelope);

    if (value !== undefined) return value;
  }

  return undefined;
};

export const errorTag = (error: RaisedFailure | undefined): string | undefined => {
  if (error === undefined) return undefined;

  const domainTag = (candidate: string | undefined): string | undefined =>
    candidate !== undefined && TAG_PATTERN.test(candidate) ? candidate : undefined;

  if (isString(error)) {
    const parsed = parseJson(error);

    if (parsed !== undefined) return errorTag(parsed);

    return domainTag(error.trim());
  }

  const envelope = envelopeOf(error);

  if (envelope === undefined) return undefined;

  const nested = envelopeOf(isRaisedFailure(envelope.error) ? envelope.error : undefined);
  const outer = envelope._tag;

  // Envelopes (`{ _tag: "Failure", error: {…} }`) and transport wrappers carry
  // the domain tag one level down.
  if (
    (outer === "Failure" ||
      outer === "Success" ||
      outer === "HttpClientError" ||
      outer === undefined) &&
    domainTag(nested?._tag) !== undefined
  )
    return domainTag(nested?._tag);

  // Transport wrappers (HttpClientError, TransportError, ParseError) are not
  // domain tags. Leaving them untagged lets errorPresentation take the
  // transport branch instead of trusting their raw message.
  return domainTag(outer) ?? domainTag(nested?._tag);
};

export type StepUpFailureFields = {
  readonly action?: Schema.Json | undefined;
  readonly methods?: Schema.Json | undefined;
  readonly reason?: string | undefined;
  readonly retryable?: boolean | undefined;
};

/**
 * Read the step-up fields from a typed API failure. Effect's HTTP client wraps
 * the decoded body in `error`, and some transports only carry the serialized
 * message.
 */
export const stepUpFailure = (error: RaisedFailure | undefined): StepUpFailureFields => {
  const envelopes = failureEnvelopes(error);

  return {
    action: firstField(envelopes, (envelope) => envelope.action),
    methods: firstField(envelopes, (envelope) => envelope.methods),
    reason: firstField(envelopes, (envelope) => envelope.reason),
    retryable: firstField(envelopes, (envelope) => envelope.retryable),
  };
};

export type ApprovalFailureFields = {
  readonly requestId?: string;
  readonly status?: string;
};

/**
 * Read the approval handle from a typed API failure. `ApprovalRequired` is a
 * real tagged error, so the fields are usually at the top level; transport
 * wrappers put them under `error` and some add a serialized message.
 */
export const approvalFailure = (error: RaisedFailure | undefined): ApprovalFailureFields => {
  const envelopes = failureEnvelopes(error);

  return {
    requestId: firstField(envelopes, (envelope) => envelope.requestId),
    status: firstField(envelopes, (envelope) => envelope.status),
  };
};

export type PreconditionFailureFields = {
  readonly current?: PreconditionCurrent | undefined;
  readonly expectedUpdatedAt?: string | undefined;
};

/** Read the winning record from a 412 so the UI can say what actually changed. */
export const preconditionFailure = (
  error: RaisedFailure | undefined,
): PreconditionFailureFields => {
  const envelopes = failureEnvelopes(error);
  const current = firstField(envelopes, (envelope) => envelope.current);

  return {
    current: current
      ? { id: current.id, name: current.name, updatedAt: current.updatedAt }
      : undefined,
    expectedUpdatedAt: firstField(envelopes, (envelope) => envelope.expectedUpdatedAt),
  };
};

const isTechnical = (message: string) =>
  /^(Decode error|HttpClientError|TransportError|ParseError|TypeError|FiberFailure|Error:|Unhandled)/i.test(
    message,
  ) ||
  /undeclared status code|https?:\/\/|at .+\(.+:\d+:\d+\)/i.test(message) ||
  /X-Amz-(?:Signature|Credential|Security-Token)|AWS4-HMAC-SHA256|\b(?:AKIA|ASIA)[A-Z0-9]{16}\b/i.test(
    message,
  ) ||
  /\b(?:SELECT|INSERT|UPDATE|DELETE)\b[\s\S]{0,80}\b(?:FROM|INTO|SET)\b/i.test(message) ||
  /syntax error|SQLSTATE|constraint failed|relation "|duplicate key|ECONNREFUSED|ENOTFOUND|ETIMEDOUT/i.test(
    message,
  );

/**
 * Strip credentials that can appear in a transport or provider message before
 * either a log line or a user-facing surface sees it. Signed R2/URL query
 * values are covered too, including the X-Amz forms.
 */
const REDACTED = "[redacted]";

const redactSensitive = (message: string): string =>
  message
    .replaceAll(/\bBearer\s+[A-Za-z0-9._~+/=-]+/gi, "Bearer " + REDACTED)
    .replaceAll(
      /([?&][^=&\s]*(?:token|key|signature|sig|secret|password|credential)[^=&\s]*)(?:=|%3D)[^&\s]*/gi,
      "$1=" + REDACTED,
    )
    .replaceAll(
      /\b([A-Za-z0-9_-]*(?:token|key|signature|sig|secret|password|credential)[A-Za-z0-9_-]*)=("[^"]*"|'[^']*'|[^\s&]+)/gi,
      "$1=" + REDACTED,
    )
    .replaceAll(/\b(?:AKIA|ASIA)[A-Z0-9]{16}\b/g, REDACTED)
    .slice(0, 400);

/**
 * Tags whose wire message is an implementation detail rather than operator
 * copy. Everything else trusts the backend text when it is not generic,
 * technical or a bare tag name.
 */
const UNTRUSTED_SERVER_MESSAGE_TAGS: ReadonlySet<string> = new Set([
  "EnterpriseInternal",
  "EnterpriseDbError",
  "EnterpriseR2InternalError",
  "EnterpriseUpstreamError",
  "EnterpriseStripeError",
  "PasswordUnavailable",
  "PasswordCheckUnavailable",
  "SessionUnavailable",
  "SessionSignOutUnavailable",
  "EmailUnavailable",
  "SsoRejected",
]);

/** The correlation value the API appends to an unexpected failure message. */
const REFERENCE_PATTERN = /\(Reference:\s*([A-Za-z0-9_-]+)\)/i;

const safeServerMessage = (tag: string, rawMessage: string | undefined): string | undefined => {
  if (!rawMessage) return undefined;
  if (TAG_PATTERN.test(rawMessage)) return undefined;
  if (GENERIC_SERVER_MESSAGES.has(rawMessage)) return undefined;
  if (isTechnical(rawMessage)) return undefined;
  if (UNTRUSTED_SERVER_MESSAGE_TAGS.has(tag)) return undefined;

  return redactSensitive(rawMessage);
};

const TRANSPORT_TAGS: ReadonlySet<string> = new Set([
  "HttpClientError",
  "TransportError",
  "RequestError",
]);

export const errorPresentation = (
  error: RaisedFailure | undefined,
  fallback = "Something went wrong. Try again.",
): ErrorPresentation => {
  const directTag = errorTag(error);
  const rawMessage =
    (error === undefined ? undefined : messageOf(error)) ?? (isString(error) ? error : undefined);
  const parsed = rawMessage ? parseJson(rawMessage) : undefined;
  const tag = directTag ?? errorTag(parsed) ?? (rawMessage ? errorTag(rawMessage) : undefined);
  const envelopes = failureEnvelopes(error);
  const reason = firstField(envelopes, (envelope) => envelope.reason);
  const retryable = firstField(envelopes, (envelope) => envelope.retryable);
  const reference =
    firstField(envelopes, (envelope) => envelope.reference) ??
    (rawMessage ? REFERENCE_PATTERN.exec(rawMessage)?.[1] : undefined);
  const current = firstField(envelopes, (envelope) => envelope.current);
  const step = firstField(envelopes, (envelope) => envelope.step);
  const details: Array<string> = [];

  if (current)
    details.push(
      'The latest version is "' + current.name + '", updated ' + current.updatedAt + ".",
    );

  if (step) details.push("Failed step: " + step + ".");

  const build = (variant: ErrorVariant, message: string): ErrorPresentation => ({
    title: TITLES[variant],
    message: reference ? message + " (Reference: " + reference + ")" : message,
    variant,
    tag,
    reference,
    details: details.length > 0 ? details : undefined,
    current: current
      ? { id: current.id, name: current.name, updatedAt: current.updatedAt }
      : undefined,
    step,
  });

  if (tag === "NewPasswordRejected" && reason) {
    const message = Match.value(reason).pipe(
      Match.when("too-short", () => "Use at least 15 characters for your password."),
      Match.when("too-long", () => "That password is too long. Use a shorter passphrase."),
      Match.when(
        "compromised",
        () => "This password has appeared in a data breach. Choose another.",
      ),
      Match.when("common", () => "This password is too common. Choose something less predictable."),
      Match.orElse(() => "Choose a stronger, less predictable password."),
    );

    return build("validation", message);
  }

  // A step-up outage is infrastructure, not a bad proof. `configuration` means
  // no factor is available at all; anything retryable stays a server problem
  // so the UI does not send the operator looking for another method.
  if (tag === "StepUpUnavailable") {
    const configuration = reason === "configuration" || retryable === false;
    const message = safeServerMessage(tag, rawMessage);

    return build(
      configuration ? "configuration" : "server",
      message ??
        (configuration
          ? "No way to confirm your identity is available for this account. Ask an administrator to set up a confirmation method."
          : "Identity confirmation is temporarily unavailable. Try again shortly."),
    );
  }

  const mapped = tag ? tagsByName.get(tag) : undefined;

  if (tag && mapped) {
    return build(mapped.variant, safeServerMessage(tag, rawMessage) ?? mapped.message);
  }

  // A recognised tag without copy is still a backend-authored failure. Never
  // fall through to message sniffing, which can call an offline device a
  // connection problem.
  if (tag) {
    return build("server", safeServerMessage(tag, rawMessage) ?? fallback);
  }

  const transport = firstField(envelopes, (envelope) =>
    envelope._tag !== undefined && TRANSPORT_TAGS.has(envelope._tag)
      ? envelope._tag
      : undefined,
  );

  if (transport !== undefined)
    return build("network", "Can't reach the server. Check your connection and try again.");

  if (rawMessage) {
    if (/too many requests|rate limit|status 429|with 429/i.test(rawMessage))
      return build("rate-limit", "Too many attempts. Wait a minute and try again.");

    // Bare words such as "offline" or "connection" appear in domain messages
    // ("device offline"); only transport-shaped failures are network errors.
    if (
      /failed to fetch|network ?error|network request failed|connection (refused|reset|closed)|load failed|ERR_(?:INTERNET|NETWORK)|HttpClientError|TransportError|RequestError/i.test(
        rawMessage,
      )
    )
      return build("network", "Can't reach the server. Check your connection and try again.");

    if (/decode error|undeclared status code|unexpected response/i.test(rawMessage))
      return build("server", "The server returned an unexpected response. Try again shortly.");

    if (!isTechnical(rawMessage) && !GENERIC_SERVER_MESSAGES.has(rawMessage))
      return build("validation", redactSensitive(rawMessage));
  }

  return build("server", fallback);
};

export const errorMessage = (error: RaisedFailure | undefined, fallback?: string): string =>
  errorPresentation(error, fallback).message;
