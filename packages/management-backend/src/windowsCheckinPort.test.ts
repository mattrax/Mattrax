import { describe, expect, it } from "vitest";
import { Effect, Schema } from "effect";
import { HttpClient } from "effect/http";
import {
  MdmOrigin,
  ManagementBackend,
  InternalServerError,
  UnknownDevice,
} from "./index.js";
import { makeWindowsCheckinPort } from "./windowsCheckinPort.js";

const httpClient = HttpClient.make(() =>
  Effect.die(new Error("unexpected HTTP request in Windows port test")),
);

const runTest = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.runPromise(
    effect.pipe(Effect.provideService(HttpClient.HttpClient, httpClient)) as Effect.Effect<
      A,
      E,
      never
    >,
  );

type Backend = ManagementBackend.Service;

const IdleManifest = Schema.TaggedStruct("Idle", {});

const backend = (overrides?: Partial<Backend>): Backend =>
  ManagementBackend.of({
    getAppleBootstrapToken: () => Effect.succeed(null),
    appleReturnToServiceConfiguration: () => Effect.succeed({ enabled: false }),
    appleDeviceEvent: () => Effect.void,
    appleManagementCheckin: () => Effect.succeed(IdleManifest.make({})),
    getAppleDeclarationTokens: () =>
      Effect.succeed({
        activationsToken: "a",
        configurationsToken: "c",
        assetsToken: "as",
        managementToken: "m",
        declarationsToken: "d",
      }),
    getAppleDeclarationItems: () =>
      Effect.succeed({ activations: [], configurations: [], assets: [], management: [] }),
    getAppleDeclaration: () => Effect.succeed(null),
    getAppleAsset: () => Effect.succeed(null),
    windowsDiscovery: () => Effect.die("unexpected discovery"),
    getWindowsEnrollmentPolicy: () => Effect.die("unexpected policy"),
    windowsEnroll: () => Effect.die("unexpected enroll"),
    windowsManagementCheckin: () => Effect.die("unexpected checkin"),
    windowsDeviceEvent: () => Effect.void,
    windowsRecordFailure: () => Effect.void,
    ...overrides,
  });

const origin = { url: "https://mdm.example.test" };

const identity = {
  identityCertificate: "CN=device-1,OU=org-1",
  identityCertificateSerial: "abcd",
  identityCertificateDerBase64: "ZGVy",
};

const enrollment = {
  authToken: "enroll-token",
  csr: "csr",
  deviceId: "device-1",
  deviceName: "DESKTOP-TEST",
  enrollmentType: "Full",
  context: { DeviceID: "device-1" },
  mdmOrigin: origin,
  tenantToken: "tenant-token",
  clientIp: "203.0.113.9",
  userAgent: "Windows MDM/1.0",
  ...identity,
};

const checkin = {
  scope: {
    deviceId: "device-1",
    tenantToken: "tenant-token",
    clientIp: "203.0.113.9",
    userAgent: "Windows MDM/1.0",
    mdmOrigin: origin,
    ...identity,
  },
  request: {
    sessionID: "1",
    msgID: "1",
    source: "device-1",
    target: "https://mdm.example.test/mdm/windows/management",
    statuses: [],
    alerts: [],
    results: [],
  },
};

