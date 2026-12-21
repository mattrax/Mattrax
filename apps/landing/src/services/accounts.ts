/**
 * Services accounts: email-code login and browser sessions.
 *
 * Login codes are 8 digits, stored only as hashes and bound to a random
 * login ID that only the requester sees, so a stranger cannot spend
 * attempts on someone else's code. Starting a login never looks up the
 * account, so responses do not reveal whether an email has one.
 */
import { Clock, Effect } from "effect";
import { HttpEffect, HttpServerRequest, HttpServerResponse } from "effect/http";
import { BadRequest, Forbidden, ServiceUnavailable, TooManyRequests, Unauthorized } from "./api";
import { BurstLimit, Mailer, ServicesConfig } from "./platform";
import { AccountStore } from "./store";
import { renderEmail } from "./email-layout";
import { randomToken, sha256Hex } from "./vendor";

const MINUTE = 60;
const DAY = 24 * 60 * MINUTE;
export const LOGIN_CODE_TTL_SECONDS = 10 * MINUTE;
export const SESSION_TTL_SECONDS = 30 * DAY;

const nowSeconds = Effect.map(Clock.currentTimeMillis, (millis) => Math.floor(millis / 1000));
const hash = (data: string) => Effect.promise(() => sha256Hex(data));

/**
 * `__Host-` pins the cookie to this host and path `/` and requires `Secure`.
 * Development serves `http://localhost`, where Safari drops `Secure` cookies,
 * so a plain-HTTP `PUBLIC_URL` gets an unprefixed, non-`Secure` cookie.
 */
export function sessionCookie(publicUrl: string) {
  const secure = new URL(publicUrl).protocol === "https:";
  return { name: secure ? "__Host-mattrax_session" : "mattrax_session", secure };
}

function cookieHeader(publicUrl: string, value: string, maxAge: number) {
  const { name, secure } = sessionCookie(publicUrl);
  return [`${name}=${value}`, "Path=/", `Max-Age=${maxAge}`, "HttpOnly", ...(secure ? ["Secure"] : []), "SameSite=Lax"].join(
    "; ",
  );
}

const setSessionCookie = (value: string, maxAge: number) =>
  Effect.gen(function* () {
    const config = yield* ServicesConfig;
    const header = cookieHeader(config.publicUrl, value, maxAge);
    yield* HttpEffect.appendPreResponseHandler((_request, response) =>
      Effect.succeed(HttpServerResponse.setHeader(response, "set-cookie", header)),
    );
  });

/** Set `retry-after` on whatever response this request ends with. */
export const setRetryAfter = (seconds: number) =>
  HttpEffect.appendPreResponseHandler((_request, response) =>
    Effect.succeed(HttpServerResponse.setHeader(response, "retry-after", String(Math.max(1, Math.ceil(seconds))))),
  );

const rateLimited = (seconds: number, message: string) =>
  setRetryAfter(seconds).pipe(Effect.andThen(Effect.fail(new TooManyRequests({ code: "rate_limited", message }))));

/**
 * Browser POSTs must come from our own pages, so another site cannot sign
 * someone in to an attacker's account or log them out.
 */
export const requireSameOrigin = Effect.gen(function* () {
  const request = yield* HttpServerRequest.HttpServerRequest;
  const config = yield* ServicesConfig;
  if (request.headers.origin !== new URL(config.publicUrl).origin) {
    return yield* new Forbidden({ code: "forbidden", message: "This request must come from a Mattrax Services page." });
  }
});

/** The /24 of an IPv4 address or the /64 of an IPv6 address, as caps count by network. */
export function ipPrefix(ip: string | undefined): string {
  const value = ip?.trim() ?? "";
  const mapped = /^::ffff:(\d+\.\d+\.\d+\.\d+)$/i.exec(value)?.[1];
  const v4 = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.\d{1,3}$/.exec(mapped ?? value);
  if (v4) return `${v4[1]}.${v4[2]}.${v4[3]}.0/24`;
  if (value.includes(":")) {
    const [head = "", tail = ""] = value.split("::", 2);
    const left = head ? head.split(":") : [];
    const right = value.includes("::") && tail ? tail.split(":") : [];
    const zeroGroups = Array.from({ length: Math.max(0, 8 - left.length - right.length) }, () => "0");
    const groups = value.includes("::") ? [...left, ...zeroGroups, ...right] : left;
    if (groups.length >= 4 && groups.slice(0, 4).every((group) => /^[0-9a-f]{1,4}$/i.test(group))) {
      return `${groups
        .slice(0, 4)
        .map((group) => Number.parseInt(group, 16).toString(16))
        .join(":")}::/64`;
    }
  }
  return "unknown";
}

const requestIpPrefix = Effect.gen(function* () {
  const request = yield* HttpServerRequest.HttpServerRequest;
  return ipPrefix(request.headers["cf-connecting-ip"]);
});

/** Deliberately loose: the code email proves the address works. */
const EMAIL_PATTERN = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;

function normaliseEmail(value: string): string | null {
  const email = value.trim().toLowerCase();
  return email.length <= 254 && EMAIL_PATTERN.test(email) ? email : null;
}

function loginCode(): string {
  // Rejection sampling keeps every 8-digit code equally likely.
  const limit = Math.floor(0x1_00_00_00_00 / 100_000_000) * 100_000_000;
  for (;;) {
    const [value] = crypto.getRandomValues(new Uint32Array(1));
    if (value < limit) return String(value % 100_000_000).padStart(8, "0");
  }
}

