import { describe, expect, it } from "vitest";
import { Effect, Layer } from "effect";
import { HttpRouter } from "effect/http";
import { InternalServerError, UnknownDevice } from "@mattrax/management-backend";
import { deserializeSoapElementNode, parseSoapEnvelope } from "@mattrax/soap";
import { RequestSecurityTokenResponseCollection } from "../src/messages.js";
import type {
  WindowsFailureReport,
  WindowsManagementRequest,
  WindowsManagementScope,
} from "@mattrax/management-backend";
import { WindowsMdmServiceLive } from "../src/service.js";
import { windowsMdmRoutes } from "../src/handlers.js";
import { mockManagementBackend, soapEnvelope } from "./helpers.js";
import { HttpClientTest } from "./httpClient.js";

const config = { origin: "https://test.mattrax.app", providerId: "Mattrax" };

async function provisioningDocument(response: string): Promise<string> {
  const parsed = await Effect.runPromise(parseSoapEnvelope(response));
  const decoded = await Effect.runPromise(
    deserializeSoapElementNode(parsed.body, RequestSecurityTokenResponseCollection),
  );
  const encoded =
    decoded.requestSecurityTokenResponse.requestedSecurityToken.binarySecurityToken.content;

  return new TextDecoder().decode(
    Uint8Array.from(atob(encoded.replaceAll(/\s/g, "")), (char) => char.charCodeAt(0)),
  );
}

async function handler(overrides?: Parameters<typeof mockManagementBackend>[0]) {
  const layer = windowsMdmRoutes.pipe(
    Layer.provideMerge(
      WindowsMdmServiceLive(config).pipe(Layer.provideMerge(mockManagementBackend(overrides))),
    ),
    Layer.provideMerge(HttpClientTest),
  );

  return HttpRouter.toWebHandler(layer).handler;
}

