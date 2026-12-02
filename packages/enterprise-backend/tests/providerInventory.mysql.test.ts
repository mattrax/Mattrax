import { Layer, ManagedRuntime } from "effect";
import { MysqlClient } from "@effect/sql-mysql2";
import type { RowDataPacket } from "mysql2/promise";
import { afterAll, beforeAll, beforeEach, describe, expect, it } from "vitest";
import { Db } from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import { applyUserPage } from "@mattrax/directory-sync";
import { makeAbmStore } from "../src/Apple/abmStore.ts";
import { makeVppStore } from "../src/Apple/vppStore.ts";
import { effectMysqlOptions, startMysqlFixture } from "./mysql.ts";
import type { MysqlFixture } from "./mysql.ts";

/**
 * The provider inventory store adapters mirror rows with MySQL's
 * `INSERT ... ON DUPLICATE KEY UPDATE col = values(col)`, which no in-memory
 * fake can run. These cases execute the real statements against MySQL so the
 * generated SQL, the unique-key behaviour and the checkpoint writes are
 * covered.
 */

const organizationId = "org-1";

const timestamp = (value: string) => new Date(value);

const createTables = async (fixture: MysqlFixture) => {
  await fixture.query(`
    CREATE TABLE apple_business_manager (
      organization_id varchar(255) PRIMARY KEY,
      credential_type varchar(16) NOT NULL DEFAULT 'abm_api',
      encrypted_token text NOT NULL,
      token_expiry datetime(3),
      apple_org_id varchar(255),
      apple_org_name varchar(255),
      mdm_server_id varchar(255),
      profile_uuid varchar(255),
      status varchar(16) NOT NULL DEFAULT 'unconfigured',
      last_synced_at datetime(3),
      last_error text,
      sync_checkpoint json,
      created_at datetime(3) NOT NULL,
      updated_at datetime(3) NOT NULL
    ) ENGINE=InnoDB
  `);

  await fixture.query(`
    CREATE TABLE abm_device (
      organization_id varchar(255) NOT NULL,
      serial varchar(255) NOT NULL,
      abm_device_id varchar(255),
      model varchar(255),
      device_family varchar(255),
      os varchar(255),
      profile_status varchar(16) NOT NULL DEFAULT 'unknown',
      assigned_profile_uuid varchar(255),
      enrollment_state varchar(16) NOT NULL DEFAULT 'UNASSIGNED',
      assigned_server_id varchar(255),
      device_id varchar(255),
      last_seen_at datetime(3),
      raw json,
      created_at datetime(3) NOT NULL,
      updated_at datetime(3) NOT NULL,
      PRIMARY KEY (organization_id, serial)
    ) ENGINE=InnoDB
  `);

  await fixture.query(`
    CREATE TABLE device (
      id varchar(255) PRIMARY KEY,
      organization_id varchar(255) NOT NULL,
      serial varchar(255),
      KEY device_organization_idx (organization_id)
    ) ENGINE=InnoDB
  `);

  await fixture.query(`
    CREATE TABLE vpp_token (
      organization_id varchar(255) PRIMARY KEY,
      encrypted_token text NOT NULL,
      token_expiry datetime(3),
      apple_org_id varchar(255),
      status varchar(16) NOT NULL DEFAULT 'unconfigured',
      last_synced_at datetime(3),
      last_error text,
      sync_checkpoint json,
      created_at datetime(3) NOT NULL,
      updated_at datetime(3) NOT NULL
    ) ENGINE=InnoDB
  `);

  await fixture.query(`
    CREATE TABLE vpp_asset (
      organization_id varchar(255) NOT NULL,
      adam_id varchar(32) NOT NULL,
      name varchar(255) NOT NULL,
      bundle_id varchar(255),
      total_licenses int NOT NULL DEFAULT 0,
      available_licenses int NOT NULL DEFAULT 0,
      assigned_licenses int NOT NULL DEFAULT 0,
      retired_licenses int NOT NULL DEFAULT 0,
      pricing_param varchar(255),
      device_assignable boolean NOT NULL DEFAULT false,
      revocable boolean NOT NULL DEFAULT false,
      product_type varchar(255),
      supported_platforms json,
      last_synced_at datetime(3),
      created_at datetime(3) NOT NULL,
      updated_at datetime(3) NOT NULL,
      PRIMARY KEY (organization_id, adam_id)
    ) ENGINE=InnoDB
  `);

  await fixture.query(`
    CREATE TABLE application (
      id varchar(255) PRIMARY KEY,
      organization_id varchar(255) NOT NULL,
      name varchar(255) NOT NULL,
      platform varchar(16) NOT NULL,
      bundle_id varchar(255),
      version varchar(255),
      source varchar(16) NOT NULL DEFAULT 'manifest',
      manifest_url text,
      store_id varchar(255),
      file_name varchar(255),
      content_type varchar(255),
      size int,
      sha256 varchar(255),
      r2_key text,
      notes text,
      self_service boolean NOT NULL DEFAULT false,
      self_service_category varchar(48),
      self_service_description text,
      catalogue_title_id varchar(255),
      catalogue_method_id varchar(255),
      catalogue_target varchar(255),
      catalogue_kind varchar(255),
      availability varchar(16) NOT NULL DEFAULT 'unknown',
      availability_reason text,
      last_seen_at datetime(3),
      remove_on_unassign boolean NOT NULL DEFAULT false,
      created_at datetime(3) NOT NULL,
      updated_at datetime(3) NOT NULL
    ) ENGINE=InnoDB
  `);

  await fixture.query(`
    CREATE TABLE \`user\` (
      id varchar(255) PRIMARY KEY,
      organization_id varchar(255) NOT NULL,
      name varchar(255) NOT NULL,
      email varchar(320) NOT NULL,
      apple_account varchar(320),
      external_id varchar(255),
      source varchar(16) NOT NULL DEFAULT 'manual',
      disabled boolean NOT NULL DEFAULT false,
      created_at datetime(3) NOT NULL,
      updated_at datetime(3) NOT NULL,
      UNIQUE KEY user_organization_email_unique (organization_id, email),
      UNIQUE KEY user_organization_external_unique (organization_id, external_id)
    ) ENGINE=InnoDB
  `);

  await fixture.query(`
    CREATE TABLE user_group_member (
      group_id varchar(255) NOT NULL,
      user_id varchar(255) NOT NULL,
      PRIMARY KEY (group_id, user_id)
    ) ENGINE=InnoDB
  `);
};

