import { Data, Effect, Option } from "effect";
import { eq, sql } from "drizzle-orm";
import {
  deploymentIdFromFingerprint,
  deploymentKeyFingerprint,
  exportDeploymentPrivateKey,
  exportDeploymentPublicKey,
  generateDeploymentKeyPair,
  openSecret,
  sealSecret,
  signDeploymentRequest,
} from "@mattrax/crypto";
import type { EnterpriseDb } from "./db.ts";
import { deploymentIdentity } from "./schema.ts";

/**
 * The self-hosted deployment identity stored in the application database.
 *
 * The row is created lazily on first use. Its private key never leaves this
 * module in plaintext: callers get a signer closure, not the key material, so
 * accidental JSON serialisation or logging cannot disclose it.
 */

export const DEPLOYMENT_IDENTITY_ROW_ID = "deployment";

export type DeploymentIdentityErrorReason =
  | "unseal_failed"
  | "missing"
  | "generate_failed"
  | "persist_failed"
  | "sign_failed";

export class DeploymentIdentityError extends Data.TaggedError("DeploymentIdentityError")<{
  readonly reason: DeploymentIdentityErrorReason;
  readonly message: string;
}> {}

export type DeploymentIdentityPublic = {
  readonly publicKey: string;
  readonly fingerprint: string;
  /** Stable analytics/usage id derived from the public fingerprint. */
  readonly deploymentId: string;
  readonly algorithm: string;
  readonly createdAt: Date;
  readonly updatedAt: Date;
  readonly rotatedAt: Date | null;
};

export type DeploymentIdentityRuntime = DeploymentIdentityPublic & {
  /**
   * Whether the sealed private key opened with the current AUTH_SECRET. A false
   * value still leaves the public identity (and its stable deployment id)
   * usable, but signing fails and callers fall back to the bearer.
   */
  readonly canSign: boolean;
  /**
   * Sign one request. The returned timestamp and signature are safe to send;
   * the private key remains captured inside this closure.
   */
  readonly signRequest: (input: {
    readonly method: string;
    readonly path: string;
    readonly body: string;
    readonly timestamp?: string;
  }) => Effect.Effect<
    { readonly timestamp: string; readonly signature: string },
    DeploymentIdentityError
  >;
};

export type DeploymentIdentityRow = typeof deploymentIdentity.$inferSelect;

const asIdentityError = (error: unknown): DeploymentIdentityError =>
  error instanceof DeploymentIdentityError
    ? error
    : new DeploymentIdentityError({
        reason: "persist_failed",
        message: "The deployment identity could not be loaded or stored.",
      });

const unsealFailed = () =>
  new DeploymentIdentityError({
    reason: "unseal_failed",
    message:
      "The deployment identity private key could not be opened with AUTH_SECRET. Restore the previous AUTH_SECRET or rotate the identity.",
  });

/** Generate a new identity row. The private key is sealed before it is returned. */
export const generateDeploymentIdentity = (input: {
  readonly authSecret: string;
  readonly now?: Date;
}): Effect.Effect<DeploymentIdentityRow, DeploymentIdentityError> =>
  Effect.gen(function* () {
    const now = input.now ?? new Date();

    const generated = yield* Effect.tryPromise({
      try: async () => {
        const pair = await generateDeploymentKeyPair();
        const publicKey = await exportDeploymentPublicKey(pair.publicKey);
        const privateKey = await exportDeploymentPrivateKey(pair.privateKey);
        const fingerprint = await deploymentKeyFingerprint(publicKey);
        const sealedPrivateKey = await sealSecret(input.authSecret, privateKey);

        return { publicKey, fingerprint, sealedPrivateKey };
      },
      catch: () =>
        new DeploymentIdentityError({
          reason: "generate_failed",
          message: "The deployment identity key pair could not be generated.",
        }),
    });

    return {
      id: DEPLOYMENT_IDENTITY_ROW_ID,
      publicKey: generated.publicKey,
      fingerprint: generated.fingerprint,
      algorithm: "Ed25519",
      sealedPrivateKey: generated.sealedPrivateKey,
      createdAt: now,
      updatedAt: now,
      rotatedAt: null,
    };
  });

export const loadDeploymentIdentityRow = (db: EnterpriseDb) =>
  Effect.gen(function* () {
    const [row] = yield* db
      .select()
      .from(deploymentIdentity)
      .where(eq(deploymentIdentity.id, DEPLOYMENT_IDENTITY_ROW_ID))
      .limit(1);

    return row;
  });

const runtimeFromRow = (
  row: DeploymentIdentityRow,
  authSecret: string,
): Effect.Effect<DeploymentIdentityRuntime, DeploymentIdentityError> =>
  Effect.gen(function* () {
    const privateKey = yield* Effect.tryPromise({
      try: () => openSecret(authSecret, row.sealedPrivateKey),
      catch: unsealFailed,
    });

    return {
      publicKey: row.publicKey,
      fingerprint: row.fingerprint,
      deploymentId: deploymentIdFromFingerprint(row.fingerprint),
      algorithm: row.algorithm,
      createdAt: row.createdAt,
      updatedAt: row.updatedAt,
      rotatedAt: row.rotatedAt,
      canSign: true,
      signRequest: (input) => {
        const timestamp = input.timestamp ?? Math.floor(Date.now() / 1_000).toString();

        return Effect.tryPromise({
          try: async () => ({
            timestamp,
            signature: await signDeploymentRequest(privateKey, {
              method: input.method,
              path: input.path,
              timestamp,
              body: input.body,
            }),
          }),
          catch: () =>
            new DeploymentIdentityError({
              reason: "sign_failed",
              message: "The deployment identity could not sign the request.",
            }),
        });
      },
    };
  });

