import { Effect } from "effect";
import { afterEach, describe, expect, it } from "vitest";
import { CliFailure, formatCliFailure, handleCliFailure } from "./failure.ts";
import { CliOutput } from "./output.ts";

const previousExitCode = process.exitCode;

afterEach(() => {
  process.exitCode = previousExitCode;
});

describe("top-level CLI failure formatter", () => {
  it("redacts the message and hint and keeps the exit code", () => {
    const formatted = formatCliFailure(
      new CliFailure({
        message: "Request failed for mtx_abcdefghijkl",
        hint: "Retry with Bearer abcdefghijklmnop",
        exitCode: 2,
      }),
    );

    expect(formatted.exitCode).toBe(2);
    expect(formatted.lines).toEqual(["Request failed for mtx_…ijkl", "Retry with Bearer …mnop"]);
  });

  it("suppresses a silent message but still prints guidance", () => {
    const formatted = formatCliFailure(
      new CliFailure({
        message: "already rendered",
        hint: "Check the document and retry.",
        silent: true,
      }),
    );

    expect(formatted.lines).toEqual(["Check the document and retry."]);
    expect(formatted.exitCode).toBe(1);
  });

  it("redacts a signed enrollment URL passed through a failure", () => {
    const formatted = formatCliFailure(
      new CliFailure({
        message:
          "Could not fetch https://mattrax.test/mdm/windows/discovery?tenant=mttxw1.eyJhbGciOiJIUzI1NiJ9.signature",
      }),
    );

    expect(formatted.lines[0]).not.toContain("eyJhbGciOiJIUzI1NiJ9");
    expect(formatted.lines[0]).toContain("tenant=mttxw1.…");
  });
});

describe("top-level CLI failure handler", () => {
  it("writes redacted diagnostics to stderr and sets the exit code", async () => {
    const out: string[] = [];
    const err: string[] = [];

    await Effect.runPromise(
      handleCliFailure(
        new CliFailure({
          message: "Failed with mtx_abcdefghijkl",
          hint: "See Bearer abcdefghijklmnop",
          exitCode: 3,
        }),
      ).pipe(
        Effect.provideService(
          CliOutput,
          CliOutput.of({
            out: (text) => Effect.sync(() => out.push(text)),
            err: (text) => Effect.sync(() => err.push(text)),
          }),
        ),
      ),
    );

    expect(out).toEqual([]);
    expect(err).toEqual(["Failed with mtx_…ijkl", "See Bearer …mnop"]);
    expect(process.exitCode).toBe(3);
  });
});
