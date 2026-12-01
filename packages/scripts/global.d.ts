/**
 * Ambient types loaded by `"types": ["@mattrax/scripts"]`.
 *
 * The host object exists only while a compiled script runs in mattraxd; this
 * file gives a local `tsc` project the same global so a script body can be
 * checked before it is pasted into Mattrax.
 */
import type { MattraxScriptHost } from "./src/index.js";

export type {
  MattraxRuntimeEnvironment,
  MattraxScriptHost,
  ScriptRunAs,
  ScriptTriggerType,
} from "./src/index.js";
export { SCRIPT_RUN_AS, SCRIPT_TRIGGER_TYPES } from "./src/index.js";

declare global {
  /** The host object available to every TypeScript script. */
  const mattrax: MattraxScriptHost;
}

export {};
