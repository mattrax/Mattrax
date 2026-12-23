import { assert, asyncProperty, boolean, constantFrom, integer } from "fast-check";
import { describe, it } from "vite-plus/test";
import { APNS_EXPIRY, ServicesWorld } from "./services-world";
import type { Action } from "./services-world";

const DAY = 86_400;
const RUNS = Number(process.env.SERVICES_PROPERTY_RUNS ?? 40);

/** Plays one scenario against a fresh world, checking every model property after each step. */
const run = async (actions: readonly Action[]) => {
  const world = await ServicesWorld.open(11);
  try {
    world.checkInvariants();
    for (const action of actions) {
      await world.apply(action);
      world.checkInvariants();
    }
  } finally {
    world.close();
  }
};

const selfHostedLink: readonly Action[] = [
  { kind: "approve", user: "alice", org: "acme", server: 0 },
  { kind: "checkout", checkout: 0, pay: true },
  { kind: "finish", approval: 0, user: "alice" },
  { kind: "complete", approval: 0, signer: 0, code: "latest", attest: true },
];

const hostedLink: readonly Action[] = [
  { kind: "approve", user: "alice", org: "acme", server: 2 },
  { kind: "complete", approval: 0, signer: 2, code: "latest", attest: true },
];

describe("Cloud Services properties", () => {
  it("revokes a self-hosted link at the daily cron exactly when it has never sent a heartbeat for more than 72 hours", async () => {
    await assert(
      asyncProperty(integer({ min: 0, max: 6 * DAY }), boolean(), async (age, heartbeat) => {
        await run([
          ...selfHostedLink,
          ...(heartbeat ? [{ kind: "heartbeat", link: 0, devices: 0, apns: "none" } as const] : []),
          { kind: "advance", seconds: age },
          { kind: "cron" },
        ]);
      }),
      { numRuns: RUNS, seed: 72, examples: [[72 * 3600, false], [72 * 3600 + 1, false], [72 * 3600 - 1, false]] },
    );
  }, 120_000);

  it("bills each hosted tenant's devices over the free allowance while it was heard from in the last 35 days", async () => {
    await assert(
      asyncProperty(integer({ min: 0, max: 25 }), integer({ min: 0, max: 40 * DAY }), boolean(), async (devices, age, paying) => {
        await run([
          ...hostedLink,
          ...(paying
            ? ([
                { kind: "addBilling", user: "alice" },
                { kind: "checkout", checkout: 0, pay: true },
                { kind: "cron" },
              ] as const)
            : []),
          { kind: "heartbeat", link: 0, devices, apns: "none" },
          { kind: "advance", seconds: age },
          { kind: "listLinks", user: "alice", org: "acme" },
          { kind: "cron" },
          { kind: "cron" },
        ]);
      }),
      { numRuns: RUNS, seed: 35, examples: [[5, 0, true], [6, 35 * DAY, true], [6, 35 * DAY + 1, true], [6, 0, false]] },
    );
  }, 120_000);

  it("sends each APNs expiry notice at most once per threshold, whatever the server reports", async () => {
    await assert(
      asyncProperty(constantFrom(...APNS_EXPIRY), constantFrom(...APNS_EXPIRY), integer({ min: 0, max: 40 * DAY }), async (first, second, gap) => {
        await run([
          ...hostedLink,
          { kind: "heartbeat", link: 0, devices: 0, apns: first },
          { kind: "cron" },
          { kind: "heartbeat", link: 0, devices: 0, apns: second },
          { kind: "advance", seconds: gap },
          { kind: "cron" },
          { kind: "heartbeat", link: 0, devices: 0, apns: first },
          { kind: "cron" },
        ]);
      }),
      { numRuns: RUNS, seed: 30 },
    );
  }, 120_000);
});