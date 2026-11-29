import { randomUUID } from "node:crypto";
import { Effect, Schema } from "effect";
import { hostname } from "node:os";
import { connect as connectNet, isIP } from "node:net";
import type { Socket } from "node:net";
import { connect as connectTls } from "node:tls";

import type { EmailTransport, OutboundEmailMessage } from "./email.ts";
import { describeEmailFailure, EmailFailure } from "./failure.ts";
import type { EmailFailureStage } from "./failure.ts";

/**
 * Minimal SMTP client for the self-hosted mailer.
 *
 * Supports only what transactional mail needs: EHLO, optional STARTTLS,
 * AUTH PLAIN/LOGIN, one envelope with several recipients and a
 * multipart/alternative body. It runs on `node:net`/`node:tls`, which work in
 * Node and in Workers with `nodejs_compat`, so the same implementation serves
 * the Node entry point and the Cloudflare Worker.
 */

const CRLF = "\r\n";

const DEFAULT_TIMEOUT_MS = 20_000;

const recipientsOf = (to: string | ReadonlyArray<string>): string[] =>
  Schema.is(Schema.String)(to) ? [to] : [...to];

/** Everything needed to reach and authenticate against the operator's SMTP server. */
export interface SmtpTransportOptions {
  host: string;
  port?: number;
  secure?: boolean;
  user?: string;
  password?: string;
  rejectUnauthorized?: boolean;
  /** Trust these certificate authorities when verifying TLS. */
  ca?: string | ReadonlyArray<string>;
  /** Explicit development-only escape hatch for servers without STARTTLS. */
  allowInsecureAuth?: "development-only";
  helo?: string;
  timeoutMs?: number;
}

export interface SmtpResponse {
  code: number;
  text: string;
}

interface PendingResponse {
  resolve: (response: SmtpResponse) => void;
  reject: (error: EmailFailure) => void;
  cleanup: () => void;
}

interface SmtpConnection {
  socket: Socket;
  channel: Channel;
}

const smtpFailure = (
  stage: EmailFailureStage,
  message: string,
  options: { readonly retryable?: boolean; readonly code?: number } = {},
): EmailFailure =>
  new EmailFailure({
    provider: "SMTP",
    message,
    stage,
    ...(options.retryable === undefined ? {} : { retryable: options.retryable }),
    ...(options.code === undefined ? {} : { code: options.code }),
  });

/** SMTP line-oriented reader. One response may span several lines. */
class Channel {
  private buffer = "";
  private pending: PendingResponse | null = null;
  private failure: EmailFailure | null = null;
  private readonly timeoutMs: number;
  private socket!: Socket;
  private onData!: (chunk: string) => void;
  private onError!: (error: Error) => void;
  private onClose!: () => void;

  constructor(socket: Socket, timeoutMs: number) {
    this.timeoutMs = timeoutMs;
    this.attach(socket);
  }

  attach(socket: Socket): void {
    this.detach();
    this.socket = socket;
    this.buffer = "";
    this.failure = null;
    socket.setEncoding("utf8");

    this.onData = (chunk: string) => {
      this.buffer += chunk;
      this.pump();
    };

    this.onError = (error: Error) => this.fail(toEmailFailure(error, "protocol", true));
    this.onClose = () => this.fail(smtpFailure("protocol", "SMTP connection closed", { retryable: true }));

    socket.on("data", this.onData);
    socket.on("error", this.onError);
    socket.on("close", this.onClose);
  }

  detach(): void {
    const socket = this.socket;

    if (!socket) return;

    socket.off("data", this.onData);
    socket.off("error", this.onError);
    socket.off("close", this.onClose);

    const pending = this.pending;

    if (!pending) return;

    this.pending = null;
    pending.cleanup();
    pending.reject(smtpFailure("protocol", "SMTP connection detached"));
  }

  fail(error: EmailFailure): void {
    this.failure ??= error;

    const pending = this.pending;

    if (!pending) return;

    this.pending = null;
    pending.cleanup();
    pending.reject(error);
  }

