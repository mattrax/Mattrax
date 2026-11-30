import { Effect, Layer, Option, Schema } from "effect";
import { HttpRouter, HttpServerResponse } from "effect/http";
import type { HttpServerRequest } from "effect/http";
import {
  authenticateDeploymentLicense,
  bindDeploymentLicenseOrigin,
  DeploymentHeartbeatRequest,
  DeploymentIdentityRegistrationRequest,
  deploymentIdFromFingerprint,
  deploymentIdentityProjection,
  MAX_DEPLOYMENT_IDENTITY_BODY_BYTES,
  recordDeploymentHeartbeat,
  registerDeploymentIdentity,
  ServicesDbService,
  touchDeploymentIdentity,
  verifyDeploymentRequestSignature,
} from "@mattrax/enterprise-billing";

/**
 * Deployment identity registration and heartbeat.
 *
 * Registration is authenticated by the licence bearer and binds the origin on
 * first contact exactly like the billing routes. The public key is public; the
 * private key never leaves the installation.
 */

const json = (body: Schema.Json, status = 200) =>
  HttpServerResponse.jsonUnsafe(body, {
    status,
    headers: { "cache-control": "no-store" },
  });

const problem = (message: string, status: number) => json({ message }, status);

const parseJson = (text: string): Schema.Json | undefined => {
  try {
    return Option.getOrUndefined(Schema.decodeUnknownOption(Schema.Json)(JSON.parse(text)));
  } catch {
    return undefined;
  }
};

const bodyOf = <A>(
  request: HttpServerRequest.HttpServerRequest,
  codec: Schema.Decoder<A>,
): Effect.Effect<{ readonly body: A; readonly text: string } | undefined> =>
  request.text.pipe(
    Effect.flatMap((text) =>
      text.length > MAX_DEPLOYMENT_IDENTITY_BODY_BYTES
        ? Effect.fail(new Error("The request body is too large."))
        : Effect.succeed(text),
    ),
    Effect.map((text) => {
      const parsed = Option.getOrUndefined(Schema.decodeUnknownOption(codec)(parseJson(text)));

      return parsed ? { body: parsed, text } : undefined;
    }),
    Effect.catch(() => Effect.succeed(undefined)),
  );

const handleRegister = (request: HttpServerRequest.HttpServerRequest) =>
  Effect.gen(function* () {
    const license = yield* authenticateDeploymentLicense(request);

    if (!license) return problem("Unauthorized.", 401);

    const parsed = yield* bodyOf(request, DeploymentIdentityRegistrationRequest);

    if (!parsed) return problem("Invalid registration request.", 400);

    const bound = yield* bindDeploymentLicenseOrigin(license, parsed.body.origin);

    if (!bound) return problem("Licence origin does not match.", 403);

    const db = yield* ServicesDbService;
    const registered = yield* Effect.option(
      registerDeploymentIdentity(db, {
        licenseId: bound.id,
        identity: parsed.body.identity,
        previousFingerprint: parsed.body.previousFingerprint ?? null,
      }),
    );

    if (Option.isNone(registered))
      return problem("The deployment identity could not be registered.", 409);

    return json({ status: "ok", ...deploymentIdentityProjection(registered.value) });
  }).pipe(
    Effect.catchCause(() =>
      Effect.succeed(problem("The deployment identity is unavailable.", 502)),
    ),
  );

const handleHeartbeat = (request: HttpServerRequest.HttpServerRequest) =>
  Effect.gen(function* () {
    const license = yield* authenticateDeploymentLicense(request);

    if (!license) return problem("Unauthorized.", 401);

    const parsed = yield* bodyOf(request, DeploymentHeartbeatRequest);

    if (!parsed) return problem("Invalid heartbeat request.", 400);

    const bound = yield* bindDeploymentLicenseOrigin(license, parsed.body.origin);

    if (!bound) return problem("Licence origin does not match.", 403);

    const db = yield* ServicesDbService;

    if (parsed.body.identity) {
      const registered = yield* Effect.option(
        registerDeploymentIdentity(db, {
          licenseId: bound.id,
          identity: parsed.body.identity,
        }),
      );

      if (Option.isNone(registered))
        return problem("The deployment identity could not be registered.", 409);
    }

    const signature = yield* verifyDeploymentRequestSignature(db, {
      licenseId: bound.id,
      method: "POST",
      path: "/v1/deployment/heartbeat",
      body: parsed.text,
      headers: request.headers,
    });

    if (signature.kind === "invalid") return problem("Invalid deployment signature.", 401);

    const now = new Date();

    yield* recordDeploymentHeartbeat(db, { licenseId: bound.id, now });

    const fingerprint =
      signature.kind === "verified" ? signature.fingerprint : parsed.body.identity?.fingerprint;

    if (fingerprint)
      yield* touchDeploymentIdentity(db, {
        licenseId: bound.id,
        fingerprint,
        now,
      });

    return json({
      status: "ok",
      deploymentId: fingerprint ? deploymentIdFromFingerprint(fingerprint) : null,
      signed: signature.kind === "verified",
    });
  }).pipe(Effect.catchCause(() => Effect.succeed(problem("The heartbeat is unavailable.", 502))));

export const deploymentIdentityRoutes = () =>
  Layer.mergeAll(
    HttpRouter.add("POST", "/v1/deployment/identity", handleRegister),
    HttpRouter.add("POST", "/v1/deployment/heartbeat", handleHeartbeat),
  );
