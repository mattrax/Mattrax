import { beforeAll, describe, expect, it } from "vitest";
import type { Schema } from "effect";
import { Effect, Layer } from "effect";
import { FetchHttpClient } from "effect/http";
import type { HttpClient } from "effect/http";
import {
  AndroidManagement,
  base64UrlEncode,
  GoogleApiError,
  PubSubOidcVerifier,
  PubSubOidcVerifierLive,
} from "@mattrax/dm-android";
import type { AndroidManagementService } from "@mattrax/dm-android";
import {
  AndroidDeliveryError,
  DEFAULT_ANDROID_POLICY_ID,
  androidCommandForAction,
  androidEnterpriseInfo,
  completeAndroidSignup,
  createAndroidEnrollmentToken,
  createAndroidSignup,
  disconnectAndroidEnterprise,
  handleAndroidPubSub,
  issueAndroidCommand,
  mergeAndroidDevice,
  mergeAndroidDeviceInfo,
  parseAndroidDeviceResource,
  reconcileAndroidEnterprise,
  refreshAndroidDevice,
  setAndroidProvisioningMode,
  syncAndroidPoliciesForTenant,
  unenrollAndroidDevice,
  withStatusReporting,
} from "../src/Device/android.ts";
import type { AndroidDeliveryConfig } from "../src/Device/android.ts";
import { makeDb, runEffect } from "./helpers.js";
import { HttpClientTest } from "./httpClient.js";

const runTest = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.runPromise(effect.pipe(Effect.provide(HttpClientTest)) as Effect.Effect<A, E, never>);

const organizationId = "org-1";

const deliveryError = (error: unknown) => {
  if (!(error instanceof AndroidDeliveryError)) throw new Error("Expected Android delivery error");

  return error;
};

const otherOrganizationId = "org-2";

const enterpriseName = "enterprises/LC123";

const deviceName = `${enterpriseName}/devices/device-1`;

const serviceAccountEmail = "android@test-project.iam.gserviceaccount.com";

const audience = "https://mattrax.test/api/v1/android/pubsub";

const jwksUri = "https://keys.test/jwks";

const kid = "android-test-key";

let privateKey: CryptoKey;

/** A JWKS public key: WebCrypto's JWK plus the key id the JWKS document advertises. */
type PublicJwk = JsonWebKey & { kid?: string };

let publicJwk: PublicJwk;

const encoder = new TextEncoder();

const config: AndroidDeliveryConfig = {
  serviceAccount: {
    clientEmail: serviceAccountEmail,
    privateKeyPem: "unused-in-tests",
    projectId: "test-project",
  },
  pubsubTopic: "projects/test-project/topics/mattrax-android",
  pubsubSubscription: "projects/test-project/subscriptions/mattrax-android",
  pubsubAudience: audience,
  jwksUri,
};

/** Claim overrides layered onto the signed push token. */
type JwtClaimOverrides = Readonly<Record<string, Schema.Json>>;

async function sign(overrides: JwtClaimOverrides = {}): Promise<string> {
  const now = Math.floor(Date.now() / 1000);
  const header = base64UrlEncode(JSON.stringify({ alg: "RS256", typ: "JWT", kid }));

  const payload = base64UrlEncode(
    JSON.stringify({
      iss: "https://accounts.google.com",
      aud: audience,
      sub: "123",
      email: serviceAccountEmail,
      email_verified: true,
      iat: now - 10,
      exp: now + 600,
      ...overrides,
    }),
  );

  const signature = await crypto.subtle.sign(
    { name: "RSASSA-PKCS1-v1_5" },
    privateKey,
    encoder.encode(`${header}.${payload}`),
  );

  return `${header}.${payload}.${base64UrlEncode(new Uint8Array(signature))}`;
}

const jwksFetch = (async () =>
  new Response(JSON.stringify({ keys: [publicJwk] }), {
    status: 200,
    headers: { "content-type": "application/json" },
  })) satisfies typeof globalThis.fetch;

const makeVerifierLayer = (fetch: typeof globalThis.fetch = jwksFetch) =>
  PubSubOidcVerifierLive({
    audience,
    serviceAccountEmail,
    jwksUri,
  }).pipe(
    Layer.provide(
      FetchHttpClient.layer.pipe(
        Layer.provide(Layer.succeed(FetchHttpClient.Fetch, fetch)),
        Layer.provide(Layer.succeed(FetchHttpClient.RequestInit, { redirect: "manual" })),
      ),
    ),
  );

function base64Json(value: Schema.Json): string {
  const bytes = encoder.encode(JSON.stringify(value));
  let binary = "";

  for (const byte of bytes) binary += String.fromCharCode(byte);

  return btoa(binary);
}

function pushBody(data: Schema.Json, type: string, messageId = "message-1") {
  return {
    message: {
      data: base64Json(data),
      attributes: { notificationType: type },
      messageId,
    },
    subscription: "projects/test-project/subscriptions/mattrax-android",
  };
}

/** Inputs the fake Android Management service recorded, by call site. */
type CreateEnterpriseInput = Parameters<AndroidManagementService["createEnterprise"]>[0];

type PatchPolicyInput = Parameters<AndroidManagementService["patchPolicy"]>[0];

type IssueCommandInput = Parameters<AndroidManagementService["issueCommand"]>[0];

type AndroidCalls = {
  signupUrls: Array<{ callbackUrl: string }>;
  enterprises: Array<CreateEnterpriseInput>;
  policies: Array<{ enterpriseName: string; policyId: string; policy: PatchPolicyInput["policy"] }>;
  devices: Array<{ deviceName: string; policyName: string }>;
  commands: Array<IssueCommandInput>;
  deleted: Array<string>;
  tokens: Array<Parameters<AndroidManagementService["createEnrollmentToken"]>[0]>;
  enterprisePatches: Array<Parameters<AndroidManagementService["patchEnterprise"]>[0]>;
  enterpriseDeletes: Array<string>;
  policyDeletes: Array<{ enterpriseName: string; policyId: string }>;
};

function makeAndroid(overrides: Partial<AndroidManagementService> = {}) {
  const calls: AndroidCalls = {
    signupUrls: [],
    enterprises: [],
    policies: [],
    devices: [],
    commands: [],
    deleted: [],
    tokens: [],
    enterprisePatches: [],
    enterpriseDeletes: [],
    policyDeletes: [],
  };

  const service = AndroidManagement.of({
    createSignupUrl: (input) => {
      calls.signupUrls.push({ callbackUrl: input.callbackUrl });

      return Effect.succeed({
        name: "signups/signup-1",
        url: "https://enterprise.google.test/signup",
      });
    },
    createEnterprise: (input) => {
      calls.enterprises.push({ ...input });

      return Effect.succeed({ name: enterpriseName });
    },
    createEnrollmentToken: (input) => {
      calls.tokens.push({ ...input });

      return Effect.succeed({
        name: `${enterpriseName}/enrollmentTokens/t1`,
        value: "TOKEN-VALUE",
        qrCode: "QR-JSON",
        expirationTimestamp: "2026-11-12T00:00:00Z",
        policyName: `${enterpriseName}/policies/${DEFAULT_ANDROID_POLICY_ID}`,
      });
    },
    patchPolicy: (input) => {
      calls.policies.push({
        enterpriseName: input.enterpriseName,
        policyId: input.policyId,
        policy: input.policy,
      });

      return Effect.succeed(input.policy);
    },
    patchDevice: (input) => {
      calls.devices.push({ deviceName: input.deviceName, policyName: input.policyName });

      return Effect.succeed({ name: input.deviceName, policyName: input.policyName });
    },
    getEnterprise: () =>
      Effect.succeed({ name: enterpriseName, enabledNotificationTypes: ["ENROLLMENT"] }),
    patchEnterprise: (input) => {
      calls.enterprisePatches.push({ ...input });

      return Effect.succeed({
        name: enterpriseName,
        enabledNotificationTypes: [...input.enabledNotificationTypes],
      });
    },
    deleteEnterprise: (input) => {
      calls.enterpriseDeletes.push(input.enterpriseName);

      return Effect.void;
    },
    listPolicies: () => Effect.succeed({ policies: [] }),
    deletePolicy: (input) => {
      calls.policyDeletes.push({ enterpriseName: input.enterpriseName, policyId: input.policyId });

      return Effect.void;
    },
    listDevices: () => Effect.succeed({ devices: [] }),
    getDevice: (input) => Effect.succeed({ name: input.deviceName }),
    getOperation: (input) => Effect.succeed({ name: input.operationName }),
    issueCommand: (input) => {
      calls.commands.push({ ...input });

      return Effect.succeed({ operationName: `${input.deviceName}/operations/op-1` });
    },
    deleteDevice: (input) => {
      calls.deleted.push(input.deviceName);

      return Effect.void;
    },
    ...overrides,
  });

  return { service, calls };
}

const tableName = (table: any): string => {
  const symbol = Object.getOwnPropertySymbols(table).find(
    (candidate) => candidate.description === "drizzle:Name",
  );

  return String(Object.getOwnPropertyDescriptor(table, symbol!)?.value);
};

const recordQueries = (db: ReturnType<typeof makeDb>) => {
  const queries: Array<{ operation: "select" | "insert" | "update" | "delete"; table: string }> =
    [];
  const mutable = db as any;
  const select = db.select.bind(db) as (...args: any[]) => any;

  mutable.select = (fields?: any) => {
    const builder: any = select(fields);
    const from = builder.from.bind(builder);
    builder.from = (table: any) => {
      queries.push({ operation: "select", table: tableName(table) });
      return from(table);
    };
    return builder;
  };

  for (const operation of ["insert", "update", "delete"] as const) {
    const original = (db[operation] as any).bind(db);
    mutable[operation] = (table: any) => {
      queries.push({ operation, table: tableName(table) });
      return original(table);
    };
  }

  return queries;
};

const androidDevices = (count: number) =>
  Array.from({ length: count }, (_, index) => {
    const id = `device-${index + 1}`;

    return {
      ...androidDeviceRow(),
      id,
      dmIdentifier: `${enterpriseName}/devices/${id}`,
    };
  });

