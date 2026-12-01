import { Effect } from "effect";
import { FetchHttpClient } from "effect/http";
import { describe, expect, it } from "vitest";
import type {
  ApplePush,
  ApplePushBatchOptions,
  ApplePushBatchResult,
} from "@mattrax/enterprise-backend";
import { runScheduledApplePush } from "./scheduledPush.js";

describe("scheduled APNs pushes", () => {
  it("forces inline delivery so the tick-scoped DB can close safely", async () => {
    const calls: Array<{ ids: ReadonlyArray<string>; options?: ApplePushBatchOptions }> = [];
    const applePush = {
      pushAppleDevices: (
        ids: ReadonlyArray<string>,
        options?: ApplePushBatchOptions,
      ): Effect.Effect<ApplePushBatchResult, never, never> => {
        calls.push({ ids, options });

        return Effect.succeed({
          requested: ids.length,
          succeeded: [...ids],
          failed: [],
          skipped: [],
          queued: 0,
          dropped: 0,
        });
      },
    } satisfies Pick<ApplePush, "pushAppleDevices">;

    const result = await Effect.runPromise(
      runScheduledApplePush(applePush, ["device-1", "device-2"]).pipe(
        Effect.provide(FetchHttpClient.layer),
      ),
    );

    expect(calls).toEqual([{ ids: ["device-1", "device-2"], options: { inline: true } }]);
    expect(result).toMatchObject({
      requested: 2,
      succeeded: ["device-1", "device-2"],
      queued: 0,
      dropped: 0,
    });
  });
});
