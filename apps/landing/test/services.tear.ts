/**
 * The Cloud Services model test (plan part 13), as a tear test over a local
 * host that runs the real Worker app (`ServicesWorld`). Run it with
 * `pnpm --filter @mattrax/landing test:tear`; `services.model.test.ts`
 * drives the same world under `vp test`.
 */
import { assert, choice, host, test } from "@anomaly/tear/mbt";
import { ModelViolation, ServicesWorld } from "./services-world";
import type { Action } from "./services-world";

type Reply = { readonly ok: true } | { readonly ok: false; readonly property: string; readonly message: string };

const services = host<ServicesWorld, Action, Reply, ReturnType<ServicesWorld["snapshot"]>>({
  open: (ctx) => ServicesWorld.open(Number(ctx.seed % 4_294_967_296n)),
  act: async (world, action) => {
    try {
      await world.apply(action);
      world.checkInvariants();
      return { ok: true };
    } catch (error) {
      if (error instanceof ModelViolation) return { ok: false, property: error.property, message: error.message };
      throw error;
    }
  },
  observe: (world) => world.snapshot(),
  close: (world) => world.close(),
});

export default test<Action, undefined, { services: typeof services }>({
  id: "cloud-services",
  maxSteps: 60,
  hosts: { services },
  choices: (w) => w.apps.services.choices().map(({ action, weight }) => choice(action, weight)),
  act: (w, action) => {
    w.hosts.services.send(action);
  },
  reply: (_w, _sent, reply) => {
    const outcome = reply as Reply;
    if (!outcome.ok) assert(false, outcome.property, outcome.message);
  },
  check: (w) => {
    for (const label of w.apps.services.labels) w.collect(label);
  },
  cover: {
    "checkout-paid": 0,
    "self-hosted-linked": 0,
    "hosted-linked": 0,
    "complete-retried": 0,
    "concurrent-completion": 0,
    "webhook-out-of-order": 0,
    "billing-lapsed": 0,
    "billing-active": 0,
    cron: 0,
  },
});
