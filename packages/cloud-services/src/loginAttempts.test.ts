import { describe, expect, it } from "vitest";
import { Effect, Layer } from "effect";
import type { Schema } from "effect";
import { HttpRouter, HttpServerResponse } from "effect/http";
import { Db } from "@mattrax/enterprise-core";
import { signInFactorForPath } from "@mattrax/enterprise-backend";
import {
  LoginAttemptBackground,
  LoginAttemptDiagnostics,
  loginAttemptObserver,
} from "./loginAttempts.js";
import { normalisePath } from "./rateLimit.js";

const chrome =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

/** Let queued request work settle without a wall-clock sleep. */
const flush = () =>
  new Promise<void>((resolve) => {
    setImmediate(resolve);
  });

/** Serve one request through a router that has the observer and a fake database. */
const requestWith = async (
  rows: Array<Schema.Json>,
  response: Effect.Effect<HttpServerResponse.HttpServerResponse, unknown>,
  path: string,
  onWrite?: (row: Schema.Json) => void,
  headers: Record<string, string> = {
    "user-agent": chrome,
    "x-mattrax-client-address": "203.0.113.8",
  },
  write?: Effect.Effect<void, unknown>,
  warnings?: string[],
  onBackground?: (work: Effect.Effect<unknown>) => void,
): Promise<Response> => {
  const db = {
    insert: () => ({
      values: (row: Schema.Json) => {
        // Record only after the write succeeds: a hung or failed insert must
        // not make a timeout test look like it committed a row.
        const record = Effect.sync(() => {
          rows.push(row);
          onWrite?.(row);
        });

        return write ? write.pipe(Effect.andThen(record)) : record;
      },
    }),
    select: () => ({
      from: () => ({
        where: () => ({
          limit: () => Effect.succeed<Array<Schema.Json>>([]),
        }),
      }),
    }),
  };

  const endpoint = HttpRouter.add("POST", "/api/v1/completePasskeySignIn", response);

  const other = HttpRouter.add("POST", "/api/v1/getSession", HttpServerResponse.json({}));

  const diagnostics = warnings
    ? Layer.succeed(
        LoginAttemptDiagnostics,
        LoginAttemptDiagnostics.of({
          warn: (message) => Effect.sync(() => warnings.push(message)),
        }),
      )
    : Layer.empty;
  const background = onBackground
    ? Layer.succeed(
        LoginAttemptBackground,
        LoginAttemptBackground.of({ run: (work) => onBackground(work) }),
      )
    : Layer.empty;

  const app = Layer.mergeAll(loginAttemptObserver, endpoint, other, diagnostics, background).pipe(
    // SAFETY: the observer only calls the `insert`/`select` chains the fake
    // implements.
    Layer.provideMerge(Layer.succeed(Db, db as never)),
  );

  return Effect.runPromise(
    Effect.acquireUseRelease(
      // SAFETY: `toWebHandler` accepts the merged router layer; the fake `Db`
      // is the only service it cannot name here.
      Effect.sync(() => HttpRouter.toWebHandler(app as never, { disableLogger: true })),
      ({ handler }) =>
        Effect.promise(() =>
          handler(
            new Request(`http://localhost${path}`, {
              method: "POST",
              headers,
            }),
          ),
        ),
      ({ dispose }) => Effect.promise(dispose),
    ),
  );
};

/** The routes the tests use answer with a fixed JSON body. */
const request = (
  rows: Array<Schema.Json>,
  body: Schema.Json,
  path: string,
  onWrite?: (row: Schema.Json) => void,
  write?: Effect.Effect<void, unknown>,
  warnings?: string[],
  onBackground?: (work: Effect.Effect<unknown>) => void,
) =>
  requestWith(
    rows,
    HttpServerResponse.json(body),
    path,
    onWrite,
    undefined,
    write,
    warnings,
    onBackground,
  );

