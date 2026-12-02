import { Effect, Option, Schema } from "effect";
import { FetchHttpClient } from "effect/http";
import { describe, expect, it } from "vitest";
import { Db } from "@mattrax/enterprise-core";
import { HttpServerResponse } from "effect/http";
import type { Table } from "drizzle-orm";
import { getTableName } from "drizzle-orm";
import { identityFromIdToken, resolveSsoAccount, ssoFailureFromOAuthError } from "./ssoIdentity.js";
import { OAuthError } from "effect/oauth";
import { AzureOidc } from "./azureOidc.js";
import {
  BYOD_STATE_COOKIE,
  APPLE_BYOD_STATE_PURPOSE,
  appleByodFailure,
  appleByodAuthorize,
  handleAppleByodSsoCallback,
  appleRemotemanagementRedirect,
} from "./appleByod.js";

const oidcTransaction = (overrides: Record<string, Schema.Json | undefined> = {}) => ({
  issuer: "https://login.microsoftonline.com/entra-tenant/v2.0",
  clientId: "client-id",
  state: "state-1",
  codeVerifier: "verifier-1",
  redirectUri: "https://app.test/api/v1/sso/azure/callback",
  requestedAt: Date.now(),
  nonce: "nonce-1",
  ...overrides,
});

const idTokenClaims = (overrides: Record<string, Schema.Json | undefined> = {}) => ({
  iss: "https://login.microsoftonline.com/entra-tenant/v2.0",
  aud: "client-id",
  sub: "subject",
  oid: "entra-object",
  email: "student@school.example",
  nonce: "nonce-1",
  name: "Student",
  exp: Math.floor(Date.now() / 1000) + 300,
  iat: Math.floor(Date.now() / 1000),
  ...overrides,
});

type OidcOverrides = {
  readonly claims?: Record<string, Schema.Json | undefined>;
  readonly authorize?: () => Effect.Effect<unknown, unknown>;
  readonly callback?: () => Effect.Effect<unknown, unknown>;
};

const oidc = (overrides: OidcOverrides = {}) => ({
  run: (
    _tenantId: string,
    _options: unknown,
    f: (client: unknown) => Effect.Effect<unknown, unknown>,
  ) =>
    f({
      authorize:
        overrides.authorize ??
        (() =>
          Effect.succeed({
            url: new URL("https://login.microsoftonline.com/entra-tenant/oauth2/v2.0/authorize"),
            transaction: oidcTransaction(),
          })),
      callback:
        overrides.callback ?? (() => Effect.succeed({ claims: idTokenClaims(overrides.claims) })),
    }),
});

const runAuthorize = (db: ReturnType<typeof rows>["db"], url: string, host: string) =>
  Effect.runPromise(
    appleByodAuthorize(
      // SAFETY: the authorize path only reads the URL and headers.
      { url, headers: { host } } as never,
      {
        origin: "https://app.test",
        clientId: "client-id",
        clientSecret: "client-secret",
        authSecret: "byod-secret",
      },
    ).pipe(
      Effect.provideService(Db, db as never),
      Effect.provideService(AzureOidc, oidc() as never),
      Effect.provide(FetchHttpClient.layer),
    ),
  );

describe("ssoIdentity helpers", () => {
  it("returns the IdP identity from verified claims", () => {
    expect(identityFromIdToken(idTokenClaims() as never)).toEqual({
      ok: true,
      identity: {
        email: "student@school.example",
        objectId: "entra-object",
        name: "Student",
      },
    });
  });

  it("rejects verified claims without an email", () => {
    expect(
      identityFromIdToken(
        idTokenClaims({ email: undefined, preferred_username: undefined, upn: undefined }) as never,
      ),
    ).toMatchObject({ ok: false, failure: { code: "unknown_account" } });
  });

  it("rejects verified claims without an immutable object id", () => {
    expect(identityFromIdToken(idTokenClaims({ oid: undefined, sub: "" }) as never)).toMatchObject({
      ok: false,
      failure: { code: "idp_rejected", email: "student@school.example" },
    });
  });

  it("maps transport and discovery failures to retryable codes", () => {
    const error = new OAuthError.OAuthError({
      reason: new OAuthError.RequestFailed({
        endpoint: "token",
        description: "network down",
      }),
    });

    expect(ssoFailureFromOAuthError(error)).toMatchObject({ code: "idp_unavailable" });
  });
});

describe("Apple callback redirect", () => {
  it("encodes the access token into the Apple callback scheme", () => {
    expect(appleRemotemanagementRedirect("a b+c/d?e&f")).toBe(
      "apple-remotemanagement-user-login://authentication-results?access-token=a%20b%2Bc%2Fd%3Fe%26f",
    );
  });
});

type FakeValue = string | number | boolean | Date | null | undefined;
type FakeRow = Record<string, FakeValue>;

