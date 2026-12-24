import { assert, asyncProperty, boolean, constantFrom, integer } from "fast-check";
import { describe, it } from "vite-plus/test";
import { ACCESS_MASKS, ServicesWorld, USERS } from "./services-world";
import type { Action } from "./services-world";

const RUNS = Number(process.env.SERVICES_PROPERTY_RUNS ?? 40);
const HOSTED = 3;
const users = constantFrom(...USERS);
const mask = integer({ min: 0, max: ACCESS_MASKS - 1 });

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

describe("Cloud Services properties", () => {
  it("shows an account a tenant exactly when its server's last published access matches the account", async () => {
    await assert(
      asyncProperty(constantFrom(0, 2, HOSTED), mask, mask, boolean(), users, async (server, published, later, deleted, user) => {
        await run([
          { kind: "setTenant", server, slot: 0, state: deleted ? "deleted" : "live" },
          { kind: "setAccess", server, slot: 0, mask: published },
          { kind: "connect", server },
          { kind: "setAccess", server, slot: 0, mask: later },
          { kind: "list", user },
          { kind: "detail", user, server, slot: 0 },
          { kind: "disconnect", server },
          { kind: "list", user },
        ]);
      }),
      { numRuns: RUNS, seed: 67 },
    );
  }, 120_000);

  it("acts on billing only after the connected server allows it, or on published billing:manage while it is away", async () => {
    await assert(
      asyncProperty(mask, mask, boolean(), boolean(), users, constantFrom("subscribe" as const, "portal" as const, "cancel" as const), async (published, current, connected, timeout, user, kind) => {
        await run([
          { kind: "setTenant", server: HOSTED, slot: 0, state: "live" },
          { kind: "setAccess", server: HOSTED, slot: 0, mask: published },
          { kind: "connect", server: HOSTED },
          { kind: "setAccess", server: HOSTED, slot: 0, mask: current },
          ...(timeout ? [{ kind: "authorizeMode", server: HOSTED, mode: "timeout" } as const] : []),
          ...(connected ? [] : [{ kind: "disconnect", server: HOSTED } as const]),
          { kind, user, server: HOSTED, slot: 0 },
        ]);
      }),
      { numRuns: RUNS, seed: 103 },
    );
  }, 120_000);

  it("grants a self-hosted origin only to its claimer or an account with tenants:write on every key reporting it", async () => {
    await assert(
      asyncProperty(users, users, mask, boolean(), boolean(), async (claimer, user, published, squat, squatterClaimed) => {
        await run([
          { kind: "setTenant", server: 0, slot: 0, state: "live" },
          { kind: "setAccess", server: 0, slot: 0, mask: published },
          { kind: "connect", server: 0 },
          { kind: "claim", user: claimer, server: 0 },
          ...(squat ? [{ kind: "connect", server: 1 } as const, ...(squatterClaimed ? [{ kind: "claim", user, server: 1 } as const] : [])] : []),
          { kind: "grant", user, origin: 0 },
        ]);
      }),
      { numRuns: RUNS, seed: 131 },
    );
  }, 120_000);

  it("keeps a connected hosted server's limit on the tenant's subscription, whatever order Stripe's events arrive in", async () => {
    await assert(
      asyncProperty(boolean(), boolean(), constantFrom("active" as const, "past_due" as const, "unpaid" as const, "canceled" as const), async (first, cron, status) => {
        const events = first ? ["evt_000005", "evt_000006"] : ["evt_000006", "evt_000005"];
        await run([
          { kind: "setTenant", server: HOSTED, slot: 0, state: "live" },
          { kind: "setAccess", server: HOSTED, slot: 0, mask: 1 },
          { kind: "connect", server: HOSTED },
          { kind: "subscribe", user: "alice", server: HOSTED, slot: 0 },
          { kind: "checkout", checkout: 0, pay: true },
          ...events.map((event) => ({ kind: "webhook", event, mode: "deliver" }) as const),
          { kind: "subscriptionStatus", subscription: "sub_000003", status },
          ...(cron ? [{ kind: "cron" } as const] : [{ kind: "webhook", event: "evt_000007", mode: "deliver" } as const]),
        ]);
      }),
      { numRuns: RUNS, seed: 5 },
    );
  }, 120_000);
});
