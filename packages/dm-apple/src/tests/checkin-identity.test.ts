import { describe, expect, it } from "vitest";
import { Effect, Layer, Predicate } from "effect";
import { CheckinScope, MdmOrigin } from "@mattrax/management-backend";
import type { AppleDeviceEvent } from "@mattrax/management-backend";
import { AppleCheckin } from "../checkin.js";
import { AppleDdm } from "../ddm.js";
import { AppleMdmOrigin, AppleRequestIdentity, appleCheckinScope } from "../request.js";
import { mockManagementBackend } from "./helpers.js";
import { HttpClientTest } from "./httpClient.js";

const origin = "https://test.mattrax.app";

const mdmOrigin = new MdmOrigin({ url: origin });

const identity = {
  identityCertificate: "CN=Device,OU=org-1",
  identityCertificateFingerprintSha256: "fingerprint-1",
  identityCertificateSerial: "a1b2c3",
  clientIp: "203.0.113.7",
  userAgent: "mdmclient/1.0",
};

const identityLayer = AppleRequestIdentity.layer(identity);

const originLayer = Layer.succeed(AppleMdmOrigin, AppleMdmOrigin.make(origin));

describe("AppleRequestIdentity", () => {
  it("builds a device scope from the verified request identity without positional arguments", async () => {
    const scope = await Effect.runPromise(
      appleCheckinScope({ kind: "device", deviceIdentifier: "udid-1" }).pipe(
        Effect.provide(Layer.mergeAll(identityLayer, originLayer)),
      ),
    );

    expect(Predicate.isTagged(scope, "device")).toBe(true);
    expect(scope).toMatchObject({
      udid: "udid-1",
      ...identity,
      mdmOrigin,
    });
  });

  it("builds a user scope with the same identity and audit fields", async () => {
    const scope = await Effect.runPromise(
      appleCheckinScope({
        kind: "user",
        deviceIdentifier: "enrollment-1",
        enrollmentId: "enrollment-1",
        userId: "user-1",
        source: "user-enrollment",
        userShortName: "oscar",
      }).pipe(Effect.provide(Layer.mergeAll(identityLayer, originLayer))),
    );

    expect(Predicate.isTagged(scope, "user")).toBe(true);
    expect(scope).toMatchObject({
      udid: "enrollment-1",
      enrollmentId: "enrollment-1",
      userId: "user-1",
      source: "user-enrollment",
      userShortName: "oscar",
      ...identity,
      mdmOrigin,
    });
  });
});

describe("AppleDdm narrow layer", () => {
  it("serves declaration tokens with only a management backend", async () => {
    const backend = mockManagementBackend({
      getAppleDeclarationTokens: () =>
        Effect.succeed({
          activationsToken: "act",
          configurationsToken: "cfg",
          assetsToken: "asset",
          managementToken: "mgmt",
          declarationsToken: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        }),
    });

    const layer = AppleDdm.layer.pipe(
      Layer.provide(backend),
      Layer.provideMerge(HttpClientTest),
    );

    const result = await Effect.runPromise(
      Effect.gen(function* () {
        const ddm = yield* AppleDdm;

        return yield* ddm.handleDeclarativeTokens(
          CheckinScope.members[0].make({ udid: "udid-1", mdmOrigin }),
        );
      }).pipe(Effect.provide(layer)),
    );

    expect(result.SyncTokens.DeclarationsToken).toBe(
      "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    );
  });
});

describe("AppleCheckin narrow layer", () => {
  it("resolves the check-in scope from the request identity service", async () => {
    let receivedScope: CheckinScope | undefined;
    let receivedEvent: AppleDeviceEvent | undefined;

    const backend = mockManagementBackend({
      appleDeviceEvent: (scope: CheckinScope, event: AppleDeviceEvent) =>
        Effect.sync(() => {
          receivedScope = scope;
          receivedEvent = event;
        }),
    });

    const layer = Layer.mergeAll(
      AppleCheckin.layer.pipe(Layer.provide(backend)),
      identityLayer,
      originLayer,
      HttpClientTest,
    );

    await Effect.runPromise(
      Effect.gen(function* () {
        const checkin = yield* AppleCheckin;

        return yield* checkin.handleAuthenticate({
          MessageType: "Authenticate",
          Topic: "com.apple.mgmt.External.test",
          UDID: "udid-1",
          SerialNumber: "SN123",
        });
      }).pipe(Effect.provide(layer)),
    );

    // Only a management backend, the request identity and the origin were
    // provided: no DDM, asset, profile, signature-trust or topic services.
    expect(receivedScope).toMatchObject({ udid: "udid-1", ...identity, mdmOrigin });
    expect(Predicate.isTagged(receivedEvent, "Authenticate")).toBe(true);
  });
});