describe("login attempt observer", () => {
  it("stores no address when only spoofable forwarding headers are present", async () => {
    const rows: Array<Schema.Json> = [];
    let signalWrite!: () => void;
    const written = new Promise<void>((resolve) => {
      signalWrite = resolve;
    });
    const body = {
      _tag: "Success",
      value: {
        _tag: "Authenticated",
        session: {
          subjectId: "account-1",
          claims: { email: "owner@example.com" },
          assurance: { method: "passkey" },
        },
      },
    };

    await requestWith(
      rows,
      HttpServerResponse.json(body),
      "/api/v1/completePasskeySignIn",
      signalWrite,
      {
        "user-agent": chrome,
        "cf-connecting-ip": "203.0.113.200",
        "x-forwarded-for": "203.0.113.201",
        "x-real-ip": "203.0.113.202",
      },
    );

    await written;

    expect(rows).toMatchObject([{ accountId: "account-1", ip: null }]);
  });

  it("records a completed session without changing the response", async () => {
    const rows: Array<Schema.Json> = [];
    let signalWrite!: () => void;
    const written = new Promise<void>((resolve) => {
      signalWrite = resolve;
    });

    const body = {
      _tag: "Success",
      value: {
        _tag: "Authenticated",
        session: {
          subjectId: "account-1",
          claims: { email: "owner@example.com" },
          assurance: { method: "passkey" },
        },
      },
    };

    const response = await request(rows, body, "/api/v1/completePasskeySignIn", signalWrite);

    expect(response.status).toBe(200);
    expect(await response.json()).toEqual(body);

    await written;

    expect(rows).toMatchObject([
      {
        accountId: "account-1",
        email: "owner@example.com",
        success: true,
        method: "passkey",
        factor: "passkey",
        ip: "203.0.113.0/24",
      },
    ]);
  });

  it("leaves a streamed completion body intact", async () => {
    const rows: Array<Schema.Json> = [];
    let signalWrite!: () => void;
    const written = new Promise<void>((resolve) => {
      signalWrite = resolve;
    });

    const body = {
      _tag: "Success",
      value: {
        _tag: "Authenticated",
        session: {
          subjectId: "account-1",
          claims: { email: "owner@example.com" },
          assurance: { method: "passkey" },
        },
      },
    };

    // The auth library answers through `HttpServerResponse.fromWeb`, which wraps
    // a one-shot stream: reading it through `toWeb` would consume the body the
    // client still needs.
    const response = await requestWith(
      rows,
      Effect.succeed(
        HttpServerResponse.fromWeb(
          new Response(JSON.stringify(body), {
            headers: { "content-type": "application/json" },
          }),
        ),
      ),
      "/api/v1/completePasskeySignIn",
      signalWrite,
    );

    expect(response.status).toBe(200);
    expect(await response.json()).toEqual(body);

    await written;

    expect(rows).toHaveLength(1);
  });

  it("matches the route after case, duplicate-slash and trailing-slash normalisation", async () => {
    const rows: Array<Schema.Json> = [];
    let signalWrite!: () => void;
    const written = new Promise<void>((resolve) => {
      signalWrite = resolve;
    });

    const response = await request(
      rows,
      {
        _tag: "Success",
        value: {
          _tag: "Authenticated",
          session: {
            subjectId: "account-1",
            claims: { email: "owner@example.com" },
            assurance: { method: "passkey" },
          },
        },
      },
      "/API/V1//completePasskeySignIn/",
      signalWrite,
    );

    expect(response.status).toBe(200);

    await written;

    expect(rows).toHaveLength(1);
    expect(signInFactorForPath(normalisePath("/API/V1//completePasskeySignIn/"))).toBe("passkey");
  });

  it("does not store an unattributable rejection", async () => {
    const rows: Array<Schema.Json> = [];

    await request(
      rows,
      { _tag: "Failure", error: { _tag: "PasskeyRejected" } },
      "/api/v1/completePasskeySignIn",
    );

    await flush();

    expect(rows).toEqual([]);
  });

  it("ignores routes that are not sign-in completions", async () => {
    const rows: Array<Schema.Json> = [];

    await request(rows, { _tag: "Success" }, "/api/v1/getSession");

    await flush();

    expect(rows).toEqual([]);
  });

  it("owns the audit write: it completes before the response resolves", async () => {
    const rows: Array<Schema.Json> = [];
    const body = {
      _tag: "Success",
      value: {
        _tag: "Authenticated",
        session: {
          subjectId: "account-1",
          claims: { email: "owner@example.com" },
          assurance: { method: "passkey" },
        },
      },
    };

    const response = await request(
      rows,
      body,
      "/api/v1/completePasskeySignIn",
      undefined,
      Effect.sleep("10 millis"),
    );

    // No `flush()`: the request joined the write, so a host that freezes the
    // isolate when the response ends cannot drop it.
    expect(response.status).toBe(200);
    expect(rows).toHaveLength(1);
  });

  it("hands the audit write to the host keep-alive instead of waiting", async () => {
    const rows: Array<Schema.Json> = [];
    const background: Array<Effect.Effect<unknown>> = [];
    const body = {
      _tag: "Success",
      value: {
        _tag: "Authenticated",
        session: {
          subjectId: "account-1",
          claims: { email: "owner@example.com" },
          assurance: { method: "passkey" },
        },
      },
    };

    const startedAt = Date.now();
    const response = await request(
      rows,
      body,
      "/api/v1/completePasskeySignIn",
      undefined,
      Effect.never,
      undefined,
      (work) => background.push(work),
    );
    const elapsed = Date.now() - startedAt;

    expect(response.status).toBe(200);
    expect(elapsed).toBeLessThan(500);
    expect(background).toHaveLength(1);
    expect(rows).toEqual([]);
  });

  it("bounds a wedged audit write and reports the deadline", async () => {
    const rows: Array<Schema.Json> = [];
    const body = {
      _tag: "Success",
      value: {
        _tag: "Authenticated",
        session: {
          subjectId: "account-1",
          claims: { email: "owner@example.com" },
          assurance: { method: "passkey" },
        },
      },
    };

    const warnings: string[] = [];
    const startedAt = Date.now();
    const response = await request(
      rows,
      body,
      "/api/v1/completePasskeySignIn",
      undefined,
      Effect.never,
      warnings,
    );
    const elapsed = Date.now() - startedAt;

    expect(response.status).toBe(200);
    expect(elapsed).toBeGreaterThanOrEqual(900);
    expect(elapsed).toBeLessThan(3_000);
    // The row is only recorded after the write; `Effect.never` committed none.
    expect(rows).toEqual([]);
    expect(warnings.some((message) => message.includes("timed out"))).toBe(true);
  });

  it("never fails the sign-in when the audit write rejects", async () => {
    const rows: Array<Schema.Json> = [];
    const body = {
      _tag: "Success",
      value: {
        _tag: "Authenticated",
        session: {
          subjectId: "account-1",
          claims: { email: "owner@example.com" },
          assurance: { method: "passkey" },
        },
      },
    };

    const response = await request(
      rows,
      body,
      "/api/v1/completePasskeySignIn",
      undefined,
      Effect.fail(new Error("database unavailable")),
    );

    expect(response.status).toBe(200);
    expect(await response.json()).toEqual(body);
  });
});