describe("Windows MDM handlers", () => {
  it("handles discovery", async () => {
    const h = await handler({
      windowsDiscovery: () =>
        Effect.succeed({
          authPolicy: "OnPremise",
          enrollmentVersion: "4.0",
          enrollmentPolicyServiceUrl: `${config.origin}/mdm/windows/policy`,
          enrollmentServiceUrl: `${config.origin}/mdm/windows/enroll`,
        }),
    });

    const body = soapEnvelope(
      `<Discover xmlns="http://schemas.microsoft.com/windows/management/2012/01/enrollment"><request><RequestVersion>5.0</RequestVersion><DeviceType>CIMClient_Windows</DeviceType><ApplicationVersion>10.0</ApplicationVersion><OSEdition>48</OSEdition><AuthPolicies><AuthPolicy>OnPremise</AuthPolicy></AuthPolicies></request></Discover>`,
    );

    const res = await h(
      new Request("http://localhost/mdm/windows/discovery", { method: "POST", body }),
    );

    expect(res.status).toBe(200);
    expect(await res.text()).toContain("EnrollmentServiceUrl");
  });

  it("handles policy", async () => {
    const h = await handler({
      getWindowsEnrollmentPolicy: () =>
        Effect.succeed({
          authToken: "token-123",
          minimalKeyLength: "2048",
          certificateValidityPeriodSeconds: "31536000",
          renewalPeriodSeconds: "3628800",
        }),
    });

    const body = soapEnvelope(
      `<GetPolicies xmlns="http://schemas.microsoft.com/windows/pki/2009/01/enrollmentpolicy"><client><lastUpdate xsi:nil="true" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"/><preferredLanguage xsi:nil="true" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"/></client><requestFilter xsi:nil="true" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"/></GetPolicies>`,
    );

    const res = await h(
      new Request("http://localhost/mdm/windows/policy", { method: "POST", body }),
    );

    expect(res.status).toBe(200);
    const text = await res.text();
    expect(text).toContain("GetPoliciesResponse");
    expect(text).toContain("minimalKeyLength");
    expect(text).toContain("31536000");
    expect(text).toContain("3628800");
  });

  it("returns configured service URLs in discovery", async () => {
    const h = await handler({
      windowsDiscovery: () =>
        Effect.succeed({
          authPolicy: "OnPremise",
          enrollmentVersion: "4.0",
          enrollmentPolicyServiceUrl: `${config.origin}/mdm/windows/policy`,
          enrollmentServiceUrl: `${config.origin}/mdm/windows/enroll`,
        }),
    });

    const body = soapEnvelope(
      `<Discover xmlns="http://schemas.microsoft.com/windows/management/2012/01/enrollment"><request><RequestVersion>5.0</RequestVersion><DeviceType>CIMClient_Windows</DeviceType><ApplicationVersion>10.0</ApplicationVersion><OSEdition>48</OSEdition><AuthPolicies><AuthPolicy>OnPremise</AuthPolicy></AuthPolicies></request></Discover>`,
    );

    const res = await h(
      new Request("http://localhost/mdm/windows/discovery", { method: "POST", body }),
    );

    const text = await res.text();
    expect(text).toContain(`${config.origin}/mdm/windows/policy`);
    expect(text).toContain(`${config.origin}/mdm/windows/enroll`);
  });

  it("forwards the tenant token from the URL to discovery", async () => {
    let received: string | undefined;

    const h = await handler({
      windowsDiscovery: (request: { tenantToken?: string }) => {
        received = request.tenantToken;

        return Effect.succeed({
          authPolicy: "OnPremise",
          enrollmentVersion: "4.0",
          enrollmentPolicyServiceUrl: `${config.origin}/mdm/windows/policy?tenant=${request.tenantToken}`,
          enrollmentServiceUrl: `${config.origin}/mdm/windows/enroll?tenant=${request.tenantToken}`,
        });
      },
    });

    const body = soapEnvelope(
      `<Discover xmlns="http://schemas.microsoft.com/windows/management/2012/01/enrollment"><request><RequestVersion>5.0</RequestVersion><DeviceType>CIMClient_Windows</DeviceType><ApplicationVersion>10.0</ApplicationVersion><OSEdition>48</OSEdition><AuthPolicies><AuthPolicy>OnPremise</AuthPolicy></AuthPolicies></request></Discover>`,
    );

    const res = await h(
      new Request("http://localhost/mdm/windows/discovery?tenant=mttxw1.abc", {
        method: "POST",
        body,
      }),
    );

    expect(res.status).toBe(200);
    expect(received).toBe("mttxw1.abc");
    const text = await res.text();
    expect(text).toContain("policy?tenant=mttxw1.abc");
    expect(text).toContain("enroll?tenant=mttxw1.abc");
  });

  it("keeps the tenant token on the provisioning management URL", async () => {
    const h = await handler({
      windowsEnroll: () =>
        Effect.succeed({
          deviceId: "device-1",
          signedCertificate: "signed",
          identityCertificate: "identity",
          username: "device-1",
          secret: "secret",
          providerId: "Mattrax",
        }),
    });

    const body = soapEnvelope(
      `<wst:RequestSecurityToken xmlns:wst="http://docs.oasis-open.org/ws-sx/ws-trust/200512"><TokenType>token</TokenType><RequestType>issue</RequestType><BinarySecurityToken ValueType="pkcs10" EncodingType="base64">csr</BinarySecurityToken><ac:AdditionalContext xmlns:ac="http://schemas.xmlsoap.org/ws/2006/12/authorization"><ContextItem Name="DeviceID"><Value>device-1</Value></ContextItem></ac:AdditionalContext></wst:RequestSecurityToken>`,
    );

    const res = await h(
      new Request("http://localhost/mdm/windows/enroll?tenant=mttxw1.abc", {
        method: "POST",
        body,
      }),
    );

    const text = await res.text();

    const provisioning = await provisioningDocument(text);

    expect(provisioning).toContain(`${config.origin}/mdm/windows/management?tenant=mttxw1.abc`);
  });

  it("handles enroll", async () => {
    const h = await handler({
      windowsEnroll: () =>
        Effect.succeed({
          deviceId: "device-1",
          signedCertificate: "signed",
          identityCertificate: "identity",
          username: "device-1",
          secret: "secret",
          providerId: "Mattrax",
        }),
    });

    const body = soapEnvelope(
      `<wst:RequestSecurityToken xmlns:wst="http://docs.oasis-open.org/ws-sx/ws-trust/200512"><TokenType>token</TokenType><RequestType>issue</RequestType><BinarySecurityToken ValueType="pkcs10" EncodingType="base64">csr</BinarySecurityToken><ac:AdditionalContext xmlns:ac="http://schemas.xmlsoap.org/ws/2006/12/authorization"><ContextItem Name="DeviceID"><Value>device-1</Value></ContextItem><ContextItem Name="DeviceName"><Value>DESKTOP</Value></ContextItem></ac:AdditionalContext></wst:RequestSecurityToken>`,
    );

    const res = await h(
      new Request("http://localhost/mdm/windows/enroll", { method: "POST", body }),
    );

    expect(res.status).toBe(200);
    const text = await res.text();
    expect(text).toContain("RequestSecurityTokenResponseCollection");
    expect(text).toContain("DeviceEnrollmentProvisionDoc");

    const provisioning = await provisioningDocument(text);

    expect(provisioning).toContain("wap-provisioningdoc");
    expect(provisioning).toContain("PROVIDER-ID");
    expect(provisioning).toContain(`${config.origin}/mdm/windows/management`);
  });

  it("handles management SyncML", async () => {
    const h = await handler({
      windowsManagementCheckin: () =>
        Effect.succeed({ commands: [{ kind: "Get", cmdID: "2", locURI: "./DevInfo/DevId" }] }),
    });

    const body = `<SyncML xmlns="SYNCML:SYNCML1.2"><SyncHdr><VerDTD>1.2</VerDTD><VerProto>DM/1.2</VerProto><SessionID>1</SessionID><MsgID>1</MsgID><Target><LocURI>server</LocURI></Target><Source><LocURI>device-1</LocURI></Source></SyncHdr><SyncBody><Alert><CmdID>2</CmdID><Data>1201</Data></Alert><Final/></SyncBody></SyncML>`;

    const res = await h(
      new Request("http://localhost/mdm/windows/management", { method: "POST", body }),
    );

    expect(res.status).toBe(200);
    expect(await res.text()).toContain("./DevInfo/DevId");
  });

  it("forwards the verified DER identity header to Windows check-in", async () => {
    let received: WindowsManagementScope | undefined;
    const h = await handler({
      windowsManagementCheckin: (scope: WindowsManagementScope) => {
        received = scope;

        return Effect.succeed({ commands: [] });
      },
    });
    const body = `<SyncML xmlns="SYNCML:SYNCML1.2"><SyncHdr><VerDTD>1.2</VerDTD><VerProto>DM/1.2</VerProto><SessionID>1</SessionID><MsgID>1</MsgID><Target><LocURI>server</LocURI></Target><Source><LocURI>device-1</LocURI></Source></SyncHdr><SyncBody><Final/></SyncBody></SyncML>`;

    const res = await h(
      new Request("http://localhost/mdm/windows/management", {
        method: "POST",
        body,
        headers: {
          "x-device-identity-certificate": "CN=device-1,OU=org-1",
          "x-device-identity-certificate-serial": "abcd",
          "x-device-identity-certificate-der-base64": "ZGVy",
        },
      }),
    );

    expect(res.status).toBe(200);
    expect(received).toMatchObject({
      deviceId: "device-1",
      identityCertificate: "CN=device-1,OU=org-1",
      identityCertificateSerial: "abcd",
      identityCertificateDerBase64: "ZGVy",
    });
  });

  it("forwards SyncML Results to the backend", async () => {
    let received: unknown;

    const h = await handler({
      windowsManagementCheckin: (
        _scope: WindowsManagementScope,
        request: WindowsManagementRequest,
      ) => {
        received = request.results;

        return Effect.succeed({
          commands: [{ kind: "Get", cmdID: "2", locURI: "./DevDetail/SwV" }],
        });
      },
    });

    const body = `<SyncML xmlns="SYNCML:SYNCML1.2"><SyncHdr><VerDTD>1.2</VerDTD><VerProto>DM/1.2</VerProto><SessionID>1</SessionID><MsgID>2</MsgID><Target><LocURI>server</LocURI></Target><Source><LocURI>device-1</LocURI></Source></SyncHdr><SyncBody><Results><CmdID>2</CmdID><MsgRef>1</MsgRef><CmdRef>3</CmdRef><Item><Source><LocURI>./DevDetail/SwV</LocURI></Source><Data>10.0.19045.3803</Data></Item></Results><Final/></SyncBody></SyncML>`;

    const res = await h(
      new Request("http://localhost/mdm/windows/management", { method: "POST", body }),
    );

    const text = await res.text();

    expect(res.status).toBe(200);
    expect(received).toMatchObject([
      {
        cmdRef: "3",
        items: [{ source: { locURI: "./DevDetail/SwV" }, data: "10.0.19045.3803" }],
      },
    ]);
    expect(text).toContain("<Get>");
    expect(text).toContain("./DevDetail/SwV");
  });
});

