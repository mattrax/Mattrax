import { Layer } from "effect";
import { HttpRouter, HttpServer } from "effect/http";
import { describe, expect, it } from "vitest";
import { Db } from "@mattrax/enterprise-core";
import {
  ANDROID_PUBSUB_MAX_BODY_BYTES,
  androidRoutes,
} from "@mattrax/enterprise-api";
import { makeDb } from "./helpers.js";

const origin = "https://mattrax.test";

const makeHandler = () =>
  HttpRouter.toWebHandler(
    androidRoutes({ origin }).pipe(
      Layer.provideMerge(Layer.succeed(Db, makeDb() as never)),
      Layer.provide(HttpServer.layerServices),
    ) as never,
    { disableLogger: true },
  );

const post = (body: BodyInit, headers: Record<string, string> = {}) =>
  new Request(`${origin}/api/v1/android/pubsub`, {
    method: "POST",
    body,
    headers,
  });

describe("Android Pub/Sub request body cap", () => {
  it("returns 413 before OIDC verification when a chunked body exceeds the cap", async () => {
    const { handler, dispose } = makeHandler();

    try {
      // No Authorization header and no Android config: if the handler ran it
      // would answer 401 or 503, never 413. Node does not add Content-Length
      // for a Uint8Array body, so this exercises the stream cap rather than the
      // declared-length fast path.
      const response = await handler(post(new Uint8Array(ANDROID_PUBSUB_MAX_BODY_BYTES + 1)));

      expect(response.status).toBe(413);
    } finally {
      await dispose();
    }
  });

  it("rejects a declared oversized Content-Length without reading the body", async () => {
    const { handler, dispose } = makeHandler();

    try {
      const response = await handler(
        post("{}", {
          "content-length": String(ANDROID_PUBSUB_MAX_BODY_BYTES + 1),
        }),
      );

      expect(response.status).toBe(413);
    } finally {
      await dispose();
    }
  });

  it("returns 400 rather than 413 when the body stream fails before the cap", async () => {
    const { handler, dispose } = makeHandler();

    try {
      const body = new ReadableStream<Uint8Array>({
        pull(controller) {
          controller.error(new Error("upload aborted"));
        },
      });
      const request = new Request(`${origin}/api/v1/android/pubsub`, {
        method: "POST",
        body,
        // Node requires this for a ReadableStream request body; the DOM typings
        // do not expose it yet.
        duplex: "half",
      } as RequestInit);
      const response = await handler(request);

      // A truncated upload is a client error, not an oversized body. It must not
      // be indistinguishable from the 413 cap response.
      expect(response.status).toBe(400);
    } finally {
      await dispose();
    }
  });

  it("accepts a body exactly at the cap", async () => {
    const { handler, dispose } = makeHandler();

    try {
      // No Android config, so reaching the handler answers 503. A 413 here
      // would mean the boundary is treated as over the cap.
      const response = await handler(post(new Uint8Array(ANDROID_PUBSUB_MAX_BODY_BYTES)));

      expect(response.status).toBe(503);
    } finally {
      await dispose();
    }
  });

  it("still verifies an in-cap body instead of rejecting it on size", async () => {
    const { handler, dispose } = makeHandler();

    try {
      // Without Android configuration the handler stops before OIDC verification,
      // which proves a normal-sized body reached handleAndroidPubSub.
      const response = await handler(post("{}"));

      expect(response.status).toBe(503);
    } finally {
      await dispose();
    }
  });
});