const codeHash = (loginId: string, code: string) => hash(`${loginId}:${code}`);

export function isDailyLimit(cause: unknown): boolean {
  const record = cause as { code?: unknown; message?: unknown } | null;
  const text = `${String(record?.code ?? "")} ${String(record?.message ?? "")}`;
  return /E_DAILY_LIMIT_EXCEEDED|LimitExceeded|Daily.*quota|quota exceeded/i.test(text);
}

export function secondsUntilUtcMidnight(now: number): number {
  return DAY - (now % DAY);
}

/** Email a login code, within the caps. Answers the same whether or not the email has an account. */
export const startEmailLogin = Effect.fn("accounts.startEmailLogin")(function* (input: { readonly email: string }) {
  const store = yield* AccountStore;
  const limiter = yield* BurstLimit;
  const mailer = yield* Mailer;
  const now = yield* nowSeconds;
  const prefix = yield* requestIpPrefix;

  if (!(yield* limiter.allow(`auth-email-start:${prefix}`))) {
    return yield* rateLimited(60, "Too many requests. Try again in a minute.");
  }
  const email = normaliseEmail(input.email);
  if (!email) return yield* new BadRequest({ code: "invalid_request", message: "Enter a valid email address." });

  const loginId = `lc_${randomToken(16)}`;
  const code = loginCode();
  const created = yield* store.createLoginCode(
    { id: loginId, email, ipPrefix: prefix, codeHash: yield* codeHash(loginId, code), expiresAt: now + LOGIN_CODE_TTL_SECONDS },
    now,
  );
  if (!created) {
    return yield* rateLimited(
      yield* store.loginCodeRetryAfter(email, prefix, now),
      "Too many sign-in codes requested. Try again later.",
    );
  }

  const sent = yield* mailer
    .send({
      to: email,
      ...renderEmail({
        subject: "Your Mattrax Services sign-in code",
        preview: "Enter this code on mattrax.app to sign in.",
        heading: "Sign in to Mattrax Services",
        intro: ["Enter this code on mattrax.app to sign in. It expires in 10 minutes."],
        code,
        body: ["If you did not try to sign in, you can ignore this email. Nobody can sign in without the code."],
        footer: ["Mattrax Services links self-hosted Mattrax servers and handles their billing."],
      }),
    })
    .pipe(
      Effect.as(true),
      Effect.catchTag("MailError", (error) =>
        Effect.logError("Sending a login code failed", error.cause).pipe(Effect.as(isDailyLimit(error.cause) ? "daily_limit" : false)),
      ),
    );
  if (sent !== true) {
    // Never sent, so it must not count against the caps or the quota.
    yield* store.deleteLoginCode(loginId);
    if (sent === "daily_limit") yield* setRetryAfter(secondsUntilUtcMidnight(now));
    return yield* new ServiceUnavailable({
      code: "services_unavailable",
      message: "We could not send the code. Try again later.",
    });
  }
  return { login_id: loginId, expires_at: now + LOGIN_CODE_TTL_SECONDS };
});

const codeInvalid = () =>
  new Forbidden({ code: "code_invalid", message: "That code is wrong or has expired. Request a new one." });

/** Check a login code. Creates the account on first login and starts a session. */
export const verifyEmailLogin = Effect.fn("accounts.verifyEmailLogin")(function* (input: {
  readonly login_id: string;
  readonly code: string;
}) {
  const store = yield* AccountStore;
  const now = yield* nowSeconds;
  const code = input.code.replaceAll(/\s+/g, "");
  if (!/^\d{8}$/.test(code)) {
    return yield* new BadRequest({ code: "invalid_request", message: "The code is 8 digits." });
  }

  const email = yield* store.consumeLoginCode(input.login_id, yield* codeHash(input.login_id, code), now);
  if (email === null) {
    if (yield* store.recordWrongAttempt(input.login_id, now)) return yield* codeInvalid();
    const retryAfter = yield* store.attemptsRetryAfter(input.login_id, now);
    if (retryAfter !== null) return yield* rateLimited(retryAfter, "Too many wrong codes. Try again later.");
    return yield* codeInvalid();
  }

  const account = yield* store.ensureAccount(`acc_${randomToken(16)}`, email, now);
  const token = randomToken(32);
  yield* store.createSession(yield* hash(token), account.id, now, now + SESSION_TTL_SECONDS);
  yield* setSessionCookie(token, SESSION_TTL_SECONDS);
  return { id: account.id, email: account.email };
});

const sessionToken = Effect.gen(function* () {
  const request = yield* HttpServerRequest.HttpServerRequest;
  const config = yield* ServicesConfig;
  const value = request.cookies[sessionCookie(config.publicUrl).name];
  return value && value.length > 0 ? value : null;
});

/** The signed-in account, or 401 `unauthenticated`. */
export const requireAccount = Effect.gen(function* () {
  const store = yield* AccountStore;
  const now = yield* nowSeconds;
  const token = yield* sessionToken;
  const session = token ? yield* store.sessionAccount(yield* hash(token), now) : null;
  if (!session) return yield* new Unauthorized({ code: "unauthenticated", message: "Sign in to continue." });
  return session;
});

/** End the session, if there is one, and clear the cookie. */
export const logout = Effect.fn("accounts.logout")(function* () {
  const store = yield* AccountStore;
  const token = yield* sessionToken;
  if (token) yield* store.deleteSession(yield* hash(token));
  yield* setSessionCookie("", 0);
});