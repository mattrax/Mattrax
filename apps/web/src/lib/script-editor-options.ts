import type {
  ScriptLanguage as ScriptLanguageDomain,
  ScriptRunAs as ScriptRunAsDomain,
  ScriptTrigger,
} from "@mattrax/enterprise-domain/client";

/**
 * Options for the script editor's design-system selects.
 *
 * The values are the domain's `SCRIPT_LANGUAGES` / `SCRIPT_RUN_AS` unions; only
 * the operator-facing labels and their order live here. A test checks that the
 * options still cover every domain value.
 */
export type ScriptLanguage = ScriptLanguageDomain;

export type ScriptRunAs = ScriptRunAsDomain;

export type ScriptSelectOption<Value extends string> = {
  readonly value: Value;
  readonly label: string;
};

export const SCRIPT_LANGUAGE_OPTIONS = [
  { value: "bash", label: "bash" },
  { value: "zsh", label: "zsh" },
  { value: "sh", label: "sh" },
  { value: "pwsh", label: "PowerShell" },
  { value: "typescript", label: "TypeScript" },
] as const satisfies ReadonlyArray<ScriptSelectOption<ScriptLanguage>>;

export const SCRIPT_RUN_AS_OPTIONS = [
  { value: "user", label: "Logged-in user" },
  { value: "root", label: "root" },
] as const satisfies ReadonlyArray<ScriptSelectOption<ScriptRunAs>>;

export const SCRIPT_TRIGGER_OPTIONS: ReadonlyArray<ScriptSelectOption<ScriptTrigger["type"]>> = [
  { value: "manual", label: "Manual only" },
  { value: "install", label: "When the profile is installed" },
  { value: "login", label: "User login" },
  { value: "logout", label: "User logout" },
  { value: "network-change", label: "Network change" },
  { value: "interval", label: "Every interval" },
  { value: "cron", label: "Cron schedule" },
];