  /** Complete the oldest response once its terminating line has arrived. */
  private pump(): void {
    const pending = this.pending;

    if (!pending) return;

    let offset = 0;
    const lines: string[] = [];

    while (true) {
      const end = this.buffer.indexOf(CRLF, offset);

      if (end === -1) return;

      const line = this.buffer.slice(offset, end);

      lines.push(line);
      offset = end + CRLF.length;

      if (!/^\d{3} /.test(line)) continue;

      this.buffer = this.buffer.slice(offset);
      this.pending = null;
      pending.cleanup();
      pending.resolve({
        code: Number(line.slice(0, 3)),
        text: lines.map((item) => item.slice(4)).join("\n"),
      });

      return;
    }
  }

  /**
   * Wait for the next complete response. The deadline and interruption are
   * Effect concerns, so cancelling the caller closes the socket through the
   * surrounding connection scope instead of leaving a timer behind.
   */
  read(
    stage: EmailFailureStage,
    timeoutMs = this.timeoutMs,
  ): Effect.Effect<SmtpResponse, EmailFailure> {
    if (this.failure) return Effect.fail(this.failure);
    if (this.pending) return Effect.fail(smtpFailure("protocol", "SMTP command already in flight"));

    return Effect.callback<SmtpResponse, EmailFailure>((resume) => {
      let settled = false;

      const finish = (effect: Effect.Effect<SmtpResponse, EmailFailure>) => {
        if (settled) return;
        settled = true;
        resume(effect);
      };

      const pending: PendingResponse = {
        resolve: (response) => finish(Effect.succeed(response)),
        reject: (error) => finish(Effect.fail(error)),
        cleanup: () => {
          if (this.pending === pending) this.pending = null;
        },
      };

      this.pending = pending;
      this.pump();

      return Effect.sync(() => pending.cleanup());
    }).pipe(
      Effect.timeoutOrElse({
        duration: timeoutMs,
        orElse: () =>
          Effect.fail(
            smtpFailure(stage, `SMTP ${stage} timed out after ${timeoutMs}ms`, {
              retryable: true,
            }),
          ),
      }),
    );
  }

  write(
    line: string,
    stage: EmailFailureStage,
    timeoutMs = this.timeoutMs,
  ): Effect.Effect<void, EmailFailure> {
    return Effect.callback<void, EmailFailure>((resume) => {
      let settled = false;

      const finish = (effect: Effect.Effect<void, EmailFailure>) => {
        if (settled) return;
        settled = true;
        resume(effect);
      };

      try {
        this.socket.write(line + CRLF, (error) =>
          finish(
            error ? Effect.fail(toEmailFailure(error, stage, true)) : Effect.void,
          ),
        );
      } catch (error) {
        finish(Effect.fail(toEmailFailure(error, stage, true)));
      }

      return Effect.void;
    }).pipe(
      Effect.timeoutOrElse({
        duration: timeoutMs,
        orElse: () =>
          Effect.fail(
            smtpFailure(stage, `SMTP ${stage} write timed out after ${timeoutMs}ms`, {
              retryable: true,
            }),
          ),
      }),
    );
  }

  command(
    label: string,
    line: string,
    expected: number[],
    stage: EmailFailureStage,
  ): Effect.Effect<SmtpResponse, EmailFailure> {
    const channel = this;

    return Effect.gen(function* () {
      yield* channel.write(line, stage);

      const response = yield* channel.read(stage);

      if (!expected.includes(response.code))
        return yield* Effect.fail(
          smtpFailure(stage, `SMTP ${label} failed with status ${response.code}`, {
            // A 4xx reply is transient; a 5xx reply is a permanent rejection of
            // this command (bad credentials, rejected recipient, and so on).
            retryable: response.code >= 400 && response.code < 500,
            code: response.code,
          }),
        );

      return response;
    });
  }
}

const toEmailFailure = (
  cause: unknown,
  stage?: EmailFailureStage,
  retryable = false,
): EmailFailure =>
  cause instanceof EmailFailure
    ? cause
    : new EmailFailure({
        provider: "SMTP",
        message: describeEmailFailure(cause),
        ...(stage === undefined ? {} : { stage }),
        retryable,
      });

