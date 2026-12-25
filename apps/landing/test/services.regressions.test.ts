import { describe, expect, it } from "vite-plus/test";
import { ServicesWorld } from "./services-world";
import type { Action } from "./services-world";

const replay = async (actions: readonly Action[]) => {
  const world = await ServicesWorld.open(7);
  try {
    world.checkInvariants();
    for (const action of actions) {
      await world.apply(action);
      world.checkInvariants();
    }
    return world.labels;
  } finally {
    world.close();
  }
};

const HOSTED = 3;
const subscribed: readonly Action[] = [
  { kind: "setTenant", server: HOSTED, slot: 0, state: "live" },
  { kind: "setAccess", server: HOSTED, slot: 0, mask: 1 },
  { kind: "connect", server: HOSTED },
  { kind: "billing", user: "alice", server: HOSTED, slot: 0 },
  { kind: "checkout", checkout: 0, pay: true },
];

describe("Cloud Services regressions", () => {
  it("lifts the limit when opening billing finds the subscription in Stripe before its webhook", async () => {
    await replay([...subscribed, { kind: "billing", user: "alice", server: HOSTED, slot: 0 }]);
  });

  it("limits a tenant again once its subscription lapses", async () => {
    const labels = await replay([
      ...subscribed,
      { kind: "webhook", event: "evt_000005", mode: "deliver" },
      { kind: "webhook", event: "evt_000006", mode: "deliver" },
      { kind: "subscriptionStatus", subscription: "sub_000003", status: "canceled" },
      { kind: "webhook", event: "evt_000007", mode: "deliver" },
    ]);
    expect(labels).toContain("limit-restored");
  });

  it("cancels a hosted tenant's subscription when its server purges it", async () => {
    const labels = await replay([
      ...subscribed,
      { kind: "webhook", event: "evt_000005", mode: "deliver" },
      { kind: "purge", server: HOSTED, slot: 0 },
    ]);
    expect(labels).toContain("purge-cancelled");
  });

  it("keeps the subscription of a tenant that disappeared from usage without a purged message", async () => {
    const labels = await replay([
      ...subscribed,
      { kind: "webhook", event: "evt_000005", mode: "deliver" },
      { kind: "setTenant", server: HOSTED, slot: 0, state: "absent" },
      { kind: "cron" },
    ]);
    expect(labels).toContain("subscribed-missing-from-usage");
  });

  it("refuses a fresh ID token forwarded by a key whose announced origin is not its audience, and accepts it through a key sharing that origin", async () => {
    const labels = await replay([
      { kind: "connect", server: 0 },
      { kind: "connect", server: 1 },
      { kind: "connect", server: 2 },
      { kind: "signIn", user: "bob", server: 2, token: "elsewhere" },
      { kind: "signIn", user: "bob", server: 1, token: "fresh" },
      { kind: "list", user: "bob" },
    ]);
    expect(labels).toContain("sign-in-refused-elsewhere");
    expect(labels).toContain("signed-in-shared-origin");
  });
});
