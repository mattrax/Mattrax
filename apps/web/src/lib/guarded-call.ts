import { Context, Effect, Layer, Option, Schema } from "effect";
import type { ApprovalRetryInput } from "~/lib/approval-retry";
import { ApprovalRequiredError, registerApprovalRetry } from "~/lib/approval-retry";
import { approvalFailure, errorTag, raisedFailure, stepUpFailure } from "~/lib/errors";
import {
  requestStepUp,
  stepUpGrant,
  StepUpActionSchema,
  StepUpMethodSchema,
} from "~/lib/step-up-bus";
import type { StepUpAction } from "~/lib/step-up-bus";

const decodeAction = Schema.decodeUnknownOption(StepUpActionSchema);
const decodeMethods = Schema.decodeUnknownOption(Schema.Array(StepUpMethodSchema));

/** Which guarded policy applies to a call, if any. */
export type GuardedCallOptions = {
  /** The action a recent step-up is required for; false when none. */
  readonly stepUp?: StepUpAction | false;
  /** Approval-page action name when it differs from the step-up action. */
  readonly approvalAction?: string;
};

/**
 * Replays the original call. The grant and approval are passed separately so
 * the state machine owns when each is added, and the call itself only has to
 * preserve its own payload.
 */
export type GuardedAttempt<A> = (
  grant: string | undefined,
  approval: ApprovalRetryInput | undefined,
) => Promise<A>;

export type GuardedCallInput<A> = {
  readonly options?: GuardedCallOptions;
  readonly attempt: GuardedAttempt<A>;
};

type GuardedDependencies = {
  readonly requestStepUp: typeof requestStepUp;
  readonly stepUpGrant: typeof stepUpGrant;
  readonly registerApprovalRetry: typeof registerApprovalRetry;
};

export type GuardedCallShape = {
  /**
   * The one retry policy shared by auth flows and enterprise endpoints:
   * an approval refusal is surfaced with its request handle, and a step-up
   * refusal prompts once and replays the call once.
   */
  readonly run: <A>(input: GuardedCallInput<A>) => Effect.Effect<A, unknown>;
};

/**
 * The guarded-call service. Both facades run through this shape; tests provide
 * a fake implementation through the Effect context instead of replacing the
 * real transport or the step-up bus.
 */
export class GuardedCall extends Context.Service<GuardedCall, GuardedCallShape>()(
  "mattrax/web/GuardedCall",
) {}

export const makeGuardedCall = (
  dependencies: Partial<GuardedDependencies> = {},
): GuardedCallShape => {
  const request = dependencies.requestStepUp ?? requestStepUp;
  const grantFor = dependencies.stepUpGrant ?? stepUpGrant;
  const rememberRetry = dependencies.registerApprovalRetry ?? registerApprovalRetry;

  const attemptOnce = <A>(attempt: GuardedAttempt<A>, grant: string | undefined, approval?: ApprovalRetryInput) =>
    Effect.tryPromise({
      try: () => attempt(grant, approval),
      catch: (error) => error,
    });

  const run = <A>(
    input: GuardedCallInput<A>,
    approval?: ApprovalRetryInput,
  ): Effect.Effect<A, unknown> => {
    const action = input.options?.stepUp || undefined;

    const runGuarded = Effect.gen(function* () {
      const first = yield* attemptOnce(input.attempt, grantFor(action), approval).pipe(
        Effect.catch((error): Effect.Effect<A, unknown> => {
          const failure = raisedFailure(error);

          if (errorTag(failure) === "ApprovalRequired") {
            const fields = approvalFailure(failure);
            const requestId = fields.requestId;

            if (requestId) {
              const status = fields.status === "approved" ? "approved" : "pending";

              rememberRetry({
                requestId,
                action: input.options?.approvalAction ?? action ?? "approval",
                // Replaying goes through this service again, so an approved
                // call that now needs a step-up gets the same prompt.
                retry: async (next) => {
                  await Effect.runPromise(run(input, next));
                },
              });

              return Effect.fail(
                new ApprovalRequiredError({
                  message:
                    status === "approved"
                      ? "This request is approved. Retry with this approval."
                      : "This action needs approval from another administrator.",
                  requestId,
                  status,
                }),
              );
            }

            return Effect.fail(error);
          }

          if (errorTag(failure) !== "StepUpRequired") return Effect.fail(error);

          const fields = stepUpFailure(failure);
          const required = Option.getOrUndefined(decodeAction(fields.action)) ?? action;

          if (!required) return Effect.fail(error);

          const methods = Option.getOrUndefined(decodeMethods(fields.methods));

          return Effect.tryPromise({
            try: async () => {
              const grant = await request(required, methods);

              // Retry exactly once. A second refusal is surfaced unchanged;
              // the dialog has already been shown for this action.
              return await input.attempt(grant, approval);
            },
            catch: (retryError) => retryError,
          });
        }),
      );

      return first;
    });

    return runGuarded as Effect.Effect<A, unknown>;
  };

  return { run };
};

const defaultGuardedCall = makeGuardedCall();

/** The application's shared implementation, bound to the browser step-up bus. */
export const guardedCallLayer = Layer.succeed(GuardedCall, defaultGuardedCall);

/** Run one guarded call with the application's shared policy. */
export const runGuarded = <A>(input: GuardedCallInput<A>): Promise<A> =>
  Effect.runPromise(defaultGuardedCall.run(input));
