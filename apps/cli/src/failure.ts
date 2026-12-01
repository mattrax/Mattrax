import { Effect, Schema } from "effect";
import { errorLine } from "./output.ts";
import { redactSecrets } from "./redact.ts";

/** A handler-level failure that the CLI formats once, without a stack trace. */
export class CliFailure extends Schema.TaggedError<CliFailure>()("CliFailure", {
  message: Schema.String,
  /** Extra guidance printed under the error. */
  hint: Schema.optional(Schema.String),
  /** Override the process exit code (defaults to 1). */
  exitCode: Schema.optional(Schema.Number),
  /** The handler already rendered the failure; do not print it twice. */
  silent: Schema.optional(Schema.Boolean),
}) {}

/**
 * The file is not a Mattrax archive, or its envelope is damaged. The passphrase
 * was not, or could not be, tried.
 */
export class MalformedArchive extends Schema.TaggedError<MalformedArchive>()("MalformedArchive", {
  message: Schema.String,
}) {}

/** The archive is well-formed but the passphrase does not decrypt it. */
export class BadPassphrase extends Schema.TaggedError<BadPassphrase>()("BadPassphrase", {
  message: Schema.String,
}) {}

export interface FormattedCliFailure {
  readonly lines: ReadonlyArray<string>;
  readonly exitCode: number;
}

/**
 * The single renderer for a `CliFailure`. Both the message and the hint pass
 * through the secret redactor so the top-level handler, a command that catches
 * its own failure and a test all print the same safe text.
 */
export const formatCliFailure = (error: CliFailure): FormattedCliFailure => {
  const lines: string[] = [];

  if (!error.silent) lines.push(redactSecrets(error.message));
  if (error.hint) lines.push(redactSecrets(error.hint));

  return { lines, exitCode: error.exitCode ?? 1 };
};

/** The process-level `CliFailure` handler: diagnostics to stderr, exit code. */
export const handleCliFailure = (error: CliFailure) =>
  Effect.gen(function* () {
    const failure = formatCliFailure(error);

    yield* Effect.forEach(failure.lines, errorLine, { discard: true });

    process.exitCode = failure.exitCode;
  });