const tableName = (table: Table) => getTableName(table);

const rows = (initial: Record<string, FakeRow[]>) => {
  const store = { ...initial };

  return {
    store,
    db: {
      query: Object.fromEntries(
        Object.keys(store).map((table) => [
          table,
          {
            findFirst: ({ where }: { where?: FakeRow } = {}) =>
              Effect.succeed(
                store[table]?.find((row) =>
                  Object.entries(where ?? {}).every(([key, value]) => row[key] === value),
                ),
              ),
          },
        ]),
      ),
    },
  };
};

const authorizeRows = () => {
  const config = rows({
    appleByodEnrollment: [
      {
        id: "challenge-1",
        organizationId: "org-1",
        challengeExpiresAt: new Date(Date.now() + 60_000),
        authorizedAt: null,
        tokenHash: null,
      },
    ],
    appleByodConfig: [
      {
        organizationId: "org-1",
        enabled: true,
        domain: "school.example",
        hardwareValidationRequired: false,
        hardwareValidatedAt: null,
      },
    ],
    ssoDomain: [{ domain: "school.example", organizationId: "org-1", isVerified: true }],
    ssoConfig: [{ organizationId: "org-1", enabled: true, azureTenantId: "entra-tenant" }],
  });

  return config;
};

describe("BYOD authorize host routing", () => {
  it("bounces a tenant-host authorize request to ORIGIN without setting a cookie", async () => {
    const response = await runAuthorize(
      rows({}).db,
      "https://school.example/mdm/apple/byod/authorize?challenge=challenge-1&user-identifier=student%40school.example",
      "school.example",
    );
    const web = HttpServerResponse.toWeb(response);
    const location = new URL(web.headers.get("location") ?? "");

    expect(web.status).toBe(302);
    expect(location.origin).toBe("https://app.test");
    expect(location.pathname).toBe("/mdm/apple/byod/authorize");
    expect(location.searchParams.get("challenge")).toBe("challenge-1");
    expect(location.searchParams.get("user-identifier")).toBe("student@school.example");
    expect(web.headers.get("set-cookie")).toBeNull();
  });

  it("sets only the dedicated BYOD state cookie on ORIGIN", async () => {
    const { db } = authorizeRows();
    const response = await runAuthorize(
      db,
      "https://app.test/mdm/apple/byod/authorize?challenge=challenge-1&user-identifier=student%40school.example",
      "app.test",
    );
    const web = HttpServerResponse.toWeb(response);
    const cookie = web.headers.get("set-cookie") ?? "";

    expect(web.status).toBe(302);
    expect(web.headers.get("location")).toContain("login.microsoftonline.com");
    expect(cookie).toContain(BYOD_STATE_COOKIE + "=");
    expect(cookie).not.toContain("__Host-sso_state=");
  });

  it("refuses to authorise a challenge that was already redeemed", async () => {
    const { db, store } = authorizeRows();

    store.appleByodEnrollment![0]!.authorizedAt = new Date();

    const response = HttpServerResponse.toWeb(
      await Effect.runPromise(
        appleByodAuthorize(
          {
            url: "https://app.test/mdm/apple/byod/authorize?challenge=challenge-1&user-identifier=student%40school.example",
            headers: { host: "app.test" },
          } as never,
          {
            origin: "https://app.test",
            clientId: "client-id",
            clientSecret: "client-secret",
            authSecret: "byod-secret",
          },
        ).pipe(
          Effect.provideService(Db, db as never),
          Effect.provideService(AzureOidc, oidc() as never),
          Effect.provide(FetchHttpClient.layer),
        ),
      ),
    );

    expect(response.status).toBe(400);
    expect(await response.text()).toContain("already been used");
  });
});

describe("Apple BYOD failure state cookie isolation", () => {
  it("only clears the BYOD state cookie when the failure owns it", () => {
    const cleared = HttpServerResponse.toWeb(appleByodFailure("invalid_request"));
    const foreign = HttpServerResponse.toWeb(appleByodFailure("invalid_request", 400, false));

    expect(cleared.headers.get("set-cookie")).toContain(`${BYOD_STATE_COOKIE}=;`);
    expect(cleared.headers.get("set-cookie")).toContain("Max-Age=0");
    expect(cleared.headers.get("set-cookie")).not.toContain("__Host-sso_state=");
    expect(foreign.headers.get("set-cookie")).toBeNull();
  });
});

