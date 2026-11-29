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