describe("Windows protocol fault history", () => {
  it("records a missing security token without changing the SOAP fault", async () => {
    const reports: Array<WindowsFailureReport> = [];

    const h = await handler({
      windowsRecordFailure: (report: WindowsFailureReport) =>
        Effect.sync(() => {
          reports.push(report);
        }),
    });

    const body = soapEnvelope(
      `<GetPolicies xmlns="http://schemas.microsoft.com/windows/pki/2009/01/enrollmentpolicy"><client/></GetPolicies>`,
      "",
    );

    const res = await h(
      new Request("http://localhost/mdm/windows/policy?tenant=tenant-token", {
        method: "POST",
        body,
      }),
    );

    const text = await res.text();

    expect(res.status).toBe(200);
    expect(text).toContain("Missing binary security token");
    expect(reports).toEqual([
      expect.objectContaining({
        phase: "policy",
        code: "missing_token",
        message: "Missing binary security token",
        tenantToken: "tenant-token",
      }),
    ]);
  });

  it("records an unparseable SyncML body as a command fault", async () => {
    const reports: Array<WindowsFailureReport> = [];

    const h = await handler({
      windowsRecordFailure: (report: WindowsFailureReport) =>
        Effect.sync(() => {
          reports.push(report);
        }),
    });

    const res = await h(
      new Request("http://localhost/mdm/windows/management", {
        method: "POST",
        body: "not-syncml",
      }),
    );

    expect(res.status).toBe(200);
    expect(await res.text()).toContain("Invalid SyncML request");
    expect(reports).toEqual([
      expect.objectContaining({
        phase: "command",
        code: "invalid_syncml",
      }),
    ]);
  });

  it("does not duplicate a failure the backend already recorded", async () => {
    const reports: Array<WindowsFailureReport> = [];

    const h = await handler({
      windowsDiscovery: () => Effect.fail(new UnknownDevice({ recorded: true })),
      windowsRecordFailure: (report: WindowsFailureReport) =>
        Effect.sync(() => {
          reports.push(report);
        }),
    });

    const body = soapEnvelope(
      `<Discover xmlns="http://schemas.microsoft.com/windows/management/2012/01/enrollment"><request><RequestVersion>5.0</RequestVersion><DeviceType>CIMClient_Windows</DeviceType><ApplicationVersion>10.0</ApplicationVersion><OSEdition>48</OSEdition><AuthPolicies><AuthPolicy>OnPremise</AuthPolicy></AuthPolicies></request></Discover>`,
    );

    const res = await h(
      new Request("http://localhost/mdm/windows/discovery?tenant=tenant-token", {
        method: "POST",
        body,
      }),
    );

    expect(res.status).toBe(200);
    expect(await res.text()).toContain("enrollment link is invalid");
    expect(reports).toEqual([]);
  });

  it("records a backend failure that was never persisted", async () => {
    const reports: Array<WindowsFailureReport> = [];

    const h = await handler({
      windowsDiscovery: () => Effect.fail(new UnknownDevice()),
      windowsRecordFailure: (report: WindowsFailureReport) =>
        Effect.sync(() => {
          reports.push(report);
        }),
    });

    const body = soapEnvelope(
      `<Discover xmlns="http://schemas.microsoft.com/windows/management/2012/01/enrollment"><request><RequestVersion>5.0</RequestVersion><DeviceType>CIMClient_Windows</DeviceType><ApplicationVersion>10.0</ApplicationVersion><OSEdition>48</OSEdition><AuthPolicies><AuthPolicy>OnPremise</AuthPolicy></AuthPolicies></request></Discover>`,
    );

    const res = await h(
      new Request("http://localhost/mdm/windows/discovery?tenant=tenant-token", {
        method: "POST",
        body,
      }),
    );

    expect(res.status).toBe(200);
    expect(reports).toEqual([
      expect.objectContaining({
        phase: "discovery",
        code: "unknown_device",
        tenantToken: "tenant-token",
      }),
    ]);
  });

  it("classifies an unpersisted internal backend failure", async () => {
    const reports: Array<WindowsFailureReport> = [];

    const h = await handler({
      windowsDiscovery: () => Effect.fail(new InternalServerError()),
      windowsRecordFailure: (report: WindowsFailureReport) =>
        Effect.sync(() => {
          reports.push(report);
        }),
    });

    const body = soapEnvelope(
      `<Discover xmlns="http://schemas.microsoft.com/windows/management/2012/01/enrollment"><request><RequestVersion>5.0</RequestVersion><DeviceType>CIMClient_Windows</DeviceType><ApplicationVersion>10.0</ApplicationVersion><OSEdition>48</OSEdition><AuthPolicies><AuthPolicy>OnPremise</AuthPolicy></AuthPolicies></request></Discover>`,
    );

    await h(
      new Request("http://localhost/mdm/windows/discovery?tenant=tenant-token", {
        method: "POST",
        body,
      }),
    );

    expect(reports).toEqual([
      expect.objectContaining({ phase: "discovery", code: "internal_error" }),
    ]);
  });

  it("includes the enrollment DeviceID in a recorded fault", async () => {
    const reports: Array<WindowsFailureReport> = [];

    const h = await handler({
      windowsEnroll: () => Effect.fail(new InternalServerError()),
      windowsRecordFailure: (report: WindowsFailureReport) =>
        Effect.sync(() => {
          reports.push(report);
        }),
    });

    const body = soapEnvelope(
      `<wst:RequestSecurityToken xmlns:wst="http://docs.oasis-open.org/ws-sx/ws-trust/200512"><TokenType>token</TokenType><RequestType>issue</RequestType><BinarySecurityToken ValueType="pkcs10" EncodingType="base64">csr</BinarySecurityToken><ac:AdditionalContext xmlns:ac="http://schemas.xmlsoap.org/ws/2006/12/authorization"><ContextItem Name="DeviceID"><Value>device-1</Value></ContextItem></ac:AdditionalContext></wst:RequestSecurityToken>`,
    );

    await h(
      new Request("http://localhost/mdm/windows/enroll?tenant=tenant-token", {
        method: "POST",
        body,
      }),
    );

    expect(reports).toEqual([
      expect.objectContaining({
        phase: "enrollment",
        code: "internal_error",
        deviceId: "device-1",
      }),
    ]);
  });
});
