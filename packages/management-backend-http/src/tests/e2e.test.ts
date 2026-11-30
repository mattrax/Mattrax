import { describe, it, expect } from "vitest";
import { createHash, createHmac } from "node:crypto";
import { Effect, Layer, Schema } from "effect";
import { FetchHttpClient, HttpRouter, HttpServer } from "effect/http";
import { HttpApiBuilder } from "effect/http-api";
import {
  ManagementBackend,
  ManagementNotSupported,
  MdmOrigin,
  UnknownDevice,
  InternalServerError,
  ServerInitiatedUnenrollment,
  WindowsEnrollmentPolicy,
} from "@mattrax/management-backend";
import type { WindowsEnrollmentContext } from "@mattrax/management-backend";
import { ManagementBackendHttp, managementApi, managementWebhookHandlers } from "../index.js";
import { mockManagementBackend } from "./helpers.js";

const runPromiseTest = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.runPromise(effect as Effect.Effect<A, E, never>);

const webhookOperations = new Map([
  ["/webhook/apple/event", "appleDeviceEvent"],
  ["/webhook/apple/checkin", "appleManagementCheckin"],
  ["/webhook/apple/bootstrap-token", "getAppleBootstrapToken"],
  ["/webhook/apple/return-to-service", "appleReturnToServiceConfiguration"],
  ["/webhook/apple/declaration-tokens", "getAppleDeclarationTokens"],
  ["/webhook/apple/declaration-items", "getAppleDeclarationItems"],
  ["/webhook/apple/declaration", "getAppleDeclaration"],
  ["/webhook/apple/asset", "getAppleAsset"],
  ["/webhook/apple/manifest", "getAppleManifest"],
  ["/webhook/apple/profile", "getAppleProfile"],
  ["/webhook/windows/discovery", "windowsDiscovery"],
  ["/webhook/windows/policy", "getWindowsEnrollmentPolicy"],
  ["/webhook/windows/enroll", "windowsEnroll"],
  ["/webhook/windows/checkin", "windowsManagementCheckin"],
  ["/webhook/windows/event", "windowsDeviceEvent"],
]);

const readJson = async (response: Response): Promise<Schema.JsonObject> =>
  Schema.decodeUnknownSync(Schema.JsonObject)(await response.json());

const TEST_WEBHOOK_SECRET = "test-webhook-secret";

async function makeHandler(
  backendLayer: Layer.Layer<any>,
  secret: string | null = TEST_WEBHOOK_SECRET,
) {
  const apiLayer = HttpApiBuilder.layer(managementApi, {
    openapiPath: "/openapi.json",
  }).pipe(
    Layer.provide(
      HttpApiBuilder.group(managementApi, "ManagementWebhook", (handlers) =>
        managementWebhookHandlers(handlers, { secret: secret ?? undefined }),
      ),
    ),
  );

  const appLayer = apiLayer.pipe(
    Layer.provideMerge(backendLayer),
    Layer.provide(HttpServer.layerServices),
    // Management methods may emit audit webhooks; the server-side graph needs
    // the transport in its request context even when the fake never uses it.
    Layer.provideMerge(FetchHttpClient.layer),
  );

  const { handler, dispose } = HttpRouter.toWebHandler(appLayer);

  /**
   * Sign every request the way `ManagementBackendHttp` does, so tests focus on
   * behaviour instead of repeating HMAC plumbing. The server now rejects
   * unsigned requests, including when no secret is configured.
   */
  const request = async (input: Request) => {
    if (input.headers.get("x-mattrax-test-passthrough") === "1") {
      const headers = new Headers(input.headers);
      headers.delete("x-mattrax-test-passthrough");

      return handler(new Request(input, { headers }));
    }

    if (!secret) return handler(input);
    const operation = webhookOperations.get(new URL(input.url).pathname);

    if (!operation) return handler(input);

    const body = await input.clone().text();
    const payload = body ? JSON.parse(body) : null;
    const timestamp = Math.floor(Date.now() / 1000).toString();

    const digest = createHash("sha256")
      .update(JSON.stringify(payload ?? null))
      .digest("hex");

    const signature = createHmac("sha256", secret)
      .update(`${operation}.${timestamp}.${digest}`)
      .digest("hex");

    const headers = new Headers(input.headers);
    headers.set("x-mattrax-timestamp", timestamp);
    headers.set("x-mattrax-signature", signature);

    return handler(new Request(input, { headers }));
  };

  return { handler: request, dispose };
}

