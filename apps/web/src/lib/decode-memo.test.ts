import { QueryClient } from "@tanstack/solid-query";
import { createRoot, createSignal } from "solid-js";
import { describe, expect, it } from "vitest";
import { createQueryVersion, memoizeByVersion } from "./decode-memo";

describe("memoizeByVersion", () => {
  it("decodes once per version even when the input identity is stable", () => {
    createRoot((dispose) => {
      const [version, setVersion] = createSignal(0);
      let decodes = 0;
      // The same object reference mutated in place models the projection store
      // a refetch reconciles into.
      const payload = { value: 1 };
      const decode = memoizeByVersion(
        () => version(),
        (input: { value: number }) => {
          decodes += 1;

          return { doubled: input.value * 2 };
        },
      );

      expect(decode(payload)).toEqual({ doubled: 2 });
      expect(decode(payload)).toEqual({ doubled: 2 });
      expect(decodes).toBe(1);

      // Contents changing behind a stable identity is not a new version: the
      // cache keeps the last decode until the query reports an update.
      payload.value = 2;
      expect(decode(payload)).toEqual({ doubled: 2 });
      expect(decodes).toBe(1);

      setVersion(1);
      expect(decode(payload)).toEqual({ doubled: 4 });
      expect(decodes).toBe(2);

      // A new version decodes once; repeated reads reuse it.
      expect(decode(payload)).toEqual({ doubled: 4 });
      expect(decodes).toBe(2);

      dispose();
    });
  });

  it("createQueryVersion follows cache writes that keep the proxy identity", async () => {
    const client = new QueryClient();
    const key = ["decode-memo-version"] as const;
    client.setQueryData(key, { value: 1 });

    await new Promise<void>((resolve) => {
      createRoot((dispose) => {
        const version = createQueryVersion(client, key);
        const start = version();

        // The cached object is replaced by a new write; its reactive proxy is
        // what a detail page reads, and the version is what invalidates decode.
        client.setQueryData(key, { value: 2 });
        client.setQueryData(key, { value: 3 });

        setTimeout(() => {
          expect(version()).toBe(start + 2);
          dispose();
          resolve();
        }, 0);
      });
    });
  });

  it("decodes again when the input reference changes at the same version", () => {
    createRoot((dispose) => {
      let decodes = 0;
      const decode = memoizeByVersion(
        () => 0,
        (input: { value: number }) => {
          decodes += 1;

          return input.value;
        },
      );

      expect(decode({ value: 1 })).toBe(1);
      expect(decode({ value: 2 })).toBe(2);
      expect(decodes).toBe(2);

      dispose();
    });
  });
});
