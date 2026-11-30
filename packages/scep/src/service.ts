import { Context, Effect, Layer, Schema } from "effect";
import type * as pkijs from "pkijs";
import { ScepError } from "./schema.js";
import {
  ScepCaStore,
  ScepChallengeAuthenticator,
  ScepIssuedCertificateStore,
} from "./repository.js";
import type {
  ScepAuthenticationRequest,
  ScepCaScope,
  ScepIssuedCertificate,
} from "./repository.js";
import { randomCertificateSerial } from "./crypto.js";
import { certificateFingerprintSha256, ensureScepCa } from "./ca.js";
import {
  parseScepPkcsReq,
  createDeviceCertificate,
  buildScepCertRep,
  buildScepCertFailure,
  certificateSerialHex,
  pemToCert,
} from "./pkcs7.js";

type AttributeValueBlock = { readonly value?: unknown };

function hasAttributeValue(node: unknown): node is AttributeValueBlock {
  return typeof node === "object" && node !== null && "value" in node;
}

function attributeValue(attribute: pkijs.AttributeTypeAndValue): string | undefined {
  const block: unknown = attribute.value.valueBlock;

  if (!hasAttributeValue(block)) return undefined;

  return Schema.is(Schema.String)(block.value) ? block.value : undefined;
}

const SCEP_CAPS = "Renewal\nSCEPStandard\nSHA-256\nSHA-1\nAES\nDES3\nPOSTPKIOperation";

export class ScepServiceTag extends Context.Service<
  ScepServiceTag,
  {
    readonly getCaCaps: () => Effect.Effect<string, ScepError>;
    /**
     * The CA certificate for a tenant. Bootstraps the tenant CA on first use;
     * there is no deployment-wide fallback, so the URL must name a tenant.
     *
     * This is always the *current* CA: a profile fetched after a rotation
     * trusts only its successor, while identities issued by the retired CA keep
     * renewing against the trust anchors in the repository.
     */
    readonly getCaCert: (
      scope: ScepCaScope,
    ) => Effect.Effect<{ raw: ArrayBuffer; isPkcs7: boolean }, ScepError, ScepCaStore>;
    readonly pkiOperation: (
      scope: ScepCaScope,
      message: ArrayBuffer,
    ) => Effect.Effect<
      ArrayBuffer,
      ScepError,
      ScepCaStore | ScepChallengeAuthenticator | ScepIssuedCertificateStore
    >;
  }
>()("ScepService") {}

/**
 * Protocol operations. Building the service requires no storage: each
 * operation declares the narrow port(s) it uses in its Effect channel, so a
 * constant-only operation such as GetCACaps runs with no repository at all.
 */
