import { Effect, Layer } from "effect";
import { WindowsCheckinError, WindowsCheckinPort } from "../src/port.js";
import type { WindowsCheckinPortContract } from "../src/port.js";

/**
 * A protocol-only port. No management backend, no database, no Apple graph:
 * the SOAP/SyncML tests exercise exactly the seam the protocol needs.
 */
export function mockWindowsCheckinPort(overrides?: Partial<WindowsCheckinPortContract>) {
  return Layer.succeed(
    WindowsCheckinPort,
    WindowsCheckinPort.of({
      discovery: overrides?.discovery ?? (() => Effect.fail(new WindowsCheckinError({ kind: "other" }))),
      policy: overrides?.policy ?? (() => Effect.fail(new WindowsCheckinError({ kind: "other" }))),
      enroll: overrides?.enroll ?? (() => Effect.fail(new WindowsCheckinError({ kind: "other" }))),
      checkin: overrides?.checkin ?? (() => Effect.fail(new WindowsCheckinError({ kind: "other" }))),
      recordFailure: overrides?.recordFailure ?? (() => Effect.void),
    }),
  );
}

export function soapEnvelope(body: string, security = "token-123") {
  return `<?xml version="1.0" encoding="UTF-8"?>
<s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope" xmlns:a="http://www.w3.org/2005/08/addressing">
  <s:Header>
    <a:MessageID>urn:uuid:test-message</a:MessageID>
    <wsse:Security xmlns:wsse="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-secext-1.0.xsd">
      <wsse:BinarySecurityToken>${security}</wsse:BinarySecurityToken>
    </wsse:Security>
  </s:Header>
  <s:Body>${body}</s:Body>
</s:Envelope>`;
}
