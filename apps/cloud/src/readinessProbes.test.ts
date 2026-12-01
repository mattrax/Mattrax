import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { createReadinessProbes, READINESS_PROBE_TTL_MS } from "./readinessProbes.js";

describe("readiness probe cache", () => {
  it("issues one database probe for two polls inside the TTL", async () => {
    const probes = createReadinessProbes(READINESS_PROBE_TTL_MS);
    let queries = 0;
    const probe = Effect.sync(() => {
      queries += 1;
    });

    await Effect.runPromise(probes.database.get(probe));
    await Effect.runPromise(probes.database.get(probe));

    expect(queries).toBe(1);
  });

  it("probes again after the TTL", async () => {
    const probes = createReadinessProbes(0);
    let queries = 0;
    const probe = Effect.sync(() => {
      queries += 1;
    });

    await Effect.runPromise(probes.database.get(probe));
    await Effect.runPromise(probes.database.get(probe));

    expect(queries).toBe(2);
  });

  it("does not pin a failed database probe for the whole TTL", async () => {
    const probes = createReadinessProbes(READINESS_PROBE_TTL_MS);
    let attempts = 0;

    const failure = await Effect.runPromise(
      Effect.exit(
        probes.database.get(
          Effect.suspend(() => {
            attempts += 1;

            return Effect.fail(new Error("database down"));
          }),
        ),
      ),
    );
    const retry = await Effect.runPromise(
      Effect.exit(probes.database.get(Effect.sync(() => void (attempts += 1)))),
    );

    expect(failure._tag).toBe("Failure");
    expect(retry._tag).toBe("Success");
    expect(attempts).toBe(2);
  });
});
