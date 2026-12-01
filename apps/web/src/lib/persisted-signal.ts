import { makePersisted } from "@solid-primitives/storage";
import { createSignal } from "solid-js";
import type { Signal } from "solid-js";

/**
 * A browser storage area narrowed to the calls a persisted signal needs.
 *
 * Tests pass a plain object; production passes `window.localStorage`.
 */
export type PersistedSignalStorage = Pick<Storage, "getItem" | "setItem" | "removeItem">;

/**
 * Resolve `localStorage` without throwing.
 *
 * Safari with cookies blocked throws on the property access itself, so simply
 * checking for the global is not enough. An unavailable store means the signal
 * still works for this page load; it just is not remembered.
 */
export const browserPersistedStorage = (): PersistedSignalStorage | undefined => {
  if (typeof window === "undefined") return undefined;

  try {
    return window.localStorage;
  } catch {
    return undefined;
  }
};

/**
 * Treat read/write failures as "not persisted".
 *
 * `makePersisted` writes on every setter call and reads while it is created;
 * neither path catches. Private mode, a full quota or a read-only policy must
 * not turn a UI preference into an exception, so the storage is guarded here.
 */
const guardedStorage = (storage: PersistedSignalStorage): PersistedSignalStorage => ({
  getItem: (key) => {
    try {
      return storage.getItem(key);
    } catch {
      return null;
    }
  },
  setItem: (key, value) => {
    try {
      storage.setItem(key, value);
    } catch {
      // The in-memory signal still updates.
    }
  },
  removeItem: (key) => {
    try {
      storage.removeItem(key);
    } catch {
      // Best effort.
    }
  },
});

export type CreatePersistedSignalOptions<T> = {
  /** Storage key. An absent key keeps the signal in memory only. */
  readonly key: string | undefined;
  /** Initial value, also used when the stored value is absent or malformed. */
  readonly initial: T;
  /** Decode one raw value; return undefined for anything that must be ignored. */
  readonly decode: (raw: string | null) => T | undefined;
  readonly serialize?: (value: T) => string;
  /** Injection seam for tests. Production resolves `window.localStorage`. */
  readonly storage?: PersistedSignalStorage;
};

/**
 * A signal whose writes are mirrored to browser storage.
 *
 * Unlike a raw `makePersisted` call this stays usable when storage is missing
 * or throws, and it decodes through the caller's schema instead of trusting
 * whatever JSON is under the key. Both matter for the dashboard: the same keys
 * are edited by older releases and by other tabs.
 */
export function createPersistedSignal<T>(options: CreatePersistedSignalOptions<T>): Signal<T> {
  const storage = options.storage ?? browserPersistedStorage();

  // makePersisted intentionally falls back to `globalThis.localStorage` when
  // no storage is supplied, so an unavailable store must bypass it entirely.
  //
  // The cast selects Solid's value overload: it excludes function values, and a
  // persisted preference is never a function.
  if (!options.key || !storage) return createSignal<T>(options.initial as never);

  const guarded = guardedStorage(storage);
  const initial = options.decode(guarded.getItem(options.key)) ?? options.initial;

  const [get, set] = makePersisted(createSignal<T>(initial as never), {
    name: options.key,
    storage: guarded,
    serialize: options.serialize,
    deserialize: (raw) => options.decode(raw) ?? options.initial,
  });

  return [get, set];
}
