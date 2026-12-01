import { describe, expect, it } from "vitest";
import { Effect, Layer, Schema } from "effect";
import type {
  WindowsEnrollmentRequest,
  WindowsManagementCheckin,
} from "../src/port.js";
import { WindowsMdmService, WindowsMdmServiceLive } from "../src/service.js";
import { mockWindowsCheckinPort } from "./helpers.js";
import { HttpClientTest } from "./httpClient.js";

const runTest = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.runPromise(effect.pipe(Effect.provide(HttpClientTest)) as Effect.Effect<A, E, never>);

const config = { origin: "https://test.mattrax.app", providerId: "Mattrax" };

const policyBody =
  '<GetPolicies xmlns="http://schemas.microsoft.com/windows/pki/2009/01/enrollmentpolicy"><client/></GetPolicies>';

const enrollBody =
  '<wst:RequestSecurityToken xmlns:wst="http://docs.oasis-open.org/ws-sx/ws-trust/200512"><TokenType>token</TokenType><RequestType>issue</RequestType><BinarySecurityToken ValueType="pkcs10" EncodingType="base64">csr</BinarySecurityToken><ac:AdditionalContext xmlns:ac="http://schemas.xmlsoap.org/ws/2006/12/authorization"><ContextItem Name="DeviceID"><Value>device-1</Value></ContextItem></ac:AdditionalContext></wst:RequestSecurityToken>';

const envelope = (body: string, security: string) => `<?xml version="1.0"?>
<s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope">
  <s:Header><wsse:Security xmlns:wsse="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-secext-1.0.xsd">${security}</wsse:Security></s:Header>
  <s:Body>${body}</s:Body>
</s:Envelope>`;

const service = (overrides?: Parameters<typeof mockWindowsCheckinPort>[0]) =>
  Effect.gen(function* () {
    return yield* WindowsMdmService;
  }).pipe(
    Effect.provide(
      WindowsMdmServiceLive(config).pipe(Layer.provide(mockWindowsCheckinPort(overrides))),
    ),
  );