/**
 * A runtime whose private key could not be opened. The public identity and its
 * stable deployment id remain available so analytics and readiness do not
 * change during an AUTH_SECRET incident; signing fails closed.
 */
const publicOnlyRuntime = (row: DeploymentIdentityRow): DeploymentIdentityRuntime => ({
  publicKey: row.publicKey,
  fingerprint: row.fingerprint,
  deploymentId: deploymentIdFromFingerprint(row.fingerprint),
  algorithm: row.algorithm,
  createdAt: row.createdAt,
  updatedAt: row.updatedAt,
  rotatedAt: row.rotatedAt,
  canSign: false,
  signRequest: () => Effect.fail(unsealFailed()),
});

const runtimeOrPublicOnly = (
  row: DeploymentIdentityRow,
  authSecret: string,
): Effect.Effect<DeploymentIdentityRuntime> =>
  Effect.map(
    Effect.option(runtimeFromRow(row, authSecret)),
    Option.getOrElse(() => publicOnlyRuntime(row)),
  );

const persistedRow = (db: EnterpriseDb) =>
  Effect.gen(function* () {
    const row = yield* loadDeploymentIdentityRow(db);

    if (!row)
      return yield* Effect.fail(
        new DeploymentIdentityError({
          reason: "missing",
          message: "The deployment identity was not persisted.",
        }),
      );

    return row;
  });

/**
 * Load the deployment identity, generating and persisting it exactly once.
 *
 * `INSERT ... ON DUPLICATE KEY UPDATE id = id` is the first-boot race
 * boundary: two processes may generate different keys, but only the first row
 * is ever read back and used.
 */
export const ensureDeploymentIdentity = (
  db: EnterpriseDb,
  input: { readonly authSecret: string; readonly now?: Date },
): Effect.Effect<DeploymentIdentityRuntime, DeploymentIdentityError> =>
  Effect.gen(function* () {
    const existing = yield* loadDeploymentIdentityRow(db);

    if (existing) return yield* runtimeOrPublicOnly(existing, input.authSecret);

    const generated = yield* generateDeploymentIdentity(input);

    yield* db
      .insert(deploymentIdentity)
      .values(generated)
      .onDuplicateKeyUpdate({ set: { id: sql`id` } })
      .pipe(
        Effect.mapError(
          () =>
            new DeploymentIdentityError({
              reason: "persist_failed",
              message: "The deployment identity could not be stored.",
            }),
        ),
      );

    return yield* runtimeOrPublicOnly(yield* persistedRow(db), input.authSecret);
  }).pipe(Effect.mapError(asIdentityError));

/** Read the identity without generating one. */
export const readDeploymentIdentity = (db: EnterpriseDb) =>
  Effect.gen(function* () {
    const row = yield* loadDeploymentIdentityRow(db);

    return row ? publicIdentity(row) : undefined;
  });

/** Public projection: never includes the sealed or plaintext private key. */
export const publicIdentity = (row: DeploymentIdentityRow): DeploymentIdentityPublic => ({
  publicKey: row.publicKey,
  fingerprint: row.fingerprint,
  deploymentId: deploymentIdFromFingerprint(row.fingerprint),
  algorithm: row.algorithm,
  createdAt: row.createdAt,
  updatedAt: row.updatedAt,
  rotatedAt: row.rotatedAt,
});

/**
 * Replace the local identity with a freshly generated key.
 *
 * The caller must register the new public key with services before relying on
 * it. The old key stays registered there until an operator revokes it, which is
 * the overlap window for a running process or a rollback.
 */
export const rotateDeploymentIdentity = (
  db: EnterpriseDb,
  input: { readonly authSecret: string; readonly now?: Date },
): Effect.Effect<DeploymentIdentityRuntime, DeploymentIdentityError> =>
  Effect.gen(function* () {
    const now = input.now ?? new Date();
    const generated = yield* generateDeploymentIdentity({ ...input, now });
    const values = { ...generated, rotatedAt: now };

    yield* db
      .insert(deploymentIdentity)
      .values(values)
      .onDuplicateKeyUpdate({
        set: {
          publicKey: values.publicKey,
          fingerprint: values.fingerprint,
          algorithm: values.algorithm,
          sealedPrivateKey: values.sealedPrivateKey,
          updatedAt: values.updatedAt,
          rotatedAt: values.rotatedAt,
        },
      })
      .pipe(
        Effect.mapError(
          () =>
            new DeploymentIdentityError({
              reason: "persist_failed",
              message: "The rotated deployment identity could not be stored.",
            }),
        ),
      );

    return yield* runtimeFromRow(yield* persistedRow(db), input.authSecret);
  }).pipe(Effect.mapError(asIdentityError));

/**
 * Open the stored private key for the local operator CLI.
 *
 * Only `apps/cloud/scripts/deployment-identity.ts` should need this; normal
 * runtime code uses {@link ensureDeploymentIdentity} and the signer closure.
 */
export const openDeploymentIdentityPrivateKey = (
  row: DeploymentIdentityRow,
  authSecret: string,
): Effect.Effect<string, DeploymentIdentityError> =>
  Effect.tryPromise({
    try: () => openSecret(authSecret, row.sealedPrivateKey),
    catch: unsealFailed,
  });
