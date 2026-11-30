import { Effect, Layer } from "effect";
import { HttpClient } from "effect/http";

/** Fails the test if a Windows route unexpectedly performs network I/O. */
export const HttpClientTest = Layer.succeed(
  HttpClient.HttpClient,
  HttpClient.make(() => Effect.die(new Error("unexpected HTTP request in test"))),
);
