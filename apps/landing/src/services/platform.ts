/** Side-effecting dependencies of the services API, as swappable Effect services. */
import { Context, Data, Effect, Layer } from "effect";
import { appleTrustStore, base64ToBytes, bytesToBase64 } from './apple';
import type { TrustStore } from './apple';
import { AWS_REGION, MATTRAX_SENDER } from "./constants";
import { sha256HexBytes } from "./signing";

export interface ServicesConfigShape {
  /** Public origin of Cloud Services, such as `https://mattrax.app`. */
  readonly publicUrl: string;
  /** Our Apple Developer Team ID. The vendor certificate's subject must carry it. */
  readonly appleTeamId: string;
  /** Who gets vendor certificate renewal reminders and vendor key alerts. */
  readonly operatorEmail: string;
  /** The KMS key ARN, or the in-memory sentinel during development. */
  readonly vendorKeyArn: string;
  readonly hostedServerKeys: readonly string[];
  readonly stripeWebhookSecret: string;
}

export class ServicesConfig extends Context.Service<ServicesConfig, ServicesConfigShape>()(
  "mattrax/services/ServicesConfig",
) {}

/** Randomness. Production uses the Web Crypto generator; tests inject a seeded one. */
export class Entropy extends Context.Service<Entropy, { readonly bytes: (length: number) => Uint8Array<ArrayBuffer> }>()(
  "mattrax/services/Entropy",
) {
  static readonly layerCrypto = Layer.succeed(Entropy, {
    bytes: (length) => crypto.getRandomValues(new Uint8Array(length)),
  });
}

export class MailError extends Data.TaggedError("MailError")<{ readonly cause: unknown }> {}

export interface Sender {
  readonly name: string;
  readonly address: string;
}

export interface Mail {
  readonly to: string;
  readonly subject: string;
  readonly text: string;
  readonly html?: string;
  /** Defaults to Mattrax's own sender. */
  readonly from?: Sender;
}

async function sha256Hex(text: string): Promise<string> {
  return sha256HexBytes(new TextEncoder().encode(text));
}

function parseJson<T>(text: string): T | null {
  try {
    return JSON.parse(text) as T;
  } catch {
    return null;
  }
}

interface SesResponse {
  MessageId?: string;
  message?: string;
  code?: string;
  __type?: string;
  name?: string;
}

/**
 * The single outgoing email function. Provider details live here; callers only
 * build a Mail. SES v2 is called through the federated credential binding,
 * which signs the request without exposing AWS keys to the Worker.
 */
export async function sendEmail(aws: AwsCredentialBinding, mail: Mail): Promise<string | null> {
  const body = JSON.stringify({
    FromEmailAddress: `${(mail.from ?? MATTRAX_SENDER).name} <${(mail.from ?? MATTRAX_SENDER).address}>`,
    Destination: { ToAddresses: [mail.to] },
    Content: {
      Simple: {
        Subject: { Data: mail.subject, Charset: "utf8" },
        Body: {
          Text: { Data: mail.text, Charset: "utf8" },
          ...(mail.html === undefined ? null : { Html: { Data: mail.html, Charset: "utf8" } }),
        },
      },
    },
  });
  const response = await aws.fetch(`https://email.${AWS_REGION}.amazonaws.com/v2/email/outbound-emails`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      "X-Amz-Content-Sha256": await sha256Hex(body),
    },
    body,
  });
  const text = await response.text();
  const result = parseJson<SesResponse>(text);
  if (!response.ok) {
    const message = result?.message ?? `SES SendEmail returned ${response.status}`;
    const error = new Error(message) as Error & { code?: string };
    error.code = result?.code ?? result?.__type ?? result?.name ?? String(response.status);
    throw error;
  }
  return result?.MessageId ?? null;
}

export class Mailer extends Context.Service<
  Mailer,
  /** Resolves to the provider's message ID, when it gives one. */
  { readonly send: (mail: Mail) => Effect.Effect<string | null, MailError> }
>()("mattrax/services/Mailer") {
  /** Send through AWS SES using the AWS federated credential binding. */
  static readonly layerSes = (aws: AwsCredentialBinding) =>
    Layer.succeed(Mailer, {
      send: (mail) =>
        Effect.tryPromise({
          try: () => sendEmail(aws, mail),
          catch: (cause) => new MailError({ cause }),
        }),
    });
}