const androidRestrictedRuleBase = {
  id: "rule-1",
  organizationId,
  name: "Block Banned",
  platform: "android",
  matchType: "android-package",
  matchValue: "com.example.banned",
  matchKey: "com.example.banned",
  action: "block-install",
  message: null,
  notificationEmails: [],
  enabled: true,
  createdByAccountId: null,
  createdAt: new Date("2026-01-01T00:00:00Z"),
  updatedAt: new Date("2026-01-01T00:00:00Z"),
};

const androidRestrictedRule = (overrides: Partial<typeof androidRestrictedRuleBase> = {}) => ({
  ...androidRestrictedRuleBase,
  ...overrides,
});

const provideAndroid = <A, E>(
  effect: Effect.Effect<A, E, AndroidManagement | PubSubOidcVerifier | HttpClient.HttpClient>,
  service: AndroidManagementService,
) =>
  runTest(
    effect.pipe(
      Effect.provideService(AndroidManagement, service),
      Effect.provide(makeVerifierLayer()),
      Effect.provide(HttpClientTest),
    ),
  );

function organizationRow(id: string, name: string) {
  return {
    id,
    name,
    displayName: name,
    slug: name.toLowerCase(),
    supportEmail: `support@${name.toLowerCase()}.test`,
    createdAt: new Date("2026-01-01T00:00:00Z"),
    updatedAt: new Date("2026-01-01T00:00:00Z"),
  };
}

function activeEnterpriseRow(organization = organizationId) {
  return {
    organizationId: organization,
    enterpriseName,
    signupUrl: null,
    signupState: null,
    pubsubTopic: config.pubsubTopic,
    pubsubSubscription: config.pubsubSubscription,
    serviceAccountEmail,
    status: "active" as const,
    lastError: null,
    lastSyncedAt: null,
    createdAt: new Date("2026-01-01T00:00:00Z"),
    updatedAt: new Date("2026-01-01T00:00:00Z"),
  };
}

/** The `device` row that `mergeAndroidDevice` merges a report into. */
type AndroidDeviceRow = NonNullable<Parameters<typeof mergeAndroidDevice>[0]["existing"]>;

function androidDeviceRow() {
  return {
    id: "device-1",
    organizationId,
    proto: "android" as const,
    status: "enrolled" as const,
    name: "Pixel 9",
    model: "Pixel 9",
    modelIdentifier: null,
    serial: null,
    enrolledAt: new Date("2026-01-01T00:00:00Z"),
    lastSeenAt: new Date("2026-01-01T00:00:00Z"),
    notes: null,
    assetTag: null,
    physicalName: null,
    vendor: "Google",
    osEdition: null,
    osVersion: "15",
    osBuild: null,
    diskTotal: null,
    diskUsed: null,
    fileVaultEnabled: null,
    batteryHealth: null,
    capabilities: null,
    modelNumber: null,
    inventoryUpdatedAt: null,
    applicationsUpdatedAt: null,
    inventoryRequestedAt: null,
    applicationsRequestedAt: null,
    dmIdentifier: deviceName,
    dmCertHash: null,
    dmIdentityFingerprint: null,
    ddmDeclarationsToken: null,
    // Columns shared by the other platforms; the Android merge never reads
    // them, but a complete `device` row must carry them.
    bitLockerEnabled: null,
    bitLockerStatus: null,
    domainName: null,
    entraDeviceId: null,
    managedCertificateCount: null,
    managementApps: null,
    osUpdateFailedAt: null,
    osUpdateFailureCount: null,
    osUpdateFailureReason: null,
    osUpdateInstallState: null,
    osUpdatePendingBuild: null,
    osUpdatePendingVersion: null,
    passcodeCompliant: null,
    passcodePresent: null,
    secureBootState: null,
    securityLockdownMode: null,
    securityUpdatedAt: null,
    tpmVersion: null,
    windowsPolicyApplied: null,
    windowsPolicyDelivered: null,
    windowsPolicyFailures: null,
    windowsPolicyRevertedAt: null,
    windowsPolicyReverting: null,
    windowsPolicyUpdatedAt: null,
  };
}

// Every describe below signs with this key, so prepare it once for the file
// rather than inside the first describe: shuffle can start with any describe.
beforeAll(async () => {
  // SAFETY: WebCrypto returns a `CryptoKeyPair` for the RSA key pair it was
  // asked to generate; the DOM runtime type is wider than that overload.
  const pair = await crypto.subtle.generateKey(
    {
      name: "RSASSA-PKCS1-v1_5",
      hash: "SHA-256",
      modulusLength: 2048,
      publicExponent: new Uint8Array([1, 0, 1]),
    },
    true,
    ["sign", "verify"],
  );

  privateKey = pair.privateKey;
  publicJwk = await crypto.subtle.exportKey("jwk", pair.publicKey);
  publicJwk.kid = kid;
  publicJwk.alg = "RS256";
  publicJwk.use = "sig";
});