/** Build the production client against the in-process test server. */
const makeClient = (
  handler: (request: Request) => Promise<Response>,
  secret: string | null = TEST_WEBHOOK_SECRET,
) => {
  const fetchImpl: typeof globalThis.fetch = (input, init) => handler(new Request(input, init));

  const httpClientLayer = FetchHttpClient.layer.pipe(
    Layer.provide(Layer.succeed(FetchHttpClient.Fetch, fetchImpl)),
  );

  return ManagementBackendHttp({ baseUrl: "http://localhost", secret: secret ?? undefined }).pipe(
    Layer.provide(httpClientLayer),
  );
};

const deviceScope = {
  _tag: "device" as const,
  udid: "test-udid-001",
  mdmOrigin: { url: "https://mdm.test" },
};

/** The generated client encodes `MdmOrigin` as the service class. */
const clientDeviceScope = {
  ...deviceScope,
  mdmOrigin: new MdmOrigin({ url: "https://mdm.test" }),
};

describe("Management Backend HTTP E2E", () => {
  it("serves a non-empty OpenAPI document", async () => {
    const { handler, dispose } = await makeHandler(mockManagementBackend({}));

    const res = await handler(new Request("http://localhost/openapi.json"));

    expect(res.status).toBe(200);

    const document = Schema.decodeUnknownSync(
      Schema.Struct({
        openapi: Schema.String,
        paths: Schema.Record(Schema.String, Schema.Json),
      }),
    )(await res.json());

    expect(document.openapi).toBe("3.1.0");
    expect(Object.keys(document.paths).length).toBeGreaterThan(0);

    await dispose();
  });

  it("handles apple device event", async () => {
    let receivedEvent: unknown;

    const backend = mockManagementBackend({
      appleDeviceEvent: (_scope: any, event: any) =>
        Effect.sync(() => {
          receivedEvent = event;
        }),
    });

    const { handler, dispose } = await makeHandler(backend);

    const event = {
      _tag: "Authenticate" as const,
      serialNumber: "SN001",
      model: "MacBookPro",
      osVersion: "14.0",
      enrollmentMode: "device" as const,
    };

    const res = await handler(
      new Request("http://localhost/webhook/apple/event", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ scope: deviceScope, event }),
      }),
    );

    expect(res.status).toBe(204);
    expect(receivedEvent).toBeDefined();
    expect(receivedEvent).toMatchObject(Schema.TaggedStruct("Authenticate", {}).make({}));
    await dispose();
  });

  it("returns an inline ADE profile from the apple device event response", async () => {
    const backend = mockManagementBackend({
      appleDeviceEvent: () => Effect.succeed({ enrollmentProfile: "cHJvZmlsZQ==" }),
    });

    const { handler, dispose } = await makeHandler(backend);

    const res = await handler(
      new Request("http://localhost/webhook/apple/event", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scope: deviceScope,
          event: {
            _tag: "Authenticate" as const,
            serialNumber: "SN001",
            enrollmentMode: "device" as const,
          },
        }),
      }),
    );

    expect(res.status).toBe(200);
    expect(
      Schema.decodeUnknownSync(Schema.Struct({ enrollmentProfile: Schema.String }))(
        await res.json(),
      ),
    ).toEqual({ enrollmentProfile: "cHJvZmlsZQ==" });

    await dispose();
  });

  it("accepts both the 204 and profile 200 responses through the HTTP client", async () => {
    for (const scenario of [
      { result: undefined, expected: undefined },
      {
        result: { enrollmentProfile: "cHJvZmlsZQ==" },
        expected: { enrollmentProfile: "cHJvZmlsZQ==" },
      },
    ]) {
      const backend = mockManagementBackend({
        appleDeviceEvent: () => Effect.succeed(scenario.result),
      });

      const { handler, dispose } = await makeHandler(backend);

      const fetchImpl: typeof globalThis.fetch = (input, init) => handler(new Request(input, init));

      const httpClientLayer = FetchHttpClient.layer.pipe(
        Layer.provide(Layer.succeed(FetchHttpClient.Fetch, fetchImpl)),
      );

      const clientLayer = ManagementBackendHttp({
        baseUrl: "http://localhost",
        secret: TEST_WEBHOOK_SECRET,
      }).pipe(Layer.provide(httpClientLayer));

      const result = await runPromiseTest(
        Effect.gen(function* () {
          const service = yield* ManagementBackend;

          return yield* service.appleDeviceEvent(clientDeviceScope, {
            _tag: "Authenticate" as const,
            serialNumber: "SN001",
            enrollmentMode: "device" as const,
          });
        }).pipe(Effect.provide(clientLayer)),
      );

      expect(result).toEqual(scenario.expected);
      await dispose();
    }
  });

  it("handles apple management checkin", async () => {
    const backend = mockManagementBackend({
      appleManagementCheckin: () =>
        Effect.succeed({
          _tag: "Command" as const,
          commandUUID: "cmd-001",
          requestType: "DeviceInformation",
          payload: { Queries: ["DeviceName"] },
        }),
    });

    const { handler, dispose } = await makeHandler(backend);

    const res = await handler(
      new Request("http://localhost/webhook/apple/checkin", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ scope: deviceScope }),
      }),
    );

    expect(res.status).toBe(200);
    const body = await readJson(res);
    expect(body._tag).toBe("Command");
    expect(body.commandUUID).toBe("cmd-001");
    await dispose();
  });

  it("handles get apple declaration tokens", async () => {
    const backend = mockManagementBackend({
      getAppleDeclarationTokens: () =>
        Effect.succeed({
          activationsToken: "act-001",
          configurationsToken: "cfg-001",
          assetsToken: "asset-001",
          managementToken: "mgmt-001",
          declarationsToken: "decl-001",
        }),
    });

    const { handler, dispose } = await makeHandler(backend);

    const res = await handler(
      new Request("http://localhost/webhook/apple/declaration-tokens", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ scope: deviceScope }),
      }),
    );

    expect(res.status).toBe(200);
    const body = await readJson(res);
    expect(body.activationsToken).toBe("act-001");
    expect(body.configurationsToken).toBe("cfg-001");
    expect(body.assetsToken).toBe("asset-001");
    expect(body.managementToken).toBe("mgmt-001");
    await dispose();
  });

  it("handles get apple declaration items", async () => {
    const backend = mockManagementBackend({
      getAppleDeclarationItems: () =>
        Effect.succeed({
          activations: [{ identifier: "act-1", serverToken: "tok-1" }],
          configurations: [{ identifier: "cfg-1", serverToken: "tok-2" }],
          assets: [{ identifier: "asset-1", serverToken: "tok-3" }],
          management: [{ identifier: "mgmt-1", serverToken: "tok-4" }],
        }),
    });

    const { handler, dispose } = await makeHandler(backend);

    const res = await handler(
      new Request("http://localhost/webhook/apple/declaration-items", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ scope: deviceScope }),
      }),
    );

    expect(res.status).toBe(200);
    const body = await readJson(res);
    expect(body.activations).toHaveLength(1);
    expect(body.configurations).toHaveLength(1);
    expect(body.assets).toHaveLength(1);
    expect(body.management).toHaveLength(1);
    await dispose();
  });

  it("handles get apple declaration", async () => {
    const backend = mockManagementBackend({
      getAppleDeclaration: (_scope: any, type: any, identifier: any) =>
        Effect.succeed({
          Identifier: identifier,
          Type: type,
          Payload: { test: true },
        }),
    });

    const { handler, dispose } = await makeHandler(backend);

    const res = await handler(
      new Request("http://localhost/webhook/apple/declaration", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scope: deviceScope,
          type: "com.apple.configuration",
          identifier: "decl-001",
        }),
      }),
    );

    expect(res.status).toBe(200);
    const body = await readJson(res);
    expect(body.Identifier).toBe("decl-001");
    expect(body.Type).toBe("com.apple.configuration");
    await dispose();
  });

  it("propagates ManagementNotSupported errors as 501", async () => {
    const backend = mockManagementBackend({
      appleManagementCheckin: () => Effect.fail(new ManagementNotSupported()),
    });

    const { handler, dispose } = await makeHandler(backend);

    const res = await handler(
      new Request("http://localhost/webhook/apple/checkin", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ scope: deviceScope }),
      }),
    );

    expect(res.status).toBe(501);
    const body = await readJson(res);
    expect(body._tag).toBe("ManagementNotSupported");
    await dispose();
  });

  it("propagates ServerInitiatedUnenrollment errors as 410", async () => {
    const backend = mockManagementBackend({
      appleManagementCheckin: () => Effect.fail(new ServerInitiatedUnenrollment()),
    });

    const { handler, dispose } = await makeHandler(backend);

    const res = await handler(
      new Request("http://localhost/webhook/apple/checkin", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ scope: deviceScope }),
      }),
    );

    expect(res.status).toBe(410);
    expect((await readJson(res))._tag).toBe("ServerInitiatedUnenrollment");
    await dispose();
  });

  it("propagates UnknownDevice errors as 404", async () => {
    const backend = mockManagementBackend({
      getAppleDeclarationTokens: () => Effect.fail(new UnknownDevice()),
    });

    const { handler, dispose } = await makeHandler(backend);

    const res = await handler(
      new Request("http://localhost/webhook/apple/declaration-tokens", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ scope: deviceScope }),
      }),
    );

    expect(res.status).toBe(404);
    const body = await readJson(res);
    expect(body._tag).toBe("UnknownDevice");
    await dispose();
  });

  it("maps getAppleProfile over the webhook", async () => {
    const backend = mockManagementBackend({
      getAppleProfile: (policyId: string, kind: string, deviceId: string) =>
        Effect.succeed({
          content: new TextEncoder().encode(`${policyId}:${kind}:${deviceId}`),
          contentType: "application/x-apple-aspen-config",
        }),
    });

    const { handler, dispose } = await makeHandler(backend);

    const res = await handler(
      new Request("http://localhost/webhook/apple/profile", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          policyId: "pl_policy-1",
          kind: "mttx.apple.device",
          deviceId: "dv_device-1",
        }),
      }),
    );

    expect(res.status).toBe(200);
    const body = await readJson(res);
    expect(body.contentType).toBe("application/x-apple-aspen-config");
    expect(atob(Schema.decodeUnknownSync(Schema.String)(body.content))).toBe(
      "pl_policy-1:mttx.apple.device:dv_device-1",
    );

    await dispose();
  });

  it("accepts legacy unprefixed ids on getAppleProfile", async () => {
    const backend = mockManagementBackend({
      getAppleProfile: (policyId: string, kind: string, deviceId: string) =>
        Effect.succeed({
          content: new TextEncoder().encode(`${policyId}:${kind}:${deviceId}`),
          contentType: "application/x-apple-aspen-config",
        }),
    });

    const { handler, dispose } = await makeHandler(backend);

    const res = await handler(
      new Request("http://localhost/webhook/apple/profile", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          policyId: "policy-1",
          kind: "mttx.apple.device",
          deviceId: "device-1",
        }),
      }),
    );

    expect(res.status).toBe(200);
    const body = await readJson(res);
    expect(atob(Schema.decodeUnknownSync(Schema.String)(body.content))).toBe(
      "policy-1:mttx.apple.device:device-1",
    );
    await dispose();
  });

  it("maps windows discovery over the webhook", async () => {
    const backend = mockManagementBackend({
      windowsDiscovery: () =>
        Effect.succeed({
          authPolicy: "OnPremise",
          enrollmentVersion: "4.0",
          enrollmentPolicyServiceUrl: "https://mdm.test/mdm/windows/policy",
          enrollmentServiceUrl: "https://mdm.test/mdm/windows/enroll",
        }),
    });

    const { handler, dispose } = await makeHandler(backend);

    const res = await handler(
      new Request("http://localhost/webhook/windows/discovery", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          requestVersion: "5.0",
          deviceType: "CIMClient_Windows",
          applicationVersion: "10.0",
          osEdition: 48,
          authPolicies: ["OnPremise"],
          mdmOrigin: { url: "https://mdm.test" },
        }),
      }),
    );

    expect(res.status).toBe(200);
    const body = await readJson(res);
    expect(body.authPolicy).toBe("OnPremise");
    expect(body.enrollmentServiceUrl).toBe("https://mdm.test/mdm/windows/enroll");
    await dispose();
  });

  it("maps windows management check-in over the webhook", async () => {
    const backend = mockManagementBackend({
      windowsManagementCheckin: () => Effect.succeed({ commands: [] }),
    });

    const { handler, dispose } = await makeHandler(backend);

    const res = await handler(
      new Request("http://localhost/webhook/windows/checkin", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          scope: { deviceId: "device-1", mdmOrigin: { url: "https://mdm.test" } },
          request: {
            sessionID: "1",
            msgID: "1",
            source: "device-1",
            target: "https://mdm.test",
            statuses: [],
            alerts: [],
          },
        }),
      }),
    );

    expect(res.status).toBe(200);
    await expect(res.json()).resolves.toEqual({ commands: [] });
    await dispose();
  });

  it("propagates signed Windows enrollment audit context through the HTTP adapter", async () => {
    const context: WindowsEnrollmentContext = {
      tenantToken: "tenant-token",
      clientIp: "203.0.113.10",
      userAgent: "Windows Enrollment Client",
    };
    let received: WindowsEnrollmentContext | undefined;

    const backend = mockManagementBackend({
      getWindowsEnrollmentPolicy: (
        _authToken: string,
        receivedContext?: WindowsEnrollmentContext,
      ) =>
        Effect.sync(() => {
          received = receivedContext;
        }).pipe(
          Effect.as({
            minimalKeyLength: "2048",
            certificateValidityPeriodSeconds: "31536000",
            renewalPeriodSeconds: "31536000",
            authToken: "enrollment-token",
          }),
        ),
    });

    const { handler, dispose } = await makeHandler(backend);
    const fetchImpl: typeof globalThis.fetch = (input, init) => handler(new Request(input, init));
    const httpClientLayer = FetchHttpClient.layer.pipe(
      Layer.provide(Layer.succeed(FetchHttpClient.Fetch, fetchImpl)),
    );
    const clientLayer = ManagementBackendHttp({
      baseUrl: "http://localhost",
      secret: TEST_WEBHOOK_SECRET,
    }).pipe(Layer.provide(httpClientLayer));

    const policy = await runPromiseTest(
      Effect.gen(function* () {
        const service = yield* ManagementBackend;

        return yield* service.getWindowsEnrollmentPolicy("auth-token", context);
      }).pipe(Effect.provide(clientLayer)),
    );

    expect(policy.authToken).toBe("enrollment-token");
    expect(received).toEqual(context);
    await dispose();
  });

  it("does not forward Windows enrollment context from an unsigned request", async () => {
    let received: WindowsEnrollmentContext | undefined;
    const backend = mockManagementBackend({
      getWindowsEnrollmentPolicy: (_authToken: string, context?: WindowsEnrollmentContext) =>
        Effect.sync(() => {
          received = context;
        }).pipe(
          Effect.as({
            minimalKeyLength: "2048",
            certificateValidityPeriodSeconds: "31536000",
            renewalPeriodSeconds: "31536000",
            authToken: "enrollment-token",
          } satisfies WindowsEnrollmentPolicy),
        ),
    });

    const { handler, dispose } = await makeHandler(backend);
    const response = await handler(
      new Request("http://localhost/webhook/windows/policy", {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "x-mattrax-test-passthrough": "1",
        },
        body: JSON.stringify({
          authToken: "auth-token",
          tenantToken: "tenant-token",
          clientIp: "203.0.113.10",
          userAgent: "spoofed-client",
        }),
      }),
    );

    expect(response.status).toBe(401);
    expect(await readJson(response)).toEqual({
      _tag: "WebhookUnauthorized",
      reason: "missing-credentials",
    });
    expect(received).toBeUndefined();
    await dispose();
  });

  it("propagates unsupported windows management", async () => {
    const backend = mockManagementBackend({
      windowsDiscovery: () => Effect.fail(new ManagementNotSupported()),
    });

    const { handler, dispose } = await makeHandler(backend);

    const res = await handler(
      new Request("http://localhost/webhook/windows/discovery", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          requestVersion: "5.0",
          deviceType: "CIMClient_Windows",
          applicationVersion: "10.0",
          osEdition: 48,
          authPolicies: ["OnPremise"],
          mdmOrigin: { url: "https://mdm.test" },
        }),
      }),
    );

    expect(res.status).toBe(501);
    const body = await readJson(res);
    expect(body._tag).toBe("ManagementNotSupported");
    await dispose();
  });

  it("propagates InternalServerError errors as 500", async () => {
    const backend = mockManagementBackend({
      getAppleDeclarationItems: () => Effect.fail(new InternalServerError()),
    });

    const { handler, dispose } = await makeHandler(backend);

    const res = await handler(
      new Request("http://localhost/webhook/apple/declaration-items", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ scope: deviceScope }),
      }),
    );

    expect(res.status).toBe(500);
    const body = await readJson(res);
    expect(body._tag).toBe("InternalServerError");
    await dispose();
  });

  it("preserves the recorded flag through the HTTP client", async () => {
    for (const tag of ["UnknownDevice", "InternalServerError"] as const) {
      const backend = mockManagementBackend({
        appleManagementCheckin: () =>
          Effect.fail(
            tag === "UnknownDevice"
              ? new UnknownDevice({ recorded: true })
              : new InternalServerError({ recorded: true }),
          ),
      });

      const { handler, dispose } = await makeHandler(backend);

      const error = await runPromiseTest(
        Effect.gen(function* () {
          const service = yield* ManagementBackend;

          return yield* Effect.flip(service.appleManagementCheckin(clientDeviceScope));
        }).pipe(Effect.provide(makeClient(handler))),
      );

      expect(error).toMatchObject({ _tag: tag, recorded: true });
      await dispose();
    }
  });

  it("preserves the recorded flag through the non-checkin normalizer", async () => {
    const backend = mockManagementBackend({
      getAppleDeclarationTokens: () => Effect.fail(new UnknownDevice({ recorded: true })),
    });

    const { handler, dispose } = await makeHandler(backend);

    const error = await runPromiseTest(
      Effect.gen(function* () {
        const service = yield* ManagementBackend;

        return yield* Effect.flip(service.getAppleDeclarationTokens(clientDeviceScope));
      }).pipe(Effect.provide(makeClient(handler))),
    );

    expect(error).toMatchObject({ _tag: "UnknownDevice", recorded: true });
    await dispose();
  });

  it("decodes errors from a backend that still reports them as 500", async () => {
    // Rolling out this contract means a new gateway can talk to an old backend
    // for one deploy window. Old backends answered every tagged error with 500,
    // so the 500 response must still decode the old tags (and recorded).
    const legacy = makeClient(() =>
      Promise.resolve(
        new Response(JSON.stringify({ _tag: "UnknownDevice", recorded: true }), {
          status: 500,
          headers: { "content-type": "application/json" },
        }),
      ),
    );

    const error = await runPromiseTest(
      Effect.gen(function* () {
        const service = yield* ManagementBackend;

        return yield* Effect.flip(service.appleManagementCheckin(clientDeviceScope));
      }).pipe(Effect.provide(legacy)),
    );

    expect(error).toMatchObject({ _tag: "UnknownDevice", recorded: true });
  });

  it("decodes a legacy 500 unenrollment error from an old backend", async () => {
    const legacy = makeClient(() =>
      Promise.resolve(
        new Response(JSON.stringify({ _tag: "ServerInitiatedUnenrollment" }), {
          status: 500,
          headers: { "content-type": "application/json" },
        }),
      ),
    );

    const error = await runPromiseTest(
      Effect.gen(function* () {
        const service = yield* ManagementBackend;

        return yield* Effect.flip(service.appleManagementCheckin(clientDeviceScope));
      }).pipe(Effect.provide(legacy)),
    );

    expect(error).toMatchObject({ _tag: "ServerInitiatedUnenrollment" });
  });

  it("decodes the declared 401 through the HTTP client", async () => {
    const client = makeClient(() =>
      Promise.resolve(
        new Response(JSON.stringify({ _tag: "WebhookUnauthorized", reason: "invalid-signature" }), {
          status: 401,
          headers: { "content-type": "application/json" },
        }),
      ),
    );

    const error = await runPromiseTest(
      Effect.gen(function* () {
        const service = yield* ManagementBackend;

        return yield* Effect.flip(
          service.appleDeviceEvent(clientDeviceScope, { _tag: "CheckOut" as const }),
        );
      }).pipe(Effect.provide(client)),
    );

    expect(error).toMatchObject({ _tag: "WebhookUnauthorized", reason: "invalid-signature" });
  });

  it("surfaces a typed 503 when the backend has no secret", async () => {
    const backend = mockManagementBackend({});
    const { handler, dispose } = await makeHandler(backend, null);

    const error = await runPromiseTest(
      Effect.gen(function* () {
        const service = yield* ManagementBackend;

        return yield* Effect.flip(
          service.appleDeviceEvent(clientDeviceScope, { _tag: "CheckOut" as const }),
        );
      }).pipe(Effect.provide(makeClient(handler))),
    );

    expect(error).toMatchObject({ _tag: "WebhookNotConfigured" });
    await dispose();
  });

  it("round trips a malformed body through the server and client", async () => {
    const backend = mockManagementBackend({});
    const { handler, dispose } = await makeHandler(backend, TEST_WEBHOOK_SECRET);

    // The HMAC covers the decoded payload, so a malformed body can never carry
    // a valid signature. Send a well-shaped envelope instead: the server
    // rejects the JSON and the client must decode the declared 400.
    const client = makeClient((request) => {
      const headers = new Headers(request.headers);
      headers.set("x-mattrax-test-passthrough", "1");
      headers.set("x-mattrax-timestamp", Math.floor(Date.now() / 1000).toString());

      headers.set("x-mattrax-signature", "0".repeat(64));

      return handler(
        new Request(request.url, { method: request.method, body: "{", headers }),
      );
    });

    const error = await runPromiseTest(
      Effect.gen(function* () {
        const service = yield* ManagementBackend;

        return yield* Effect.flip(
          service.appleDeviceEvent(clientDeviceScope, { _tag: "CheckOut" as const }),
        );
      }).pipe(Effect.provide(client)),
    );

    expect(error).toMatchObject({ _tag: "MalformedWebhookPayload", reason: "invalid-json" });
    await dispose();
  });
});