const connectSocket = (options: SmtpTransportOptions, socket?: Socket): Socket => {
  const port = options.port ?? (options.secure ? 465 : 587);
  const rejectUnauthorized = options.rejectUnauthorized !== false;
  const ca =
    typeof options.ca === "string"
      ? options.ca
      : options.ca === undefined
        ? undefined
        : [...options.ca];

  if (options.secure || socket)
    return connectTls({
      ...(socket === undefined ? {} : { socket }),
      host: options.host,
      port,
      servername: isIP(options.host) ? undefined : options.host,
      rejectUnauthorized,
      ...(ca === undefined ? {} : { ca }),
    });

  return connectNet({ host: options.host, port });
};

const waitForSocket = (
  socket: Socket,
  event: "connect" | "secureConnect",
  timeoutMs: number,
  stage: EmailFailureStage,
): Effect.Effect<void, EmailFailure> =>
  Effect.callback<void, EmailFailure>((resume) => {
    let settled = false;

    const cleanup = () => {
      socket.off(event, onReady);
      socket.off("error", onError);
      socket.off("close", onClose);
    };

    const finish = (error?: EmailFailure) => {
      if (settled) return;
      settled = true;
      cleanup();

      resume(error ? Effect.fail(error) : Effect.void);
    };

    const onReady = () => finish();
    const onError = (error: Error) => finish(toEmailFailure(error, stage, true));
    const onClose = () =>
      finish(smtpFailure(stage, "SMTP connection closed", { retryable: true }));

    socket.once(event, onReady);
    socket.once("error", onError);
    socket.once("close", onClose);

    return Effect.sync(cleanup);
  }).pipe(
    Effect.timeoutOrElse({
      duration: timeoutMs,
      orElse: () =>
        Effect.fail(
          smtpFailure(stage, `SMTP connection timed out after ${timeoutMs}ms`, {
            retryable: true,
          }),
        ),
    }),
  );

const connectConnection = (
  options: SmtpTransportOptions,
  timeoutMs: number,
): Effect.Effect<SmtpConnection, EmailFailure> =>
  Effect.suspend(() => {
    let socket: Socket;

    try {
      socket = connectSocket(options);
    } catch (error) {
      return Effect.fail(toEmailFailure(error, "connect", true));
    }

    return waitForSocket(
      socket,
      options.secure ? "secureConnect" : "connect",
      timeoutMs,
      "connect",
    ).pipe(
      Effect.map(() => ({ socket, channel: new Channel(socket, timeoutMs) })),
      // Acquisition failed or was interrupted: release the socket before the
      // error reaches the caller.
      Effect.onError(() => Effect.sync(() => socket.destroy())),
    );
  });

const greeting = (
  channel: Channel,
  options: SmtpTransportOptions,
): Effect.Effect<SmtpResponse, EmailFailure> =>
  Effect.gen(function* () {
    const response = yield* channel.read("greeting");

    if (response.code !== 220)
      return yield* Effect.fail(
        smtpFailure("greeting", `SMTP greeting failed with status ${response.code}`, {
          retryable: response.code >= 400 && response.code < 500,
          code: response.code,
        }),
      );

    const name = options.helo ?? hostname();
    const ehlo = yield* channel.command("EHLO", `EHLO ${name}`, [250, 502, 500], "ehlo");

    if (ehlo.code === 250) return ehlo;

    return yield* channel.command("HELO", `HELO ${name}`, [250], "ehlo");
  });