describe("Android Enterprise delivery", () => {
  it("reports unconfigured tenants and fails closed", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
    });

    const info = await runEffect(androidEnterpriseInfo(db, organizationId));
    expect(info.configured).toBe(false);
    expect(info.status).toBe("disabled");
    expect(info.available).toBe(false);

    const { service } = makeAndroid();

    const configError = await provideAndroid(
      Effect.flip(
        createAndroidSignup({
          db,
          origin: "https://mattrax.test",
          authSecret: "secret",
          organization: { id: organizationId, name: "Acme" },
        }),
      ),
      service,
    );

    expect(configError.kind).toBe("not_configured");

    const sync = await provideAndroid(
      syncAndroidPoliciesForTenant({ db, organizationId }),
      service,
    );

    expect(sync).toEqual({ devices: 0, updated: 0, skipped: 0, failed: 0 });
  });

  it("creates a signup URL, binds state to the tenant, and stores the enterprise", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [],
    });

    const { service, calls } = makeAndroid();

    const signup = await provideAndroid(
      createAndroidSignup({
        db,
        config,
        origin: "https://mattrax.test",
        authSecret: "test-secret",
        organization: { id: organizationId, name: "Acme" },
      }),
      service,
    );

    expect(signup.url).toBe("https://enterprise.google.test/signup");
    expect(calls.signupUrls).toHaveLength(1);
    const callback = new URL(calls.signupUrls[0].callbackUrl);
    expect(callback.pathname).toBe("/api/v1/android/signup/callback");
    const state = callback.searchParams.get("state");
    expect(state).toBeTruthy();

    const pending = db.store.android_enterprise![0]!;
    expect(pending.status).toBe("pending");
    expect(pending.signupUrl).toBe("signups/signup-1");
    expect(pending.signupState).toBeTruthy();

    const completed = await provideAndroid(
      completeAndroidSignup({
        db,
        config,
        authSecret: "test-secret",
        state: state!,
        enterpriseToken: "enterprise-token-1",
      }),
      service,
    );

    expect(completed).toEqual({ organizationId, enterpriseName });
    expect(calls.enterprises[0]).toMatchObject({
      signupUrlName: "signups/signup-1",
      enterpriseToken: "enterprise-token-1",
      displayName: "Acme",
      contactEmail: "support@acme.test",
      pubsubTopic: config.pubsubTopic,
    });
    expect(calls.policies[0]).toMatchObject({
      enterpriseName,
      policyId: DEFAULT_ANDROID_POLICY_ID,
      policy: {},
    });

    const row = db.store.android_enterprise![0]!;
    expect(row.status).toBe("active");
    expect(row.enterpriseName).toBe(enterpriseName);
    expect(row.signupState).toBeNull();
    expect(db.store.audit_log!.map((entry: any) => entry.action)).toEqual(
      expect.arrayContaining(["android.signup_started", "android.enterprise_connected"]),
    );
  });

  it("rejects a tampered or replayed signup state", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [],
    });

    const { service, calls } = makeAndroid();
    await provideAndroid(
      createAndroidSignup({
        db,
        config,
        origin: "https://mattrax.test",
        authSecret: "test-secret",
        organization: { id: organizationId, name: "Acme" },
      }),
      service,
    );
    const callback = new URL(calls.signupUrls[0].callbackUrl);
    const state = callback.searchParams.get("state")!;

    const error = await runTest(
      Effect.flip(
        completeAndroidSignup({
          db,
          config,
          authSecret: "test-secret",
          state: `${state}tampered`,
          enterpriseToken: "enterprise-token-1",
        }).pipe(Effect.provideService(AndroidManagement, service)),
      ),
    );

    expect(error.kind).toBe("invalid_state");
    expect(db.store.android_enterprise![0]!.status).toBe("pending");
  });

  it("scopes Pub/Sub notifications by enterprise and creates a device once", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
    });

    const { service, calls } = makeAndroid();
    const token = await sign();

    const device = {
      name: deviceName,
      state: "ACTIVE",
      hardwareInfo: { model: "Pixel 9", manufacturer: "Google", serialNumber: "SER-1" },
      softwareInfo: { androidVersion: "15" },
      enrollmentTime: "2026-11-11T00:00:00Z",
      lastStatusReportTime: "2026-11-11T00:05:00Z",
    };

    const result = await provideAndroid(
      handleAndroidPubSub({
        db,
        config,
        authSecret: "test-secret",
        origin: "https://mattrax.test",
        authorization: `Bearer ${token}`,
        body: pushBody(device, "ENROLLMENT"),
      }),
      service,
    );

    expect(result.status).toBe("ok");
    expect(db.store.device).toHaveLength(1);
    expect(db.store.device![0]).toMatchObject({
      organizationId,
      proto: "android",
      status: "enrolled",
      dmIdentifier: deviceName,
      serial: "SER-1",
    });
    expect(db.store.android_device).toHaveLength(1);
    expect(calls.devices[0]).toMatchObject({ deviceName });
    const assigned = calls.policies[0];
    expect(assigned.enterpriseName).toBe(enterpriseName);
    expect(assigned.policyId).toMatch(/^mattrax-/);

    const duplicate = await provideAndroid(
      handleAndroidPubSub({
        db,
        config,
        authSecret: "test-secret",
        origin: "https://mattrax.test",
        authorization: `Bearer ${token}`,
        body: pushBody(device, "ENROLLMENT"),
      }),
      service,
    );

    expect(duplicate.status).toBe("duplicate");
    expect(db.store.device).toHaveLength(1);
    expect(calls.policies).toHaveLength(1);
  });

  it("applies an enrollment answer when the reported serial changes", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: [
        {
          id: "device-1",
          organizationId,
          proto: "android",
          status: "enrolled",
          name: "Pixel",
          serial: "OLD-SER",
          dmIdentifier: deviceName,
          enrolledAt: new Date("2026-10-01T00:00:00Z"),
          lastSeenAt: new Date("2026-10-01T00:00:00Z"),
        },
      ],
      attribute_definition: [
        {
          id: "attr-1",
          organizationId,
          key: "cost_centre",
          label: "Cost centre",
          type: "text",
          options: null,
          required: false,
          visibility: "visible",
          source: "manual",
          scriptId: null,
          scriptOutputKey: null,
          sortOrder: 0,
          createdAt: new Date("2026-10-01T00:00:00Z"),
          updatedAt: new Date("2026-10-01T00:00:00Z"),
        },
      ],
      enrollment_answer: [
        {
          id: "answer-1",
          organizationId,
          enrollmentId: "enrollment-1",
          serial: "SER-1",
          attributeId: "attr-1",
          value: "EMEA",
          createdAt: new Date("2026-10-01T00:00:00Z"),
        },
      ],
    });

    const { service } = makeAndroid();
    const token = await sign();

    await provideAndroid(
      handleAndroidPubSub({
        db,
        config,
        authSecret: "test-secret",
        origin: "https://mattrax.test",
        authorization: `Bearer ${token}`,
        body: pushBody(
          {
            name: deviceName,
            state: "ACTIVE",
            hardwareInfo: { model: "Pixel 9", manufacturer: "Google", serialNumber: "SER-1" },
            softwareInfo: { androidVersion: "15" },
            enrollmentTime: "2026-11-11T00:00:00Z",
            lastStatusReportTime: "2026-11-11T00:05:00Z",
          },
          "ENROLLMENT",
        ),
      }),
      service,
    );

    expect(db.store.device!.find((row) => row.id === "device-1")!.serial).toBe("SER-1");
    expect(db.store.enrollment_answer).toEqual([]);
    expect(db.store.device_attribute).toEqual([
      expect.objectContaining({
        deviceId: "device-1",
        attributeId: "attr-1",
        organizationId,
        value: "EMEA",
      }),
    ]);
  });

  it("shares one scoped JWKS cache across Pub/Sub deliveries", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
    });

    const { service } = makeAndroid();
    const token = await sign();
    const body = pushBody({ name: deviceName, state: "ACTIVE" }, "ENROLLMENT");
    let jwksRequests = 0;
    const fetch: typeof globalThis.fetch = async () => {
      jwksRequests++;

      return jwksFetch();
    };

    const program = Effect.gen(function* () {
      yield* handleAndroidPubSub({
        db,
        config,
        authSecret: "test-secret",
        origin: "https://mattrax.test",
        authorization: `Bearer ${token}`,
        body,
      });
      yield* handleAndroidPubSub({
        db,
        config,
        authSecret: "test-secret",
        origin: "https://mattrax.test",
        authorization: `Bearer ${token}`,
        body,
      });
    }).pipe(
      Effect.provideService(AndroidManagement, service),
      Effect.provide(makeVerifierLayer(fetch)),
    );

    await runTest(program);
    expect(jwksRequests).toBe(1);
  });

  it("records Android notifications and policy delivery in the organisation event log", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
    });

    const { service } = makeAndroid();
    const token = await sign();

    const device = {
      name: deviceName,
      state: "ACTIVE",
      hardwareInfo: { model: "Pixel 9", manufacturer: "Google", serialNumber: "SER-1" },
      softwareInfo: { androidVersion: "15" },
      enrollmentTime: "2026-11-11T00:00:00Z",
      lastStatusReportTime: "2026-11-11T00:05:00Z",
    };

    const push = (type: string, messageId: string) =>
      provideAndroid(
        handleAndroidPubSub({
          db,
          config,
          authSecret: "test-secret",
          origin: "https://mattrax.test",
          authorization: `Bearer ${token}`,
          body: pushBody(device, type, messageId),
        }),
        service,
      );

    await push("ENROLLMENT", "message-1");
    await push("STATUS_REPORT", "message-2");
    // A second status notification in the same bucket folds into the first.
    await push("STATUS_REPORT", "message-3");

    const audit = db.store.audit_log ?? [];
    const rowsFor = (action: string) => audit.filter((row) => row.action === action);

    expect(rowsFor("device.enrolled")).toHaveLength(1);
    expect(rowsFor("mdm.policy_delivered").length).toBeGreaterThan(0);
    expect(rowsFor("mdm.status_report")).toHaveLength(1);

    const checkIns = rowsFor("mdm.checkin");
    expect(checkIns).toHaveLength(1);
    expect(checkIns[0]).toMatchObject({
      organizationId,
      actorAccountId: null,
      actorType: "system",
      category: "mdm",
      action: "mdm.checkin",
      targetType: "device",
      targetId: db.store.device![0]!.id,
      deviceId: db.store.device![0]!.id,
      protocol: "android",
      // Google Pub/Sub is the caller, not the device; there is no device
      // address to record and the column stays null.
      ip: null,
      metadata: { checkIns: 3, channels: ["android"] },
    });
  });

  it("rejects Pub/Sub requests without a valid Google OIDC token", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
    });

    const { service } = makeAndroid();
    const body = pushBody({ name: deviceName }, "ENROLLMENT");

    const missing = await runTest(
      Effect.flip(
        handleAndroidPubSub({
          db,
          config,
          origin: "https://mattrax.test",
          body,
        }).pipe(
          Effect.provideService(AndroidManagement, service),
          Effect.provide(makeVerifierLayer()),
        ),
      ),
    );

    expect(deliveryError(missing).kind).toBe("unauthorized");

    const wrongAudienceToken = await sign({ aud: "https://other.test/pubsub" });

    const wrongAudience = await runTest(
      Effect.flip(
        handleAndroidPubSub({
          db,
          config,
          origin: "https://mattrax.test",
          authorization: `Bearer ${wrongAudienceToken}`,
          body,
        }).pipe(
          Effect.provideService(AndroidManagement, service),
          Effect.provide(makeVerifierLayer()),
        ),
      ),
    );

    expect(deliveryError(wrongAudience).kind).toBe("unauthorized");

    const wrongIssuerToken = await sign({ iss: "https://evil.test" });

    const wrongIssuer = await runTest(
      Effect.flip(
        handleAndroidPubSub({
          db,
          config,
          origin: "https://mattrax.test",
          authorization: `Bearer ${wrongIssuerToken}`,
          body,
        }).pipe(
          Effect.provideService(AndroidManagement, service),
          Effect.provide(makeVerifierLayer()),
        ),
      ),
    );

    expect(deliveryError(wrongIssuer).kind).toBe("unauthorized");

    const validToken = await sign();
    const [header, payload, signature] = validToken.split(".");
    const tampered = `${header}.${payload}.${signature.slice(0, -2)}AA`;

    const badSignature = await runTest(
      Effect.flip(
        handleAndroidPubSub({
          db,
          config,
          origin: "https://mattrax.test",
          authorization: `Bearer ${tampered}`,
          body,
        }).pipe(
          Effect.provideService(AndroidManagement, service),
          Effect.provide(makeVerifierLayer()),
        ),
      ),
    );

    expect(deliveryError(badSignature).kind).toBe("unauthorized");
    expect(db.store.device).toHaveLength(0);
  });

  it("ignores notifications that name another enterprise", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
    });

    const { service } = makeAndroid();
    const token = await sign();

    const foreign = {
      name: "enterprises/LC999/devices/device-9",
      state: "ACTIVE",
    };

    const result = await provideAndroid(
      handleAndroidPubSub({
        db,
        config,
        authSecret: "test-secret",
        origin: "https://mattrax.test",
        authorization: `Bearer ${token}`,
        body: pushBody(foreign, "ENROLLMENT"),
      }),
      service,
    );

    expect(result.status).toBe("ignored");
    expect(db.store.device).toHaveLength(0);
  });

  it("compiles and pushes the effective Android policy idempotently", async () => {
    const db = makeDb({
      organization: [
        organizationRow(organizationId, "Acme"),
        organizationRow(otherOrganizationId, "Other"),
      ],
      android_enterprise: [activeEnterpriseRow()],
      device: [
        androidDeviceRow(),
        { ...androidDeviceRow(), id: "other-device", organizationId: otherOrganizationId },
      ],
      policy: [
        {
          id: "policy-1",
          organizationId,
          name: "Android baseline",
          notes: null,
          priority: 10,
          createdAt: new Date("2026-01-01T00:00:00Z"),
          updatedAt: new Date("2026-01-02T00:00:00Z"),
        },
      ],
      configuration: [
        {
          policyId: "policy-1",
          kind: "mttx.android.policy.designer",
          data: {
            policy: {
              cameraDisabled: true,
              applications: [{ packageName: "com.example.app", installType: "FORCE_INSTALLED" }],
            },
            draft: { name: "Android baseline" },
          },
          hash: "hash-1",
        },
      ],
      device_policy: [{ deviceId: "device-1", policyId: "policy-1", mode: "include" }],
    });

    const { service, calls } = makeAndroid();

    const first = await provideAndroid(
      syncAndroidPoliciesForTenant({ db, config, organizationId }),
      service,
    );

    expect(first).toEqual({ devices: 1, updated: 1, skipped: 0, failed: 0 });
    expect(calls.policies).toHaveLength(1);
    expect(calls.policies[0].policy).toEqual({
      applications: [{ packageName: "com.example.app", installType: "FORCE_INSTALLED" }],
      cameraDisabled: true,
      statusReportingSettings: {
        softwareInfoEnabled: true,
        applicationReportsEnabled: true,
        memoryInfoEnabled: true,
        networkInfoEnabled: true,
      },
    });
    expect(calls.devices).toEqual([{ deviceName, policyName: calls.policies[0].policyId }]);
    expect(db.store.android_device![0]).toMatchObject({
      deviceId: "device-1",
      policyId: calls.policies[0].policyId,
    });

    const second = await provideAndroid(
      syncAndroidPoliciesForTenant({ db, config, organizationId }),
      service,
    );

    expect(second).toEqual({ devices: 1, updated: 0, skipped: 1, failed: 0 });
    expect(calls.policies).toHaveLength(1);
  });

  it("does not push policy to a device that has already been retired", async () => {
    const retired = {
      ...androidDeviceRow(),
      id: "device-2",
      status: "unenrolled" as const,
      name: "Retired Pixel",
      dmIdentifier: "enterprises/enterprise-1/devices/device-2",
    };

    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: [androidDeviceRow(), retired],
    });

    const { service, calls } = makeAndroid();

    const result = await provideAndroid(
      syncAndroidPoliciesForTenant({ db, config, organizationId }),
      service,
    );

    expect(result).toEqual({ devices: 1, updated: 1, skipped: 0, failed: 0 });
    expect(calls.devices).toEqual([{ deviceName, policyName: calls.policies[0].policyId }]);
  });

  it("adds assigned Managed Google Play apps and removes unassigned ones", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: [androidDeviceRow()],
      policy: [
        {
          id: "policy-1",
          organizationId,
          name: "Android baseline",
          notes: null,
          priority: 10,
          createdAt: new Date("2026-01-01T00:00:00Z"),
          updatedAt: new Date("2026-01-02T00:00:00Z"),
        },
      ],
      configuration: [
        {
          policyId: "policy-1",
          kind: "mttx.android.policy.designer",
          data: {
            policy: {
              applications: [{ packageName: "com.microsoft.teams", installType: "AVAILABLE" }],
            },
          },
          hash: "hash-1",
        },
      ],
      device_policy: [{ deviceId: "device-1", policyId: "policy-1", mode: "include" }],
      application: [
        {
          id: "app-1",
          organizationId,
          name: "Gmail",
          platform: "android",
          bundleId: "com.google.android.gm",
        },
        {
          id: "app-2",
          organizationId,
          name: "Teams",
          platform: "android",
          bundleId: "com.microsoft.teams",
        },
        {
          id: "app-3",
          organizationId,
          name: "Apple only",
          platform: "apple",
          bundleId: "com.example.ios",
        },
      ],
      application_device: [
        { deviceId: "device-1", applicationId: "app-1" },
        { deviceId: "device-1", applicationId: "app-3" },
      ],
      application_group: [{ groupId: "group-1", applicationId: "app-2" }],
      group_device: [{ groupId: "group-1", deviceId: "device-1" }],
    });

    const { service, calls } = makeAndroid();

    await provideAndroid(syncAndroidPoliciesForTenant({ db, config, organizationId }), service);

    expect(calls.policies[0].policy.applications).toEqual([
      // The explicit policy fragment keeps its install type.
      { packageName: "com.microsoft.teams", installType: "AVAILABLE" },
      // The direct assignment is added as a required install. The Apple entry
      // in the same catalogue never reaches a Google policy.
      {
        packageName: "com.google.android.gm",
        installType: "FORCE_INSTALLED",
        autoUpdateMode: "AUTO_UPDATE_DEFAULT",
      },
    ]);

    // Unassigning the app removes it from the compiled policy, which is how
    // Google is told to uninstall it.
    db.store.application_device = [];

    await provideAndroid(syncAndroidPoliciesForTenant({ db, config, organizationId }), service);

    expect(calls.policies[1].policy.applications).toEqual([
      { packageName: "com.microsoft.teams", installType: "AVAILABLE" },
    ]);
  });

  it("compiles in-scope restricted software as installType BLOCKED", async () => {
    const now = new Date("2026-01-01T00:00:00Z");

    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: [androidDeviceRow()],
      policy: [
        {
          id: "policy-1",
          organizationId,
          name: "Android baseline",
          notes: null,
          priority: 10,
          createdAt: now,
          updatedAt: now,
        },
      ],
      configuration: [
        {
          policyId: "policy-1",
          kind: "mttx.android.policy.designer",
          data: {
            policy: {
              applications: [{ packageName: "com.example.banned", installType: "FORCE_INSTALLED" }],
            },
          },
          hash: "hash-1",
        },
      ],
      device_policy: [{ deviceId: "device-1", policyId: "policy-1", mode: "include" }],
      restricted_software: [
        {
          id: "rule-1",
          organizationId,
          name: "Block Banned",
          platform: "android",
          matchType: "android-package",
          matchValue: "com.example.banned",
          matchKey: "com.example.banned",
          action: "block-install",
          message: null,
          notificationEmails: [],
          enabled: true,
          createdByAccountId: null,
          createdAt: now,
          updatedAt: now,
        },
        {
          id: "rule-2",
          organizationId,
          name: "Unscoped",
          platform: "android",
          matchType: "android-package",
          matchValue: "com.example.unscoped",
          matchKey: "com.example.unscoped",
          action: "block-install",
          message: null,
          notificationEmails: [],
          enabled: true,
          createdByAccountId: null,
          createdAt: now,
          updatedAt: now,
        },
      ],
      restricted_software_assignment: [
        {
          restrictedSoftwareId: "rule-1",
          organizationId,
          targetType: "device",
          targetId: "device-1",
          mode: "include",
          createdAt: now,
        },
        {
          restrictedSoftwareId: "rule-2",
          organizationId,
          targetType: "group",
          targetId: "group-without-members",
          mode: "include",
          createdAt: now,
        },
      ],
    });

    const { service, calls } = makeAndroid();

    await provideAndroid(syncAndroidPoliciesForTenant({ db, config, organizationId }), service);

    expect(calls.policies[0].policy.applications).toEqual([
      { packageName: "com.example.banned", installType: "BLOCKED" },
    ]);
  });

  it("does not compile a restricted rule from another tenant", async () => {
    const now = new Date("2026-01-01T00:00:00Z");

    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: [androidDeviceRow()],
      restricted_software: [
        {
          id: "rule-foreign",
          organizationId: otherOrganizationId,
          name: "Foreign",
          platform: "android",
          matchType: "android-package",
          matchValue: "com.example.banned",
          matchKey: "com.example.banned",
          action: "block-install",
          message: null,
          notificationEmails: [],
          enabled: true,
          createdByAccountId: null,
          createdAt: now,
          updatedAt: now,
        },
      ],
      restricted_software_assignment: [
        {
          restrictedSoftwareId: "rule-foreign",
          organizationId: otherOrganizationId,
          targetType: "device",
          targetId: "device-1",
          mode: "include",
          createdAt: now,
        },
      ],
    });

    const { service, calls } = makeAndroid();

    await provideAndroid(syncAndroidPoliciesForTenant({ db, config, organizationId }), service);

    expect(calls.policies[0].policy.applications ?? []).toEqual([]);
  });

  it("resolves group-scoped Android rules from the tenant membership snapshot", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: androidDevices(2),
      restricted_software: [androidRestrictedRule()],
      restricted_software_assignment: [
        {
          restrictedSoftwareId: "rule-1",
          organizationId,
          targetType: "group",
          targetId: "group-1",
          mode: "include",
          createdAt: new Date("2026-01-01T00:00:00Z"),
        },
      ],
      group_device: [{ groupId: "group-1", deviceId: "device-1" }],
    });
    const { service, calls } = makeAndroid();

    await provideAndroid(syncAndroidPoliciesForTenant({ db, config, organizationId }), service);

    expect(calls.policies[0].policy.applications).toContainEqual({
      packageName: "com.example.banned",
      installType: "BLOCKED",
    });
    expect(calls.policies[1].policy.applications ?? []).toEqual([]);
  });

  it("bounds restricted-software queries when no Android rules apply", async () => {
    const sync = async (deviceCount: number) => {
      const db = makeDb({
        organization: [organizationRow(organizationId, "Acme")],
        android_enterprise: [activeEnterpriseRow()],
        device: androidDevices(deviceCount),
      });
      const queries = recordQueries(db);
      const { service } = makeAndroid();
      const result = await provideAndroid(
        syncAndroidPoliciesForTenant({ db, config, organizationId }),
        service,
      );
      const featureQueries = queries.filter((query) =>
        query.table.startsWith("restricted_software"),
      );

      return { result, featureQueries };
    };

    const single = await sync(1);
    const many = await sync(6);

    expect(single.result).toEqual({ devices: 1, updated: 1, skipped: 0, failed: 0 });
    expect(many.result).toEqual({ devices: 6, updated: 6, skipped: 0, failed: 0 });
    expect(single.featureQueries).toEqual([{ operation: "select", table: "restricted_software" }]);
    expect(many.featureQueries).toEqual(single.featureQueries);
  });

  it("skips violation queries when enabled Android rules apply to no devices", async () => {
    const sync = async (deviceCount: number) => {
      const db = makeDb({
        organization: [organizationRow(organizationId, "Acme")],
        android_enterprise: [activeEnterpriseRow()],
        device: androidDevices(deviceCount),
        restricted_software: [androidRestrictedRule()],
        restricted_software_assignment: [
          {
            restrictedSoftwareId: "rule-1",
            organizationId,
            targetType: "device",
            targetId: "missing-device",
            mode: "include",
            createdAt: new Date("2026-01-01T00:00:00Z"),
          },
        ],
      });
      const queries = recordQueries(db);
      const { service } = makeAndroid();
      const result = await provideAndroid(
        syncAndroidPoliciesForTenant({ db, config, organizationId }),
        service,
      );
      const featureQueries = queries.filter((query) =>
        query.table.startsWith("restricted_software"),
      );

      return { result, featureQueries };
    };

    const single = await sync(1);
    const many = await sync(6);

    expect(single.result).toEqual({ devices: 1, updated: 1, skipped: 0, failed: 0 });
    expect(many.result).toEqual({ devices: 6, updated: 6, skipped: 0, failed: 0 });
    expect(single.featureQueries).toEqual([
      { operation: "select", table: "restricted_software" },
      { operation: "select", table: "restricted_software_assignment" },
    ]);
    expect(many.featureQueries).toEqual(single.featureQueries);
  });

  it("loads Android rules once and batches the empty violation lookup across devices", async () => {
    const devices = androidDevices(3);
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: devices,
      restricted_software: [androidRestrictedRule()],
      restricted_software_assignment: devices.map((device) => ({
        restrictedSoftwareId: "rule-1",
        organizationId,
        targetType: "device",
        targetId: device.id,
        mode: "include",
        createdAt: new Date("2026-01-01T00:00:00Z"),
      })),
    });
    const queries = recordQueries(db);
    const { service, calls } = makeAndroid();

    const result = await provideAndroid(
      syncAndroidPoliciesForTenant({ db, config, organizationId }),
      service,
    );

    expect(result).toEqual({ devices: 3, updated: 3, skipped: 0, failed: 0 });
    expect(calls.policies).toHaveLength(3);
    for (const policy of calls.policies)
      expect(policy.policy.applications).toContainEqual({
        packageName: "com.example.banned",
        installType: "BLOCKED",
      });
    expect(queries.filter((query) => query.table.startsWith("restricted_software"))).toEqual([
      { operation: "select", table: "restricted_software" },
      { operation: "select", table: "restricted_software_assignment" },
      { operation: "select", table: "restricted_software_violation" },
    ]);
  });

  it("issues an enrollment token only while the enterprise is active", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
    });

    const { service } = makeAndroid();

    const token = await provideAndroid(
      createAndroidEnrollmentToken({ db, config, organizationId }),
      service,
    );

    expect(token).toEqual({
      value: "TOKEN-VALUE",
      qrCode: "QR-JSON",
      policyName: `${enterpriseName}/policies/${DEFAULT_ANDROID_POLICY_ID}`,
      expiresAt: "2026-11-12T00:00:00Z",
    });

    const disabled = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [{ ...activeEnterpriseRow(), status: "disabled" }],
    });

    const error = await runTest(
      Effect.flip(
        createAndroidEnrollmentToken({ db: disabled, config, organizationId }).pipe(
          Effect.provideService(AndroidManagement, service),
        ),
      ),
    );

    expect(error.kind).toBe("conflict");
  });

  it("records erase and restart commands through the AMAPI client", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: [androidDeviceRow()],
    });

    const { service, calls } = makeAndroid();

    const wipe = await provideAndroid(
      issueAndroidCommand({
        db,
        config,
        organizationId,
        device: { id: "device-1", dmIdentifier: deviceName },
        action: "wipe",
      }),
      service,
    );

    expect(wipe?.operationName).toContain("/operations/op-1");
    expect(calls.commands[0]).toMatchObject({ deviceName, type: "WIPE" });
    expect(db.store.device_command![0]).toMatchObject({
      organizationId,
      deviceId: "device-1",
      requestType: "AndroidWipe",
      status: "sent",
    });

    const restart = await provideAndroid(
      issueAndroidCommand({
        db,
        config,
        organizationId,
        device: { id: "device-1", dmIdentifier: deviceName },
        action: "restart",
      }),
      service,
    );

    expect(restart?.operationName).toBeDefined();
    expect(calls.commands[1]).toMatchObject({ deviceName, type: "REBOOT" });
  });

  it("does not leak another tenant's enterprise when completing signup", async () => {
    const db = makeDb({
      organization: [
        organizationRow(organizationId, "Acme"),
        organizationRow(otherOrganizationId, "Other"),
      ],
      android_enterprise: [],
    });

    const { service, calls } = makeAndroid();
    await provideAndroid(
      createAndroidSignup({
        db,
        config,
        origin: "https://mattrax.test",
        authSecret: "test-secret",
        organization: { id: organizationId, name: "Acme" },
      }),
      service,
    );
    const state = new URL(calls.signupUrls[0].callbackUrl).searchParams.get("state")!;

    await provideAndroid(
      completeAndroidSignup({
        db,
        config,
        authSecret: "test-secret",
        state,
        enterpriseToken: "enterprise-token-1",
      }),
      service,
    );
    expect(db.store.android_enterprise).toHaveLength(1);
    expect(db.store.android_enterprise![0]!.organizationId).toBe(organizationId);
    expect(db.store.android_enterprise![0]!.organizationId).not.toBe(otherOrganizationId);
  });

  it("surfaces Google failures without leaking credentials", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [],
    });

    const { service } = makeAndroid({
      createSignupUrl: () =>
        Effect.fail(
          new GoogleApiError({ message: `permission denied for ${serviceAccountEmail}` }),
        ),
    });

    const error = await runTest(
      Effect.flip(
        createAndroidSignup({
          db,
          config,
          origin: "https://mattrax.test",
          authSecret: "test-secret",
          organization: { id: organizationId, name: "Acme" },
        }).pipe(Effect.provideService(AndroidManagement, service)),
      ),
    );

    expect(error).toBeInstanceOf(AndroidDeliveryError);
    expect(error.kind).toBe("upstream");
    expect(error.message).not.toContain(serviceAccountEmail);
    expect(error.message).toContain("[email]");
  });
});

