import { beforeEach, describe, expect, it } from "vitest";
import { Effect, Fiber } from "effect";
import { parseCertificateMetadata } from "@mattrax/apns";
import {
  extractTopicFromCertPem,
  extractTopicFromCertPemEffect,
  resetAppleTopicCache,
} from "../cert.js";
import { generateTestCertPem } from "./helpers.js";

describe("Apple MDM topic cache", () => {
  // Parsing is the expensive read the cache exists to avoid, so counting the
  // injected parser's calls is the requirement here. The counter wraps the
  // real parser, so every parse still runs production code.
  const countingParser = () => {
    let calls = 0;

    const parse: typeof parseCertificateMetadata = async (pem) => {
      calls++;

      return parseCertificateMetadata(pem);
    };

    return { parse, count: () => calls };
  };

  beforeEach(() => resetAppleTopicCache());

  it("parses one certificate once across rebuilt service instances", async () => {
    const pem = await generateTestCertPem("com.apple.mgmt.External.shared");
    const { parse, count } = countingParser();

    expect(await extractTopicFromCertPem(pem, parse)).toBe("com.apple.mgmt.External.shared");
    expect(await extractTopicFromCertPem(pem, parse)).toBe("com.apple.mgmt.External.shared");
    expect(count()).toBe(1);
  });

  it("shares one parse between concurrent callers", async () => {
    const pem = await generateTestCertPem("com.apple.mgmt.External.concurrent");
    let calls = 0;
    let start!: () => void;
    const started = new Promise<void>((resolve) => {
      start = resolve;
    });
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });

    const parse: typeof parseCertificateMetadata = async (value) => {
      calls++;
      start();
      await gate;

      return parseCertificateMetadata(value);
    };

    const first = extractTopicFromCertPem(pem, parse);
    const second = extractTopicFromCertPem(pem, parse);
    await started;
    release();

    expect(await Promise.all([first, second])).toEqual([
      "com.apple.mgmt.External.concurrent",
      "com.apple.mgmt.External.concurrent",
    ]);
    expect(calls).toBe(1);
  });

  it("does not retain an interrupted parse", async () => {
    const pem = await generateTestCertPem("com.apple.mgmt.External.interrupted");
    let calls = 0;
    let start!: () => void;
    const started = new Promise<void>((resolve) => {
      start = resolve;
    });

    const parse: typeof parseCertificateMetadata = async (value) => {
      calls++;

      if (calls === 1) {
        start();
        await new Promise<void>(() => {});
      }

      return parseCertificateMetadata(value);
    };

    const topic = await Effect.runPromise(
      Effect.gen(function* () {
        const fiber = yield* Effect.forkChild(extractTopicFromCertPemEffect(pem, parse));
        yield* Effect.promise(() => started);
        yield* Fiber.interrupt(fiber);

        return yield* extractTopicFromCertPemEffect(pem, parse);
      }),
    );

    expect(topic).toBe("com.apple.mgmt.External.interrupted");
    expect(calls).toBe(2);
  });

  it("parses a rotated certificate again and returns the new topic", async () => {
    const first = await generateTestCertPem("com.apple.mgmt.External.first");
    const rotated = await generateTestCertPem("com.apple.mgmt.External.rotated");
    const { parse, count } = countingParser();

    expect(await extractTopicFromCertPem(first, parse)).toBe("com.apple.mgmt.External.first");
    expect(await extractTopicFromCertPem(rotated, parse)).toBe("com.apple.mgmt.External.rotated");
    expect(count()).toBe(2);
  });

  it("retries a certificate the parser could not read", async () => {
    const pem = await generateTestCertPem("com.apple.mgmt.External.retried");
    let calls = 0;

    const parse: typeof parseCertificateMetadata = async (value) => {
      calls++;

      if (calls === 1) throw new Error("transient parse failure");

      return parseCertificateMetadata(value);
    };

    expect(await extractTopicFromCertPem(pem, parse)).toBeNull();
    expect(await extractTopicFromCertPem(pem, parse)).toBe("com.apple.mgmt.External.retried");
    expect(calls).toBe(2);
  });

  it("keeps the CN fallback and retries unreadable input", async () => {
    const pem = await generateTestCertPem("com.apple.mgmt.External.cn", false);
    const { parse, count } = countingParser();

    expect(await extractTopicFromCertPem(pem, parse)).toBe("com.apple.mgmt.External.cn");
    expect(await extractTopicFromCertPem("not-a-pem", parse)).toBeNull();
    expect(await extractTopicFromCertPem("not-a-pem", parse)).toBeNull();
    expect(count()).toBe(3);
  });
});
