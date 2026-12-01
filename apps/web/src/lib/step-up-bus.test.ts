import { STEP_UP_ACTIONS } from "@mattrax/enterprise-domain/client";
import { Effect, Fiber } from "effect";
import { beforeEach, describe, expect, it } from "vitest";
import {
  cancelStepUp,
  completeStepUp,
  forgetStepUpGrants,
  pendingStepUp,
  requestStepUp,
  requestStepUpEffect,
  stepUpActionLabel,
} from "./step-up-bus";

describe("step-up bus", () => {
  beforeEach(() => {
    cancelStepUp();
    forgetStepUpGrants();
  });

  it("rejects every waiter when a native passkey ceremony is cancelled", async () => {
    const first = requestStepUp("backup-pin", ["passkey"]);
    const second = requestStepUp("backup-pin", ["passkey"]);
    const settled = Promise.allSettled([first, second]);
    const cancellation = new Error("Passkey confirmation cancelled.");

    expect(pendingStepUp()?.action).toBe("backup-pin");
    cancelStepUp(cancellation);

    const results = await settled;

    expect(results).toEqual([
      { status: "rejected", reason: cancellation },
      { status: "rejected", reason: cancellation },
    ]);
    expect(pendingStepUp()).toBeNull();
  });

  it("can open a fresh request after cancellation", async () => {
    const cancelled = requestStepUp("backup-pin", ["passkey"]);
    const settled = Promise.allSettled([cancelled]);

    cancelStepUp();
    await settled;

    const retried = requestStepUp("backup-pin", ["passkey"]);

    expect(pendingStepUp()?.action).toBe("backup-pin");
    completeStepUp("grant-1");
    await expect(retried).resolves.toBe("grant-1");
  });

  it("labels every action in the domain catalogue", () => {
    for (const action of STEP_UP_ACTIONS) expect(stepUpActionLabel(action), action).toMatch(/\S/);

    // The action the server requires that this list used to omit.
    expect(stepUpActionLabel("certificate-upload")).toBe("upload this certificate");
  });

  it("resolves concurrent waiters with one completed grant", async () => {
    const first = requestStepUp("backup-pin", ["passkey"]);
    const second = requestStepUp("backup-pin", ["passkey"]);

    completeStepUp("grant-1");

    await expect(Promise.all([first, second])).resolves.toEqual(["grant-1", "grant-1"]);
    expect(pendingStepUp()).toBeNull();
  });

  it("deregisters an interrupted waiter and dismisses an empty dialog", async () => {
    const fiber = Effect.runFork(requestStepUpEffect("backup-pin", ["passkey"]));

    await Effect.runPromise(Effect.yieldNow);

    expect(pendingStepUp()?.action).toBe("backup-pin");

    await Effect.runPromise(Fiber.interrupt(fiber));

    expect(pendingStepUp()).toBeNull();
  });

  it("deregisters a waiter aborted through the promise adapter", async () => {
    const controller = new AbortController();
    const pending = requestStepUp("backup-pin", ["passkey"], { signal: controller.signal });

    await Effect.runPromise(Effect.yieldNow);

    expect(pendingStepUp()?.action).toBe("backup-pin");

    controller.abort();

    await expect(pending).rejects.toBeDefined();
    expect(pendingStepUp()).toBeNull();
  });

  it("keeps the dialog for another waiter when one caller is interrupted", async () => {
    const interrupted = Effect.runFork(requestStepUpEffect("backup-pin", ["passkey"]));

    await Effect.runPromise(Effect.yieldNow);

    const remaining = requestStepUp("backup-pin", ["passkey"]);

    await Effect.runPromise(Fiber.interrupt(interrupted));

    expect(pendingStepUp()?.action).toBe("backup-pin");

    completeStepUp("grant-1");

    await expect(remaining).resolves.toBe("grant-1");
    expect(pendingStepUp()).toBeNull();
  });
});
