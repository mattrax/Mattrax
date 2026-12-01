import { Effect } from "effect";
import { SoftwareUpdateBackground } from "@mattrax/enterprise-backend";
import type { WaitUntilContext } from "./runtimeWiring.js";

/** Tie stale-while-revalidate work to the Worker invocation, not the response fiber. */
export const softwareUpdateRequestService = (ctx: WaitUntilContext) =>
  SoftwareUpdateBackground.of({
    run: (effect) => ctx.waitUntil(Effect.runPromise(effect)),
  });