const callbackDb = (rows: Record<string, FakeRow[]>) => {
  const defaults: Array<[string, FakeRow[]]> = [
    ["appleByodEnrollment", []],
    ["appleByodConfig", []],
    ["ssoConfig", []],
    ["user", []],
    ["account", []],
    ["member", []],
    ["ssoIdentity", []],
    ["ssoDomain", []],
    ["authCredentials", []],
    ["loginAttempt", []],
  ];
  const store = Object.fromEntries([...defaults, ...Object.entries(rows)]);
  const matches = (row: FakeRow, where: FakeRow = {}) =>
    Object.entries(where).every(([key, value]) => row[key] === value);

  return {
    store,
    db: {
      query: Object.fromEntries(
        Object.keys(store).map((table) => [
          table,
          {
            findFirst: ({ where }: { where?: FakeRow } = {}) =>
              Effect.succeed(store[table]?.find((row) => matches(row, where))),
            findMany: ({ where }: { where?: FakeRow } = {}) =>
              Effect.succeed(store[table]?.filter((row) => matches(row, where)) ?? []),
          },
        ]),
      ),
      insert: (table: Table) => ({
        values: (value: FakeRow) => {
          store[tableName(table)]?.push(value);

          return Effect.void;
        },
        ignore: () => ({
          values: (value: FakeRow) => {
            store[tableName(table)]?.push(value);

            return Effect.void;
          },
        }),
      }),
      update: () => ({
        set: (value: FakeRow) => ({
          where: () => {
            const row = store.appleByodEnrollment?.[0];

            if (row) Object.assign(row, value);

            return Effect.succeed({ affectedRows: row ? 1 : 0 });
          },
        }),
      }),
      select: () => ({
        from: () => ({
          where: () => ({ limit: () => Effect.succeed(store.authCredentials ?? []) }),
        }),
      }),
    },
  };
};

const callbackInput = (rows: Record<string, FakeRow[]>) => {
  const { db, store } = callbackDb(rows);
  const payload = {
    sub: "org-1",
    email: "student@school.example",
    exp: Date.now() + 60_000,
    purpose: APPLE_BYOD_STATE_PURPOSE,
    tenantId: "org-1",
    transaction: oidcTransaction(),
    challengeId: "challenge-1",
  };

  return {
    db,
    store,
    input: {
      request: { headers: {}, remoteAddress: Option.none() } as never,
      code: "code-1",
      payload: payload as never,
      db: db as never,
      oidc: oidc(),
      options: {
        origin: "https://app.test",
        clientId: "client-id",
        clientSecret: "client-secret",
        authSecret: "byod-secret",
      },
    },
  };
};

const byodCallbackRows = () => ({
  appleByodEnrollment: [
    {
      id: "challenge-1",
      organizationId: "org-1",
      managedAppleAccount: null,
      accountId: undefined,
      directoryUserId: undefined,
      requestHash: "request-hash",
      challengeExpiresAt: new Date(Date.now() + 60_000),
      authorizedAt: null,
      tokenHash: null,
    },
  ],
  appleByodConfig: [
    {
      organizationId: "org-1",
      enabled: true,
      domain: "school.example",
      hardwareValidationRequired: false,
      hardwareValidatedAt: null,
    },
  ],
  ssoConfig: [
    { organizationId: "org-1", enabled: true, azureTenantId: "entra-tenant", autoProvision: false },
  ],
});

