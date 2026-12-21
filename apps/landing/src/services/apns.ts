/**
 * APNs CSR signing links.
 *
 * A Mattrax server creates a link with the tenant's CSR and polls it. A person
 * opens the link, verifies an email address with an emailed code and approves
 * it, and the Worker signs the CSR with the vendor key. Codes, poll tokens and
 * session tokens are stored only as SHA-256 hashes.
 */
import { Clock, Effect } from "effect";
import {
  BadGateway,
  BadRequest,
  Conflict,
  Forbidden,
  Gone,
  NotFound,
  TooManyRequests,
  Unauthorized,
  type CreateLinkRequest,
  type LinkState,
  type SendEmailRequest,
  type VerifyCodeRequest,
} from "./api";
import { base64ToBytes, bytesToBase64, InvalidCsr, MAX_CSR_DER_BYTES, validateRsaCsr } from "./apple";
import { Mailer, ServicesConfig, Turnstile, Vendor } from "./platform";
import { ApnsStore, constantTimeEqual, type LinkRecord } from "./store";

export const LINK_TTL_SECONDS = 30 * 60;
export const CODE_TTL_SECONDS = 10 * 60;
export const SESSION_TTL_SECONDS = 15 * 60;

export const RATE_LIMIT_WINDOW_SECONDS = 60 * 60;
export const CREATE_LIMIT_PER_HOUR = 20;
export const EMAIL_LIMIT_PER_LINK_PER_HOUR = 5;
export const EMAIL_LIMIT_PER_ADDRESS_PER_HOUR = 5;
export const EMAIL_LIMIT_PER_IP_PER_HOUR = 20;

const MAX_CSR_BASE64_CHARS = 24 * 1024;
const MAX_TENANT_NAME_CHARS = 200;
const MAX_SERVER_ORIGIN_CHARS = 500;

const nowSeconds = Effect.map(Clock.currentTimeMillis, (millis) => Math.floor(millis / 1000));

/** The page where a person approves a link. */
export function verificationUrl(publicUrl: string, linkId: string): string {
  return `${publicUrl.replace(/\/+$/, "")}/services/link/${encodeURIComponent(linkId)}`;
}

