import { describe, it } from "vite-plus/test";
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
  } finally {
    world.close();
  }
};

const HOSTED = 3;
const subscribed: readonly Action[] = [
  { kind: "setTenant", server: HOSTED, slot: 0, state: "live" },
  { kind: "setAccess", server: HOSTED, slot: 0, mask: 1 },
  { kind: "connect", server: HOSTED },
  { kind: "subscribe", user: "alice", server: HOSTED, slot: 0 },
  { kind: "checkout", checkout: 0, pay: true },
];

describe("Cloud Services regressions", () => {
  it("lifts the limit when a subscription found in Stripe before its webhook refuses a second Checkout", async () => {
    await replay([...subscribed, { kind: "subscribe", user: "alice", server: HOSTED, slot: 0 }]);
  });

  it("limits a tenant again when it is undeleted after its subscription ended while its server was away", async () => {
    await replay([
      ...subscribed,
      { kind: "webhook", event: "evt_000005", mode: "deliver" },
      { kind: "webhook", event: "evt_000006", mode: "deliver" },
      { kind: "setTenant", server: HOSTED, slot: 0, state: "deleted" },
      { kind: "publish", server: HOSTED },
      { kind: "disconnect", server: HOSTED },
      { kind: "subscriptionStatus", subscription: "sub_000003", status: "canceled" },
      { kind: "webhook", event: "evt_000007", mode: "deliver" },
      { kind: "connect", server: HOSTED },
      { kind: "setTenant", server: HOSTED, slot: 0, state: "live" },
      { kind: "publish", server: HOSTED },
    ]);
  });
});