describe("Android remote actions", () => {
  const device = { id: "device-1", dmIdentifier: deviceName };

  const activeCommandRow = (
    overrides: {
      id?: string;
      status?: string;
      requestType?: string;
      payload?: { type: string; operationName: string };
    } = {},
  ) => ({
    id: "command-1",
    organizationId,
    deviceId: "device-1",
    requestType: "AndroidResetPassword",
    payload: {
      type: "RESET_PASSWORD",
      operationName: `${deviceName}/operations/op-1`,
    },
    status: "sent",
    dedupeKey: "dedupe-1",
    expiresAt: null,
    resultStatus: null,
    resultDetail: null,
    createdAt: new Date("2026-01-01T00:00:00Z"),
    updatedAt: new Date("2026-01-01T00:00:00Z"),
    ...overrides,
  });

  const androidMappingRow = () => ({
    deviceId: "device-1",
    organizationId,
    enterpriseName,
    deviceName,
    policyId: null,
    policyHash: null,
    state: "ACTIVE",
    managementMode: "DEVICE_OWNER",
    ownership: "COMPANY_OWNED",
    apiLevel: 34,
    securityPatchLevel: null,
    appliedPolicyName: null,
    appliedPolicyVersion: null,
    enrollmentTokenName: null,
    disabledReason: null,
    networkOperator: null,
    totalRam: null,
    lastError: null,
    lastSyncedAt: null,
    createdAt: new Date("2026-01-01T00:00:00Z"),
    updatedAt: new Date("2026-01-01T00:00:00Z"),
  });

  it("maps every supported action onto an AMAPI command", () => {
    expect(androidCommandForAction("wipe")).toEqual({
      type: "WIPE",
      requestType: "AndroidWipe",
    });
    expect(androidCommandForAction("restart")).toEqual({
      type: "REBOOT",
      requestType: "AndroidReboot",
    });
    expect(androidCommandForAction("lock")).toEqual({
      type: "LOCK",
      requestType: "AndroidLock",
    });
    expect(androidCommandForAction("start-lost-mode")).toEqual({
      type: "START_LOST_MODE",
      requestType: "AndroidStartLostMode",
    });
    expect(androidCommandForAction("stop-lost-mode")).toEqual({
      type: "STOP_LOST_MODE",
      requestType: "AndroidStopLostMode",
    });
    expect(androidCommandForAction("reset-password")).toEqual({
      type: "RESET_PASSWORD",
      requestType: "AndroidResetPassword",
    });
    expect(androidCommandForAction("clear-app-data")).toEqual({
      type: "CLEAR_APP_DATA",
      requestType: "AndroidClearAppData",
    });
    expect(androidCommandForAction("request-device-info")).toEqual({
      type: "REQUEST_DEVICE_INFO",
      requestType: "AndroidRequestDeviceInfo",
    });
    expect(androidCommandForAction("relinquish-ownership")).toEqual({
      type: "RELINQUISH_OWNERSHIP",
      requestType: "AndroidRelinquishOwnership",
    });

    // Sync is a policy push, not a command, and unsupported/platform-specific
    // actions must not reach Google as an empty command.
    expect(androidCommandForAction("sync")).toBeNull();
    expect(androidCommandForAction("shutdown")).toBeNull();
    expect(androidCommandForAction("clear-passcode")).toBeNull();
  });

  it("sends lost mode, device info and managed app data parameters", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: [androidDeviceRow()],
      policy: [
        {
          id: "policy-1",
          organizationId,
          name: "Android baseline",
          notes: null,
          priority: 10,
          createdAt: new Date("2026-01-01T00:00:00Z"),
          updatedAt: new Date("2026-01-02T00:00:00Z"),
        },
      ],
      configuration: [
        {
          policyId: "policy-1",
          kind: "mttx.android.policy.designer",
          data: {
            policy: {
              applications: [
                { packageName: "com.example.browser", installType: "FORCE_INSTALLED" },
                { packageName: "com.example.blocked", installType: "BLOCKED" },
              ],
            },
          },
          hash: "hash-1",
        },
      ],
      device_policy: [{ deviceId: "device-1", policyId: "policy-1", mode: "include" }],
      application: [
        {
          id: "app-1",
          organizationId,
          name: "Mail",
          platform: "android",
          bundleId: "com.example.mail",
          source: "store",
          createdAt: new Date("2026-01-01T00:00:00Z"),
          updatedAt: new Date("2026-01-01T00:00:00Z"),
        },
        {
          id: "app-2",
          organizationId,
          name: "Chat",
          platform: "android",
          bundleId: "com.example.chat",
          source: "store",
          createdAt: new Date("2026-01-01T00:00:00Z"),
          updatedAt: new Date("2026-01-01T00:00:00Z"),
        },
      ],
      application_device: [
        { deviceId: "device-1", applicationId: "app-1" },
        { deviceId: "device-1", applicationId: "app-2" },
      ],
    });

    const { service, calls } = makeAndroid();

    await provideAndroid(
      issueAndroidCommand({
        db,
        config,
        organizationId,
        device,
        action: "start-lost-mode",
      }),
      service,
    );
    expect(calls.commands[0]).toMatchObject({
      deviceName,
      type: "START_LOST_MODE",
      startLostModeParams: {
        lostMessage: {
          defaultMessage:
            "This device has been reported lost. Please return it to your organisation.",
        },
      },
    });

    await provideAndroid(
      issueAndroidCommand({
        db,
        config,
        organizationId,
        device,
        action: "stop-lost-mode",
      }),
      service,
    );
    expect(calls.commands[1]).toMatchObject({
      deviceName,
      type: "STOP_LOST_MODE",
      stopLostModeParams: {},
    });

    await provideAndroid(
      issueAndroidCommand({
        db,
        config,
        organizationId,
        device,
        action: "request-device-info",
      }),
      service,
    );
    expect(calls.commands[2]).toMatchObject({
      deviceName,
      type: "REQUEST_DEVICE_INFO",
      requestDeviceInfoParams: { deviceInfo: "EID" },
    });

    await provideAndroid(
      issueAndroidCommand({
        db,
        config,
        organizationId,
        device,
        action: "clear-app-data",
      }),
      service,
    );
    expect(calls.commands[3]).toMatchObject({
      deviceName,
      type: "CLEAR_APP_DATA",
      clearAppsDataParams: {
        packageNames: expect.arrayContaining([
          "com.example.browser",
          "com.example.mail",
          "com.example.chat",
        ]),
      },
    });
    // A blocked package is in the policy but was never installed.
    expect(calls.commands[3].clearAppsDataParams?.packageNames).not.toContain(
      "com.example.blocked",
    );
  });

  it("rejects clearing app data when no managed app is assigned", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: [androidDeviceRow()],
    });

    const { service, calls } = makeAndroid();

    const error = await runTest(
      Effect.flip(
        issueAndroidCommand({
          db,
          config,
          organizationId,
          device,
          action: "clear-app-data",
        }).pipe(Effect.provideService(AndroidManagement, service)),
      ),
    );

    expect(error).toBeInstanceOf(AndroidDeliveryError);
    expect(error.kind).toBe("invalid_payload");
    expect(calls.commands).toHaveLength(0);
    expect(db.store.device_command ?? []).toHaveLength(0);
  });

  it("generates a temporary password without persisting or returning it", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: [androidDeviceRow()],
    });

    const { service, calls } = makeAndroid();

    const result = await provideAndroid(
      issueAndroidCommand({
        db,
        config,
        organizationId,
        device,
        action: "reset-password",
      }),
      service,
    );

    const sent = calls.commands[0];

    expect(sent).toMatchObject({ deviceName, type: "RESET_PASSWORD" });
    expect(sent.resetPasswordFlags).toEqual(["REQUIRE_ENTRY", "LOCK_NOW"]);
    expect(sent.newPassword).toMatch(/^[A-Za-z0-9]{16}$/);
    expect(sent.newPassword).toMatch(/[A-Z]/);
    expect(sent.newPassword).toMatch(/[a-z]/);
    expect(sent.newPassword).toMatch(/[0-9]/);
    expect(result).toEqual({
      operationName: expect.stringContaining("op-1"),
      commandId: expect.stringMatching(
        /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/,
      ),
    });
    expect(JSON.stringify(result)).not.toContain(sent.newPassword!);
    expect(JSON.stringify(db.store.device_command![0])).not.toContain(sent.newPassword!);
  });

  it("de-duplicates a repeated command instead of issuing it twice", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: [androidDeviceRow()],
    });

    const { service, calls } = makeAndroid();

    const first = await provideAndroid(
      issueAndroidCommand({
        db,
        config,
        organizationId,
        device,
        action: "request-device-info",
      }),
      service,
    );

    const second = await provideAndroid(
      issueAndroidCommand({
        db,
        config,
        organizationId,
        device,
        action: "request-device-info",
      }),
      service,
    );

    expect(second).toEqual(first);
    expect(calls.commands).toHaveLength(1);
    expect(db.store.device_command).toHaveLength(1);
  });

  it("retires a device by deleting its Google resource and cancelling commands", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: [androidDeviceRow()],
      android_device: [androidMappingRow()],
      device_command: [activeCommandRow(), activeCommandRow({ id: "command-2", status: "queued" })],
    });

    const { service, calls } = makeAndroid();

    const result = await provideAndroid(
      unenrollAndroidDevice({ db, config, organizationId, device }),
      service,
    );

    expect(result).toEqual({ deviceId: "device-1" });
    expect(calls.deleted).toEqual([deviceName]);
    expect(db.store.device![0]).toMatchObject({ status: "unenrolled" });
    expect(db.store.android_device![0]).toMatchObject({ state: "DELETED" });
    expect(db.store.device_command).toMatchObject([
      { status: "cancelled", dedupeKey: null, resultStatus: "Reconciled" },
      { status: "cancelled", dedupeKey: null, resultStatus: "Reconciled" },
    ]);
  });

  it("treats an already-deleted Google device as a successful unenroll", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: [androidDeviceRow()],
    });

    const { service } = makeAndroid({
      deleteDevice: () => Effect.fail(new GoogleApiError({ message: "not found", status: 404 })),
    });

    await expect(
      provideAndroid(unenrollAndroidDevice({ db, config, organizationId, device }), service),
    ).resolves.toEqual({ deviceId: "device-1" });
    expect(db.store.device![0]).toMatchObject({ status: "unenrolled" });
  });

  it("refuses to unenroll a device linked to another enterprise", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: [androidDeviceRow()],
    });

    const { service, calls } = makeAndroid();

    const error = await runTest(
      Effect.flip(
        unenrollAndroidDevice({
          db,
          config,
          organizationId,
          device: { id: "device-1", dmIdentifier: "enterprises/LC999/devices/device-9" },
        }).pipe(Effect.provideService(AndroidManagement, service)),
      ),
    );

    expect(error.kind).toBe("invalid_payload");
    expect(calls.deleted).toEqual([]);
  });

  it("reconciles the matching Android command from a COMMAND Pub/Sub notification", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: [androidDeviceRow()],
      android_device: [androidMappingRow()],
      device_command: [
        activeCommandRow(),
        activeCommandRow({
          id: "command-2",
          requestType: "AndroidLock",
          payload: { type: "LOCK", operationName: `${deviceName}/operations/op-2` },
        }),
      ],
    });

    const { service } = makeAndroid();
    const token = await sign();

    const completed = await provideAndroid(
      handleAndroidPubSub({
        db,
        config,
        authSecret: "test-secret",
        origin: "https://mattrax.test",
        authorization: `Bearer ${token}`,
        body: pushBody(
          {
            name: `${deviceName}/operations/op-1`,
            metadata: { deviceName },
            done: true,
          },
          "COMMAND",
          "command-message-1",
        ),
      }),
      service,
    );

    expect(completed.status).toBe("ok");
    expect(db.store.device_command![0]).toMatchObject({
      status: "succeeded",
      resultStatus: "COMPLETED",
      dedupeKey: null,
    });
    // The other in-flight command keeps waiting for its own operation.
    expect(db.store.device_command![1]).toMatchObject({ status: "sent" });

    const failed = await provideAndroid(
      handleAndroidPubSub({
        db,
        config,
        authSecret: "test-secret",
        origin: "https://mattrax.test",
        authorization: `Bearer ${token}`,
        body: pushBody(
          {
            name: `${deviceName}/operations/op-2`,
            metadata: { deviceName },
            error: { code: 3, message: "The device rejected the command." },
          },
          "COMMAND",
          "command-message-2",
        ),
      }),
      service,
    );

    expect(failed.status).toBe("ok");
    expect(db.store.device_command![1]).toMatchObject({
      status: "failed",
      resultStatus: "FAILED",
      dedupeKey: null,
    });
    expect(db.store.device_command![1]!.resultDetail).toContain("rejected");
    expect(db.store.audit_log!.map((entry: any) => entry.action)).toContain(
      "device.command_failed",
    );
  });

  it("stores the requested device information on the reconciled command", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: [androidDeviceRow()],
      android_device: [androidMappingRow()],
      device_command: [
        activeCommandRow({
          id: "command-1",
          requestType: "AndroidRequestDeviceInfo",
          payload: {
            type: "REQUEST_DEVICE_INFO",
            operationName: `${deviceName}/operations/op-eid`,
          },
        }),
      ],
    });

    const { service } = makeAndroid();
    const token = await sign();

    await provideAndroid(
      handleAndroidPubSub({
        db,
        config,
        authSecret: "test-secret",
        origin: "https://mattrax.test",
        authorization: `Bearer ${token}`,
        body: pushBody(
          {
            name: `${deviceName}/operations/op-eid`,
            metadata: {
              deviceName,
              requestDeviceInfoStatus: {
                status: "SUCCESS",
                eidInfo: { eid: { eidValue: "89049032005008882600000000000001" } },
              },
            },
            done: true,
          },
          "COMMAND",
          "command-message-eid",
        ),
      }),
      service,
    );

    expect(db.store.device_command![0]).toMatchObject({
      status: "succeeded",
      resultStatus: "COMPLETED",
    });
    expect(db.store.device_command![0]!.resultDetail).toContain("89049032005008882600000000000001");
  });
});

