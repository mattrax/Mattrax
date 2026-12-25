import { assert, asyncProperty, boolean, constantFrom, integer } from "fast-check";
import { describe, it } from "vite-plus/test";
import { ACCESS_MASKS, ServicesWorld, SIGN_INS, USERS } from "./services-world";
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
  it("routes an account to a server only through a fresh Cloud ID token for the origin that key announced", async () => {
    await assert(
      asyncProperty(users, constantFrom(0, 1, 2, HOSTED), constantFrom(...SIGN_INS), async (user, server, token) => {
        await run([{ kind: "connect", server }, { kind: "signIn", user, server, token }]);
      }),
      { numRuns: RUNS, seed: 17 },
    );
  }, 120_000);

  it("shows an account exactly what each routed server answers live, offline servers without tenants, and forgets a route only on an empty answer", async () => {
    await assert(
      asyncProperty(constantFrom(0, 1, 2, HOSTED), mask, mask, boolean(), boolean(), boolean(), users, async (server, before, after, deleted, disconnect, timeout, user) => {
        await run([
          { kind: "setTenant", server, slot: 0, state: deleted ? "deleted" : "live" },
          { kind: "setAccess", server, slot: 0, mask: before },
          { kind: "connect", server },
          { kind: "signIn", user, server, token: "fresh" },
          { kind: "list", user },
          { kind: "setAccess", server, slot: 0, mask: after },
          ...(timeout ? [{ kind: "accessMode", server, mode: "timeout" } as const] : []),
          ...(disconnect ? [{ kind: "disconnect", server } as const] : []),
          { kind: "list", user },
          { kind: "advance", seconds: 3600 },
          { kind: "list", user },
        ]);
      }),
      { numRuns: RUNS, seed: 67 },
    );
  }, 120_000);

  it("acts on billing only after a live answer with billing:manage on that tenant, and refuses while the server is away", async () => {
    await assert(
      asyncProperty(mask, boolean(), boolean(), users, constantFrom(0, HOSTED), async (current, connected, timeout, user, server) => {
        await run([
          { kind: "setTenant", server, slot: 0, state: "live" },
          { kind: "setAccess", server, slot: 0, mask: current },
          { kind: "connect", server },
          ...(timeout ? [{ kind: "accessMode", server, mode: "timeout" } as const] : []),
          ...(connected ? [] : [{ kind: "disconnect", server } as const]),
          { kind: "billing", user, server, slot: 0 },
        ]);
      }),
      { numRuns: RUNS, seed: 103 },
    );
  }, 120_000);

  it("grants any verified account a tenant on a key that announced an origin, bound to that key", async () => {
    await assert(
      asyncProperty(users, constantFrom(0, 1, 2, HOSTED), boolean(), async (user, server, connect) => {
        await run([...(connect ? [{ kind: "connect", server } as const] : []), { kind: "grant", user, server }]);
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
          { kind: "billing", user: "alice", server: HOSTED, slot: 0 },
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