describe("WindowsCheckinPort from ManagementBackend", () => {
  it("translates the protocol discovery request into the backend contract", async () => {
    let received: Parameters<Backend["windowsDiscovery"]>[0] | undefined;
    const port = makeWindowsCheckinPort(
      backend({
        windowsDiscovery: (request) => {
          received = request;

          return Effect.succeed({
            authPolicy: "OnPremise",
            enrollmentVersion: "4.0",
            enrollmentPolicyServiceUrl: "https://policy",
            enrollmentServiceUrl: "https://enroll",
          });
        },
      }),
    );

    const result = await runTest(
      port.discovery({
        emailAddress: "user@example.com",
        requestVersion: "5.0",
        deviceType: "CIMClient_Windows",
        applicationVersion: "10.0",
        osEdition: 48,
        authPolicies: ["OnPremise"],
        tenantToken: "tenant-token",
        clientIp: "203.0.113.9",
        userAgent: "Windows MDM/1.0",
        mdmOrigin: origin,
      }),
    );

    expect(received).toMatchObject({
      emailAddress: "user@example.com",
      authPolicies: ["OnPremise"],
      tenantToken: "tenant-token",
      clientIp: "203.0.113.9",
      userAgent: "Windows MDM/1.0",
    });
    expect(received?.mdmOrigin).toBeInstanceOf(MdmOrigin);
    expect(received?.mdmOrigin.url).toBe(origin.url);
    expect(result.enrollmentServiceUrl).toBe("https://enroll");
  });

  it("forwards the policy token and request context", async () => {
    let received:
      | {
          authToken: string;
          context: Parameters<Backend["getWindowsEnrollmentPolicy"]>[1];
        }
      | undefined;
    const port = makeWindowsCheckinPort(
      backend({
        getWindowsEnrollmentPolicy: (authToken, context) => {
          received = { authToken, context };

          return Effect.succeed({
            minimalKeyLength: "2048",
            certificateValidityPeriodSeconds: "31536000",
            renewalPeriodSeconds: "18144000",
            authToken,
          });
        },
      }),
    );

    const result = await runTest(
      port.policy({
        authToken: "policy-token",
        tenantToken: "tenant-token",
        clientIp: "203.0.113.9",
        userAgent: "Windows MDM/1.0",
      }),
    );

    expect(received).toEqual({
      authToken: "policy-token",
      context: {
        tenantToken: "tenant-token",
        clientIp: "203.0.113.9",
        userAgent: "Windows MDM/1.0",
      },
    });
    expect(result.authToken).toBe("policy-token");
  });

  it("forwards enrollment identity and MdmOrigin into the backend contract", async () => {
    let received: Parameters<Backend["windowsEnroll"]>[0] | undefined;
    const port = makeWindowsCheckinPort(
      backend({
        windowsEnroll: (request) => {
          received = request;

          return Effect.succeed({
            deviceId: "device-1",
            signedCertificate: "signed",
            identityCertificate: "identity",
            username: "device-1",
            secret: "secret",
            providerId: "Mattrax",
          });
        },
      }),
    );

    await runTest(port.enroll(enrollment));

    expect(received).toMatchObject(identity);
    expect(received?.mdmOrigin).toBeInstanceOf(MdmOrigin);
    expect(received?.mdmOrigin.url).toBe(origin.url);
    expect(received?.context).toEqual({ DeviceID: "device-1" });
  });

  it("passes the protocol scope, identity proof and SyncML request to the backend", async () => {
    let received:
      | {
          scope: Parameters<Backend["windowsManagementCheckin"]>[0];
          request: Parameters<Backend["windowsManagementCheckin"]>[1];
        }
      | undefined;
    const port = makeWindowsCheckinPort(
      backend({
        windowsManagementCheckin: (scope, request) => {
          received = { scope, request };

          return Effect.succeed({
            commands: [{ kind: "Get", cmdID: "2", locURI: "./DevInfo/DevId" }],
          });
        },
      }),
    );

    const response = await runTest(port.checkin(checkin));

    expect(received?.scope).toMatchObject({
      deviceId: "device-1",
      tenantToken: "tenant-token",
      ...identity,
    });
    expect(received?.scope.mdmOrigin).toBeInstanceOf(MdmOrigin);
    expect(received?.scope.mdmOrigin.url).toBe(origin.url);
    expect(received?.request).toMatchObject({ sessionID: "1", source: "device-1" });
    expect(response.commands).toEqual([
      { kind: "Get", cmdID: "2", locURI: "./DevInfo/DevId" },
    ]);
  });

  it("emits the ManagementCheckin event after a successful check-in", async () => {
    const events: Array<Parameters<Backend["windowsDeviceEvent"]>[1]> = [];
    const port = makeWindowsCheckinPort(
      backend({
        windowsManagementCheckin: () => Effect.succeed({ commands: [] }),
        windowsDeviceEvent: (_scope, event) =>
          Effect.sync(() => {
            events.push(event);
          }),
      }),
    );

    await runTest(port.checkin(checkin));

    expect(events).toEqual([{ _tag: "ManagementCheckin", deviceId: "device-1" }]);
  });

  it("does not emit the ManagementCheckin event when the check-in fails", async () => {
    const events: Array<Parameters<Backend["windowsDeviceEvent"]>[1]> = [];
    const port = makeWindowsCheckinPort(
      backend({
        windowsManagementCheckin: () => Effect.fail(new UnknownDevice()),
        windowsDeviceEvent: (_scope, event) =>
          Effect.sync(() => {
            events.push(event);
          }),
      }),
    );

    const result = await runTest(port.checkin(checkin).pipe(Effect.flip));

    expect(result).toMatchObject({ kind: "unknown_device" });
    expect(events).toEqual([]);
  });

  it("logs a device-event failure without changing the check-in response", async () => {
    const port = makeWindowsCheckinPort(
      backend({
        windowsManagementCheckin: () => Effect.succeed({ commands: [] }),
        windowsDeviceEvent: () => Effect.fail(new InternalServerError()),
      }),
    );

    const response = await runTest(port.checkin(checkin));

    expect(response.commands).toEqual([]);
  });

  it("reduces backend failures to the protocol decisions on every operation", async () => {
    const discoveryFailure = await runTest(
      makeWindowsCheckinPort(
        backend({ windowsDiscovery: () => Effect.fail(new UnknownDevice()) }),
      )
        .discovery({
          requestVersion: "5.0",
          deviceType: "CIMClient_Windows",
          applicationVersion: "10.0",
          osEdition: 48,
          authPolicies: ["OnPremise"],
          mdmOrigin: origin,
        })
        .pipe(Effect.flip),
    );
    const recordedFailure = await runTest(
      makeWindowsCheckinPort(
        backend({ windowsDiscovery: () => Effect.fail(new UnknownDevice({ recorded: true })) }),
      )
        .discovery({
          requestVersion: "5.0",
          deviceType: "CIMClient_Windows",
          applicationVersion: "10.0",
          osEdition: 48,
          authPolicies: ["OnPremise"],
          mdmOrigin: origin,
        })
        .pipe(Effect.flip),
    );
    const policyFailure = await runTest(
      makeWindowsCheckinPort(
        backend({ getWindowsEnrollmentPolicy: () => Effect.fail(new InternalServerError()) }),
      )
        .policy({ authToken: "token" })
        .pipe(Effect.flip),
    );
    const enrollFailure = await runTest(
      makeWindowsCheckinPort(
        backend({ windowsEnroll: () => Effect.fail(new UnknownDevice()) }),
      )
        .enroll(enrollment)
        .pipe(Effect.flip),
    );
    const checkinFailure = await runTest(
      makeWindowsCheckinPort(
        backend({ windowsManagementCheckin: () => Effect.fail(new UnknownDevice()) }),
      )
        .checkin(checkin)
        .pipe(Effect.flip),
    );

    expect(discoveryFailure).toMatchObject({ kind: "unknown_device", recorded: false });
    expect(recordedFailure).toMatchObject({ kind: "unknown_device", recorded: true });
    expect(policyFailure).toMatchObject({ kind: "internal_error", recorded: false });
    expect(enrollFailure).toMatchObject({ kind: "unknown_device" });
    expect(checkinFailure).toMatchObject({ kind: "unknown_device" });
  });

  it("forwards protocol faults to the backend recorder", async () => {
    let received: Parameters<NonNullable<Backend["windowsRecordFailure"]>>[0] | undefined;
    const port = makeWindowsCheckinPort(
      backend({
        windowsRecordFailure: (report) =>
          Effect.sync(() => {
            received = report;
          }),
      }),
    );

    await runTest(
      port.recordFailure!({
        phase: "policy",
        code: "missing_token",
        message: "Missing binary security token",
        tenantToken: "tenant-token",
      }),
    );

    expect(received).toMatchObject({
      phase: "policy",
      code: "missing_token",
      tenantToken: "tenant-token",
    });
  });

  it("treats a missing backend recorder as a no-op", async () => {
    const port = makeWindowsCheckinPort(backend({ windowsRecordFailure: undefined }));

    await expect(
      runTest(
        port.recordFailure!({
          phase: "command",
          code: "invalid_syncml",
          message: "Invalid SyncML request",
        }),
      ),
    ).resolves.toBeUndefined();
  });
});
