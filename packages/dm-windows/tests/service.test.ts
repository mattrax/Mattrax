import { describe, expect, it } from "vitest";
import { Cause, Effect, Exit, Fiber, Layer } from "effect";
import { WindowsMdmService, WindowsMdmServiceLive, retryingLazyImport } from "../src/service.js";
import { mockManagementBackend } from "./helpers.js";
import { HttpClientTest } from "./httpClient.js";

const runTest = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.runPromise(effect.pipe(Effect.provide(HttpClientTest)) as Effect.Effect<A, E, never>);

describe("Windows lazy implementation loading", () => {
  it("shares one in-flight import and retries after a rejected import", async () => {
    let calls = 0;
    const load = retryingLazyImport(async () => {
      calls++;

      if (calls === 1) throw new Error("transient chunk failure");

      return "implementation";
    });

    const { failed, first, second } = await runTest(
      Effect.gen(function* () {
        const failed = yield* Effect.exit(load);
        const [first, second] = yield* Effect.all([load, load], { concurrency: "unbounded" });

        return { failed, first, second };
      }),
    );

    expect(Exit.isFailure(failed)).toBe(true);
    expect(first).toBe("implementation");
    expect(second).toBe("implementation");
    expect(calls).toBe(2);
  });

  it("does not retain an interrupted load and starts a fresh one", async () => {
    let calls = 0;
    let start!: () => void;
    const started = new Promise<void>((resolve) => {
      start = resolve;
    });

    const load = retryingLazyImport(() => {
      calls++;

      if (calls === 1) {
        start();

        return new Promise<string>(() => {});
      }

      return Promise.resolve("implementation");
    });

    const result = await runTest(
      Effect.gen(function* () {
        const fiber = yield* Effect.forkChild(load);
        yield* Effect.promise(() => started);
        yield* Fiber.interrupt(fiber);

        return yield* load;
      }),
    );

    expect(result).toBe("implementation");
    expect(calls).toBe(2);
  });
});

describe("Windows interrupt boundaries", () => {
  it("does not swallow an interrupted best-effort device event", async () => {
    const program = Effect.gen(function* () {
      const implementation = yield* WindowsMdmService;

      return yield* implementation
        .management(
          '<SyncML xmlns="SYNCML:SYNCML1.2"><SyncHdr><VerDTD>1.2</VerDTD><VerProto>DM/1.2</VerProto><SessionID>1</SessionID><MsgID>1</MsgID><Target><LocURI>server</LocURI></Target><Source><LocURI>device-1</LocURI></Source></SyncHdr><SyncBody><Final/></SyncBody></SyncML>',
        )
        .pipe(Effect.exit);
    }).pipe(
      Effect.provide(
        WindowsMdmServiceLive({ origin: "https://test.mattrax.app" }).pipe(
          Layer.provide(
            mockManagementBackend({
              windowsManagementCheckin: () => Effect.succeed({ commands: [] }),
              windowsDeviceEvent: () => Effect.failCause(Cause.interrupt(123)),
            }),
          ),
        ),
      ),
    );
    const result = await runTest(program);

    expect(result._tag).toBe("Failure");
    if (result._tag === "Failure") expect(Cause.hasInterrupts(result.cause)).toBe(true);
  });
});