describe("Android device inventory", () => {
  const statusReportTime = "2026-11-11T00:05:00Z";

  const fullResource = {
    name: deviceName,
    enterpriseName,
    state: "ACTIVE",
    managementMode: "DEVICE_OWNER",
    ownership: "COMPANY_OWNED",
    apiLevel: 34,
    appliedPolicyName: `${enterpriseName}/policies/mattrax-abc123`,
    appliedPolicyVersion: "7",
    enrollmentTokenName: `${enterpriseName}/enrollmentTokens/t1`,
    disabledReason: { localizedMessage: "Contact IT" },
    hardwareInfo: {
      brand: "google",
      hardware: "husky",
      manufacturer: "Google",
      model: "Pixel 8 Pro",
      serialNumber: "SER-1",
    },
    softwareInfo: {
      androidVersion: "14",
      androidBuildNumber: "UQ1A.240205.004",
      securityPatchLevel: "2024-02-05",
    },
    memoryInfo: { totalRam: "12345678901", totalInternalStorage: "128000000000" },
    networkInfo: { networkOperatorName: "Vodafone" },
    applicationReports: [
      {
        packageName: "com.example.work",
        displayName: "Work App",
        versionName: "3.2.1",
        state: "INSTALLED",
      },
      {
        packageName: "com.example.gone",
        displayName: "Gone",
        versionName: "1.0.0",
        state: "REMOVED",
      },
    ],
    enrollmentTime: "2026-11-10T00:00:00Z",
    lastStatusReportTime: statusReportTime,
  };

  it("parses the whole device resource", () => {
    const resource = parseAndroidDeviceResource(fullResource, enterpriseName);

    expect(resource).toMatchObject({
      name: deviceName,
      state: "ACTIVE",
      managementMode: "DEVICE_OWNER",
      ownership: "COMPANY_OWNED",
      apiLevel: 34,
      appliedPolicyName: `${enterpriseName}/policies/mattrax-abc123`,
      appliedPolicyVersion: "7",
      enrollmentTokenName: `${enterpriseName}/enrollmentTokens/t1`,
      disabledReason: "Contact IT",
      hardwareName: "husky",
      model: "Pixel 8 Pro",
      manufacturer: "Google",
      serial: "SER-1",
      osVersion: "14",
      buildNumber: "UQ1A.240205.004",
      securityPatchLevel: "2024-02-05",
      networkOperator: "Vodafone",
      totalRam: 12345678901,
      totalInternalStorage: 128000000000,
      hasInventory: true,
    });
    expect(resource!.lastSeenAt.toISOString()).toBe("2026-11-11T00:05:00.000Z");
    // Removed packages are not installed, so they are not inventoried.
    expect(resource!.applications).toEqual([
      { bundleId: "com.example.work", name: "Work App", version: "3.2.1" },
    ]);
  });

  it("reports a partial resource without inventory", () => {
    const resource = parseAndroidDeviceResource(
      { name: deviceName, state: "ACTIVE", lastStatusReportTime: statusReportTime },
      enterpriseName,
    );

    expect(resource).toMatchObject({ name: deviceName, state: "ACTIVE", hasInventory: false });
    expect(resource!.model).toBeUndefined();
    expect(resource!.applications).toBeUndefined();
  });

  it("never blanks a known value with a partial notification", () => {
    const full = parseAndroidDeviceResource(fullResource, enterpriseName)!;
    const at = new Date("2026-11-11T00:05:00.000Z");

    const first = mergeAndroidDevice({
      resource: full,
      serial: "SER-1",
      status: "enrolled",
      now: at,
    });

    expect(first).toMatchObject({
      name: "Pixel 8 Pro",
      physicalName: "Pixel 8 Pro",
      model: "Pixel 8 Pro",
      modelIdentifier: "husky",
      osVersion: "14",
      osBuild: "UQ1A.240205.004",
      diskTotal: "128000000000",
      serial: "SER-1",
      inventoryUpdatedAt: at,
    });

    // The fixture is the complete `device` row shape this merge is written for;
    // `Object.assign` keeps its required columns while the patch overrides the
    // ones the merge produced.
    const existing = Object.assign(androidDeviceRow(), first) as AndroidDeviceRow;

    const partial = parseAndroidDeviceResource(
      { name: deviceName, state: "ACTIVE", lastStatusReportTime: statusReportTime },
      enterpriseName,
    )!;

    const merged = mergeAndroidDevice({
      existing,
      resource: partial,
      serial: null,
      status: "enrolled",
      now: new Date("2026-11-12T00:00:00.000Z"),
    });

    expect(merged).toMatchObject({
      name: "Pixel 8 Pro",
      model: "Pixel 8 Pro",
      modelIdentifier: "husky",
      serial: "SER-1",
      osVersion: "14",
      osBuild: "UQ1A.240205.004",
      diskTotal: "128000000000",
      // A report with no inventory must not move the inventory clock.
      inventoryUpdatedAt: at,
    });

    // Operator renames survive the next reported name.
    const renamed = { ...existing, name: "Warehouse scanner" };
    expect(
      mergeAndroidDevice({
        existing: renamed,
        resource: parseAndroidDeviceResource(
          { ...fullResource, hardwareInfo: { ...fullResource.hardwareInfo, model: "Pixel 9" } },
          enterpriseName,
        )!,
        serial: "SER-1",
        status: "enrolled",
        now: at,
      }),
    ).toMatchObject({ name: "Warehouse scanner", physicalName: "Pixel 9" });
  });

  it("merges the android_device columns without clearing them", () => {
    const full = parseAndroidDeviceResource(fullResource, enterpriseName)!;

    expect(mergeAndroidDeviceInfo(full)).toMatchObject({
      managementMode: "DEVICE_OWNER",
      ownership: "COMPANY_OWNED",
      apiLevel: 34,
      securityPatchLevel: "2024-02-05",
      appliedPolicyName: `${enterpriseName}/policies/mattrax-abc123`,
      enrollmentTokenName: `${enterpriseName}/enrollmentTokens/t1`,
      disabledReason: "Contact IT",
      networkOperator: "Vodafone",
      totalRam: 12345678901,
    });

    const partial = parseAndroidDeviceResource(
      { name: deviceName, state: "ACTIVE" },
      enterpriseName,
    )!;

    // Omitted fields are absent from the patch, so an update cannot null them.
    expect(mergeAndroidDeviceInfo(partial)).toEqual({ state: "ACTIVE" });
  });

  it("persists inventory and application reports across notifications", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
    });

    const { service } = makeAndroid();
    const token = await sign();

    const deliver = (body: Schema.Json, messageId: string) =>
      provideAndroid(
        handleAndroidPubSub({
          db,
          config,
          authSecret: "test-secret",
          origin: "https://mattrax.test",
          authorization: `Bearer ${token}`,
          body: pushBody(body, "STATUS_REPORT", messageId),
        }),
        service,
      );

    expect((await deliver(fullResource, "message-1")).status).toBe("ok");

    expect(db.store.device![0]).toMatchObject({
      proto: "android",
      status: "enrolled",
      name: "Pixel 8 Pro",
      physicalName: "Pixel 8 Pro",
      model: "Pixel 8 Pro",
      modelIdentifier: "husky",
      serial: "SER-1",
      osEdition: "Android",
      osVersion: "14",
      osBuild: "UQ1A.240205.004",
      diskTotal: "128000000000",
    });
    expect(db.store.device![0]!.inventoryUpdatedAt).toBeInstanceOf(Date);
    expect(db.store.device![0]!.applicationsUpdatedAt).toBeInstanceOf(Date);

    expect(db.store.android_device![0]).toMatchObject({
      managementMode: "DEVICE_OWNER",
      ownership: "COMPANY_OWNED",
      apiLevel: 34,
      securityPatchLevel: "2024-02-05",
      appliedPolicyName: `${enterpriseName}/policies/mattrax-abc123`,
      enrollmentTokenName: `${enterpriseName}/enrollmentTokens/t1`,
      state: "ACTIVE",
    });

    expect(db.store.device_application!.map((row: any) => row.bundleId)).toEqual([
      "com.example.work",
    ]);
    expect(db.store.device_application![0]).toMatchObject({
      name: "Work App",
      version: "3.2.1",
      organizationId,
      deviceId: db.store.device![0]!.id,
    });

    // A later status report that omits hardwareInfo must keep everything the
    // first report established.
    await deliver(
      { name: deviceName, state: "ACTIVE", lastStatusReportTime: "2026-11-12T00:00:00Z" },
      "message-2",
    );

    expect(db.store.device![0]).toMatchObject({
      name: "Pixel 8 Pro",
      model: "Pixel 8 Pro",
      serial: "SER-1",
      osVersion: "14",
      osBuild: "UQ1A.240205.004",
    });
    expect(db.store.android_device![0]).toMatchObject({ managementMode: "DEVICE_OWNER" });
    // The app inventory is untouched because the report carried none.
    expect(db.store.device_application).toHaveLength(1);

    // A newer full report replaces the application list.
    await deliver(
      {
        ...fullResource,
        lastStatusReportTime: "2026-11-13T00:00:00Z",
        applicationReports: [
          { packageName: "com.example.work", displayName: "Work App", versionName: "4.0.0" },
          { packageName: "com.example.mail", displayName: "Mail", versionName: "1.0.0" },
        ],
      },
      "message-3",
    );

    expect(
      db.store
        .device_application!.map((row: any) => row.bundleId)
        .sort((a: string, b: string) => a.localeCompare(b)),
    ).toEqual(["com.example.mail", "com.example.work"]);

    // Repeating the same list refreshes the report clock without duplicating
    // rows or rewriting the inventory.
    await deliver(
      {
        ...fullResource,
        lastStatusReportTime: "2026-11-14T00:00:00Z",
        applicationReports: [
          { packageName: "com.example.work", displayName: "Work App", versionName: "4.0.0" },
          { packageName: "com.example.mail", displayName: "Mail", versionName: "1.0.0" },
        ],
      },
      "message-4",
    );

    expect(db.store.device_application).toHaveLength(2);
  });

  it("keeps inventory reporting on in every compiled policy", () => {
    expect(withStatusReporting({ cameraDisabled: true })).toEqual({
      cameraDisabled: true,
      statusReportingSettings: {
        softwareInfoEnabled: true,
        applicationReportsEnabled: true,
        memoryInfoEnabled: true,
        networkInfoEnabled: true,
      },
    });

    // An explicit tenant value still wins.
    expect(
      withStatusReporting({
        statusReportingSettings: { applicationReportsEnabled: false },
      }),
    ).toEqual({
      statusReportingSettings: {
        applicationReportsEnabled: false,
        softwareInfoEnabled: true,
        memoryInfoEnabled: true,
        networkInfoEnabled: true,
      },
    });
  });
});