/** Per-IP burst limiting for open endpoints. */
export class BurstLimit extends Context.Service<
  BurstLimit,
  { readonly allow: (key: string) => Effect.Effect<boolean> }
>()("mattrax/services/BurstLimit") {
  static readonly layerCloudflare = (binding: RateLimit) =>
    Layer.succeed(BurstLimit, {
      // If the limiter itself fails, let the request through: it only absorbs bursts.
      allow: (key) =>
        Effect.tryPromise(() => binding.limit({ key })).pipe(
          Effect.map((outcome) => outcome.success),
          Effect.catch((error) => Effect.logWarning("Burst limiter failed", error).pipe(Effect.as(true))),
        ),
    });
}

export const HEALTH_PROBE_TIMEOUT_MS = 5000;

export async function fetchHealthKeyId(origin: string, fetcher: typeof fetch = fetch): Promise<string | null> {
  const response = await fetcher(new URL("/api/v1/health", origin), {
    redirect: "manual",
    headers: { accept: "application/json" },
    signal: AbortSignal.timeout(HEALTH_PROBE_TIMEOUT_MS),
  });
  if (response.status !== 200) return null;
  const body: unknown = await response.json();
  if (typeof body !== "object" || body === null || !("services" in body)) return null;
  const services: unknown = body.services;
  if (typeof services !== "object" || services === null || !("key_id" in services)) return null;
  return typeof services.key_id === "string" ? services.key_id : null;
}

export class OriginProbe extends Context.Service<OriginProbe, { readonly keyIdAt: (origin: string) => Effect.Effect<string | null> }>()(
  "mattrax/services/OriginProbe",
) {
  static readonly layerFetch = Layer.succeed(OriginProbe, {
    keyIdAt: (origin) =>
      Effect.tryPromise(() => fetchHealthKeyId(origin)).pipe(
        Effect.catch((error) => Effect.logInfo("Could not reach a server's health endpoint", { origin, error }).pipe(Effect.as(null))),
      ),
  });
}

export interface KeyAuditEvent {
  readonly id: string;
  readonly name: string;
  readonly actorArn: string;
}

interface CloudTrailLookupRequest {
  LookupAttributes: { AttributeKey: string; AttributeValue: string }[];
  StartTime: number;
  MaxResults: number;
  NextToken?: string;
}

interface CloudTrailDetail {
  userIdentity?: { arn?: string; invokedBy?: string };
}

interface CloudTrailLookupResponse {
  Events?: { EventId?: string; EventName?: string; CloudTrailEvent?: string }[];
  NextToken?: string;
}

export class KeyAuditError extends Data.TaggedError("KeyAuditError")<{ readonly cause: unknown }> {}

/** Reads CloudTrail management events for the vendor key. */
export class KeyAudit extends Context.Service<
  KeyAudit,
  { readonly lookup: (since: number) => Effect.Effect<readonly KeyAuditEvent[], KeyAuditError> }
>()("mattrax/services/KeyAudit") {
  static readonly layerNone = Layer.succeed(KeyAudit, { lookup: () => Effect.succeed([]) });

  static readonly layerCloudTrail = (aws: AwsCredentialBinding, keyArn: string) =>
    Layer.succeed(KeyAudit, {
      lookup: (since) =>
        Effect.tryPromise({
          try: async () => {
            const events: KeyAuditEvent[] = [];
            let nextToken: string | undefined;
            do {
              const request: CloudTrailLookupRequest = {
                LookupAttributes: [{ AttributeKey: "ResourceName", AttributeValue: keyArn }],
                StartTime: since,
                MaxResults: 50,
              };
              if (nextToken) request.NextToken = nextToken;
              const body = JSON.stringify(request);
              const response = await aws.fetch(`https://cloudtrail.${AWS_REGION}.amazonaws.com/`, {
                method: "POST",
                headers: {
                  "Content-Type": "application/x-amz-json-1.1",
                  "X-Amz-Target": "com.amazonaws.cloudtrail.v20131101.CloudTrail_20131101.LookupEvents",
                  "X-Amz-Content-Sha256": await sha256Hex(body),
                },
                body,
              });
              const text = await response.text();
              if (!response.ok) throw new Error(`CloudTrail LookupEvents returned ${response.status}: ${text.slice(0, 500)}`);
              const result = parseJson<CloudTrailLookupResponse>(text);
              for (const event of result?.Events ?? []) {
                let actorArn = "unknown";
                const detail = parseJson<CloudTrailDetail>(event.CloudTrailEvent ?? "{}");
                actorArn = detail?.userIdentity?.arn ?? detail?.userIdentity?.invokedBy ?? actorArn;
                if (event.EventId && event.EventName) {
                  events.push({ id: event.EventId, name: event.EventName, actorArn });
                }
              }
              nextToken = result?.NextToken;
            } while (nextToken);
            return events;
          },
          catch: (cause) => new KeyAuditError({ cause }),
        }),
    });
}

