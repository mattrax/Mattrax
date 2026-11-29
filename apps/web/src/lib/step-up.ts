import type { PublicKeyCredentialRequestOptionsJSON } from "@simplewebauthn/browser";
import {
  StepUpGrantResponse,
  StepUpMethods,
  StepUpPasskeyStarted,
  StepUpRequired,
} from "@mattrax/enterprise-domain/client";
import { Effect, Layer, Option, Schema } from "effect";
import { HttpBody, HttpClient, HttpClientRequest, HttpClientResponse } from "effect/http";
import { webHttpClientLayer } from "~/lib/web-http";
import { errorPresentation, errorTag, raisedFailure, stepUpFailure } from "~/lib/errors";
import {
  requestStepUp,
  stepUpGrant,
  STEP_UP_METHODS,
  StepUpActionSchema,
  StepUpMethodSchema,
} from "~/lib/step-up-bus";
import type { StepUpAction, StepUpMethod } from "~/lib/step-up-bus";

/**
 * WebAuthn authentication options.
 *
 * The domain keeps the field as JSON so the browser bundle stays free of the
 * passkey server implementation. This guard checks the fields the browser
 * helper dereferences and passes the object through unchanged.
 */
const PasskeyRequestOptions = Schema.declare(
  (input: unknown): input is PublicKeyCredentialRequestOptionsJSON =>
    typeof input === "object" &&
    input !== null &&
    !Array.isArray(input) &&
    "challenge" in input &&
    typeof input.challenge === "string" &&
    "rpId" in input &&
    typeof input.rpId === "string",
);

const FailureEnvelope = Schema.Struct({
  _tag: Schema.Literal("Failure"),
  message: Schema.optional(Schema.String),
  error: Schema.optional(Schema.Unknown),
});

const isFailureEnvelope = Schema.is(FailureEnvelope);

const decodeAction = Schema.decodeUnknownOption(StepUpActionSchema);

const decodeMethods = Schema.decodeUnknownOption(Schema.Array(StepUpMethodSchema));

const errorName = (error: unknown): string | undefined => {
  if (typeof error !== "object" || error === null || !("name" in error)) return undefined;

  return typeof error.name === "string" ? error.name : undefined;
};

/** Native passkey dismissal surfaces as NotAllowedError, sometimes wrapped. */
export const isPasskeyCancellation = (error: unknown): boolean => {
  if (errorName(error) === "NotAllowedError") return true;

  const cause =
    typeof error === "object" && error !== null && "cause" in error ? error.cause : undefined;

  return errorName(cause) === "NotAllowedError";
};

const stepUpPath = (path: string) => `/api/v1/account/step-up${path}`;

/**
 * Build the step-up client over an HTTP layer.
 *
 * The app binds it to the browser fetch client below. Tests provide a fake
 * `HttpClient` layer instead, so the decode boundaries are exercised without
 * replacing a module or the global fetch.
 */