describe("Android provisioning modes", () => {
  it("sends the tenant's mode on every enrollment token", async () => {
    for (const [mode, allowPersonalUsage] of [
      ["work-profile", "PERSONAL_USAGE_ALLOWED"],
      ["fully-managed", "PERSONAL_USAGE_DISALLOWED"],
      ["dedicated", "PERSONAL_USAGE_DISALLOWED_USERLESS"],
    ] as const) {
      const db = makeDb({
        organization: [organizationRow(organizationId, "Acme")],
        android_enterprise: [{ ...activeEnterpriseRow(), provisioningMode: mode }],
      });

      const { service, calls } = makeAndroid({
        createEnrollmentToken: (input) => {
          calls.tokens.push({ ...input });

          return Effect.succeed({
            name: `${enterpriseName}/enrollmentTokens/t1`,
            value: "TOKEN-VALUE",
            qrCode: "QR-JSON",
            expirationTimestamp: "2026-11-12T00:00:00Z",
            policyName: `${enterpriseName}/policies/${DEFAULT_ANDROID_POLICY_ID}`,
          });
        },
      });

      const token = await provideAndroid(
        createAndroidEnrollmentToken({ db, config, organizationId }),
        service,
      );

      expect(token.provisioningMode).toBe(mode);
      expect(calls.tokens[0]).toMatchObject({ allowPersonalUsage, oneTimeOnly: true });
    }
  });

  it("records the mode used for tokens issued from now on", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
    });

    await runEffect(
      setAndroidProvisioningMode({
        db,
        config,
        organizationId,
        mode: "fully-managed",
      }),
    );

    expect(db.store.android_enterprise![0]).toMatchObject({ provisioningMode: "fully-managed" });

    const info = await runEffect(androidEnterpriseInfo(db, organizationId, config));

    expect(info.provisioningMode).toBe("fully-managed");
  });

  it("refuses a mode before the enterprise exists", async () => {
    const db = makeDb({ organization: [organizationRow(organizationId, "Acme")] });

    await expect(
      runEffect(setAndroidProvisioningMode({ db, config, organizationId, mode: "fully-managed" })),
    ).rejects.toBeInstanceOf(AndroidDeliveryError);
  });
});