describe("Windows SOAP protocol boundaries", () => {
  const expectHeaderRejected = async (route: "policy" | "enroll") => {
    let portCalls = 0;
    const implementation = await runTest(
      service({
        policy: () => {
          portCalls++;

          return Effect.succeed({
            authToken: "token",
            minimalKeyLength: "2048",
            certificateValidityPeriodSeconds: "31536000",
            renewalPeriodSeconds: "15552000",
          });
        },
        enroll: () => {
          portCalls++;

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
    const security = Array.from({ length: 5_000 }, () => "<wsse:BinarySecurityToken/>").join("");
    const started = performance.now();
    const result = await runTest(
      implementation[route](envelope(route === "policy" ? policyBody : enrollBody, security)).pipe(
        Effect.result,
      ),
    );

    expect(performance.now() - started).toBeLessThan(2_000);
    expect(result).toMatchObject({
      _tag: "Failure",
      failure: {
        _tag: "WindowsMdmError",
        code: "invalid_envelope",
        cause: { reason: "header_too_large" },
      },
    });
    expect(portCalls).toBe(0);
  };

  it("rejects thousands of token-shaped elements on the policy route", async () => {
    await expectHeaderRejected("policy");
  });

  it("rejects thousands of token-shaped elements on the enroll route", async () => {
    await expectHeaderRejected("enroll");
  });

  const expectBodyRejected = async (route: "policy" | "enroll") => {
    let portCalls = 0;
    const implementation = await runTest(
      service({
        policy: () => {
          portCalls++;

          return Effect.die("port must not run");
        },
        enroll: () => {
          portCalls++;

          return Effect.die("port must not run");
        },
      }),
    );
    const result = await runTest(
      implementation[route](envelope(`<Payload>${"x".repeat(1024 * 1024 + 1)}</Payload>`, "")).pipe(
        Effect.result,
      ),
    );

    expect(result).toMatchObject({
      _tag: "Failure",
      failure: { cause: { reason: "request_too_large" } },
    });
    expect(portCalls).toBe(0);
  };

  it("rejects an oversized body on the policy route before token validation", async () => {
    await expectBodyRejected("policy");
  });

  it("rejects an oversized body on the enroll route before token validation", async () => {
    await expectBodyRejected("enroll");
  });

  it("reads exactly one direct WS-Security token and strips XML whitespace", async () => {
    let token: string | undefined;
    const implementation = await runTest(
      service({
        policy: (request) => {
          token = request.authToken;

          return Effect.succeed({
            authToken: "next",
            minimalKeyLength: "2048",
            certificateValidityPeriodSeconds: "31536000",
            renewalPeriodSeconds: "15552000",
          });
        },
      }),
    );

    await runTest(
      implementation.policy(
        envelope(policyBody, "<wsse:BinarySecurityToken>  token-123\n </wsse:BinarySecurityToken>"),
      ),
    );

    expect(token).toBe("token-123");
  });

  it("forwards renewal possession proof only from trusted request identity", async () => {
    const EnrollmentProof = Schema.Struct({
      identityCertificate: Schema.optional(Schema.String),
      identityCertificateSerial: Schema.optional(Schema.String),
      identityCertificateDerBase64: Schema.optional(Schema.String),
    });
    type CapturedEnrollment = Pick<WindowsEnrollmentRequest, "tenantToken" | "context"> &
      typeof EnrollmentProof.Type;
    const requests: CapturedEnrollment[] = [];
    const implementation = await runTest(
      service({
        enroll: (request: WindowsEnrollmentRequest) => {
          requests.push({
            tenantToken: request.tenantToken,
            context: request.context,
            ...Schema.decodeUnknownSync(EnrollmentProof)(request),
          });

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
    const body =
      '<wst:RequestSecurityToken xmlns:wst="http://docs.oasis-open.org/ws-sx/ws-trust/200512"><TokenType>token</TokenType><RequestType>issue</RequestType><BinarySecurityToken ValueType="pkcs10" EncodingType="base64">csr</BinarySecurityToken><ac:AdditionalContext xmlns:ac="http://schemas.xmlsoap.org/ws/2006/12/authorization"><ContextItem Name="DeviceID"><Value>device-1</Value></ContextItem><ContextItem Name="identityCertificateSerial"><Value>spoofed-serial</Value></ContextItem><ContextItem Name="identityCertificateDerBase64"><Value>spoofed-der</Value></ContextItem></ac:AdditionalContext></wst:RequestSecurityToken>';

    await runTest(
      implementation.enroll(
        envelope(body, "<wsse:BinarySecurityToken>token</wsse:BinarySecurityToken>"),
        {
          identityCertificate: "CN=device-1,OU=org-1",
          identityCertificateSerial: "trusted-serial",
          identityCertificateDerBase64: "trusted-der",
          tenantToken: "tenant-token",
        },
      ),
    );
    await runTest(
      implementation.enroll(
        envelope(body, "<wsse:BinarySecurityToken>token</wsse:BinarySecurityToken>"),
      ),
    );

    expect(requests[0]).toMatchObject({
      identityCertificate: "CN=device-1,OU=org-1",
      identityCertificateSerial: "trusted-serial",
      identityCertificateDerBase64: "trusted-der",
      tenantToken: "tenant-token",
      context: {
        identityCertificateSerial: "spoofed-serial",
        identityCertificateDerBase64: "spoofed-der",
      },
    });
    expect(requests[1].identityCertificate).toBeUndefined();
    expect(requests[1].identityCertificateSerial).toBeUndefined();
    expect(requests[1].identityCertificateDerBase64).toBeUndefined();
  });

  it("passes a protocol-local scope and decoded SyncML request to the port", async () => {
    let received: WindowsManagementCheckin | undefined;
    const implementation = await runTest(
      service({
        checkin: (checkin: WindowsManagementCheckin) => {
          received = checkin;

          return Effect.succeed({ commands: [] });
        },
      }),
    );

    await runTest(
      implementation.management(
        '<SyncML xmlns="SYNCML:SYNCML1.2"><SyncHdr><VerDTD>1.2</VerDTD><VerProto>DM/1.2</VerProto><SessionID>1</SessionID><MsgID>1</MsgID><Target><LocURI>server</LocURI></Target><Source><LocURI>device-1</LocURI></Source></SyncHdr><SyncBody><Final/></SyncBody></SyncML>',
        {
          identityCertificate: "CN=device-1,OU=org-1",
          identityCertificateSerial: "abcd",
          identityCertificateDerBase64: "ZGVy",
          tenantToken: "tenant-token",
        },
      ),
    );

    expect(received).toEqual({
      scope: {
        deviceId: "device-1",
        identityCertificate: "CN=device-1,OU=org-1",
        identityCertificateSerial: "abcd",
        identityCertificateDerBase64: "ZGVy",
        tenantToken: "tenant-token",
        clientIp: undefined,
        userAgent: undefined,
        mdmOrigin: { url: config.origin },
      },
      request: {
        sessionID: "1",
        msgID: "1",
        source: "device-1",
        target: "server",
        statuses: [],
        alerts: [],
        results: [],
      },
    });
  });

  it("ignores tokens in the wrong namespace, nested tokens, and ambiguous duplicates", async () => {
    const implementation = await runTest(service());
    const securities = [
      '<wrong:BinarySecurityToken xmlns:wrong="urn:wrong">token</wrong:BinarySecurityToken>',
      "<wrapper><wsse:BinarySecurityToken>token</wsse:BinarySecurityToken></wrapper>",
      "<wsse:BinarySecurityToken>one</wsse:BinarySecurityToken><wsse:BinarySecurityToken>two</wsse:BinarySecurityToken>",
    ];

    for (const security of securities) {
      const result = await runTest(
        implementation.policy(envelope(policyBody, security)).pipe(Effect.result),
      );

      expect(result).toMatchObject({
        _tag: "Failure",
        failure: { _tag: "WindowsMdmError", code: "missing_token" },
      });
    }
  });

  it("returns malformed envelopes through the typed error channel", async () => {
    const result = await runTest(
      service().pipe(
        Effect.flatMap((implementation) => implementation.policy("<invalid")),
        Effect.result,
      ),
    );

    expect(result).toMatchObject({
      _tag: "Failure",
      failure: {
        _tag: "WindowsMdmError",
        code: "invalid_envelope",
        cause: { _tag: "SoapEnvelopeError", reason: "invalid_xml" },
      },
    });
  });
});