const authenticate = (
  channel: Channel,
  options: SmtpTransportOptions,
  capabilities: SmtpResponse,
): Effect.Effect<void, EmailFailure> =>
  Effect.gen(function* () {
    if (!options.user) return;

    const authLine = capabilities.text
      .split("\n")
      .map((line) => line.trim())
      .find((line) => /^AUTH\b/i.test(line));

    if (!authLine)
      return yield* Effect.fail(smtpFailure("auth", "SMTP server does not offer AUTH"));

    const mechanisms = authLine.toUpperCase();
    const password = options.password ?? "";

    if (mechanisms.includes("PLAIN")) {
      const token = Buffer.from(
        `\u0000${options.user}\u0000${password}`,
        "utf8",
      ).toString("base64");

      yield* channel.command("AUTH", `AUTH PLAIN ${token}`, [235], "auth");

      return;
    }

    if (mechanisms.includes("LOGIN")) {
      yield* channel.command("AUTH LOGIN", "AUTH LOGIN", [334], "auth");
      yield* channel.command(
        "AUTH username",
        Buffer.from(options.user, "utf8").toString("base64"),
        [334],
        "auth",
      );
      yield* channel.command(
        "AUTH password",
        Buffer.from(password, "utf8").toString("base64"),
        [235],
        "auth",
      );

      return;
    }

    return yield* Effect.fail(
      smtpFailure("auth", "SMTP server offers no supported AUTH mechanism"),
    );
  });

const sanitizeHeader = (value: string | null | undefined): string =>
  String(value ?? "")
    .replaceAll(/[\r\n]+/g, " ")
    .trim();

/**
 * Headers the MIME builder owns. A caller-supplied header may never replace
 * them: a second `Subject` or an injected `Bcc` would change how the message
 * is routed or displayed.
 */
const RESERVED_HEADERS = new Set([
  "date",
  "from",
  "to",
  "cc",
  "bcc",
  "subject",
  "message-id",
  "mime-version",
  "reply-to",
  "content-type",
  "content-transfer-encoding",
  "content-disposition",
]);

/** One extra header line. Names are restricted to RFC 5322 field characters. */
const customHeader = (name: string, value: string): string | null => {
  const field = sanitizeHeader(name);

  if (!/^[!-9;-~]+$/.test(field) || RESERVED_HEADERS.has(field.toLowerCase())) return null;

  return `${field}: ${sanitizeHeader(value)}`;
};

const formatAddress = (
  address: { readonly name?: string | undefined; readonly email: string } | null | undefined,
): string => {
  const email = sanitizeHeader(address?.email);
  const name = sanitizeHeader(address?.name);

  if (!email.includes("@") || /[<>]/.test(email)) throw new Error("invalid sender address");

  if (!name) return `<${email}>`;

  return `"${name.replaceAll(/(["\\])/g, String.raw`\$1`)}" <${email}>`;
};

const encodeSubject = (value: string | undefined): string => {
  const subject = sanitizeHeader(value);

  if (/^[\u0020-\u007e]*$/.test(subject)) return subject;

  return `=?UTF-8?B?${Buffer.from(subject, "utf8").toString("base64")}?=`;
};

const wrapBase64 = (encoded: string): string => {
  const lines: string[] = [];

  for (let index = 0; index < encoded.length; index += 76)
    lines.push(encoded.slice(index, index + 76));

  return lines.join(CRLF);
};

const base64Body = (value: string): string =>
  wrapBase64(Buffer.from(String(value), "utf8").toString("base64"));