export const makeStepUpClient = (httpClient: Layer.Layer<HttpClient.HttpClient>) => {
  const call = <S extends Schema.ConstraintDecoder<unknown>>(
    schema: S,
    path: string,
    body?: Schema.Json,
  ): Promise<S["Type"]> => {
    const headers = {
      "x-effect-auth-csrf": "1",
      ...(body === undefined ? {} : { "content-type": "application/json" }),
    };

    const effect: Effect.Effect<S["Type"], Error | StepUpRequired, HttpClient.HttpClient> =
      Effect.gen(function* () {
        const client = yield* HttpClient.HttpClient;
        const response = yield* client
          .execute(
            HttpClientRequest.make(body === undefined ? "GET" : "POST")(stepUpPath(path), {
              headers,
              ...(body === undefined ? {} : { body: HttpBody.jsonUnsafe(body) }),
            }),
          )
          .pipe(
            Effect.catch(() => Effect.fail(new Error("The step-up service could not be reached"))),
          );
        const raw = yield* HttpClientResponse.schemaBodyJson(Schema.Json)(response).pipe(
          Effect.catch(() => Effect.succeed(null)),
        );
        const failed = isFailureEnvelope(raw);

        if (response.status < 200 || response.status >= 300 || failed) {
          const failure = failed ? raw.error : raw;
          const failureValue = raisedFailure(failure);
          const action = Option.getOrUndefined(decodeAction(stepUpFailure(failureValue).action));
          const methods = Option.getOrUndefined(decodeMethods(stepUpFailure(failureValue).methods));
          const message = errorPresentation(
            failureValue,
            "We couldn't confirm that action. Try again.",
          ).message;

          if (errorTag(failureValue) === "StepUpRequired" && action !== undefined)
            return yield* Effect.fail(
              new StepUpRequired({ message, action, methods: methods ?? [] }),
            );

          return yield* Effect.fail(new Error(message));
        }

        return yield* Schema.decodeUnknownEffect(schema)(raw).pipe(
          Effect.catch(() =>
            Effect.fail(
              new Error("The step-up service returned an unexpected response. Try again."),
            ),
          ),
        );
      });

    return Effect.runPromise(effect.pipe(Effect.provide(httpClient)));
  };

  const stepUpMethods = () => call(StepUpMethods, "");

  /**
   * Run the interactive part of a step-up. The caller (the dialog) already
   * knows which factors the account has; this only performs the ceremony and
   * returns a grant, which is bound to the session and the action.
   */
  const performStepUp = async (
    action: StepUpAction,
    method: StepUpMethod,
    input: { code?: string },
  ): Promise<StepUpGrantResponse> => {
    if (method === "totp")
      return call(StepUpGrantResponse, "/totp", { code: input.code ?? "", action });

    const started = await call(StepUpPasskeyStarted, "/passkey/begin", { action });
    const optionsJSON = Option.getOrUndefined(
      Schema.decodeUnknownOption(PasskeyRequestOptions)(started.options),
    );

    if (!optionsJSON)
      throw new Error("The step-up service returned an unexpected response. Try again.");

    let response: unknown;

    try {
      const { startAuthentication } = await import("@simplewebauthn/browser");
      response = await startAuthentication({
        optionsJSON,
        useBrowserAutofill: false,
      });
    } catch (error) {
      throw new Error(
        isPasskeyCancellation(error)
          ? "Passkey confirmation cancelled."
          : "That passkey wasn't confirmed. Try again or use another method.",
        { cause: error },
      );
    }

    return call(StepUpGrantResponse, "/passkey/complete", {
      stepUpToken: started.stepUpToken,
      response: JSON.stringify(response),
    });
  };

  /**
   * Return a cached grant for `action`, or prompt for one with the factors the
   * account actually has. Used by flows that carry the grant as an action proof
   * rather than as a request header.
   */
  const requireStepUpGrant = async (action: StepUpAction): Promise<string> => {
    const cached = stepUpGrant(action);

    if (cached) return cached;

    let methods: ReadonlyArray<StepUpMethod> | undefined;

    try {
      const available = await call(StepUpMethods, "");
      methods = STEP_UP_METHODS.filter((method) => available[method]);
    } catch {
      // Fall back to offering every method; the dialog reports a rejection.
    }

    return requestStepUp(action, methods);
  };

  /**
   * Retry a request that failed with `StepUpRequired` after the user confirms a
   * factor. Non-step-up failures pass through unchanged.
   */
  const withStepUp = async <T>(
    action: StepUpAction,
    run: (grant: string | undefined) => Promise<T>,
  ): Promise<T> => {
    try {
      return await run(stepUpGrant(action));
    } catch (error) {
      const failure = raisedFailure(error);

      if (errorTag(failure) !== "StepUpRequired") throw error;

      const fields = stepUpFailure(failure);
      const required = Option.getOrUndefined(decodeAction(fields.action)) ?? action;
      const methods = Option.getOrUndefined(decodeMethods(fields.methods));

      return run(await requestStepUp(required, methods));
    }
  };

  return { stepUpMethods, performStepUp, requireStepUpGrant, withStepUp };
};

const browserStepUp = makeStepUpClient(webHttpClientLayer);

export const stepUpMethods = browserStepUp.stepUpMethods;

export const performStepUp = browserStepUp.performStepUp;

export const requireStepUpGrant = browserStepUp.requireStepUpGrant;

export const withStepUp = browserStepUp.withStepUp;
