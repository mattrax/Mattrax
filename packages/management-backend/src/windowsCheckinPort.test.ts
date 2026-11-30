import { describe, expect, it } from "vitest";
import { Effect, Schema } from "effect";
import {
  MdmOrigin,
  ManagementBackend,
  InternalServerError,
  UnknownDevice,
} from "./index.js";
import { makeWindowsCheckinPort } from "./windowsCheckinPort.js";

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

    const result = await Effect.runPromise(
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

  it("passes the protocol scope and SyncML request through to the backend", async () => {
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

    const response = await Effect.runPromise(
      port.checkin({
        scope: {
          deviceId: "device-1",
          identityCertificate: "CN=device-1,OU=org-1",
          identityCertificateSerial: "abcd",
          tenantToken: "tenant-token",
          clientIp: "203.0.113.9",
          userAgent: "Windows MDM/1.0",
          mdmOrigin: origin,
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
      }),
    );

    expect(received?.scope).toMatchObject({
      deviceId: "device-1",
      identityCertificate: "CN=device-1,OU=org-1",
      tenantToken: "tenant-token",
    });
    expect(received?.scope.mdmOrigin).toBeInstanceOf(MdmOrigin);
    expect(received?.request).toMatchObject({ sessionID: "1", source: "device-1" });
    expect(response.commands).toEqual([
      { kind: "Get", cmdID: "2", locURI: "./DevInfo/DevId" },
    ]);
  });

  it("reduces backend failures to the protocol decisions", async () => {
    const notRecorded = await Effect.runPromise(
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
    const recorded = await Effect.runPromise(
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
    const internal = await Effect.runPromise(
      makeWindowsCheckinPort(
        backend({ windowsDiscovery: () => Effect.fail(new InternalServerError()) }),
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

    expect(notRecorded).toMatchObject({ kind: "unknown_device", recorded: false });
    expect(recorded).toMatchObject({ kind: "unknown_device", recorded: true });
    expect(internal).toMatchObject({ kind: "internal_error", recorded: false });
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

    await Effect.runPromise(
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
});