export const ScepService = Layer.effect(
  ScepServiceTag,
  Effect.sync(() => {
    const getCaCaps = (): Effect.Effect<string, ScepError> => Effect.succeed(SCEP_CAPS);

    const getCaCert = (
      scope: ScepCaScope,
    ): Effect.Effect<{ raw: ArrayBuffer; isPkcs7: boolean }, ScepError, ScepCaStore> =>
      Effect.gen(function* () {
        const caStore = yield* ScepCaStore;
        const ca = yield* ensureScepCa(caStore, scope);
        // Return raw DER for a single CA cert (Apple expects this)
        const raw = ca.caCert.toSchema().toBER(false);

        return { raw, isPkcs7: false };
      });

    const pkiOperation = (
      scope: ScepCaScope,
      message: ArrayBuffer,
    ): Effect.Effect<
      ArrayBuffer,
      ScepError,
      ScepCaStore | ScepChallengeAuthenticator | ScepIssuedCertificateStore
    > =>
      Effect.gen(function* () {
        const caStore = yield* ScepCaStore;
        const authenticator = yield* ScepChallengeAuthenticator;
        const issuedCertificates = yield* ScepIssuedCertificateStore;

        const ca = yield* ensureScepCa(caStore, scope);
        const issuedBy = yield* certificateFingerprintSha256(ca.caCert);

        const req = yield* parseScepPkcsReq(message, ca.caCert, ca.privateKeyJwk).pipe(
          Effect.mapError(
            (cause) =>
              new ScepError({
                message: cause.message,
                reason: "invalid_request",
                cause,
              }),
          ),
        );

        const failureCertRep = (failInfo: "1" | "2" | "4" = "2") =>
          Effect.tryPromise({
            try: () =>
              buildScepCertFailure(
                ca.caCert,
                ca.privateKey,
                req.transactionId,
                req.senderNonce,
                failInfo,
              ),
            catch: (cause) =>
              new ScepError({
                message: "Failed to build SCEP failure response",
                reason: "internal",
                cause,
              }),
          });

        const csrValid = yield* Effect.tryPromise({
          try: () => req.csr.verify(),
          catch: (cause) =>
            new ScepError({
              message: "Failed to verify the CSR signature",
              reason: "invalid_request",
              cause,
            }),
        });

        if (!csrValid) return yield* failureCertRep("1");

        // The tenant is authenticated before issuance and must match the tenant
        // in the SCEP URL. A challenge minted for tenant A can never issue an
        // identity from tenant B's CA, even if an attacker swaps the URL.
        let authentication:
          | { organizationalUnit?: string; enrollmentId?: string; referenceId?: string }
          | void;

        let issued: ScepIssuedCertificate | null = null;

        if (req.renewal) {
          const signer = req.signerCerts[0];

          if (!signer) return yield* failureCertRep("1");

          // A renewal is authenticated by the certificate being renewed. It may
          // have been issued by the current CA or by a predecessor that is still
          // inside its overlap window, so every live trust anchor is tried.
          const anchors = yield* caStore.trustedCaCertificates(scope, new Date());
          const anchorPems = anchors.length > 0 ? anchors : [ca.certPem];

          let valid = false;

          for (const anchorPem of anchorPems) {
            const anchor = yield* Effect.tryPromise({
              try: () => pemToCert(anchorPem),
              catch: (cause) =>
                new ScepError({
                  message: "Failed to parse a trusted SCEP CA certificate",
                  reason: "internal",
                  cause,
                }),
            });
            const matches = yield* Effect.tryPromise({
              try: () => signer.verify(anchor),
              catch: () =>
                new ScepError({
                  message: "Failed to verify renewal signer",
                  reason: "invalid_request",
                }),
            }).pipe(Effect.match({ onFailure: () => false, onSuccess: (value) => value }));

            if (matches) {
              valid = true;
              break;
            }
          }

          if (!valid) return yield* failureCertRep("1");

          const signerExpiry = signer.notAfter.value;

          if (signerExpiry.getTime() <= Date.now()) return yield* failureCertRep("4");
          const serial = certificateSerialHex(signer);
          issued = issuedCertificates.findIssuedCertificate
            ? yield* issuedCertificates.findIssuedCertificate(scope, serial)
            : null;

          if (
            issuedCertificates.findIssuedCertificate &&
            (!issued || issued.notAfter <= new Date())
          )
            return yield* failureCertRep("4");
          const ou = signer.subject.typesAndValues.find((item) => item.type === "2.5.4.11");

          const value = issued?.organizationId ?? (ou ? attributeValue(ou) : undefined);

          authentication = value
            ? {
                organizationalUnit: value,
                enrollmentId: issued?.enrollmentId,
                referenceId: issued?.referenceId,
              }
            : undefined;
        } else {
          // Allow repository to authenticate/validate the incoming request before issuance.
          const authenticationRequest: ScepAuthenticationRequest = {
            transactionId: req.transactionId,
            challengePassword: req.challengePassword,
            renewal: req.renewal,
            subject: req.csr.subject.typesAndValues.flatMap((attribute) => {
              const value = attributeValue(attribute);

              return value === undefined ? [] : [{ type: attribute.type, value }];
            }),
            signerCertificates: req.signerCerts.map((certificate) => {
              const ou = certificate.subject.typesAndValues.find(
                (attribute) => attribute.type === "2.5.4.11",
              );
              const organizationalUnit = ou ? attributeValue(ou) : undefined;

              return {
                serial: certificateSerialHex(certificate),
                notAfter: certificate.notAfter.value,
                organizationalUnit,
              };
            }),
          };
          // Only an expected challenge rejection becomes a SCEP failure
          // CertRep. Database, key and configuration outages remain internal
          // failures so the HTTP layer can report and metric them as 500s.
          const authenticated = yield* authenticator
            .authenticatePkcsReq(scope, authenticationRequest)
            .pipe(
              Effect.catchIf(
                (error) => error.reason !== "internal",
                () => Effect.succeed(null),
              ),
              Effect.map((value) => value ?? {}),
            );

          if (authenticated === null) return yield* failureCertRep("2");
          authentication = authenticated;
        }

        if (authentication?.organizationalUnit !== scope.organizationId)
          return yield* failureCertRep("2");
        // Allow ten minutes of clock skew between the CA and device, matching
        // common SCEP clients. An identity never outlives the CA that signed it:
        // towards the end of a CA's life the remaining overlap clamps the
        // validity instead of issuing certificates the chain cannot support.
        const notBefore = new Date(Date.now() - 10 * 60 * 1000);

        const notAfter = new Date(
          Math.min(
            notBefore.getTime() + 365 * 24 * 60 * 60 * 1000,
            ca.caCert.notAfter.value.getTime(),
          ),
        );

        const serial = randomCertificateSerial();

        const publicKey = yield* Effect.tryPromise({
          try: () => req.csr.getPublicKey(),
          catch: (cause) =>
            new ScepError({
              message: "Failed to extract public key from CSR",
              reason: "internal",
              cause,
            }),
        });

        const subject: Array<{ type: string; value: string }> = [];

        for (const rdn of req.csr.subject.typesAndValues) {
          const value = attributeValue(rdn);

          if (value !== undefined) subject.push({ type: rdn.type, value });
        }

        if (!subject.some((item) => item.type === "2.5.4.3"))
          subject.push({ type: "2.5.4.3", value: "device" });

        // Pin the certificate to the tenant whose CA and URL authenticated this
        // request, regardless of what the CSR requested.
        const filtered = subject.filter((item) => item.type !== "2.5.4.11");

        filtered.push({ type: "2.5.4.11", value: scope.organizationId });
        subject.length = 0;
        subject.push(...filtered);

        const deviceCert = yield* Effect.tryPromise({
          try: () =>
            createDeviceCertificate(serial, subject, publicKey, ca.caCert, ca.privateKey, {
              notBefore,
              notAfter,
            }),
          catch: (cause) =>
            new ScepError({
              message: "Failed to create device certificate",
              reason: "internal",
              cause,
            }),
        });

        if (issuedCertificates.recordIssuedCertificate) {
          yield* issuedCertificates.recordIssuedCertificate({
            serial: certificateSerialHex(deviceCert),
            organizationId: scope.organizationId,
            enrollmentId: authentication?.enrollmentId,
            referenceId: authentication?.referenceId,
            // Renewals must stay linked to the device so revocation, health and
            // the next renewal keep working instead of orphaning the identity.
            deviceId: issued?.deviceId,
            // Which CA signed it. A rotated fleet therefore has an auditable
            // record of when every identity moved to the successor CA.
            caFingerprintSha256: issuedBy,
            notAfter,
          });
        }

        const response = yield* Effect.tryPromise({
          try: () =>
            buildScepCertRep(
              deviceCert,
              ca.caCert,
              ca.privateKey,
              req.transactionId,
              req.senderNonce,
              req.signerCerts,
            ),
          catch: (cause) =>
            new ScepError({
              message: "Failed to build SCEP CertRep",
              reason: "internal",
              cause,
            }),
        });

        return response;
      });

    return ScepServiceTag.of({
      getCaCaps,
      getCaCert,
      pkiOperation,
    });
  }),
);
