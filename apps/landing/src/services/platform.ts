/** Side-effecting dependencies of the services API, as swappable Effect services. */
import { Context, Data, Effect, Layer } from "effect";
import { appleTrustStore, base64ToBytes, bytesToBase64 } from './apple';
import type { TrustStore } from './apple';

export interface ServicesConfigShape {
  /** Public origin that links in email point at, such as `https://mattrax.app`. */
  readonly publicUrl: string;
  /** Our Apple Developer Team ID. The vendor certificate's subject must carry it. */
  readonly appleTeamId: string;
  /** Who gets vendor certificate renewal reminders and email quota alerts. */
  readonly operatorEmail: string;
  /** The Stripe price for a self-hosted tenant's monthly subscription. */
  readonly stripePriceSelfHosted: string;
  /** Verifies `Stripe-Signature` on webhooks. */
  readonly stripeWebhookSecret: string;
}

export class ServicesConfig extends Context.Service<ServicesConfig, ServicesConfigShape>()(
  "mattrax/services/ServicesConfig",
) {}

export class MailError extends Data.TaggedError("MailError")<{ readonly cause: unknown }> {}

export interface Mail {
  readonly to: string;
  readonly subject: string;
  readonly text: string;
}

export class Mailer extends Context.Service<
  Mailer,
  /** Resolves to the provider's message ID, when it gives one. */
  { readonly send: (mail: Mail) => Effect.Effect<string | null, MailError> }
>()("mattrax/services/Mailer") {
  /** Send through a Cloudflare Email Service `send_email` binding. */
  static readonly layerCloudflare = (binding: SendEmail, from: string) =>
    Layer.succeed(Mailer, {
      send: ({ to, subject, text }) =>
        Effect.tryPromise({
          try: () => binding.send({ from: { name: "Mattrax", email: from }, to, subject, text }),
          catch: (cause) => new MailError({ cause }),
        }).pipe(Effect.map((result) => result?.messageId ?? null)),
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
            const response = await aws.fetch(`https://kms.${region}.amazonaws.com/`, {
              method: "POST",
              headers: { "Content-Type": "application/x-amz-json-1.1", "X-Amz-Target": `TrentService.${operation}` },
              body: JSON.stringify(body),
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