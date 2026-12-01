import { afterEach, describe, expect, it, vi } from "vitest";
import { installGlobals } from "../../../../packages/config/testing/globals.ts";
import { recorder } from "../../../../packages/config/testing/recorder.ts";
import { createSessionStore } from "./auth";
import { SESSION_PRESENCE_COOKIE } from "./session-presence";

const NativeRequest = globalThis.Request;

const session = {
  sessionId: "session-1",
  subjectId: "account-1",
  claims: { name: "Ada", email: "ada@example.com", emailVerified: true },
};

let restoreGlobals = () => {};

const setBrowser = (cookie: string, respond: () => Promise<Response>) => {
  const fetch = recorder(async () => respond());

  restoreGlobals();
  restoreGlobals = installGlobals({
    document: { cookie },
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

  return fetch;
};

afterEach(() => {
  restoreGlobals();
  restoreGlobals = () => {};
});

describe("client session loading", () => {
  it("settles signed out without an auth request when presence is missing", async () => {
    const fetch = setBrowser("", async () => Response.json(null));
    const store = createSessionStore(undefined);

    store.ensureLoaded();

    expect(fetch).not.toHaveBeenCalled();
    expect(store.data()).toBeNull();
    expect(store.pending()).toBe(false);
  });

  it("skips the auth request when presence has expired", async () => {
    const fetch = setBrowser(
      `${SESSION_PRESENCE_COOKIE}=v1.${Date.now() - 60_000}`,
      async () => Response.json(null),
    );
    const store = createSessionStore(undefined);

    store.ensureLoaded();

    expect(fetch).not.toHaveBeenCalled();
    expect(store.data()).toBeNull();
  });

  it("still resolves the session when presence is active", async () => {
    const fetch = setBrowser(
      `${SESSION_PRESENCE_COOKIE}=v1.${Date.now() + 60_000}`,
      async () => Response.json({ _tag: "Success", value: session }),
    );
    const store = createSessionStore(undefined);

    store.ensureLoaded();
    await vi.waitFor(() => expect(store.data()).toMatchObject({ subjectId: "account-1" }));

    expect(fetch).toHaveBeenCalledTimes(1);
  });
});
