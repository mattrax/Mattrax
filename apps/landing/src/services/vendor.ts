/**
 * The Apple MDM vendor certificate: daily renewal, the operator's upload,
 * Worker health and APNs CSR signing.
 *
 * Apple only issues the vendor certificate in the Developer portal, so
 * renewal cannot be automated. The daily cron builds a CSR from the KMS key
 * and emails the operator an upload link until the certificate Apple returns
 * is uploaded. Upload tokens are stored only as SHA-256 hashes.
 */
import { Clock, Effect, Option, Schema } from "effect";
import {
  BadRequest,
  Forbidden,
  NotFound,
  PayloadTooLarge,
  ServiceUnavailable,
  TooManyRequests,
} from "./api";
import {
  appleChain,
  assembleCsr,
  base64ToBytes,
  bytesToBase64,
  chainPem,
  checkVendorCertificate,
  decodePem,
  encodePem,
  InvalidCsr,
  InvalidVendorCertificate,
  pushCsrPlist,
  validateRsaCsr,
  vendorCsrInfo,
} from "./apple";
import { VENDOR_PAGE_PATH } from "./paths";
import { sendWorkerEmail } from "./email";
import { BurstLimit, ServicesConfig, Vendor, VendorTrust } from "./platform";
import { VendorStore } from './store';
import type { LiveVendorCertificate } from './store';
import { parseCertificate } from "./x509";

const DAY = 24 * 60 * 60;
/** Renewal starts this long before the live certificate expires. */
export const RENEW_BEFORE_SECONDS = 30 * DAY;
/** Health fails this long before expiry, as a backstop if the emails are missed. */
export const HEALTHY_FOR_SECONDS = 7 * DAY;
export const UPLOAD_TOKEN_TTL_SECONDS = 3 * DAY;
/** A vendor certificate is about 1.5 KiB; base64 in JSON makes it a little larger. */
export const MAX_UPLOAD_BYTES = 16 * 1024;

const nowSeconds = Effect.map(Clock.currentTimeMillis, (millis) => Math.floor(millis / 1000));

export function randomToken(bytes: number): string {
  const buffer = crypto.getRandomValues(new Uint8Array(bytes));
  return bytesToBase64(buffer).replaceAll('+', "-").replaceAll('/', "_").replace(/=+$/, "");
}

