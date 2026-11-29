import { Deferred, Effect, Exit, Fiber, PlatformError, Sink, Stdio } from "effect";
import { describe, expect, it } from "vitest";
import { CliOutput, errorLine, line, processOutputLayer, rawLine } from "./output.ts";

describe("CLI output", () => {
  it("redacts secrets on user-facing lines, including signed enrollment URLs", async () => {
    const lines: string[] = [];

    await Effect.runPromise(
      line(
        "Open https://mattrax.test/mdm/windows/discovery?tenant=mttxw1.eyJhbGciOiJIUzI1NiJ9.signature",
      ).pipe(
        Effect.provideService(
          CliOutput,
          CliOutput.of({
            out: (text) => Effect.sync(() => lines.push(text)),
            err: (text) => Effect.sync(() => lines.push(text)),
          }),
        ),
      ),
    );

    expect(lines).toHaveLength(1);
    expect(lines[0]).not.toContain("eyJhbGciOiJIUzI1NiJ9");
    expect(lines[0]).toContain("tenant=mttxw1.…");
  });

  it("writes data documents verbatim", async () => {
    const lines: string[] = [];
    const document = "webclip:\n  url: https://example.test/?token=secret-value\n";

    await Effect.runPromise(
      rawLine(document).pipe(
        Effect.provideService(
          CliOutput,
          CliOutput.of({
            out: (text) => Effect.sync(() => lines.push(text)),
            err: () => Effect.void,
          }),
        ),
      ),
    );

    expect(lines).toEqual([document]);
  });

  it("redacts diagnostics at the Stdio sink", async () => {
    const err: string[] = [];
    const stdio = Stdio.layerTest({
      stdout: () => Sink.drain,
      stderr: () =>
        Sink.forEach((text: string | Uint8Array) =>
          Effect.sync(() =>
            err.push(typeof text === "string" ? text : new TextDecoder().decode(text)),
          ),
        ),
    });

    await Effect.runPromise(
      errorLine("Failed for Bearer abcdefghijklmnop").pipe(
        Effect.provide(processOutputLayer),
        Effect.provide(stdio),
      ),
    );

    expect(err.join("")).not.toContain("abcdefghijklmnop");
    expect(err.join("")).toContain("Bearer …mnop");
  });

  it("represents EPIPE as an Effect failure", async () => {
    const epipe = Object.assign(new Error("broken pipe"), { code: "EPIPE" });
    const error = PlatformError.systemError({
      _tag: "Unknown",
      module: "Stdio",
      method: "stdout",
      cause: epipe,
    });
    const stdio = Stdio.layerTest({
      stdout: () => Sink.fail(error),
      stderr: () => Sink.drain,
    });

    const exit = await Effect.runPromise(
      Effect.exit(line("output").pipe(Effect.provide(processOutputLayer), Effect.provide(stdio))),
    );

    expect(Exit.isFailure(exit)).toBe(true);
    if (Exit.isFailure(exit)) expect(exit.cause.reasons[0]).toMatchObject({ error });
  });

  it("waits for the stdout sink instead of discarding backpressure", async () => {
    const started = await Effect.runPromise(Deferred.make<void>());
    const release = await Effect.runPromise(Deferred.make<void>());
    const stdio = Stdio.layerTest({
      stdout: () =>
        Sink.fromEffect(
          Deferred.succeed(started, undefined).pipe(
            Effect.andThen(Deferred.await(release)),
            Effect.asVoid,
          ),
        ),
      stderr: () => Sink.drain,
    });
    const fiber = Effect.runFork(
      line("output").pipe(Effect.provide(processOutputLayer), Effect.provide(stdio)),
    );

    await Effect.runPromise(Deferred.await(started));
    let completed = false;
    const removeObserver = fiber.addObserver(() => {
      completed = true;
    });
    await Effect.runPromise(Effect.yieldNow);
    expect(completed).toBe(false);

    await Effect.runPromise(Deferred.succeed(release, undefined));
    await Effect.runPromise(Fiber.join(fiber));
    removeObserver();
  });
});
