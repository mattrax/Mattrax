// @vitest-environment happy-dom
import { render } from "@solidjs/web";
import type { JSX } from "@solidjs/web";
import {
  QueryClient,
  QueryClientProvider,
  infiniteQueryOptions,
  queryOptions,
} from "@tanstack/solid-query";
import { createSignal, flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DeviceRow } from "@mattrax/enterprise-domain/client";
import type { enterprise, enterpriseQueries } from "~/lib/enterprise";
import { asFake, recorder } from "../../../../../../../../../packages/config/testing/recorder.ts";
import { useDeviceActivity, useDeviceLockScreen, useDeviceUsers } from "./controllers";
import { COMMAND_PAGE_SIZE } from "./controllers";
import type { DeviceControllerScope } from "./controllers";

const at = "2026-11-30T00:00:00.000Z";

const makeClient = () =>
  new QueryClient({
    defaultOptions: { queries: { retry: false, gcTime: Number.POSITIVE_INFINITY } },
  });

const cleanups: Array<() => void> = [];

const mount = (client: QueryClient, node: () => JSX.Element) => {
  const host = document.createElement("div");
  document.body.append(host);
  const dispose = render(
    () => <QueryClientProvider client={client}>{node()}</QueryClientProvider>,
    host,
  );
  cleanups.push(() => {
    dispose();
    client.clear();
  });

  return host;
};

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.replaceChildren();
});

const settled = <T,>(key: readonly unknown[], data: T) =>
  queryOptions({
    queryKey: key,
    queryFn: async () => data,
    initialData: data,
    staleTime: Number.POSITIVE_INFINITY,
  });

const toastFake = () => ({ success: recorder(), error: recorder(), warning: recorder() });

describe("useDeviceUsers", () => {
  it("seeds the selection, tracks edits and saves through the injected API", async () => {
    const client = makeClient();
    const setDeviceUsers = recorder<[string, string, string[]], Promise<void>>(
      async () => undefined,
    );
    const users = [
      { id: "user-1", name: "Ada", email: "ada@example.com" },
      { id: "user-2", name: "Grace", email: "grace@example.com" },
    ];
    const scope = {
      tenantId: "tenant-1",
      deviceId: "device-1",
      queryClient: client,
      enterprise: asFake<typeof enterprise>({ setDeviceUsers }),
      enterpriseQueries: asFake<typeof enterpriseQueries>({
        deviceUsers: () => settled(["device-users"], { users }),
        directory: () => settled(["directory"], { users, groups: [] }),
      }),
      toast: asFake<DeviceControllerScope["toast"]>(toastFake()),
    };

    let controller!: ReturnType<typeof useDeviceUsers>;
    mount(client, () => {
      controller = useDeviceUsers(scope);
      return <div />;
    });
    flush();

    expect([...controller.selectedUsers()]).toEqual(["user-1", "user-2"]);
    expect(controller.usersDirty()).toBe(false);

    controller.toggleUser("user-2");
    flush();
    expect([...controller.selectedUsers()]).toEqual(["user-1"]);
    expect(controller.usersDirty()).toBe(true);

    controller.saveUsers.mutate();
    await vi.waitFor(() => expect(controller.usersMessage()).toBe("Device users saved."));
    expect(setDeviceUsers.calls).toEqual([["tenant-1", "device-1", ["user-1"]]]);
    expect(controller.usersDirty()).toBe(false);
  });
});

describe("useDeviceActivity", () => {
  it("pages command history on the client and merges activity pages", () => {
    const client = makeClient();
    const commands = Array.from({ length: 25 }, (_, index) => ({
      id: `command-${index}`,
      requestType: "DeviceLock",
      status: "succeeded",
      statusLabel: "Succeeded",
      createdAt: at,
      updatedAt: at,
    }));
    const scope = {
      tenantId: "tenant-1",
      deviceId: "device-1",
      queryClient: client,
      enterprise: asFake<typeof enterprise>({}),
      enterpriseQueries: asFake<typeof enterpriseQueries>({
        deviceCommands: () => settled(["commands"], { commands }),
        deviceActivity: (tenantId: string | undefined, deviceId: string | undefined) =>
          infiniteQueryOptions({
            queryKey: ["activity", tenantId, deviceId],
            queryFn: async () => ({ events: [], hasMore: false }),
            initialPageParam: undefined as string | undefined,
            getNextPageParam: () => undefined,
            initialData: {
              pages: [
                {
                  events: [
                    { id: "event-1", kind: "command", title: "Locked", at },
                    { id: "event-2", kind: "audit", title: "Renamed", at },
                  ],
                  hasMore: false,
                },
              ],
              pageParams: [undefined],
            },
          }),
      }),
      toast: asFake<DeviceControllerScope["toast"]>(toastFake()),
    };

    let controller!: ReturnType<typeof useDeviceActivity>;
    mount(client, () => {
      controller = useDeviceActivity(scope);
      return <div />;
    });
    flush();

    expect(controller.commandRows()).toHaveLength(25);
    expect(controller.visibleCommands()).toHaveLength(COMMAND_PAGE_SIZE);
    expect(controller.hasOlderCommands()).toBe(true);
    expect(controller.activityEvents().map((event) => event.id)).toEqual(["event-1", "event-2"]);

    controller.setCommandLimit(40);
    flush();
    expect(controller.visibleCommands()).toHaveLength(25);
    expect(controller.hasOlderCommands()).toBe(false);
  });
});

describe("useDeviceLockScreen", () => {
  it("validates the draft and queues the override through the command API", async () => {
    const client = makeClient();
    const deviceAction = recorder<[string, string, unknown], Promise<unknown>>(async () => ({
      pin: null,
    }));
    const [row, setRow] = createSignal<DeviceRow | undefined>({
      id: "device-1",
      proto: "apple",
      name: "iPad",
      status: "enrolled",
      effectiveLockScreenMessage: "",
      effectiveLockScreenIncludeAssetTag: false,
    } as DeviceRow);

    const scope = {
      tenantId: "tenant-1",
      deviceId: "device-1",
      queryClient: client,
      enterprise: asFake<typeof enterprise>({ deviceAction }),
      enterpriseQueries: asFake<typeof enterpriseQueries>({}),
      toast: asFake<DeviceControllerScope["toast"]>(toastFake()),
    };

    let controller!: ReturnType<typeof useDeviceLockScreen>;
    mount(client, () => {
      controller = useDeviceLockScreen(scope, {
        row,
        rowSnapshot: row,
        isPlaceholderData: () => false,
        dataUpdatedAt: () => 1,
        supports: (action) => action === "set-lock-screen-message",
        invalidate: async () => undefined,
      });
      return <div />;
    });
    flush();

    expect(controller.lockScreenSupported()).toBe(true);
    expect(controller.lockScreenProblem()).toBe("Enter a lock screen message.");
    expect(controller.lockScreenDirty()).toBe(false);

    controller.setLockScreenMessage("If found, call IT");
    flush();
    expect(controller.lockScreenDirty()).toBe(true);
    expect(controller.lockScreenProblem()).toBeNull();

    controller.applyLockScreenMessage.mutate({
      message: "If found, call IT",
      includeAssetTag: false,
    });
    await vi.waitFor(() => expect(deviceAction.calls).toHaveLength(1));
    expect(deviceAction.calls[0]?.[2]).toMatchObject({
      action: "set-lock-screen-message",
      lockScreenMessage: "If found, call IT",
      lockScreenIncludeAssetTag: false,
    });

    setRow({ ...row()!, name: "iPad 2" });
    flush();
  });
});