describe.skipIf(!process.env.TEST_MYSQL_URL)("provider inventory on disposable MySQL", () => {
  let fixture: MysqlFixture;
  let runtime: ManagedRuntime.ManagedRuntime<Db, never>;
  let db: EnterpriseDb;

  beforeAll(async () => {
    fixture = (await startMysqlFixture())!;
    await createTables(fixture);

    const database = MysqlClient.layer(effectMysqlOptions(fixture.connection));
    runtime = ManagedRuntime.make(Db.layer.pipe(Layer.provide(database), Layer.orDie));
    db = await runtime.runPromise(Db);
  });

  beforeEach(async () => {
    await fixture.query("DELETE FROM abm_device");
    await fixture.query("DELETE FROM apple_business_manager");
    await fixture.query("DELETE FROM device");
    await fixture.query("DELETE FROM vpp_asset");
    await fixture.query("DELETE FROM vpp_token");
    await fixture.query("DELETE FROM application");
    await fixture.query("DELETE FROM `user`");
    await fixture.query("DELETE FROM user_group_member");
  });

  afterAll(async () => {
    await runtime?.dispose();
    await fixture?.dispose();
  });

  it("upserts ABM device chunks and their checkpoint without resetting createdAt", async () => {
    const store = makeAbmStore(db);
    const createdAt = timestamp("2026-01-01T00:00:00.000Z");

    await runtime.runPromise(
      store.insertTenant(organizationId, { encryptedToken: "sealed", status: "active" }),
    );

    await runtime.runPromise(
      store.writeDeviceChunk(
        organizationId,
        [
          {
            serial: "SERIAL-1",
            createdAt,
            model: "Old model",
            profileStatus: "unassigned",
            enrollmentState: "UNASSIGNED",
          },
          {
            serial: "SERIAL-2",
            createdAt,
            model: "iPad",
            profileStatus: "unassigned",
            enrollmentState: "UNASSIGNED",
          },
        ],
        { fingerprint: "fingerprint-1", completed: 1 },
      ),
    );

    await runtime.runPromise(
      store.writeDeviceChunk(
        organizationId,
        [
          {
            serial: "SERIAL-1",
            createdAt: timestamp("2026-06-01T00:00:00.000Z"),
            model: "MacBook Pro",
            os: "macOS",
            profileStatus: "assigned",
            enrollmentState: "ASSIGNED",
          },
        ],
        { fingerprint: "fingerprint-1", completed: 2 },
      ),
    );

    const rows = await fixture.query<RowDataPacket[]>("SELECT * FROM abm_device ORDER BY serial");

    expect(rows).toHaveLength(2);
    expect(rows[0]).toMatchObject({
      serial: "SERIAL-1",
      model: "MacBook Pro",
      os: "macOS",
      enrollment_state: "ASSIGNED",
    });
    expect(new Date(rows[0]!.created_at as Date).getTime()).toBe(createdAt.getTime());

    const tenant = await runtime.runPromise(store.loadTenant(organizationId));
    expect(tenant?.syncCheckpoint).toEqual({ fingerprint: "fingerprint-1", completed: 2 });

    await fixture.query(
      "INSERT INTO device (id, organization_id, serial) VALUES ('device-1', ?, 'SERIAL-1')",
      [organizationId],
    );

    const ids = await runtime.runPromise(
      store.deviceIdsBySerial(organizationId, ["SERIAL-1", "SERIAL-2", "MISSING"]),
    );
    expect([...ids]).toEqual([["SERIAL-1", "device-1"]]);

    await runtime.runPromise(store.markDevicesRemoved(organizationId, ["SERIAL-1", "SERIAL-2"]));

    const removed = await fixture.query<RowDataPacket[]>(
      "SELECT serial, enrollment_state, updated_at FROM abm_device ORDER BY serial",
    );
    expect(removed.map((row) => row.enrollment_state)).toEqual(["REMOVED", "REMOVED"]);

    // An already-removed device is not rewritten by the next sync.
    const updatedAt = removed[0]!.updated_at as Date;
    await runtime.runPromise(store.markDevicesRemoved(organizationId, ["SERIAL-1"]));

    const again = await fixture.query<RowDataPacket[]>(
      "SELECT updated_at FROM abm_device WHERE serial = 'SERIAL-1'",
    );
    expect(new Date(again[0]!.updated_at as Date).getTime()).toBe(new Date(updatedAt).getTime());
  });

  it("upserts VPP assets with their catalogue rows and skips already-stale churn", async () => {
    const store = makeVppStore(db);
    const createdAt = timestamp("2026-01-01T00:00:00.000Z");

    await runtime.runPromise(store.insertTenant(organizationId, { encryptedToken: "sealed" }));

    await runtime.runPromise(
      store.writeAssetChunk(
        organizationId,
        {
          assets: [
            {
              adamId: "111",
              createdAt,
              name: "Old name",
              totalLicenses: 1,
              availableLicenses: 1,
            },
          ],
          catalogue: [],
        },
        { fingerprint: "fingerprint-1", completed: 1 },
      ),
    );

    await runtime.runPromise(
      store.writeAssetChunk(
        organizationId,
        {
          assets: [
            {
              adamId: "111",
              createdAt: timestamp("2026-06-01T00:00:00.000Z"),
              name: "Pages",
              bundleId: "com.apple.Pages",
              totalLicenses: 5,
              availableLicenses: 5,
              deviceAssignable: true,
              revocable: true,
            },
            {
              adamId: "222",
              createdAt: timestamp("2026-06-01T00:00:00.000Z"),
              name: "Numbers",
              totalLicenses: 2,
              availableLicenses: 2,
            },
          ],
          catalogue: [
            {
              name: "Numbers",
              bundleId: "com.apple.Numbers",
              storeId: "222",
              platform: "apple",
              source: "store",
              version: null,
              manifestUrl: null,
              fileName: null,
              contentType: null,
              size: null,
              sha256: null,
              r2Key: null,
              notes: "Synced from Apple Apps and Books",
            },
          ],
        },
        { fingerprint: "fingerprint-1", completed: 2 },
      ),
    );

    const assets = await fixture.query<RowDataPacket[]>("SELECT * FROM vpp_asset ORDER BY adam_id");

    expect(assets).toHaveLength(2);
    expect(assets[0]).toMatchObject({
      adam_id: "111",
      name: "Pages",
      bundle_id: "com.apple.Pages",
      total_licenses: 5,
      device_assignable: 1,
    });
    expect(new Date(assets[0]!.created_at as Date).getTime()).toBe(createdAt.getTime());

    const apps = await fixture.query<RowDataPacket[]>(
      "SELECT store_id, source FROM application ORDER BY store_id",
    );
    expect(apps).toEqual([{ store_id: "222", source: "store" }]);

    const tenant = await runtime.runPromise(store.loadTenant(organizationId));
    expect(tenant?.syncCheckpoint).toEqual({ fingerprint: "fingerprint-1", completed: 2 });

    await runtime.runPromise(store.markAssetsUnavailable(organizationId, ["111"]));

    const [stale] = await fixture.query<RowDataPacket[]>(
      "SELECT total_licenses, available_licenses, updated_at FROM vpp_asset WHERE adam_id = '111'",
    );
    expect(stale).toMatchObject({ total_licenses: 0, available_licenses: 0 });

    // Zeroing is idempotent: a later sync does not rewrite an already-zeroed
    // row (matching how ABM skips already-removed devices).
    const updatedAt = new Date(stale!.updated_at as Date).getTime();
    await runtime.runPromise(store.markAssetsUnavailable(organizationId, ["111"]));

    const [again] = await fixture.query<RowDataPacket[]>(
      "SELECT updated_at FROM vpp_asset WHERE adam_id = '111'",
    );
    expect(new Date(again!.updated_at as Date).getTime()).toBe(updatedAt);
  });

  it("applies a directory user page with the real upsert and identity update", async () => {
    const changedUserIds = new Set<string>();
    const seenExternalIds = new Set<string>();
    const page = (users: Parameters<typeof applyUserPage>[1]) =>
      runtime.runPromise(
        applyUserPage(db, users, {
          organizationId,
          source: "google",
          seenExternalIds,
          changedUserIds,
          at: timestamp("2026-01-02T00:00:00.000Z"),
        }),
      );

    await page([
      { externalId: "idp-1", email: "a@example.com", name: "Ada" },
      { externalId: "idp-2", email: "b@example.com", name: "Bob" },
    ]);

    await page([
      { externalId: "idp-1", email: "a@example.com", name: "Ada Lovelace" },
      { externalId: "idp-3", email: "c@example.com", name: "Cleo" },
    ]);

    const rows = await fixture.query<RowDataPacket[]>(
      "SELECT external_id, email, name FROM `user` ORDER BY external_id",
    );

    expect(rows).toHaveLength(3);
    expect(rows[0]).toMatchObject({ external_id: "idp-1", name: "Ada Lovelace" });
    expect(rows[2]).toMatchObject({ external_id: "idp-3", email: "c@example.com" });

    // A changed address is applied by id and does not touch another person.
    await page([{ externalId: "idp-1", email: "renamed@example.com", name: "Ada L." }]);

    const renamed = await fixture.query<RowDataPacket[]>(
      "SELECT id, email FROM `user` WHERE external_id = 'idp-1'",
    );
    expect(renamed).toHaveLength(1);
    expect(renamed[0]).toMatchObject({ email: "renamed@example.com" });
  });
});
