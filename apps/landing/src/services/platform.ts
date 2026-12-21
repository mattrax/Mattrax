/** Side-effecting dependencies of the services API, as swappable Effect services. */
import { Context, Data, Effect, Layer } from "effect";
import { VendorIdentity } from "./apple";

export interface ServicesConfigShape {
  /** Public origin the verification links point at, such as `https://mattrax.app`. */
  readonly publicUrl: string;
  /** Public Turnstile site key rendered on the verification page. */
  readonly turnstileSiteKey: string;
}

export class ServicesConfig extends Context.Service<ServicesConfig, ServicesConfigShape>()(
  "mattrax/services/ServicesConfig",
) {}

export class MailError extends Data.TaggedError("MailError")<{ readonly cause: unknown }> {}

export class Mailer extends Context.Service<
  Mailer,
  {
    readonly sendCode: (options: {
      readonly to: string;
      readonly code: string;
      readonly tenantName: string;
      readonly verificationUrl: string;
    }) => Effect.Effect<void, MailError>;
  }
>()("mattrax/services/Mailer") {
  /** Send through a Cloudflare Email Service `send_email` binding. */
  static readonly layerCloudflare = (binding: SendEmail, from: string) =>
    Layer.succeed(Mailer, {
      sendCode: ({ to, code, tenantName, verificationUrl }) =>
        Effect.tryPromise({
          try: () =>
            binding.send({
              from: { name: "Mattrax", email: from },
              to,
              subject: `Your Mattrax verification code for ${tenantName}`,
              text: [
                `Your verification code for ${tenantName} is: ${code}`,
                "",
                "Open this link to approve the Apple Push certificate request:",
                verificationUrl,
                "",
                "The code expires in 10 minutes. If you did not request this, ignore this email.",
                "",
              ].join("\n"),
            }),
          catch: (cause) => new MailError({ cause }),
        }).pipe(Effect.asVoid),
    });
}

export class TurnstileUnavailable extends Data.TaggedError("TurnstileUnavailable")<{ readonly cause: unknown }> {}

export class Turnstile extends Context.Service<
  Turnstile,
  {
    /** Whether Cloudflare accepts `token`. Fails only when the check itself could not run. */
    readonly verify: (token: string, remoteIp: string | null) => Effect.Effect<boolean, TurnstileUnavailable>;
  }
>()("mattrax/services/Turnstile") {
  static readonly layerCloudflare = (secret: string | undefined) =>
    Layer.succeed(Turnstile, {
      verify: (token, remoteIp) =>
        Effect.tryPromise({
          try: async () => {
            if (!secret) throw new Error("TURNSTILE_SECRET is not configured");
            const response = await fetch("https://challenges.cloudflare.com/turnstile/v0/siteverify", {
              method: "POST",
              headers: { "content-type": "application/json" },
              body: JSON.stringify({ secret, response: token, ...(remoteIp ? { remoteip: remoteIp } : {}) }),
            });
            if (!response.ok) throw new Error(`siteverify returned ${response.status}`);
            const verdict = (await response.json()) as { success?: unknown };
            return verdict.success === true;
          },
          catch: (cause) => new TurnstileUnavailable({ cause }),
        }),
    });
}

export class VendorUnavailable extends Data.TaggedError("VendorUnavailable")<{ readonly cause: unknown }> {}

/** The Apple MDM vendor identity that signs tenant CSRs. */
export class Vendor extends Context.Service<
  Vendor,
  { readonly identity: Effect.Effect<VendorIdentity, VendorUnavailable> }
>()("mattrax/services/Vendor") {
  /** Load the identity from PEM secrets once and reuse it. A failed load is retried on the next call. */
  static readonly layerPem = (certificatePem: string | undefined, keyPem: string | undefined) =>
    Layer.sync(Vendor, () => {
      let cached: Promise<VendorIdentity> | undefined;
      const load = () => {
        if (!certificatePem?.trim() || !keyPem?.trim()) {
          return Promise.reject(new Error("APPLE_VENDOR_CERT or APPLE_VENDOR_KEY is not configured"));
        }
        cached ??= VendorIdentity.fromPem(certificatePem, keyPem).catch((error: unknown) => {
          cached = undefined;
          throw error;
        });
        return cached;
      };
      return {
        identity: Effect.tryPromise({ try: load, catch: (cause) => new VendorUnavailable({ cause }) }),
      };
    });
}
