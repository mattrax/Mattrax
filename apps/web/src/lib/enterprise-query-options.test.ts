// @vitest-environment happy-dom
import { QueryClient, QueryObserver } from "@tanstack/solid-query";
import { describe, expect, it } from "vitest";
import { recorder } from "../../../../packages/config/testing/recorder.ts";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseQueries } from "~/lib/enterprise/queries";

describe("enterprise query options", () => {
  it("does not refetch a preloaded key when the route mounts", async () => {
    const client = new QueryClient({
      defaultOptions: { queries: { staleTime: 30_000, retry: false } },
    });
    type UserData = Awaited<ReturnType<typeof enterprise.getUser>>;
    const queryFn = recorder<[], Promise<UserData>>(async () => ({}) as UserData);
    const options = {
      ...enterpriseQueries.user("tenant-1", "user-1"),
      queryFn,
      enabled: true,
    };

    await client.prefetchQuery(options);
    expect(queryFn.calls).toHaveLength(1);

    const unsubscribe = new QueryObserver(client, options).subscribe(() => undefined);
    await new Promise<void>((resolve) => {
      setTimeout(resolve, 10);
    });

    expect(queryFn.calls).toHaveLength(1);
    unsubscribe();
  });
});
