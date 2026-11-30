import { describe, expect, it } from "vitest";
import { Context, Deferred, Effect, Exit, Layer, Scope } from "effect";
import { Db } from "@mattrax/enterprise-core";
import { ManagementBackendEnterpriseLive } from "@mattrax/mdm-apple";
import { BackgroundDelivery, BackgroundDeliveryLive } from "@mattrax/mdm-core";
import { makeDb } from "./fake-db.js";

const origin = "https://enterprise.test";

const layerWith = (options: Parameters<typeof ManagementBackendEnterpriseLive.layer>[1]) =>
  ManagementBackendEnterpriseLive.layer(origin, options).pipe(
    Layer.provideMerge(Layer.succeed(Db, makeDb() as never)),
  );

describe("management backend background delivery", () => {
  it("reuses a host-owned queue across rebuilt graphs and keeps it alive when one graph closes", async () => {
    const outcome = await Effect.runPromise(
      Effect.gen(function* () {
        const queueScope = yield* Scope.make();
        const host = yield* Layer.buildWithScope(
          BackgroundDeliveryLive({ concurrency: 1 }),
          queueScope,
        ).pipe(Effect.map((context) => Context.get(context, BackgroundDelivery)));

        const firstScope = yield* Scope.make();
        const secondScope = yield* Scope.make();
        const layer = layerWith({ backgroundDelivery: host });
        const first = yield* Layer.buildWithScope(layer, firstScope);
        const second = yield* Layer.buildWithScope(layer, secondScope);

        const firstQueue = Context.get(first, BackgroundDelivery);
        const secondQueue = Context.get(second, BackgroundDelivery);

        yield* Scope.close(firstScope, Exit.void);

        const done = yield* Deferred.make<void>();
        yield* firstQueue.enqueue(
          "after-first-graph-closed",
          Deferred.succeed(done, undefined),
        );
        yield* Deferred.await(done);

        yield* Scope.close(secondScope, Exit.void);
        yield* Scope.close(queueScope, Exit.void);

        return {
          shared: firstQueue === host && secondQueue === host,
          acceptedAfterDispose: yield* host.enqueue("after-owner-closed", Effect.void),
        };
      }),
    );

    expect(outcome.shared).toBe(true);
    expect(outcome.acceptedAfterDispose).toBe(false);
  });

  it("builds an independent queue for each rebuilt graph when no host queue is provided", async () => {
    const outcome = await Effect.runPromise(
      Effect.gen(function* () {
        const firstScope = yield* Scope.make();
        const secondScope = yield* Scope.make();
        const layer = layerWith({});
        const first = yield* Layer.buildWithScope(layer, firstScope);
        const second = yield* Layer.buildWithScope(layer, secondScope);

        const firstQueue = Context.get(first, BackgroundDelivery);
        const secondQueue = Context.get(second, BackgroundDelivery);
        const firstWorkers = yield* firstQueue.workerCount;
        const secondWorkers = yield* secondQueue.workerCount;

        yield* Scope.close(firstScope, Exit.void);
        yield* Scope.close(secondScope, Exit.void);

        return { shared: firstQueue === secondQueue, firstWorkers, secondWorkers };
      }),
    );

    expect(outcome.shared).toBe(false);
    expect(outcome.firstWorkers).toBe(0);
    expect(outcome.secondWorkers).toBe(0);
  });
});