export async function sha256Hex(data: Uint8Array<ArrayBuffer> | string): Promise<string> {
  const bytes = typeof data === "string" ? new TextEncoder().encode(data) : data;
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

const hash = (data: string) => Effect.promise(() => sha256Hex(data));
const isoDate = (seconds: number) => new Date(seconds * 1000).toISOString().slice(0, 10);

const servicesUnavailable = (message: string) => new ServiceUnavailable({ code: "services_unavailable", message });

/** Build a CSR for the vendor key, signed by the key itself, and store it as pending. */
const createPendingCsr = Effect.fn("vendor.createPendingCsr")(function* (now: number) {
  const store = yield* VendorStore;
  const vendor = yield* Vendor;
  const info = vendorCsrInfo(yield* vendor.publicKey);
  const csr = assembleCsr(info, yield* vendor.sign(info));
  // Proves KMS signed with the key in the CSR before anyone uploads it to Apple.
  yield* Effect.tryPromise({ try: () => validateRsaCsr(csr), catch: (cause) => cause }).pipe(Effect.orDie);
  const id = `vc_${randomToken(16)}`;
  yield* store.createPending(id, csr, now);
  return id;
});

const emailUploadLink = Effect.fn("vendor.emailUploadLink")(function* (live: LiveVendorCertificate | null, now: number) {
  const store = yield* VendorStore;
  const config = yield* ServicesConfig;
  const token = randomToken(32);
  yield* store.tokenCreate(yield* hash(token), now + UPLOAD_TOKEN_TTL_SECONDS);
  // The token is in the fragment, so it never reaches server logs or Referer headers.
  const url = `${config.publicUrl.replace(/\/+$/, "")}${VENDOR_PAGE_PATH}#token=${token}`;
  const status = live
    ? `The Apple MDM vendor certificate expires on ${isoDate(live.notAfter)}.`
    : "There is no live Apple MDM vendor certificate, so APNs signing is unavailable.";
  yield* sendWorkerEmail("vendor_renewal_reminder", {
    to: config.operatorEmail,
    subject: live ? `Renew the Mattrax MDM vendor certificate (expires ${isoDate(live.notAfter)})` : "Upload the Mattrax MDM vendor certificate",
    text: [
      status,
      "",
      "1. Open this link and download the CSR. The link works for 3 days:",
      url,
      "2. Upload the CSR in the Apple Developer portal (Certificates, MDM CSR) and download the certificate Apple returns.",
      "3. Upload that certificate on the same page.",
      "",
      "This email repeats every day until the new certificate is uploaded.",
      "",
    ].join("\n"),
  }).pipe(
    Effect.catchTag("MailError", (error) => Effect.logError("Sending the vendor renewal email failed", error.cause)),
  );
});

/**
 * The daily renewal check. With no live certificate, or one that expires
 * within 30 days, and no pending CSR, build one. While a CSR is pending,
 * email the operator a fresh upload link.
 */
export const renewVendorCertificate = Effect.fn("vendor.renew")(function* () {
  const store = yield* VendorStore;
  const now = yield* nowSeconds;
  yield* store.tokensDeleteExpired(now);
  const live = yield* store.live;
  let pending = yield* store.pending;
  if (!pending && (!live || live.notAfter - now < RENEW_BEFORE_SECONDS)) {
    const created = yield* createPendingCsr(now).pipe(
      Effect.catchTag("VendorUnavailable", (error) =>
        Effect.logError("Building the vendor CSR failed", error.cause).pipe(Effect.as(null)),
      ),
    );
    if (created === null) return;
    pending = yield* store.pending;
  }
  if (pending) yield* emailUploadLink(live, now);
});

/** The pending CSR as PEM, which is what the Apple Developer portal accepts. */
export const pendingCsrPem = Effect.fn("vendor.pendingCsr")(function* () {
  const store = yield* VendorStore;
  const pending = yield* store.pending;
  if (!pending) return yield* new NotFound({ code: "not_found", message: "No vendor certificate renewal is pending." });
  return `${encodePem("CERTIFICATE REQUEST", pending.csrDer)}\n`;
});

const UploadRequest = Schema.Struct({
  token: Schema.String,
  /** The certificate Apple returned: PEM, or base64 of the DER `.cer` file. */
  certificate: Schema.String,
});

function certificateBytes(value: string): Uint8Array<ArrayBuffer> | null {
  try {
    if (value.includes("-----BEGIN")) return decodePem(value).find((block) => block.label === "CERTIFICATE")?.der ?? null;
    return base64ToBytes(value.replaceAll(/\s+/g, ""));
  } catch {
    return null;
  }
}

/** Accept the certificate Apple issued for the pending CSR and make it live. */
export const uploadVendorCertificate = Effect.fn("vendor.upload")(function* (body: string, remoteIp: string | null) {
  const store = yield* VendorStore;
  const limiter = yield* BurstLimit;
  const config = yield* ServicesConfig;
  const trust = yield* VendorTrust;
  const now = yield* nowSeconds;

  if (!(yield* limiter.allow(`vendor-certificate:${remoteIp ?? "unknown"}`))) {
    return yield* new TooManyRequests({ code: "rate_limited", message: "Too many uploads. Try again in a minute." });
  }
  if (body.length > MAX_UPLOAD_BYTES) {
    return yield* new PayloadTooLarge({ code: "too_large", message: "The certificate is too large." });
  }
  const invalid = (message: string) => new BadRequest({ code: "invalid_request", message });
  const request = Option.getOrUndefined(
    Schema.decodeUnknownOption(UploadRequest)(
      (() => {
        try {
          return JSON.parse(body) as unknown;
        } catch {
          return undefined;
        }
      })(),
    ),
  );
  if (!request) return yield* invalid("Send JSON with token and certificate.");

  if (request.token.length === 0 || !(yield* store.tokenValid(yield* hash(request.token), now))) {
    return yield* new Forbidden({
      code: "code_invalid",
      message: "The upload link is invalid or has expired. Use the link in the latest renewal email.",
    });
  }
  const pending = yield* store.pending;
  if (!pending) return yield* invalid("No vendor certificate renewal is pending.");

  const der = certificateBytes(request.certificate);
  if (!der || der.length === 0) return yield* invalid("The certificate must be a PEM or DER file.");
  const live = yield* store.live;
  const accepted = yield* Effect.tryPromise({
    try: () =>
      checkVendorCertificate(der, {
        csrDer: pending.csrDer,
        liveNotAfter: live?.notAfter ?? null,
        teamId: config.appleTeamId,
        now,
        trust,
      }),
    catch: (error) => error,
  }).pipe(
    Effect.catch((error) =>
      error instanceof InvalidVendorCertificate ? Effect.fail(invalid(error.message)) : Effect.die(error),
    ),
  );
  // Until the vendor extension OID is confirmed, record what Apple sets.
  yield* Effect.logInfo("Vendor certificate accepted", { appleExtensions: accepted.appleExtensions });

  const notAfter = accepted.certificate.notAfter;
  if (!(yield* store.activate(pending.id, der, notAfter, now))) {
    return yield* invalid("No vendor certificate renewal is pending.");
  }
  yield* sendWorkerEmail("vendor_renewed", {
    to: config.operatorEmail,
    subject: "Mattrax MDM vendor certificate renewed",
    text: `The new Apple MDM vendor certificate is live. It expires on ${isoDate(notAfter)}.\n`,
  }).pipe(
    Effect.catchTag("MailError", (error) => Effect.logError("Sending the renewal confirmation failed", error.cause)),
  );
  return { not_after: notAfter };
});

/** Healthy while a live vendor certificate has at least 7 days left. Reads only D1. */
export const vendorHealth = Effect.fn("vendor.health")(function* () {
  const store = yield* VendorStore;
  const now = yield* nowSeconds;
  const live = yield* store.live;
  if (!live) return yield* servicesUnavailable("There is no live Apple MDM vendor certificate.");
  if (live.notAfter - now < HEALTHY_FOR_SECONDS) {
    return yield* servicesUnavailable(`The Apple MDM vendor certificate expires on ${isoDate(live.notAfter)}.`);
  }
  return { ok: true };
});

/**
 * Sign a tenant's push certificate CSR and build the plist for Apple's Push
 * Certificates Portal. Fails with `services_unavailable` when there is no
 * live vendor certificate or KMS cannot sign.
 */
export const signPushCsr = Effect.fn("vendor.signPushCsr")(function* (csrDer: Uint8Array<ArrayBuffer>) {
  const store = yield* VendorStore;
  const vendor = yield* Vendor;
  const trust = yield* VendorTrust;
  const now = yield* nowSeconds;
  const live = yield* store.live;
  if (!live || live.notAfter <= now) return yield* servicesUnavailable("APNs signing is unavailable. Try again later.");

  yield* Effect.tryPromise({ try: () => validateRsaCsr(csrDer), catch: (error) => error }).pipe(
    Effect.catch((error) =>
      error instanceof InvalidCsr
        ? Effect.fail(new BadRequest({ code: "invalid_request", message: "The CSR must be a valid RSA-2048 or stronger PKCS#10 CSR." }))
        : Effect.die(error),
    ),
  );

  const certificate = parseCertificate(live.certificateDer);
  const chain = yield* Effect.promise(() => appleChain(certificate, trust, now));
  if (!chain) {
    yield* Effect.logError("The live vendor certificate no longer chains to a bundled Apple CA");
    return yield* servicesUnavailable("APNs signing is unavailable. Try again later.");
  }
  const signature = yield* vendor.sign(csrDer).pipe(
    Effect.tapError((error) => Effect.logError("Signing with the vendor key failed", error.cause)),
    Effect.mapError(() => servicesUnavailable("APNs signing is unavailable. Try again later.")),
  );
  // Catches a key that no longer matches the live certificate before Apple does.
  const verified = yield* Effect.promise(async () => {
    const key = await crypto.subtle.importKey("spki", certificate.spki, { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" }, false, [
      "verify",
    ]);
    return crypto.subtle.verify("RSASSA-PKCS1-v1_5", key, signature, csrDer);
  });
  if (!verified) {
    yield* Effect.logError("The vendor key's signature does not verify against the live vendor certificate");
    return yield* servicesUnavailable("APNs signing is unavailable. Try again later.");
  }
  return new TextEncoder().encode(pushCsrPlist(chainPem(chain), csrDer, signature));
});