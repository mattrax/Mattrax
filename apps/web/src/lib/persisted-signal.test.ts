import { createRoot } from "solid-js";
import { describe, expect, it } from "vitest";
import { createPersistedSignal } from "./persisted-signal";
import type { PersistedSignalStorage } from "./persisted-signal";

type Flags = Record<string, boolean>;

const decodeFlags = (raw: string | null): Flags | undefined => {
  if (raw === null) return undefined;

  try {
    const value: unknown = JSON.parse(raw);

    if (value === null || typeof value !== "object" || Array.isArray(value)) return undefined;

    return value as Flags;
  } catch {
    return undefined;
  }
};

const memoryStorage = (initial: Record<string, string> = {}) => {
  const values = new Map(Object.entries(initial));

  const storage: PersistedSignalStorage & {
    readonly values: Map<string, string>;
  } = {
    values,
    getItem: (key) => values.get(key) ?? null,
    setItem: (key, value) => void values.set(key, value),
    removeItem: (key) => void values.delete(key),
  };

  return storage;
};

const withRoot = <T>(run: () => T): T => {
  let result!: T;

  createRoot((dispose) => {
    result = run();
    dispose();
  });

  return result;
};

describe("createPersistedSignal", () => {
  it("reads the stored value at creation and writes every change", () => {
    const storage = memoryStorage({ "table:columns": '{"team":true}' });

    const [flags, setFlags] = withRoot(() =>
      createPersistedSignal<Flags>({
        key: "table:columns",
        initial: {},
        decode: decodeFlags,
        storage,
      }),
    );

    expect(flags()).toEqual({ team: true });

    setFlags({ name: false });

    expect(flags()).toEqual({ name: false });
    expect(storage.getItem("table:columns")).toBe('{"name":false}');
  });

  it("restores what a previous page load wrote", () => {
    const storage = memoryStorage();

    const [, setFlags] = withRoot(() =>
      createPersistedSignal<Flags>({ key: "recents", initial: {}, decode: decodeFlags, storage }),
    );

    setFlags({ device: true });

    const [restored] = withRoot(() =>
      createPersistedSignal<Flags>({ key: "recents", initial: {}, decode: decodeFlags, storage }),
    );

    expect(restored()).toEqual({ device: true });
  });

  it("ignores malformed stored data instead of throwing", () => {
    for (const raw of ["not json", "null", "[]", '"value"']) {
      const storage = memoryStorage({ flags: raw });

      const [flags] = withRoot(() =>
        createPersistedSignal<Flags>({
          key: "flags",
          initial: { default: true },
          decode: decodeFlags,
          storage,
        }),
      );

      expect(flags()).toEqual({ default: true });
    }
  });

  it("keeps working when the storage area throws", () => {
    const storage: PersistedSignalStorage = {
      getItem: () => {
        throw new Error("blocked");
      },
      setItem: () => {
        throw new Error("quota");
      },
      removeItem: () => {
        throw new Error("blocked");
      },
    };

    const [flags, setFlags] = withRoot(() =>
      createPersistedSignal<Flags>({ key: "flags", initial: {}, decode: decodeFlags, storage }),
    );

    expect(flags()).toEqual({});

    expect(() => setFlags({ safe: true })).not.toThrow();
    expect(flags()).toEqual({ safe: true });
  });

  it("stays in memory when there is no key or no storage", () => {
    const [withoutKey, setWithoutKey] = withRoot(() =>
      createPersistedSignal<Flags>({ key: undefined, initial: {}, decode: decodeFlags }),
    );

    expect(() => setWithoutKey({ memory: true })).not.toThrow();
    expect(withoutKey()).toEqual({ memory: true });

    const [withoutStorage] = withRoot(() =>
      createPersistedSignal<Flags>({
        key: "flags",
        initial: { default: true },
        decode: decodeFlags,
        // A real browser resolution happens through window.localStorage; in
        // this Node test there is no window, so the key alone must not persist.
      }),
    );

    expect(withoutStorage()).toEqual({ default: true });
  });
});
