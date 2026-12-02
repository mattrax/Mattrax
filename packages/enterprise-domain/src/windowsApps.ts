import { Schema } from "effect";
import { NullableString } from "./Errors.js";
import { WindowsDetectionRule } from "./Application.js";

/**
 * The Windows agent's Win32 application channel.
 *
 * Windows MDM has no CSP that runs an installer, so a Win32 package is executed
 * by `mattraxd` running as SYSTEM. The agent polls
 * `GET /api/v1/windows-agent/apps`, downloads and verifies the package, runs
 * the command and posts the result to
 * `POST /api/v1/windows-agent/apps/results`. The same HMAC device bearer token
 * used by the script and activation channels authenticates both calls.
 */

export const WindowsAppCommandKind = Schema.Literals(["install", "uninstall"]);

export type WindowsAppCommandKind = typeof WindowsAppCommandKind.Type;

/**
 * One command handed to the agent.
 *
 * `commandId` is the `device_command` row id: the result is matched back to
 * it, so the agent must echo it unchanged. `context` is a literal because v1
 * only supports SYSTEM execution; a per-user install is rejected server-side
 * rather than run in the wrong session.
 */
export const WindowsAppCommandPayload = Schema.Struct({
  kind: WindowsAppCommandKind,
  applicationId: Schema.String,
  installerId: Schema.optional(NullableString),
  name: Schema.String,
  /** Stable identifier recorded as install provenance. */
  bundleId: Schema.String,
  version: Schema.optional(NullableString),
  /** HTTPS package URL. Install only. */
  url: Schema.optional(NullableString),
  /** SHA-256 hex the downloaded package must match. Install only. */
  sha256: Schema.optional(NullableString),
  /** File name used inside the agent's per-app temp directory. */
  fileName: Schema.optional(NullableString),
  /** Command line run after the package is downloaded, or on uninstall. */
  command: Schema.String,
  /** Directory the command runs in, relative to the package temp directory. */
  workingDirectory: Schema.optional(NullableString),
  successExitCodes: Schema.Array(Schema.Number),
  rebootExitCodes: Schema.Array(Schema.Number),
  detectionRules: Schema.Array(WindowsDetectionRule),
  context: Schema.Literal("system"),
  /** Wall-clock budget for the command. */
  timeoutSeconds: Schema.Number,
});

export type WindowsAppCommandPayload = typeof WindowsAppCommandPayload.Type;

export const WindowsAppAgentCommand = WindowsAppCommandPayload.pipe(
  Schema.fieldsAssign({ commandId: Schema.String }),
);

export type WindowsAppAgentCommand = typeof WindowsAppAgentCommand.Type;

export const WindowsAppAgentSyncResponse = Schema.Struct({
  commands: Schema.Array(WindowsAppAgentCommand),
});

export type WindowsAppAgentSyncResponse = typeof WindowsAppAgentSyncResponse.Type;

/**
 * `installed` and `removed` are the success outcomes for an install and an
 * uninstall. `pending-reboot` means a reboot code (3010) was returned before
 * detection could observe the change; it is an accepted success with
 * `rebootRequired` and is not retried. `not-detected` means the command ran
 * but the detection rules still (install) or no longer (uninstall) disagree; it
 * is a failure. `unsupported` means the rules could not be evaluated at all
 * and is never treated as success.
 */
export const WindowsAppOutcome = Schema.Literals([
  "installed",
  "removed",
  "pending-reboot",
  "not-detected",
  "failed",
  "unsupported",
]);

export type WindowsAppOutcome = typeof WindowsAppOutcome.Type;

export const WindowsAppDetectionResult = Schema.Struct({
  /** Stable description of the rule that was evaluated. */
  rule: Schema.String,
  detected: Schema.Boolean,
  detail: Schema.optional(NullableString),
});

export type WindowsAppDetectionResult = typeof WindowsAppDetectionResult.Type;

export const WindowsAppResultRequest = Schema.Struct({
  commandId: Schema.String,
  applicationId: Schema.String,
  kind: WindowsAppCommandKind,
  outcome: WindowsAppOutcome,
  exitCode: Schema.optional(Schema.NullOr(Schema.Number)),
  /** Version the detection rules reported, when they expose one. */
  version: Schema.optional(NullableString),
  rebootRequired: Schema.optional(Schema.Boolean),
  /** True for 1618: another installation is in progress; retry later. */
  retryable: Schema.optional(Schema.Boolean),
  detection: Schema.Array(WindowsAppDetectionResult),
  stdout: Schema.optional(Schema.String),
  stderr: Schema.optional(Schema.String),
  detail: Schema.optional(NullableString),
  durationMs: Schema.optional(Schema.NullOr(Schema.Number)),
  occurredAt: Schema.optional(NullableString),
});

export type WindowsAppResultRequest = typeof WindowsAppResultRequest.Type;

export const WindowsAppResultResponse = Schema.Struct({
  status: Schema.Literal("ok"),
  duplicate: Schema.Boolean,
  outcome: WindowsAppOutcome,
});

export type WindowsAppResultResponse = typeof WindowsAppResultResponse.Type;
