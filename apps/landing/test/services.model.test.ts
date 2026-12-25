import { array, assert, asyncProperty, nat, noBias } from "fast-check";
import { describe, expect, it } from "vite-plus/test";
import { ModelViolation, ServicesWorld } from "./services-world";
import type { WeightedAction } from "./services-world";

const RUNS = Number(process.env.SERVICES_MODEL_RUNS ?? 300);
const STEPS = Number(process.env.SERVICES_MODEL_STEPS ?? 60);
const SEED = Number(process.env.SERVICES_MODEL_SEED ?? 20_270_120);

const pick = (choices: readonly WeightedAction[], draw: number) => {
  const total = choices.reduce((sum, choice) => sum + choice.weight, 0);
  let remaining = draw % total;
  for (const choice of choices) {
    if (remaining < choice.weight) return choice.action;
    remaining -= choice.weight;
  }
  throw new Error("no choice");
};

/**
 * Plays one choice tape against a fresh world: each number picks the next
 * action from what `choices()` offers now, so fast-check shrinks a failure to
 * the shortest tape that still breaks a property.
 */
const play = async (tape: readonly number[], seen: Map<string, number>) => {
  const world = await ServicesWorld.open(7);
  const steps: string[] = [];
  try {
    world.checkInvariants();
    for (const draw of tape) {
      const action = pick(world.choices(), draw);
      steps.push(JSON.stringify(action));
      await world.apply(action);
      world.checkInvariants();
    }
  } catch (error) {
    if (error instanceof ModelViolation) throw new Error(`${error.message}\n  steps:\n    ${steps.join("\n    ")}`, { cause: error });
    throw error;
  } finally {
    for (const label of world.labels) seen.set(label, (seen.get(label) ?? 0) + 1);
    world.close();
  }
};

describe("Cloud Services model", () => {
  it("keeps published access, claims, grants, billing authorisation, limits, webhooks and the cron consistent under any sequence of actions", async () => {
    const seen = new Map<string, number>();
    await assert(
      asyncProperty(noBias(array(nat(), { minLength: 1, maxLength: STEPS, size: "max" })), async (tape) => {
        await play(tape, seen);
      }),
      { numRuns: RUNS, seed: SEED },
    );
    const required = [
      "published-hosted",
      "published-self-hosted",
      "reconnected",
      "listed-tenants",
      "claimed",
      "claim-refused",
      "claim-code-reissued",
      "grant-hosted",
      "grant-claimer",
      "grant-writer",
      "grant-refused",
      "grant-bound-to-squatter",
      "grant-shared-origin",
      "origin-confirmed",
      "origin-unconfirmed",
      "domain-hidden-while-unconfirmed",
      "shown-offline-while-silent",
      "billing-reauthorized",
      "billing-live-allowed",
      "billing-live-denied",
      "billing-fallback-allowed",
      "billing-fallback-refused",
      "billing-unreachable",
      "billing-checkout",
      "billing-portal",
      "checkout-paid",
      "limit-lifted",
      "limit-restored",
      "metered",
      "webhook-out-of-order",
      "webhook-duplicated",
      "webhook-dropped",
      "stripe-outage",
      "cron",
    ];
    expect(required.filter((label) => !seen.has(label))).toEqual([]);
  }, 600_000);
});