describe("BYOD callback security", () => {
  // The callback's IdP exchange uses the shared fetch port, so a fake layer
  // replaces the network without touching globalThis.
  type CallbackInput = ReturnType<typeof callbackInput>["input"];

  const runCallback = (input: CallbackInput) =>
    Effect.runPromise(
      handleAppleByodSsoCallback(input as never).pipe(
        Effect.provideService(AzureOidc, (input.oidc ?? oidc()) as never),
        Effect.provide(FetchHttpClient.layer),
      ),
    );

  const completeCallback = async (rows: Record<string, FakeRow[]>) => {
    const { input, store } = callbackInput(rows);
    const response = HttpServerResponse.toWeb(await runCallback(input));

    return { response, store, enrollment: store.appleByodEnrollment?.[0] };
  };

  const identityRows = (overrides: { externalId?: string | null } = {}) => ({
    ...byodCallbackRows(),
    account: [
      {
        id: "account-1",
        name: "Student",
        email: "student@school.example",
        emailVerified: true,
        disabled: false,
        authRevision: "revision-1",
        image: null,
        createdAt: new Date(),
        updatedAt: new Date(),
      },
    ],
    member: [{ id: "member-1", organizationId: "org-1", accountId: "account-1" }],
    ssoIdentity: [
      {
        organizationId: "org-1",
        objectId: "entra-object",
        accountId: "account-1",
        createdAt: new Date(),
      },
    ],
    user: [
      {
        id: "directory-1",
        organizationId: "org-1",
        name: "Student",
        email: "student@school.example",
        externalId: Object.hasOwn(overrides, "externalId") ? overrides.externalId : "entra-object",
        source: "entra",
        disabled: false,
        createdAt: new Date(),
        updatedAt: new Date(),
      },
    ],
  });

  it("refuses a directory person that directory sync has not imported", async () => {
    const { input, store } = callbackInput(identityRows());
    store.user = [];
    const response = HttpServerResponse.toWeb(await runCallback(input));
    const body = await response.text();

    expect(response.status).toBe(403);
    expect(body).toContain("directory person");
    expect(store.appleByodEnrollment?.[0]).toMatchObject({
      accountId: undefined,
      directoryUserId: undefined,
      tokenHash: null,
    });
  });

  it("refuses an IdP address that is not the Managed Apple Account", async () => {
    const { db, input } = callbackInput(byodCallbackRows());
    input.oidc = oidc({ claims: { email: "other@school.example" } });
    const response = HttpServerResponse.toWeb(await runCallback({ ...input, db: db as never }));
    const body = await response.text();

    expect(response.status).toBe(403);
    expect(body).toContain("Managed Apple Account");
  });

  it("refuses an email-equal directory person with a different immutable external id", async () => {
    const { response, enrollment } = await completeCallback(
      identityRows({ externalId: "different-entra-object" }),
    );

    expect(response.status).toBe(403);
    expect(await response.text()).toContain("directory person");
    expect(enrollment).toMatchObject({
      accountId: undefined,
      directoryUserId: undefined,
      tokenHash: null,
    });
  });

  it("refuses a directory person without an immutable external id", async () => {
    for (const externalId of [undefined, null]) {
      const { response, enrollment } = await completeCallback(identityRows({ externalId }));

      expect(response.status).toBe(403);
      expect(await response.text()).toContain("directory person");
      expect(enrollment).toMatchObject({
        accountId: undefined,
        directoryUserId: undefined,
        tokenHash: null,
      });
    }
  });

  it("refuses a disabled directory person with a matching immutable external id", async () => {
    const rows = identityRows();
    rows.user[0]!.disabled = true;

    const { response, enrollment } = await completeCallback(rows);

    expect(response.status).toBe(403);
    expect(await response.text()).toContain("directory person");
    expect(enrollment).toMatchObject({
      accountId: undefined,
      directoryUserId: undefined,
      tokenHash: null,
    });
  });

  it("refuses an account that is not already linked to the immutable IdP object", async () => {
    const rows = { ...identityRows(), ssoIdentity: [] };
    rows.ssoConfig = [{ ...rows.ssoConfig[0]!, autoProvision: true }];

    const { response, store, enrollment } = await completeCallback(rows);

    expect(response.status).toBe(403);
    expect(await response.text()).toContain("No Mattrax account");
    expect(store.ssoIdentity).toEqual([]);
    expect(store.account).toHaveLength(1);
    expect(enrollment).toMatchObject({
      accountId: undefined,
      directoryUserId: undefined,
      tokenHash: null,
    });
  });

  it("refuses a disabled object-bound account", async () => {
    const rows = identityRows();
    rows.account[0]!.disabled = true;

    const { response, enrollment } = await completeCallback(rows);

    expect(response.status).toBe(403);
    expect(await response.text()).toContain("account is disabled");
    expect(enrollment).toMatchObject({
      accountId: undefined,
      directoryUserId: undefined,
      tokenHash: null,
    });
  });

  it("binds transitively linked identities through the immutable object id", async () => {
    const { response, enrollment } = await completeCallback(identityRows());

    expect(response.status).toBe(308);
    expect(response.headers.get("location")).toMatch(
      /^apple-remotemanagement-user-login:\/\/authentication-results\?access-token=/,
    );
    expect(enrollment).toMatchObject({
      accountId: "account-1",
      directoryUserId: "directory-1",
    });
    expect(enrollment?.tokenHash).toEqual(expect.stringMatching(/^[0-9a-f]{64}$/));
    expect(enrollment?.authorizedAt).toBeInstanceOf(Date);
  });
});

describe("SSO identity resolution policy", () => {
  it("can require an existing object-bound account without linking or provisioning", async () => {
    const { db, store } = callbackDb({
      account: [
        {
          id: "account-1",
          name: "Student",
          email: "student@school.example",
          emailVerified: true,
          disabled: false,
          authRevision: "revision-1",
          image: null,
          createdAt: new Date(),
          updatedAt: new Date(),
        },
      ],
      member: [{ id: "member-1", organizationId: "org-1", accountId: "account-1" }],
    });

    const result = await Effect.runPromise(
      resolveSsoAccount({
        db: db as never,
        tenantId: "org-1",
        autoProvision: true,
        email: "student@school.example",
        objectId: "entra-object",
        requireExistingIdentity: true,
      }),
    );

    expect(result).toMatchObject({ ok: false, failure: { code: "unknown_account" } });
    expect(store.ssoIdentity).toEqual([]);
    expect(store.account).toHaveLength(1);
    expect(store.member).toHaveLength(1);
  });
});
