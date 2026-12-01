import { Effect, Layer } from "effect";
import { HttpClient, HttpClientRequest, HttpClientResponse } from "effect/http";
import { describe, expect, it } from "vitest";
import { StepUpRequired } from "@mattrax/enterprise-domain/client";
import { recorder } from "../../../../packages/config/testing/recorder.ts";
import { cancelStepUp, completeStepUp, forgetStepUpGrants, pendingStepUp } from "./step-up-bus";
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

describe("auth flow step-up retry", () => {
  const idleClient = () =>
    Layer.succeed(
      HttpClient.HttpClient,
      HttpClient.make((request) =>
        Effect.succeed(HttpClientResponse.fromWeb(request, Response.json({}))),
      ),
    );

  it("retries a StepUpRequired failure through the shared guarded-call policy", async () => {
    forgetStepUpGrants();
    const run = recorder(async (grant: string | undefined) => {
      if (!grant)
        throw new StepUpRequired({
          message: "Confirm again",
          action: "backup-pin",
          methods: ["totp"],
        });

      return grant;
    });
    const client = makeStepUpClient(idleClient());
    const promise = client.withStepUp("backup-pin", run);

    try {
      for (let attempt = 0; attempt < 20 && !pendingStepUp(); attempt += 1)
        await new Promise<void>((resolve) => {
          setTimeout(resolve, 0);
        });

      expect(pendingStepUp()?.action).toBe("backup-pin");
      completeStepUp("grant-auth");

      await expect(promise).resolves.toBe("grant-auth");
      expect(run.calls).toEqual([
        [undefined, undefined],
        ["grant-auth", undefined],
      ]);
    } finally {
      cancelStepUp();
      forgetStepUpGrants();
    }
  });
});