describe("Management webhook signing", () => {
  const secret = "test-webhook-secret";

  const sign = async (operation: string, payload: Schema.Json) => {
    const timestamp = Math.floor(Date.now() / 1000).toString();

    const digest = createHash("sha256")
      .update(JSON.stringify(payload ?? null))
      .digest("hex");

    const signature = createHmac("sha256", secret)
      .update(`${operation}.${timestamp}.${digest}`)
      .digest("hex");

    return {
      "x-mattrax-timestamp": timestamp,
      "x-mattrax-signature": signature,
    };
  };

  it("accepts a correctly signed request", async () => {
    let received = false;

    const backend = mockManagementBackend({
      appleDeviceEvent: () =>
        Effect.sync(() => {
          received = true;
        }),
    });

    const { handler, dispose } = await makeHandler(backend, secret);

    const payload = {
      scope: deviceScope,
      event: { _tag: "CheckOut" as const },
    };

    const body = JSON.stringify(payload);

    const response = await handler(
      new Request("http://localhost/webhook/apple/event", {
        method: "POST",
        headers: {
          "content-type": "application/json",
          ...(await sign("appleDeviceEvent", payload)),
        },
        body,
      }),
    );

    expect(response.status).toBe(204);
    expect(received).toBe(true);
    await dispose();
  });

  it("returns a typed 401 for unsigned and tampered requests", async () => {
    const backend = mockManagementBackend({});
    const { handler, dispose } = await makeHandler(backend, secret);
    const payload = { scope: deviceScope, event: { _tag: "CheckOut" as const } };

    const unsigned = await handler(
      new Request("http://localhost/webhook/apple/event", {
        method: "POST",
        headers: {
          "content-type": "application/json",
          "x-mattrax-test-passthrough": "1",
        },
        body: JSON.stringify(payload),
      }),
    );

    expect(unsigned.status).toBe(401);
    expect(await readJson(unsigned)).toEqual({
      _tag: "WebhookUnauthorized",
      reason: "missing-credentials",
    });

    const headers = await sign("appleDeviceEvent", payload);

    const tampered = await handler(
      new Request("http://localhost/webhook/apple/event", {
        method: "POST",
        headers: {
          "content-type": "application/json",
          "x-mattrax-test-passthrough": "1",
          ...headers,
        },
        body: JSON.stringify({
          scope: { ...deviceScope, udid: "tampered-udid" },
          event: { _tag: "CheckOut" as const },
        }),
      }),
    );

    expect(tampered.status).toBe(401);
    expect(await readJson(tampered)).toEqual({
      _tag: "WebhookUnauthorized",
      reason: "invalid-signature",
    });
    await dispose();
  });

  it("returns a typed 401 for a malformed signature header", async () => {
    const backend = mockManagementBackend({});
    const { handler, dispose } = await makeHandler(backend, secret);
    const payload = { scope: deviceScope, event: { _tag: "CheckOut" as const } };

    const response = await handler(
      new Request("http://localhost/webhook/apple/event", {
        method: "POST",
        headers: {
          "content-type": "application/json",
          "x-mattrax-test-passthrough": "1",
          "x-mattrax-timestamp": Math.floor(Date.now() / 1000).toString(),
          "x-mattrax-signature": "00",
        },
        body: JSON.stringify(payload),
      }),
    );

    expect(response.status).toBe(401);
    expect(await readJson(response)).toEqual({
      _tag: "WebhookUnauthorized",
      reason: "invalid-signature",
    });
    await dispose();
  });

  it("returns a typed 401 for a stale timestamp", async () => {
    const backend = mockManagementBackend({});
    const { handler, dispose } = await makeHandler(backend, secret);
    const payload = { scope: deviceScope, event: { _tag: "CheckOut" as const } };
    const staleTimestamp = String(Math.floor(Date.now() / 1000) - 3600);
    const digest = createHash("sha256")
      .update(JSON.stringify(payload ?? null))
      .digest("hex");
    const staleSignature = createHmac("sha256", secret)
      .update(`appleDeviceEvent.${staleTimestamp}.${digest}`)
      .digest("hex");

    const response = await handler(
      new Request("http://localhost/webhook/apple/event", {
        method: "POST",
        headers: {
          "content-type": "application/json",
          "x-mattrax-test-passthrough": "1",
          "x-mattrax-timestamp": staleTimestamp,
          "x-mattrax-signature": staleSignature,
        },
        body: JSON.stringify(payload),
      }),
    );

    expect(response.status).toBe(401);
    expect(await readJson(response)).toEqual({
      _tag: "WebhookUnauthorized",
      reason: "stale-timestamp",
    });
    await dispose();
  });

  it("fails closed with a typed 503 when no secret is configured", async () => {
    let received = false;

    const backend = mockManagementBackend({
      appleDeviceEvent: () =>
        Effect.sync(() => {
          received = true;
        }),
    });

    const { handler, dispose } = await makeHandler(backend, null);
    const payload = { scope: deviceScope, event: { _tag: "CheckOut" as const } };

    const response = await handler(
      new Request("http://localhost/webhook/apple/event", {
        method: "POST",
        headers: {
          "content-type": "application/json",
          ...(await sign("appleDeviceEvent", payload)),
        },
        body: JSON.stringify(payload),
      }),
    );

    expect(response.status).toBe(503);
    expect(await readJson(response)).toEqual({ _tag: "WebhookNotConfigured" });
    expect(received).toBe(false);
    await dispose();
  });

  it("returns a declared 400 for an unparseable apple device event body", async () => {
    const backend = mockManagementBackend({});
    const { handler, dispose } = await makeHandler(backend, secret);

    const response = await handler(
      new Request("http://localhost/webhook/apple/event", {
        method: "POST",
        headers: {
          "content-type": "application/json",
          "x-mattrax-test-passthrough": "1",
          "x-mattrax-timestamp": Math.floor(Date.now() / 1000).toString(),
          "x-mattrax-signature": "0".repeat(64),
        },
        body: "{",
      }),
    );

    expect(response.status).toBe(400);
    expect(await readJson(response)).toEqual({
      _tag: "MalformedWebhookPayload",
      reason: "invalid-json",
    });
    await dispose();
  });

  it("returns a declared 400 for a body that is not an apple device event", async () => {
    const backend = mockManagementBackend({});
    const { handler, dispose } = await makeHandler(backend, secret);

    const response = await handler(
      new Request("http://localhost/webhook/apple/event", {
        method: "POST",
        headers: {
          "content-type": "application/json",
          "x-mattrax-test-passthrough": "1",
          "x-mattrax-timestamp": Math.floor(Date.now() / 1000).toString(),
          "x-mattrax-signature": "0".repeat(64),
        },
        body: JSON.stringify({ event: { _tag: "CheckOut" } }),
      }),
    );

    expect(response.status).toBe(400);
    expect(await readJson(response)).toEqual({
      _tag: "MalformedWebhookPayload",
      reason: "invalid-payload",
    });
    await dispose();
  });

  it("rejects an unsigned malformed body as unauthorized before parsing it", async () => {
    const backend = mockManagementBackend({});
    const { handler, dispose } = await makeHandler(backend, secret);

    const response = await handler(
      new Request("http://localhost/webhook/apple/event", {
        method: "POST",
        headers: {
          "content-type": "application/json",
          "x-mattrax-test-passthrough": "1",
        },
        body: "{",
      }),
    );

    expect(response.status).toBe(401);
    expect(await readJson(response)).toEqual({
      _tag: "WebhookUnauthorized",
      reason: "missing-credentials",
    });
    await dispose();
  });
});
