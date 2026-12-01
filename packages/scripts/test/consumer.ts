import { SCRIPT_TRIGGER_TYPES } from "@mattrax/scripts";
import type { MattraxScriptHost, ScriptTriggerType } from "@mattrax/scripts";

const host: MattraxScriptHost = mattrax;
const trigger: ScriptTriggerType = host.trigger;
const allTriggers: readonly string[] = SCRIPT_TRIGGER_TYPES;
const hostname: string = host.env.HOSTNAME ?? "unknown";

console.log(hostname, trigger, host.runAs, allTriggers);
mattrax.exit(host.runAs === "root" ? 0 : 1);

// @ts-expect-error -- exit only accepts a number
mattrax.exit("no");

// @ts-expect-error -- run metadata is read-only
mattrax.scriptId = "other";

// @ts-expect-error -- the trigger union is closed
const invalidTrigger: ScriptTriggerType = "startup";
void invalidTrigger;