export function randomToken(bytes: number): string {
  const buffer = crypto.getRandomValues(new Uint8Array(bytes));
  return bytesToBase64(buffer).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

/** A uniformly distributed 6-digit code. */
export function generateCode(): string {
  const [random] = crypto.getRandomValues(new Uint32Array(1));
  return Math.floor((random! * 1_000_000) / 2 ** 32)
    .toString()
    .padStart(6, "0");
}

export async function sha256Hex(data: Uint8Array<ArrayBuffer> | string): Promise<string> {
  const bytes = typeof data === "string" ? new TextEncoder().encode(data) : data;
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

const hash = (data: Uint8Array<ArrayBuffer> | string) => Effect.promise(() => sha256Hex(data));

/** Hash a verification code bound to its link and email. */
const hashCode = (linkId: string, email: string, code: string) => hash(`${linkId}\n${email}\n${code}`);

function remoteIpKey(remoteIp: string | null): string {
  return (remoteIp?.trim() || "unknown").slice(0, 64).toLowerCase();
}

const CONTROL_CHARS = /[\u0000-\u001f\u007f-\u009f]/;

export function validateTenantName(raw: string): string | null {
  const name = raw.trim();
  if (name.length === 0 || [...name].length > MAX_TENANT_NAME_CHARS || CONTROL_CHARS.test(name)) return null;
  return name;
}

/** Normalise an http(s) origin, or return null if `raw` is not one. */
export function validateServerOrigin(raw: string): string | null {
  const origin = raw.trim();
  if (origin.length === 0 || [...origin].length > MAX_SERVER_ORIGIN_CHARS) return null;
  if (/[\s?#@]/.test(origin) || CONTROL_CHARS.test(origin)) return null;
  const match = /^(https?):\/\/([^/]+)\/?$/.exec(origin);
  if (!match) return null;
  const [, scheme, authority] = match as unknown as [string, string, string];

  let host: string;
  let port: string | undefined;
  const ipv6 = /^\[([0-9a-fA-F:.]+)\](?::(.*))?$/.exec(authority);
  if (ipv6) {
    host = `[${ipv6[1]}]`;
    port = ipv6[2];
    if (authority.length > host.length && port === undefined) return null;
  } else {
    if (authority.startsWith("[")) return null;
    const colon = authority.indexOf(":");
    host = colon === -1 ? authority : authority.slice(0, colon);
    port = colon === -1 ? undefined : authority.slice(colon + 1);
    if (
      host.length === 0 ||
      host.length > 253 ||
      /^[.-]|[.-]$/.test(host) ||
      host.includes("..") ||
      !/^[A-Za-z0-9.-]+$/.test(host)
    ) {
      return null;
    }
  }
  if (port !== undefined) {
    if (!/^[0-9]{1,5}$/.test(port)) return null;
    const value = Number(port);
    if (value === 0 || value > 65535) return null;
    return `${scheme}://${host}:${port}`;
  }
  return `${scheme}://${host}`;
}

/** Normalise an email address to lowercase, or return null if it is not a plain ASCII address. */
export function normalizeEmail(raw: string): string | null {
  const email = raw.trim();
  if (email.length === 0 || email.length > 254 || !/^[\x21-\x7e]+$/.test(email) || /[<>,]/.test(email)) return null;
  const at = email.indexOf("@");
  if (at === -1) return null;
  const local = email.slice(0, at);
  const domain = email.slice(at + 1);
  if (local.length === 0 || local.length > 64 || domain.length === 0 || domain.length > 253 || domain.includes("@")) {
    return null;
  }
  if (/^\.|\.$/.test(local) || local.includes("..") || !/^[A-Za-z0-9.!#$%&'*+/=?^_`{|}~-]+$/.test(local)) return null;
  const labels = domain.split(".");
  if (labels.length < 2) return null;
  for (const label of labels) {
    if (label.length === 0 || label.length > 63 || /^-|-$/.test(label) || !/^[A-Za-z0-9-]+$/.test(label)) return null;
  }
  return email.toLowerCase();
}

const notFound = () => new NotFound({ code: "not_found", message: "Link not found." });
const expired = () => new Gone({ code: "link_expired", message: "This request has expired." });
const rateLimited = () => new TooManyRequests({ code: "rate_limited", message: "Too many requests. Try again later." });

const checkRateLimit = Effect.fn(function* (key: string, limit: number, now: number) {
  const store = yield* ApnsStore;
  const allowed = yield* store.rateLimitHit(key, limit, RATE_LIMIT_WINDOW_SECONDS, now);
  if (!allowed) return yield* rateLimited();
});

const verifyTurnstile = Effect.fn(function* (token: string, remoteIp: string | null) {
  const turnstile = yield* Turnstile;
  if (token.trim().length === 0) {
    return yield* new Forbidden({
      code: "turnstile_failed",
      message: "Complete the Turnstile challenge and try again.",
    });
  }
  const ok = yield* turnstile.verify(token.trim(), remoteIp).pipe(
    Effect.catchTag("TurnstileUnavailable", (error) =>
      Effect.logError("Turnstile verification unavailable", error.cause).pipe(
        Effect.andThen(
          Effect.fail(
            new BadGateway({
              code: "turnstile_unavailable",
              message: "Could not verify the challenge. Try again later.",
            }),
          ),
        ),
      ),
    ),
  );
  if (!ok) {
    return yield* new Forbidden({ code: "turnstile_failed", message: "Turnstile verification failed. Try again." });
  }
});

/** Load a link and, if it has passed its expiry while pending, mark it expired. */
const loadLink = Effect.fn(function* (linkId: string, now: number) {
  const store = yield* ApnsStore;
  const link = yield* store.linkGet(linkId);
  if (!link) return null;
  if (link.state === "pending" && now >= link.expiresAt) {
    yield* store.linkExpire(link.id);
    return { ...link, state: "expired" as LinkState };
  }
  return link;
});

const pendingLink = Effect.fn(function* (linkId: string, now: number) {
  const link = yield* loadLink(linkId, now);
  if (!link) return yield* notFound();
  switch (link.state) {
    case "pending":
      return link;
    case "signed":
      return yield* new Conflict({ code: "link_not_pending", message: "This request has already been signed." });
    case "denied":
      return yield* new Conflict({ code: "link_not_pending", message: "This request has been denied." });
    case "expired":
      return yield* expired();
  }
});

export const createLink = Effect.fn("apns.createLink")(function* (
  request: typeof CreateLinkRequest.Type,
  remoteIp: string | null,
) {
  const store = yield* ApnsStore;
  const config = yield* ServicesConfig;
  const now = yield* nowSeconds;
  yield* checkRateLimit(`create:ip:${remoteIpKey(remoteIp)}`, CREATE_LIMIT_PER_HOUR, now);

  const tenantName = validateTenantName(request.tenant_name);
  if (tenantName === null) {
    const message = CONTROL_CHARS.test(request.tenant_name.trim())
      ? "tenant_name contains invalid characters."
      : "tenant_name must be between 1 and 200 characters.";
    return yield* new BadRequest({ code: "invalid_request", message });
  }
  const serverOrigin = validateServerOrigin(request.server_origin);
  if (serverOrigin === null) {
    return yield* new BadRequest({ code: "invalid_request", message: "server_origin must be an http or https origin." });
  }

  const csrBase64 = request.csr_der.trim();
  if (csrBase64.length === 0 || csrBase64.length > MAX_CSR_BASE64_CHARS) {
    return yield* new BadRequest({ code: "invalid_csr", message: "The certificate request is missing or too large." });
  }
  const csrDer = yield* Effect.try({
    try: () => base64ToBytes(csrBase64),
    catch: () =>
      new BadRequest({ code: "invalid_csr", message: "The certificate request must be valid base64-encoded DER." }),
  });
  if (csrDer.length === 0 || csrDer.length > MAX_CSR_DER_BYTES) {
    return yield* new BadRequest({
      code: "invalid_csr",
      message: "The certificate request must be no larger than 16 KiB.",
    });
  }
  yield* Effect.tryPromise({ try: () => validateRsaCsr(csrDer), catch: (error) => error }).pipe(
    Effect.catch((error) =>
      error instanceof InvalidCsr
        ? Effect.fail(
            new BadRequest({
              code: "invalid_csr",
              message: "The certificate request must be a valid RSA-2048 or stronger PKCS#10 CSR.",
            }),
          )
        : Effect.die(error),
    ),
  );

  const linkId = randomToken(24);
  const pollToken = randomToken(32);
  const expiresAt = now + LINK_TTL_SECONDS;
  yield* store.linkCreate({
    id: linkId,
    csrDer,
    csrSha256: yield* hash(csrDer),
    tenantName,
    serverOrigin,
    pollTokenHash: yield* hash(pollToken),
    createdAt: now,
    expiresAt,
  });

  return {
    link_id: linkId,
    poll_token: pollToken,
    verification_url: verificationUrl(config.publicUrl, linkId),
    expires_at: expiresAt,
  };
});

export const sendEmail = Effect.fn("apns.sendEmail")(function* (
  linkId: string,
  request: typeof SendEmailRequest.Type,
  remoteIp: string | null,
) {
  const store = yield* ApnsStore;
  const mailer = yield* Mailer;
  const config = yield* ServicesConfig;
  const now = yield* nowSeconds;
  const link = yield* pendingLink(linkId, now);
  const email = normalizeEmail(request.email);
  if (email === null) return yield* new BadRequest({ code: "invalid_email", message: "Enter a valid email address." });

  // Check Turnstile before counting the request, so callers who never pass the
  // challenge cannot use up the quotas of a link, address or IP.
  yield* verifyTurnstile(request.turnstile_token, remoteIp);

  yield* checkRateLimit(`email:link:${link.id}`, EMAIL_LIMIT_PER_LINK_PER_HOUR, now);
  yield* checkRateLimit(`email:addr:${email}`, EMAIL_LIMIT_PER_ADDRESS_PER_HOUR, now);
  yield* checkRateLimit(`email:ip:${remoteIpKey(remoteIp)}`, EMAIL_LIMIT_PER_IP_PER_HOUR, now);

  const code = generateCode();
  const expiresAt = now + CODE_TTL_SECONDS;
  yield* store.codeInvalidate(link.id, email, now);
  yield* store.codeCreate({
    id: randomToken(16),
    linkId: link.id,
    email,
    codeHash: yield* hashCode(link.id, email, code),
    createdAt: now,
    expiresAt,
  });

  yield* mailer
    .sendCode({
      to: email,
      code,
      tenantName: link.tenantName,
      verificationUrl: verificationUrl(config.publicUrl, link.id),
    })
    .pipe(
      Effect.catchTag("MailError", (error) =>
        Effect.logError("Sending verification email failed", error.cause).pipe(
          Effect.andThen(store.codeInvalidate(link.id, email, now)),
          Effect.andThen(
            Effect.fail(
              new BadGateway({
                code: "email_failed",
                message: "Could not send the verification email. Try again later.",
              }),
            ),
          ),
        ),
      ),
    );

  return { ok: true, expires_at: expiresAt };
});

export const verifyCode = Effect.fn("apns.verifyCode")(function* (
  linkId: string,
  request: typeof VerifyCodeRequest.Type,
  remoteIp: string | null,
) {
  const store = yield* ApnsStore;
  const now = yield* nowSeconds;
  const link = yield* pendingLink(linkId, now);
  const email = normalizeEmail(request.email);
  if (email === null) return yield* new BadRequest({ code: "invalid_email", message: "Enter a valid email address." });

  const code = request.code.trim();
  if (!/^[0-9]{6}$/.test(code)) {
    return yield* new BadRequest({ code: "invalid_code", message: "Enter the 6-digit code from your email." });
  }

  yield* verifyTurnstile(request.turnstile_token, remoteIp);

  const outcome = yield* store.codeVerify(link.id, email, yield* hashCode(link.id, email, code), now);
  switch (outcome._tag) {
    case "Ok":
      break;
    case "Wrong":
      if (outcome.attemptsLeft === 0) {
        return yield* new TooManyRequests({
          code: "too_many_attempts",
          message: "Too many incorrect attempts. Request a new code.",
        });
      }
      return yield* new BadRequest({
        code: "invalid_code",
        message: `Incorrect code. ${outcome.attemptsLeft} attempts remaining.`,
      });
    case "Gone":
      return yield* new BadRequest({
        code: "invalid_code",
        message: "The code is invalid or has expired. Request a new code.",
      });
  }

  const sessionToken = randomToken(32);
  const expiresAt = now + SESSION_TTL_SECONDS;
  yield* store.sessionCreate(yield* hash(sessionToken), { linkId: link.id, email, expiresAt }, now);
  yield* store.linkSetVerifiedEmail(link.id, email);

  return { session_token: sessionToken, expires_at: expiresAt };
});

export const approve = Effect.fn("apns.approve")(function* (linkId: string, sessionToken: string) {
  const store = yield* ApnsStore;
  const vendor = yield* Vendor;
  const now = yield* nowSeconds;

  const token = sessionToken.trim();
  if (token.length === 0) {
    return yield* new Unauthorized({ code: "unauthorized", message: "A verified session is required." });
  }
  const session = yield* store.sessionGet(yield* hash(token));
  if (!session) {
    return yield* new Unauthorized({
      code: "unauthorized",
      message: "The verification session is invalid or has expired.",
    });
  }
  if (now >= session.expiresAt) {
    return yield* new Unauthorized({
      code: "session_expired",
      message: "The verification session has expired. Verify your email again.",
    });
  }
  if (session.linkId !== linkId) {
    return yield* new Unauthorized({
      code: "unauthorized",
      message: "The verification session does not belong to this link.",
    });
  }

  const link = yield* loadLink(linkId, now);
  if (!link) return yield* notFound();
  switch (link.state) {
    case "signed":
      return { state: "signed" as const };
    case "expired":
      return yield* expired();
    case "denied":
      return yield* new Conflict({ code: "link_not_pending", message: "This request has been denied." });
    case "pending":
      break;
  }

  yield* store.linkSetVerifiedEmail(link.id, session.email);

  const signingFailed = new BadGateway({
    code: "signing_failed",
    message: "Could not sign the certificate request. Try again later.",
  });
  const plist = yield* vendor.identity.pipe(
    Effect.flatMap((identity) => Effect.tryPromise(() => identity.signPushCsr(link.csrDer))),
    Effect.tapError((error) => Effect.logError("Signing APNs CSR failed", error)),
    Effect.mapError(() => signingFailed),
  );
  yield* store.linkSign(link.id, plist, now);

  return { state: "signed" as const };
});

/** Check a poll token against a link without leaking timing. */
const authorizePoll = Effect.fn(function* (link: LinkRecord, pollToken: string) {
  const forbidden = new Forbidden({
    code: "forbidden",
    message: "A valid poll token is required to view this request.",
  });
  if (pollToken.length === 0) return yield* forbidden;
  if (!constantTimeEqual(yield* hash(pollToken), link.pollTokenHash)) return yield* forbidden;
});

export const getStatus = Effect.fn("apns.getStatus")(function* (linkId: string, pollToken: string) {
  const store = yield* ApnsStore;
  const now = yield* nowSeconds;
  let link = yield* store.linkGet(linkId);
  if (!link) return yield* notFound();
  // Check the token before any state change, so callers without it cannot
  // even trigger an expiry write.
  yield* authorizePoll(link, pollToken);
  if (link.state === "pending" && now >= link.expiresAt) {
    yield* store.linkExpire(link.id);
    link = { ...link, state: "expired" };
  }
  return {
    id: link.id,
    state: link.state,
    tenant_name: link.tenantName,
    server_origin: link.serverOrigin,
    csr_fingerprint: link.csrSha256,
    verified_email: link.verifiedEmail,
    expires_at: link.expiresAt,
    plist: link.plist ? bytesToBase64(link.plist) : null,
  };
});

/** The non-secret details the verification page shows. */
export const getSummary = Effect.fn("apns.getSummary")(function* (linkId: string) {
  const config = yield* ServicesConfig;
  const link = yield* loadLink(linkId, yield* nowSeconds);
  if (!link) return yield* notFound();
  return {
    id: link.id,
    state: link.state,
    tenant_name: link.tenantName,
    server_origin: link.serverOrigin,
    csr_fingerprint: link.csrSha256,
    // Shown once signed, as a record of who approved it.
    verified_email: link.state === "signed" ? link.verifiedEmail : null,
    expires_at: link.expiresAt,
    turnstile_site_key: config.turnstileSiteKey,
  };
});