describe("Android reconciliation", () => {
  /** A second Google device the tenant does not know about yet. */
  const secondDeviceName = `${enterpriseName}/devices/device-2`;

  it("pulls devices, retires missing ones and re-asserts notifications", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      // device-1 still exists in Google; device-gone was deleted there.
      device: [
        androidDeviceRow(),
        {
          ...androidDeviceRow(),
          id: "device-gone",
          name: "Old Pixel",
          dmIdentifier: `${enterpriseName}/devices/gone`,
        },
      ],
      android_device: [
        {
          deviceId: "device-1",
          organizationId,
          enterpriseName,
          deviceName,
          policyId: null,
          policyHash: null,
          state: "ACTIVE",
          updatedAt: new Date("2026-01-01T00:00:00Z"),
          createdAt: new Date("2026-01-01T00:00:00Z"),
        },
        {
          deviceId: "device-gone",
          organizationId,
          enterpriseName,
          deviceName: `${enterpriseName}/devices/gone`,
          policyId: "mattrax-stale",
          policyHash: "stale",
          state: "ACTIVE",
          updatedAt: new Date("2026-01-01T00:00:00Z"),
          createdAt: new Date("2026-01-01T00:00:00Z"),
        },
      ],
      android_pubsub_message: [],
    });

    const { service, calls } = makeAndroid({
      listDevices: () =>
        Effect.succeed({
          devices: [
            {
              name: deviceName,
              state: "ACTIVE",
              managementMode: "PROFILE_OWNER",
              ownership: "PERSONALLY_OWNED",
              hardwareInfo: { model: "Pixel 9", manufacturer: "Google" },
              softwareInfo: { androidVersion: "15" },
            },
            {
              name: secondDeviceName,
              state: "ACTIVE",
              managementMode: "DEVICE_OWNER",
              ownership: "COMPANY_OWNED",
              hardwareInfo: { model: "Pixel 8", manufacturer: "Google" },
              softwareInfo: { androidVersion: "14" },
            },
          ],
        }),
      // The enterprise was created before Mattrax asked for COMMAND events.
      getEnterprise: () =>
        Effect.succeed({ name: enterpriseName, enabledNotificationTypes: ["ENROLLMENT"] }),
      listPolicies: () =>
        Effect.succeed({
          policies: [
            { name: `${enterpriseName}/policies/${DEFAULT_ANDROID_POLICY_ID}` },
            { name: `${enterpriseName}/policies/mattrax-stale` },
            { name: `${enterpriseName}/policies/mattrax-live` },
          ],
        }),
    });

    const result = await provideAndroid(
      reconcileAndroidEnterprise({ db, config, organizationId }),
      service,
    );

    // Two Google devices, one of which was new to the tenant.
    expect(result.reconciled).toBe(2);
    expect(db.store.device).toHaveLength(3);

    const pulled = db.store.device!.find((row) => row.dmIdentifier === secondDeviceName);

    expect(pulled).toMatchObject({ proto: "android", status: "enrolled", model: "Pixel 8" });

    // The device Google no longer lists is retired rather than left enrolled.
    expect(result.removed).toBe(1);
    expect(db.store.device!.find((row) => row.id === "device-gone")).toMatchObject({
      status: "unenrolled",
    });

    // Notification types are re-asserted so a missed COMMAND event can be fixed.
    expect(calls.enterprisePatches).toEqual([
      {
        enterpriseName,
        enabledNotificationTypes: ["ENROLLMENT", "STATUS_REPORT", "COMMAND"],
      },
    ]);

    // Superseded policies are deleted: the retired device no longer references
    // `mattrax-stale`, and no device references `mattrax-live`. The baseline
    // policy and the freshly assigned policy survive.
    expect(result.policiesPruned).toBe(2);
    expect(calls.policyDeletes).toEqual([
      { enterpriseName, policyId: "mattrax-stale" },
      { enterpriseName, policyId: "mattrax-live" },
    ]);
    expect(db.store.android_device!.find((row) => row.deviceId === "device-gone")).toMatchObject({
      policyId: null,
      state: "DELETED",
    });
  });

  it("reconciles a command whose notification never arrived", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: [androidDeviceRow()],
      android_device: [
        {
          deviceId: "device-1",
          organizationId,
          enterpriseName,
          deviceName,
          policyId: null,
          policyHash: null,
          state: "ACTIVE",
          updatedAt: new Date("2026-01-01T00:00:00Z"),
          createdAt: new Date("2026-01-01T00:00:00Z"),
        },
      ],
      device_command: [
        {
          id: "command-1",
          organizationId,
          deviceId: "device-1",
          requestType: "AndroidLock",
          payload: { type: "LOCK", operationName: `${deviceName}/operations/op-1` },
          status: "sent",
          dedupeKey: "android:lock",
          expiresAt: new Date("2099-01-01T00:00:00Z"),
          resultStatus: null,
          resultDetail: null,
          createdAt: new Date("2026-01-01T00:00:00Z"),
          updatedAt: new Date("2026-01-01T00:00:00Z"),
        },
      ],
    });

    const { service } = makeAndroid({
      listDevices: () => Effect.succeed({ devices: [{ name: deviceName, state: "ACTIVE" }] }),
      getEnterprise: () =>
        Effect.succeed({
          name: enterpriseName,
          enabledNotificationTypes: ["ENROLLMENT", "STATUS_REPORT", "COMMAND"],
        }),
      getOperation: () => Effect.succeed({ name: `${deviceName}/operations/op-1`, done: true }),
    });

    const result = await provideAndroid(
      reconcileAndroidEnterprise({ db, config, organizationId }),
      service,
    );

    expect(result.commands).toBe(1);
    expect(db.store.device_command![0]).toMatchObject({
      status: "succeeded",
      dedupeKey: null,
      resultStatus: "COMPLETED",
    });
  });

  it("reports an enterprise deleted in the Google console instead of guessing", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
    });

    const { service } = makeAndroid({
      getEnterprise: () => Effect.fail(new GoogleApiError({ message: "not found", status: 404 })),
    });

    await expect(
      provideAndroid(reconcileAndroidEnterprise({ db, config, organizationId }), service),
    ).rejects.toMatchObject({
      message: expect.stringContaining("no longer exists in Google"),
    });
  });
});

