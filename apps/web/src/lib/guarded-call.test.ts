import { ApprovalRequired, StepUpRequired } from "@mattrax/enterprise-domain/client";
import { RequestId } from "@mattrax/crypto";
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { recorder } from "../../../../packages/config/testing/recorder.ts";
import { ApprovalRequiredError } from "./approval-retry";
import { makeGuardedCall } from "./guarded-call";
import type { ApprovalRetryInput } from "./approval-retry";

const dependencies = (overrides: {
  requestStepUp?: (action: string, methods?: ReadonlyArray<string>) => Promise<string>;
  stepUpGrant?: (action: string | undefined) => string | undefined;
  registerApprovalRetry?: (entry: {
    requestId: string;
    action: string;
    retry: (input: ApprovalRetryInput) => Promise<void>;
  }) => void;
} = {}) =>
  makeGuardedCall({
    requestStepUp: (overrides.requestStepUp ?? (async () => "grant-1")) as never,
    stepUpGrant: (overrides.stepUpGrant ?? (() => undefined)) as never,
    registerApprovalRetry: (overrides.registerApprovalRetry ?? (() => undefined)) as never,
  });

const stepUpFailure = (action = "backup-pin") =>
  new StepUpRequired({ message: "Confirm again", action, methods: ["totp"] });

const approvalFailure = (status: "pending" | "approved" = "pending") =>
  new ApprovalRequired({
    message: "Needs approval",
    requestId: RequestId.fromParam("req_test"),
    status,
  });

describe("guarded call service", () => {
  it("prompts for step-up and retries exactly once with the issued grant", async () => {
    const requestStepUp = recorder(async (_action: string, _methods?: ReadonlyArray<string>) => "grant-1");
    const attempt = recorder(async (grant: string | undefined) => {
      if (!grant) throw stepUpFailure();

      return grant;
    });
    const call = dependencies({ requestStepUp });

    await expect(
      Effect.runPromise(call.run({ options: { stepUp: "backup-pin" }, attempt })),
    ).resolves.toBe("grant-1");

    expect(requestStepUp.calls).toEqual([["backup-pin", ["totp"]]]);
    expect(attempt.calls).toEqual([[undefined, undefined], ["grant-1", undefined]]);
  });

  it("uses a cached grant before prompting", async () => {
    const requestStepUp = recorder(async () => "prompted");
    const attempt = recorder(async (grant: string | undefined) => grant ?? "missing");
    const call = dependencies({ requestStepUp, stepUpGrant: () => "cached" });

    await expect(
      Effect.runPromise(call.run({ options: { stepUp: "backup-pin" }, attempt })),
    ).resolves.toBe("cached");

    expect(requestStepUp.calls).toEqual([]);
    expect(attempt.calls).toEqual([["cached", undefined]]);
  });

  it("surfaces a second step-up refusal without prompting again", async () => {
    const requestStepUp = recorder(async () => "grant-1");
    const attempt = recorder(async () => {
      throw stepUpFailure();
    });
    const call = dependencies({ requestStepUp });
    const promise = Effect.runPromise(
      call.run({ options: { stepUp: "backup-pin" }, attempt }),
    );

    await expect(promise).rejects.toMatchObject({ _tag: "StepUpRequired" });
    expect(requestStepUp.calls).toHaveLength(1);
    expect(attempt.calls).toEqual([[undefined, undefined], ["grant-1", undefined]]);
  });

  it("passes an unrelated failure through unchanged", async () => {
    const failure = new Error("network down");
    const call = dependencies();

    await expect(
      Effect.runPromise(
        call.run({
          attempt: async () => {
            throw failure;
          },
        }),
      ),
    ).rejects.toBe(failure);
  });

  it("registers an approval retry and reports the request handle", async () => {
    const registerApprovalRetry = recorder((_entry: {
      requestId: string;
      action: string;
      retry: (input: ApprovalRetryInput) => Promise<void>;
    }) => undefined);
    const attempt = recorder(async (_grant: string | undefined, approval?: ApprovalRetryInput) => {
      if (!approval) throw approvalFailure();

      return approval.approvalId;
    });
    const call = dependencies({ registerApprovalRetry });

    await expect(
      Effect.runPromise(
        call.run({ options: { stepUp: "tenant-delete" }, attempt }),
      ),
    ).rejects.toBeInstanceOf(ApprovalRequiredError);

    expect(registerApprovalRetry.calls).toHaveLength(1);
    const entry = registerApprovalRetry.calls[0]![0];
    expect(entry.requestId).toBe("req_test");
    expect(entry.action).toBe("tenant-delete");

    await entry.retry({ approvalId: "req_test" });
    expect(attempt.calls).toEqual([[undefined, undefined], [undefined, { approvalId: "req_test" }]]);
  });

  it("marks an already-approved request for replay", async () => {
    const attempt = async () => {
      throw approvalFailure("approved");
    };
    const call = dependencies();

    await expect(
      Effect.runPromise(call.run({ attempt })),
    ).rejects.toMatchObject({
      requestId: "req_test",
      status: "approved",
      message: "This request is approved. Retry with this approval.",
    });
  });
});
