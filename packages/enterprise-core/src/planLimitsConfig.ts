import { Schema } from "effect";

/**
 * A single plan limit. `null` means unlimited. `0` means the plan allows none.
 */
export type PlanLimit = number | null;

export type PlanLimits = {
  readonly devices: PlanLimit;
  readonly tenants: PlanLimit;
};

/**
 * Deployment-level plan catalogue, parsed from `MATTRAX_PLAN_LIMITS`.
 *
 * The JSON format is a map of plan name to limits, optionally wrapped in a
 * `plans` object with a `defaultPlan` for tenants that have no subscription:
 *
 *   { "free": { "devices": 50, "tenants": 1 }, "device": { "devices": null } }
 *
 *   { "defaultPlan": "free", "plans": { "free": { "devices": 50 } } }
 *
 * Missing limits are unlimited. Invalid values are reported in `warnings` and
 * treated as unlimited so a bad deployment secret cannot lock customers out or
 * crash the Worker.
 */
export type PlanLimitsConfig = {
  /** False when the secret is absent or unparseable; all limits are unlimited. */
  readonly configured: boolean;
  readonly defaultPlan: string;
  readonly plans: Readonly<Record<string, PlanLimits>>;
  readonly warnings: ReadonlyArray<string>;
};

export const DEFAULT_PLAN_NAME = "free";

export const UNLIMITED_PLAN_LIMITS: PlanLimits = Object.freeze({
  devices: null,
  tenants: null,
});

const isRecord = (value: Schema.Json): value is Schema.JsonObject =>
  Schema.is(Schema.JsonObject)(value);

const normalizeLimit = (value: Schema.Json, path: string, warnings: string[]): PlanLimit => {
  if (value === null || value === undefined) return null;

  if (Schema.is(Schema.Number)(value) && Number.isSafeInteger(value) && value >= 0) return value;
  warnings.push(
    `MATTRAX_PLAN_LIMITS: "${path}" must be a non-negative whole number or null; treating it as unlimited.`,
  );

  return null;
};

/**
 * Parse the `MATTRAX_PLAN_LIMITS` secret. Never throws: malformed input yields
 * an unconfigured (unlimited) catalogue plus warnings for the caller to log.
 */
export const parsePlanLimits = (raw?: string | null): PlanLimitsConfig => {
  const warnings: string[] = [];

  const absent = (): PlanLimitsConfig => ({
    configured: false,
    defaultPlan: DEFAULT_PLAN_NAME,
    plans: {},
    warnings,
  });

  const text = raw?.trim();

  if (!text) return absent();

  let decoded: Schema.Json;

  try {
    decoded = Schema.decodeUnknownSync(Schema.Json)(JSON.parse(text));
  } catch {
    warnings.push(
      "MATTRAX_PLAN_LIMITS: the value is not valid JSON; plan limits are disabled (unlimited).",
    );

    return absent();
  }

  if (!isRecord(decoded)) {
    warnings.push(
      "MATTRAX_PLAN_LIMITS: the value must be a JSON object; plan limits are disabled (unlimited).",
    );

    return absent();
  }

  let defaultPlan = DEFAULT_PLAN_NAME;
  const rawDefault = decoded.defaultPlan ?? decoded.$defaultPlan;

  if (rawDefault !== undefined) {
    if (Schema.is(Schema.String)(rawDefault) && rawDefault.trim()) defaultPlan = rawDefault.trim();
    else
      warnings.push(
        `MATTRAX_PLAN_LIMITS: "defaultPlan" must be a non-empty string; using "${DEFAULT_PLAN_NAME}".`,
      );
  }

  if (decoded.plans !== undefined && !isRecord(decoded.plans))
    warnings.push(
      'MATTRAX_PLAN_LIMITS: "plans" must be an object; plan limits are disabled (unlimited).',
    );
  const nestedPlans = isRecord(decoded.plans) ? decoded.plans : undefined;
  const source = nestedPlans ?? decoded;
  const plans: Record<string, PlanLimits> = {};

  for (const [rawName, value] of Object.entries(source)) {
    // Reserved keys only apply to the flat format.
    if (!nestedPlans && (rawName === "defaultPlan" || rawName === "$defaultPlan")) continue;

    if (!nestedPlans && rawName === "plans") continue;

    const name = rawName.trim();

    if (!name) {
      warnings.push("MATTRAX_PLAN_LIMITS: ignoring a plan with an empty name.");
      continue;
    }

    if (!isRecord(value)) {
      warnings.push(
        `MATTRAX_PLAN_LIMITS: plan "${name}" must be an object; ignoring it (unlimited).`,
      );
      continue;
    }

    const unknownKeys = Object.keys(value).filter((key) => key !== "devices" && key !== "tenants");

    if (unknownKeys.length > 0)
      warnings.push(
        `MATTRAX_PLAN_LIMITS: plan "${name}" has unknown keys (${unknownKeys.join(
          ", ",
        )}); only "devices" and "tenants" are enforced.`,
      );
    plans[name.toLowerCase()] = {
      devices: normalizeLimit(value.devices, `${name}.devices`, warnings),
      tenants: normalizeLimit(value.tenants, `${name}.tenants`, warnings),
    };
  }

  if (!plans[defaultPlan.toLowerCase()])
    warnings.push(
      `MATTRAX_PLAN_LIMITS: default plan "${defaultPlan}" is not defined; unsubscribed tenants are unlimited.`,
    );

  return { configured: true, defaultPlan: defaultPlan.toLowerCase(), plans, warnings };
};

/**
 * Limits for a plan name. An absent config, an unknown plan or a plan without
 * limits is unlimited — an unrecognised Stripe plan must not lock out a paying
 * customer.
 */
export const planLimitsFor = (
  config: PlanLimitsConfig | undefined,
  plan: string | null | undefined,
): PlanLimits => {
  if (!config?.configured) return UNLIMITED_PLAN_LIMITS;
  const name = (plan?.trim() || config.defaultPlan).toLowerCase();

  return config.plans[name] ?? UNLIMITED_PLAN_LIMITS;
};