describe("Android disconnection", () => {
  it("deletes the enterprise and retires local devices", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: [androidDeviceRow()],
      android_device: [
        {
          deviceId: "device-1",
          organizationId,
          enterpriseName,
          deviceName,
          policyId: null,
          policyHash: null,
          state: "ACTIVE",
          updatedAt: new Date("2026-01-01T00:00:00Z"),
          createdAt: new Date("2026-01-01T00:00:00Z"),
        },
      ],
    });

    const { service, calls } = makeAndroid();

    const result = await provideAndroid(
      disconnectAndroidEnterprise({ db, config, organizationId }),
      service,
    );

    expect(result).toEqual({ enterpriseName });
    expect(calls.enterpriseDeletes).toEqual([enterpriseName]);
    expect(db.store.android_enterprise).toHaveLength(0);
    expect(db.store.android_device).toHaveLength(0);
    expect(db.store.device![0]).toMatchObject({ status: "unenrolled" });
  });

  it("treats an already-deleted enterprise as disconnected", async () => {
    const db = makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
    });

    const { service } = makeAndroid({
      deleteEnterprise: () => Effect.fail(new GoogleApiError({ message: "gone", status: 404 })),
    });

    await expect(
      provideAndroid(disconnectAndroidEnterprise({ db, config, organizationId }), service),
    ).resolves.toEqual({ enterpriseName });
    expect(db.store.android_enterprise).toHaveLength(0);
  });
});

describe("Android device refresh", () => {
  const seed = () =>
    makeDb({
      organization: [organizationRow(organizationId, "Acme")],
      android_enterprise: [activeEnterpriseRow()],
      device: [androidDeviceRow()],
      android_device: [
        {
          deviceId: "device-1",
          organizationId,
          enterpriseName,
          deviceName,
          policyId: null,
          policyHash: null,
          state: "ACTIVE",
          updatedAt: new Date("2026-01-01T00:00:00Z"),
          createdAt: new Date("2026-01-01T00:00:00Z"),
        },
      ],
    });

  it("updates the device from Google and pushes its policy", async () => {
    const db = seed();

    const { service, calls } = makeAndroid({
      getDevice: () =>
        Effect.succeed({
          name: deviceName,
          state: "ACTIVE",
          managementMode: "PROFILE_OWNER",
          ownership: "PERSONALLY_OWNED",
          hardwareInfo: { model: "Pixel 9 Pro", manufacturer: "Google" },
          softwareInfo: { androidVersion: "16", securityPatchLevel: "2026-11-01" },
          memoryInfo: { totalRam: "8589934592" },
        }),
    });

    const result = await provideAndroid(
      refreshAndroidDevice({
        db,
        config,
        organizationId,
        device: { id: "device-1", dmIdentifier: deviceName },
      }),
      service,
    );

    expect(result.status).toBe("refreshed");
    expect(db.store.device![0]).toMatchObject({
      model: "Pixel 9 Pro",
      status: "enrolled",
    });
    expect(db.store.android_device![0]).toMatchObject({ managementMode: "PROFILE_OWNER" });
    // The refresh also delivers the freshly compiled policy.
    expect(calls.devices.length).toBeGreaterThan(0);
  });

  it("retires a device Google no longer has", async () => {
    const db = seed();

    const { service } = makeAndroid({
      getDevice: () => Effect.fail(new GoogleApiError({ message: "not found", status: 404 })),
    });

    const result = await provideAndroid(
      refreshAndroidDevice({
        db,
        config,
        organizationId,
        device: { id: "device-1", dmIdentifier: deviceName },
      }),
      service,
    );

    expect(result.status).toBe("retired");
    expect(db.store.device![0]).toMatchObject({ status: "unenrolled" });
    expect(db.store.android_device![0]).toMatchObject({ state: "DELETED", policyId: null });
  });
});
