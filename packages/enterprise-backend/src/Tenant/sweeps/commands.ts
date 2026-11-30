import { Effect } from "effect";
import { Db } from "@mattrax/enterprise-core";
import { sweepDeviceCommands } from "@mattrax/mdm-core";
import {
  sweepWindowsStateCommands,
  WINDOWS_STATE_COMMAND_RETENTION_DAYS,
} from "@mattrax/mdm-windows";
import { sweepScriptExecutions } from "../../Policy/scripts.ts";

export type CommandSweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
  /**
   * Terminal device-command rows older than this many days are deleted.
   * Defaults to 90. Active commands are never pruned; they expire first.
   * Set to `0` to keep command history indefinitely.
   */
  readonly commandRetentionDays?: number;
  /**
   * Windows policy and inventory command rows older than this many days are
   * deleted. Defaults to `WINDOWS_STATE_COMMAND_RETENTION_DAYS` (30). These
   * rows are regenerated from device state on every check-in, so they are
   * ephemeral delivery bookkeeping rather than an action queue. Set to `0` to
   * keep them indefinitely.
   */
  readonly windowsCommandRetentionDays?: number;
  /**
   * Terminal script-execution rows older than this many days are deleted.
   * Defaults to 30. Queued runs expire first; they are never pruned while
   * active. Set to `0` to keep script results indefinitely.
   */
  readonly scriptExecutionRetentionDays?: number;
};

export type CommandSweepResult = {
  /** Active commands whose delivery deadline elapsed during this run. */
  readonly expiredCommands: number;
  /** Terminal command rows deleted by retention. */
  readonly purgedCommands: number;
  /** Uninstall rows whose inventory deadline passed without a report. */
  readonly failedUninstalls: number;
  /** Windows state-generated command rows deleted by retention. */
  readonly purgedWindowsCommands: number;
  /** Queued script runs whose deadline elapsed during this run. */
  readonly expiredScriptRuns: number;
  /** Terminal script-execution rows deleted by retention. */
  readonly purgedScriptRuns: number;
};

/**
 * Device command and script queue housekeeping.
 *
 * Android commands are issued directly and rely on a Pub/Sub notification to
 * become terminal; if that never arrives the row would stay `sent` forever.
 * The generic sweep applies every command's delivery deadline regardless of
 * platform, then prunes terminal history past retention. Windows policy and
 * inventory rows are regenerated from device state on every check-in and are
 * written without an expiry, so the generic sweep never classifies them as
 * terminal; prune them by age with their own bound. Script runs that no device
 * collected before their deadline must not fire weeks later, and script output
 * can be large, so terminal results are pruned on the same schedule.
 */
export const runCommandSweep = (
  options: CommandSweepOptions = {},
): Effect.Effect<CommandSweepResult, unknown, Db> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();
    const commandRetentionDays = options.commandRetentionDays ?? 90;
    const result = {
      expiredCommands: 0,
      purgedCommands: 0,
      failedUninstalls: 0,
      purgedWindowsCommands: 0,
      expiredScriptRuns: 0,
      purgedScriptRuns: 0,
    };

    const commands = yield* sweepDeviceCommands(db, {
      now,
      retentionDays: commandRetentionDays,
    });

    result.expiredCommands = commands.expired;
    result.purgedCommands = commands.pruned;
    result.failedUninstalls = commands.failedUninstalls;

    const windowsCommands = yield* sweepWindowsStateCommands(db, {
      now,
      retentionDays: options.windowsCommandRetentionDays ?? WINDOWS_STATE_COMMAND_RETENTION_DAYS,
    });

    result.purgedWindowsCommands = windowsCommands.pruned;

    const scriptRuns = yield* sweepScriptExecutions(db, {
      now,
      retentionDays: options.scriptExecutionRetentionDays,
    });

    result.expiredScriptRuns = scriptRuns.expired;
    result.purgedScriptRuns = scriptRuns.pruned;

    return result;
  });
