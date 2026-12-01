import { afterEach, describe, expect, it, vi } from "vitest";
import { installGlobals } from "../../../../packages/config/testing/globals.ts";
import { recorder } from "../../../../packages/config/testing/recorder.ts";
import { createSessionStore } from "./auth";
import { SESSION_PRESENCE_COOKIE } from "./session-presence";

const NativeRequest = globalThis.Request;

// Effect's fetch layer can hold the first `globalThis.fetch` it builds against,
// so every test reuses one recorder (like the auth transport tests) instead of
// installing a new function it would ignore.
const fetch = recorder(async () => Response.json(null));

const session = {
  sessionId: "session-1",
  subjectId: "account-1",
  claims: { name: "Ada", email: "ada@example.com", emailVerified: true },
};

let restoreGlobals = () => {};

const setBrowser = (cookie: string, respond: () => Promise<Response>, pathname = "/") => {
  fetch.mockClear().mockImplementation(async () => respond());
  const document = { cookie };

  restoreGlobals();
  restoreGlobals = installGlobals({
    document,
    location: { pathname },
    fetch,
    Request: class extends NativeRequest {
      constructor(input: RequestInfo | URL, init?: RequestInit) {
        super(
          typeof input === "string" && input.startsWith("/")
            ? new URL(input, "https://mattrax.test")
            : input,
          init,
        );
      }
    },
  });

  return { document, fetch };
};

afterEach(() => {
  restoreGlobals();
  restoreGlobals = () => {};
});

describe("client session loading", () => {
  it("settles signed out without an auth request on a public page", async () => {
    const { fetch } = setBrowser("", async () => Response.json(null));
    const store = createSessionStore(undefined);

    store.ensureLoaded();

    expect(fetch).not.toHaveBeenCalled();
    expect(store.data()).toBeNull();
    expect(store.pending()).toBe(false);
  });

  it("skips the auth request on a public page when presence has expired", async () => {
    const { fetch } = setBrowser(`${SESSION_PRESENCE_COOKIE}=v1.${Date.now() - 60_000}`, async () =>
      Response.json(null),
    );
    const store = createSessionStore(undefined);

    store.ensureLoaded();

    expect(fetch).not.toHaveBeenCalled();
    expect(store.data()).toBeNull();
  });

  it("still asks the API on a dashboard page without a presence cookie", async () => {
    const { fetch } = setBrowser(
      "",
      async () => Response.json({ _tag: "Success", value: session }),
      "/t/acme",
    );
    const store = createSessionStore(undefined);

    store.ensureLoaded();
    await vi.waitFor(() => expect(store.data()).toMatchObject({ subjectId: "account-1" }));

    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it("does not latch a signed-out public fast path, so a later check can retry", async () => {
    const { document, fetch } = setBrowser("", async () =>
      Response.json({ _tag: "Success", value: session }),
    );
    const store = createSessionStore(undefined);

    store.ensureLoaded();
    expect(store.data()).toBeNull();
    expect(fetch).not.toHaveBeenCalled();

    // The user signs in elsewhere in the browser; the presence shadow appears.
    document.cookie = `${SESSION_PRESENCE_COOKIE}=v1.${Date.now() + 60_000}`;
    store.ensureLoaded();
    await vi.waitFor(() => expect(store.data()).toMatchObject({ subjectId: "account-1" }));

    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it("still resolves the session on a public page when presence is active", async () => {
    const { fetch } = setBrowser(`${SESSION_PRESENCE_COOKIE}=v1.${Date.now() + 60_000}`, async () =>
      Response.json({ _tag: "Success", value: { ...session, subjectId: "account-5" } }),
    );
    const store = createSessionStore(undefined);

    store.ensureLoaded();
    await vi.waitFor(() => expect(store.data()).toMatchObject({ subjectId: "account-5" }));

    expect(fetch).toHaveBeenCalledTimes(1);
  });
});
