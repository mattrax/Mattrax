import { Effect, Layer } from "effect";
import { HttpClient } from "effect/http";

/**
 * A test HttpClient that fails if a test accidentally performs network I/O.
 * Route tests still have the client in their request context, which is the
 * requirement these layers are exercising.
 */
export const HttpClientTest = Layer.succeed(
  HttpClient.HttpClient,
  HttpClient.make(() => Effect.die(new Error("unexpected HTTP request in test"))),
);