/** A filename that cannot break out of the Content-Disposition header. */
const attachmentFilename = (value: string): string =>
  sanitizeHeader(value).replaceAll(/["\\]/g, "_").slice(0, 180) || "attachment";

/**
 * Render the RFC 5322 message. Pure so the relay's wire format is unit-tested
 * without a server.
 */
export const buildMimeMessage = (message: OutboundEmailMessage, now: Date = new Date()): string => {
  const from = formatAddress(message.from);
  const to = recipientsOf(message.to).map((address) => sanitizeHeader(address));

  if (to.length === 0) throw new Error("at least one recipient is required");

  for (const address of to)
    if (!address.includes("@") || /[<>,]/.test(address))
      throw new Error("invalid recipient address");

  const subject = encodeSubject(message.subject);

  const domain = sanitizeHeader(message.from?.email).split("@").at(-1) ?? "localhost";

  const headers = [
    `Date: ${now.toUTCString()}`,
    `From: ${from}`,
    `To: ${to.join(", ")}`,
    `Subject: ${subject}`,
    `Message-ID: <${randomUUID()}@${domain}>`,
    "MIME-Version: 1.0",
  ];

  if (message.replyTo) {
    const replyTo = Schema.is(Schema.String)(message.replyTo)
      ? formatAddress({ name: "", email: message.replyTo })
      : formatAddress(message.replyTo);

    headers.push(`Reply-To: ${replyTo}`);
  }

  // Extra headers (for example `OTP-Token`) come from the caller, so both the
  // name and the value are flattened before they reach the wire.
  for (const [name, value] of Object.entries(message.headers ?? {})) {
    const header = customHeader(name, value);

    if (header) headers.push(header);
  }

  const text = message.text?.trim() ? message.text : null;
  const html = message.html?.trim() ? message.html : null;

  if (!text && !html) throw new Error("a text or html body is required");

  /** The message body as one MIME entity, without the enclosing headers. */
  const bodyEntity = (): string => {
    if (text && html) {
      const boundary = `mattrax-${randomUUID()}`;

      return [
        `Content-Type: multipart/alternative; boundary="${boundary}"`,
        "",
        `--${boundary}`,
        'Content-Type: text/plain; charset="utf-8"',
        "Content-Transfer-Encoding: base64",
        "",
        base64Body(text),
        `--${boundary}`,
        'Content-Type: text/html; charset="utf-8"',
        "Content-Transfer-Encoding: base64",
        "",
        base64Body(html),
        `--${boundary}--`,
      ].join(CRLF);
    }

    return [
      html
        ? 'Content-Type: text/html; charset="utf-8"'
        : 'Content-Type: text/plain; charset="utf-8"',
      "Content-Transfer-Encoding: base64",
      "",
      // The check above guarantees one of the two bodies is present; `?? ""`
      // only satisfies the type of the nullable pair.
      base64Body(html ?? text ?? ""),
    ].join(CRLF);
  };

  const attachments = message.attachments ?? [];

  if (attachments.length === 0) return [...headers, "", bodyEntity()].join(CRLF);

  // A report is body + one attachment, so the MIME tree is mixed(alternative,
  // attachment...). Anything that does not understand the attachment still
  // renders the summary body.
  const mixed = `mattrax-${randomUUID()}`;
  headers.push(`Content-Type: multipart/mixed; boundary="${mixed}"`);
  const parts: string[] = [...headers, "", `--${mixed}`, bodyEntity()];

  for (const attachment of attachments) {
    parts.push(
      `--${mixed}`,
      `Content-Type: ${sanitizeHeader(attachment.contentType) || "application/octet-stream"}; name="${attachmentFilename(attachment.filename)}"`,
      "Content-Transfer-Encoding: base64",
      `Content-Disposition: attachment; filename="${attachmentFilename(attachment.filename)}"`,
      "",
      wrapBase64(attachment.contentBase64.replaceAll(/\s+/g, "")),
    );
  }

  parts.push(`--${mixed}--`);

  return parts.join(CRLF);
};

/** RFC 5321 transparency: a body line beginning with `.` is sent with two. */
export const dotStuff = (body: string): string => body.replaceAll(/(^|\r\n)\./g, "$1..");

const sendBody = (
  channel: Channel,
  message: string,
  timeoutMs: number,
): Effect.Effect<void, EmailFailure> =>
  Effect.gen(function* () {
    yield* channel.write(dotStuff(message) + CRLF + ".", "data", timeoutMs);

    const response = yield* channel.read("data", timeoutMs);

    if (response.code !== 250)
      return yield* Effect.fail(
        smtpFailure("data", `SMTP DATA failed with status ${response.code}`),
      );
  });

const runSmtp = (
  connection: SmtpConnection,
  options: SmtpTransportOptions,
  message: OutboundEmailMessage,
  payload: string,
  timeoutMs: number,
): Effect.Effect<void, EmailFailure> =>
  Effect.gen(function* () {
    const channel = connection.channel;
    let capabilities = yield* greeting(channel, options);
    let encrypted = options.secure === true;

    if (!encrypted && /STARTTLS/i.test(capabilities.text)) {
      yield* channel.command("STARTTLS", "STARTTLS", [220], "starttls");
      channel.detach();

      const secure = yield* Effect.try({
        try: () => connectSocket(options, connection.socket),
        catch: (cause) => toEmailFailure(cause, "starttls", true),
      });
      // Replace the owned socket before waiting so the connection finalizer
      // destroys the TLS socket if the handshake fails or is interrupted.
      connection.socket = secure;
      yield* waitForSocket(secure, "secureConnect", timeoutMs, "starttls");
      channel.attach(secure);
      encrypted = true;
      capabilities = yield* channel.command(
        "EHLO",
        `EHLO ${options.helo ?? hostname()}`,
        [250],
        "ehlo",
      );
    }

    if (options.user && !encrypted && options.allowInsecureAuth !== "development-only")
      return yield* Effect.fail(
        smtpFailure(
          "auth",
          "SMTP authentication requires TLS and the server did not advertise STARTTLS",
        ),
      );

    yield* authenticate(channel, options, capabilities);
    yield* channel.command(
      "MAIL FROM",
      `MAIL FROM:<${sanitizeHeader(message.from?.email)}>`,
      [250],
      "mail",
    );

    for (const recipient of recipientsOf(message.to))
      yield* channel.command(
        "RCPT TO",
        `RCPT TO:<${sanitizeHeader(recipient)}>`,
        [250, 251],
        "recipient",
      );

    yield* channel.command("DATA", "DATA", [354], "data");
    // A large attachment can legitimately take longer than a command; the
    // body gets a looser deadline while the surrounding protocol commands keep
    // the configured timeout.
    yield* sendBody(channel, payload, Math.max(timeoutMs * 6, 120_000));

    // QUIT failing must not turn a delivered message into a failure, but it is
    // still diagnosed instead of being silently discarded.
    yield* channel.command("QUIT", "QUIT", [221], "quit").pipe(
      Effect.catch((error) =>
        Effect.logWarning("SMTP QUIT failed after message delivery", error.message),
      ),
    );
  });

/**
 * Deliver one message. The socket and every protocol timer belong to this
 * Effect's scope, so interruption closes the connection before AUTH or DATA
 * can continue in the background.
 */
export const sendSmtpMail = (
  options: SmtpTransportOptions,
  message: OutboundEmailMessage,
): Effect.Effect<{ recipients: number }, EmailFailure> =>
  Effect.scoped(
    Effect.gen(function* () {
      const timeoutMs = options.timeoutMs ?? DEFAULT_TIMEOUT_MS;
      // Validate the envelope and render the body before opening a connection,
      // so a malformed request cannot leave SMTP in a transaction.
      const payload = yield* Effect.try({
        try: () => buildMimeMessage(message),
        catch: (cause) => toEmailFailure(cause, "message"),
      });

      if (options.user && !options.secure && options.allowInsecureAuth === "development-only")
        yield* Effect.logWarning(
          "Insecure SMTP AUTH development override enabled; credentials will be sent without TLS if STARTTLS is unavailable",
        );

      const connection = yield* Effect.acquireRelease(
        connectConnection(options, timeoutMs),
        (connection) =>
          Effect.sync(() => {
            connection.channel.detach();
            connection.socket.destroy();
          }),
        { interruptible: true },
      );

      yield* runSmtp(connection, options, message, payload, timeoutMs);

      return { recipients: recipientsOf(message.to).length };
    }),
  );

/**
 * SMTP delivery. `node:net`/`node:tls` run in Node and in Workers with
 * `nodejs_compat`, so hosted and self-hosted deployments use one client.
 * Import this adapter from `@mattrax/email/smtp`; the package root stays
 * portable.
 */
export const smtpEmailTransport = (options: SmtpTransportOptions): EmailTransport => ({
  send: (message) => sendSmtpMail(options, message).pipe(Effect.asVoid),
});