/** The Apple CAs a vendor certificate must chain to. Tests swap in their own. */
export class VendorTrust extends Context.Service<VendorTrust, TrustStore>()("mattrax/services/VendorTrust") {
  static readonly layerApple = Layer.sync(VendorTrust, appleTrustStore);
}

export class VendorUnavailable extends Data.TaggedError("VendorUnavailable")<{ readonly cause: unknown }> {}

/**
 * The Apple MDM vendor private key. It signs with RSASSA-PKCS1-v1_5 and
 * SHA-256, and never leaves its store.
 */
export class Vendor extends Context.Service<
  Vendor,
  {
    /** The key's SubjectPublicKeyInfo DER. */
    readonly publicKey: Effect.Effect<Uint8Array<ArrayBuffer>, VendorUnavailable>;
    readonly sign: (message: Uint8Array<ArrayBuffer>) => Effect.Effect<Uint8Array<ArrayBuffer>, VendorUnavailable>;
  }
>()("mattrax/services/Vendor") {
  /**
   * The key in AWS KMS. `aws` is a federated credential binding, which signs
   * each request with SigV4 outside the Worker. Only the SHA-256 digest is
   * sent, and KMS signatures with PKCS#1 v1.5 are deterministic.
   */
  static readonly layerKms = (aws: AwsCredentialBinding, keyArn: string) =>
    Layer.sync(Vendor, () => {
      // Sign in the key's own region, so a replica ARN works unchanged.
      const region = /^arn:aws[a-z-]*:kms:([a-z0-9-]+):/.exec(keyArn)?.[1] ?? "us-east-1";
      const call = <A>(operation: "Sign" | "GetPublicKey", body: object) =>
        Effect.tryPromise({
          try: async () => {
            const payload = JSON.stringify(body);
            const response = await aws.fetch(`https://kms.${region}.amazonaws.com/`, {
              method: "POST",
              headers: {
                "Content-Type": "application/x-amz-json-1.1",
                "X-Amz-Target": `TrentService.${operation}`,
                "X-Amz-Content-Sha256": await sha256Hex(payload),
              },
              body: payload,
            });
            const text = await response.text();
            if (!response.ok) throw new Error(`KMS ${operation} returned ${response.status}: ${text.slice(0, 500)}`);
            return JSON.parse(text) as A;
          },
          catch: (cause) => new VendorUnavailable({ cause }),
        });
      return {
        publicKey: call<{ PublicKey: string }>("GetPublicKey", { KeyId: keyArn }).pipe(
          Effect.map((result) => base64ToBytes(result.PublicKey)),
        ),
        sign: (message) =>
          Effect.promise(() => crypto.subtle.digest("SHA-256", message)).pipe(
            Effect.flatMap((digest) =>
              call<{ Signature: string }>("Sign", {
                KeyId: keyArn,
                Message: bytesToBase64(new Uint8Array(digest)),
                MessageType: "DIGEST",
                SigningAlgorithm: "RSASSA_PKCS1_V1_5_SHA_256",
              }),
            ),
            Effect.map((result) => base64ToBytes(result.Signature)),
          ),
      };
    });

  /** A key held in memory, for tests and local development. */
  static readonly layerMemory = (key: CryptoKeyPair) =>
    Layer.succeed(Vendor, {
      publicKey: Effect.promise(async () => new Uint8Array(await crypto.subtle.exportKey("spki", key.publicKey))),
      sign: (message) =>
        Effect.promise(async () => new Uint8Array(await crypto.subtle.sign("RSASSA-PKCS1-v1_5", key.privateKey, message))),
    });

  /** A fresh in-memory key. Anything signed with it is useless once the isolate goes away. */
  static readonly layerGenerated = Layer.unwrap(
    Effect.promise(() =>
      crypto.subtle.generateKey(
        { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256", modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]) },
        true,
        ["sign", "verify"],
      ),
    ).pipe(Effect.map((key) => Vendor.layerMemory(key))),
  );
}