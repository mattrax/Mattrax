/**
 * Types for a Mattrax TypeScript script.
 *
 * A script is a single file with no imports. The runtime provides `console`
 * and the `mattrax` host object; there is no filesystem, network or process
 * API. Reference this package to get completion for the host:
 *
 * ```ts
 * import type { MattraxScriptHost } from "@mattrax/scripts";
 *
 * const host: MattraxScriptHost = mattrax;
 * console.log(host.env.HOSTNAME);
 * ```
 *
 * The server compiles the body when the script is saved, so the source may use
 * TypeScript syntax freely. This package describes only the runtime surface; it
 * is not a runtime implementation.
 */

export const SCRIPT_TRIGGER_TYPES = [
  "manual",
  "cron",
  "interval",
  "login",
  "logout",
  "network-change",
  "install",
] as const;

export type ScriptTriggerType = (typeof SCRIPT_TRIGGER_TYPES)[number];

export const SCRIPT_RUN_AS = ["root", "user"] as const;

export type ScriptRunAs = (typeof SCRIPT_RUN_AS)[number];

/** Environment names every run receives in addition to the operator's entries. */
export type MattraxRuntimeEnvironment = {
  readonly MATTRAX_TRIGGER_TYPE: ScriptTriggerType;
  readonly MATTRAX_SCRIPT_ID: string;
  readonly MATTRAX_RUN_AS: ScriptRunAs;
};

/**
 * The `mattrax` global. `env` also contains every environment entry the
 * operator configured for the script, so its index signature is
 * `string | undefined`.
 */
export interface MattraxScriptHost {
  readonly env: Readonly<
    Record<string, string | undefined> & {
      readonly MATTRAX_TRIGGER_TYPE?: ScriptTriggerType;
      readonly MATTRAX_SCRIPT_ID?: string;
      readonly MATTRAX_RUN_AS?: ScriptRunAs;
    }
  >;
  readonly scriptId: string;
  readonly trigger: ScriptTriggerType;
  readonly runAs: ScriptRunAs;
  /** Stop the script with an OS exit status (masked to eight bits). */
  exit(code?: number): never;
}

declare global {
  /** The host object available to every TypeScript script. */
  const mattrax: MattraxScriptHost;
}

export {};
