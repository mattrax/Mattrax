import { Effect, Layer, ManagedRuntime } from "effect";
import { MysqlClient } from "@effect/sql-mysql2";
import type { RowDataPacket } from "mysql2/promise";
import { afterAll, beforeAll, beforeEach, describe, expect, it } from "vitest";
import {
  DEPLOYMENT_IDENTITY_ROW_ID,
  Db,
  DeploymentIdentityError,
  ensureDeploymentIdentity,
  loadDeploymentIdentityRow,
  openDeploymentIdentityPrivateKey,
  rotateDeploymentIdentity,
} from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import { effectMysqlOptions, startMysqlFixture } from "./mysql.ts";
import type { MysqlFixture } from "./mysql.ts";

const authSecret = "deployment-identity-test-secret-0123456789abcdef";

describe.skipIf(!process.env.TEST_MYSQL_URL)("deployment identity on disposable MySQL", () => {
  let fixture: MysqlFixture;
  let runtime: ManagedRuntime.ManagedRuntime<Db, never>;
  let db: EnterpriseDb;

  beforeAll(async () => {
    fixture = (await startMysqlFixture())!;
    const database = MysqlClient.layer(effectMysqlOptions(fixture.connection));
    runtime = ManagedRuntime.make(Db.layer.pipe(Layer.provide(database), Layer.orDie));
    db = await runtime.runPromise(Db);
  });

  beforeEach(async () => {
    await fixture.query("DELETE FROM deployment_identity");
  });

  afterAll(async () => {
    await runtime?.dispose();
    await fixture?.dispose();
  });

  it("creates one sealed identity and returns it unchanged on restart", async () => {
    const first = await runtime.runPromise(ensureDeploymentIdentity(db, { authSecret }));
    const second = await runtime.runPromise(ensureDeploymentIdentity(db, { authSecret }));

    expect(second.fingerprint).toBe(first.fingerprint);
    expect(second.publicKey).toBe(first.publicKey);
    expect(second.deploymentId).toBe(first.deploymentId);

    const rows = await fixture.query<RowDataPacket[]>("SELECT * FROM deployment_identity");

    expect(rows).toHaveLength(1);

    const sealed = rows[0]?.sealed_private_key;
    const stored = typeof sealed === "string" ? sealed : "";
    const row = await runtime.runPromise(loadDeploymentIdentityRow(db));

    expect(row).toBeDefined();
    const plaintext = await runtime.runPromise(openDeploymentIdentityPrivateKey(row!, authSecret));

    expect(plaintext).not.toBe("");
    expect(stored).not.toBe(plaintext);
    expect(stored).not.toContain(plaintext);

    const signature = await Effect.runPromise(
      first.signRequest({
        method: "POST",
        path: "/api/platform/billing/usage",
        body: "{}",
        timestamp: "1764547200",
      }),
    );
    expect(signature.signature).toMatch(/^[A-Za-z0-9_-]+$/);
    expect(JSON.stringify(first)).not.toContain(plaintext);
    expect(JSON.stringify(first)).not.toContain("sealedPrivateKey");
  });

  it("keeps the stable public id but cannot sign when AUTH_SECRET no longer opens the key", async () => {
    const original = await runtime.runPromise(ensureDeploymentIdentity(db, { authSecret }));
    const wrong = await runtime.runPromise(
      ensureDeploymentIdentity(db, {
        authSecret: "wrong-secret-0123456789abcdef012345",
      }),
    );

    expect(wrong.canSign).toBe(false);
    expect(wrong.fingerprint).toBe(original.fingerprint);
    expect(wrong.deploymentId).toBe(original.deploymentId);

    const error = await runtime.runPromise(
      wrong
        .signRequest({
          method: "POST",
          path: "/api/platform/billing/usage",
          body: "{}",
        })
        .pipe(Effect.flip),
    );

    expect(error).toBeInstanceOf(DeploymentIdentityError);
    expect(error).toMatchObject({ reason: "unseal_failed" });
    expect(String(error)).not.toContain("wrong-secret");
  });

  it("resolves concurrent first boots to one persisted identity", async () => {
    const results = await Promise.all(
      Array.from({ length: 5 }, () =>
        runtime.runPromise(ensureDeploymentIdentity(db, { authSecret })),
      ),
    );

    expect(new Set(results.map((identity) => identity.fingerprint)).size).toBe(1);

    const rows = await fixture.query<RowDataPacket[]>(
      "SELECT fingerprint FROM deployment_identity",
    );
    expect(rows).toHaveLength(1);
    expect(rows[0]?.fingerprint).toBe(results[0]?.fingerprint);
  });

  it("rotates the singleton row and marks the rotation", async () => {
    const first = await runtime.runPromise(ensureDeploymentIdentity(db, { authSecret }));
    const rotated = await runtime.runPromise(
      rotateDeploymentIdentity(db, {
        authSecret,
        now: new Date("2026-12-01T10:00:00.000Z"),
      }),
    );

    expect(rotated.fingerprint).not.toBe(first.fingerprint);
    expect(rotated.rotatedAt?.toISOString()).toBe("2026-12-01T10:00:00.000Z");

    const rows = await fixture.query<RowDataPacket[]>("SELECT id FROM deployment_identity");

    expect(rows.map((row) => row.id)).toEqual([DEPLOYMENT_IDENTITY_ROW_ID]);

    const stored = await fixture.query<RowDataPacket[]>(
      "SELECT fingerprint FROM deployment_identity",
    );
    expect(stored[0]?.fingerprint).toBe(rotated.fingerprint);

    // Deleting the row simulates a database restore/loss: the next boot
    // creates a new identity rather than resurrecting the old key.
    await fixture.query("DELETE FROM deployment_identity");
    const recreated = await runtime.runPromise(ensureDeploymentIdentity(db, { authSecret }));
    expect(recreated.fingerprint).not.toBe(rotated.fingerprint);
  });
});
