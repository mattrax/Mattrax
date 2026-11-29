import { Effect, Layer } from "effect";
import { HttpClient, HttpClientRequest, HttpClientResponse } from "effect/http";
import { describe, expect, it } from "vitest";
import { makeStepUpClient } from "./step-up";

const beginResponse = (options: unknown) =>
  Response.json({
    stepUpToken: "token",
    expiresAtMillis: 1_700_000_000_000,
    options,
  });

/** Inject the start reply through the same HTTP client boundary the app uses. */
const performStepUp = (options: unknown) => {
  const origin = HttpClient.mapRequest(HttpClientRequest.prependUrl("https://app.test"));
  const client = HttpClient.make((request) =>
    Effect.succeed(HttpClientResponse.fromWeb(request, beginResponse(options))),
  ).pipe(origin);

  return makeStepUpClient(Layer.succeed(HttpClient.HttpClient, client)).performStepUp;
};

describe("step-up passkey start", () => {
  it("surfaces a begin payload the WebAuthn helper could not use", async () => {
    await expect(
      performStepUp({ challenge: 1, rpId: "mattrax.app" })("backup-pin", "passkey", {}),
    ).rejects.toThrow("The step-up service returned an unexpected response. Try again.");
  });

  it("accepts options that carry the fields WebAuthn requires", async () => {
    // The guard passed, so the failure comes from the ceremony itself (no
    // platform authenticator in the test runtime) rather than the payload.
    await expect(
      performStepUp({ challenge: "abc", rpId: "mattrax.app" })("backup-pin", "passkey", {}),
    ).rejects.toThrow(/passkey/i);
  });
});
