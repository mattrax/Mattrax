// @vitest-environment happy-dom
import { render } from "@solidjs/web";
import type { JSX } from "@solidjs/web";
import {
  QueryClient,
  QueryClientProvider,
  infiniteQueryOptions,
  queryOptions,
  useInfiniteQuery,
  useQuery,
} from "@tanstack/solid-query";
import { Show, createSignal, flush } from "solid-js";
import { Button } from "@mattrax/ui";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DeviceId } from "@mattrax/crypto";
import type { DeviceRow } from "@mattrax/enterprise-domain/client";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import type { enterprise } from "~/lib/enterprise/clients";
import type { enterpriseQueries } from "~/lib/enterprise/queries";
import { asFake, recorder } from "../../../../../../../../../packages/config/testing/recorder.ts";
import {
  useDeviceActivity,
  useDeviceLockScreen,
  useDeviceLostMode,
  useDeviceRemoteActions,
  useDeviceUsers,
} from "./controllers";
import { COMMAND_PAGE_SIZE } from "./controllers";
import type { DeviceControllerScope } from "./controllers";
import LostModePanel from "./panels/lost-mode-panel";
import RemoteActionsPanel from "./panels/remote-actions-panel";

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

const settled = <T,>(key: readonly unknown[], data: NonNullable<T>) =>
  queryOptions({
    queryKey: key,
    queryFn: async () => data,
    initialData: data,
    staleTime: Number.POSITIVE_INFINITY,
  });

const toastFake = () => ({ success: recorder(), error: recorder(), warning: recorder() });

describe("device scope group keys", () => {
  it("mounts the infinite group table and the scope page against one client", () => {
    const client = makeClient();

    const GroupTable = () => {
      const query = useInfiniteQuery(() => ({
        queryKey: enterpriseKeys.entitySearch("tenant-1", "group", { limit: 200 }),
        queryFn: async () => ({ groups: [], total: 0 }),
        initialPageParam: 0,
        getNextPageParam: () => undefined,
        initialData: { pages: [{ groups: [{ id: "table-group" }], total: 1 }], pageParams: [0] },
      }));

      return <span data-testid="table">{query.data?.pages[0]?.groups[0]?.id ?? "none"}</span>;
    };

    const ScopeDirectory = () => {
      const query = useQuery(() => ({
        queryKey: enterpriseKeys.deviceGroupScopeDirectory("tenant-1"),
        queryFn: async () => ({ groups: [], total: 0 }),
        initialData: { groups: [{ id: "scope-group", name: "Scope" }], total: 1 },
      }));

      return <span data-testid="scope">{query.data?.groups[0]?.id ?? "none"}</span>;
    };

    const host = mount(client, () => (
      <>
        <GroupTable />
        <ScopeDirectory />
      </>
    ));

    flush();
    expect(host.querySelector('[data-testid="table"]')?.textContent).toBe("table-group");
    expect(host.querySelector('[data-testid="scope"]')?.textContent).toBe("scope-group");
  });
});

describe("useDeviceUsers", () => {
  it("seeds the selection, tracks edits and saves through the injected API", async () => {
    const client = makeClient();
    const invalidateQueries = recorder();
    const scopeClient = asFake<QueryClient>({ invalidateQueries });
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
      queryClient: scopeClient,
      enterprise: asFake<typeof enterprise>({ setDeviceUsers }),
      enterpriseQueries: asFake<typeof enterpriseQueries>({
        deviceUsers: () => settled(["device-users"], { users }),
        searchUsers: () =>
          infiniteQueryOptions({
            queryKey: ["user-search"],
            queryFn: async () => ({
              users: users.map((user) => ({ ...user, source: "manual", disabled: false })),
              total: users.length,
            }),
            initialPageParam: 0,
            getNextPageParam: () => undefined,
          }),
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
    expect(invalidateQueries).toHaveBeenCalledWith({
      queryKey: enterpriseKeys.deviceUsers("tenant-1", "device-1"),
    });
    expect(invalidateQueries).toHaveBeenCalledWith({
      queryKey: enterpriseKeys.deviceEffectivePolicy("tenant-1", "device-1"),
    });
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
    const [row] = createSignal<DeviceRow | undefined>({
      id: DeviceId.fromParam("dv_device-1"),
      proto: "apple",
      name: "iPad",
      status: "enrolled",
      enrolledAt: "2026-06-01T00:00:00.000Z",
      lastSeenAt: "2026-06-01T00:00:00.000Z",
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
  });
});

describe("panel drafts", () => {
  it("seeds Lost Mode from the authoritative row and keeps drafts across remounts", async () => {
    const client = makeClient();
    const commands = recorder<[unknown], void>();
    const [authoritative, setAuthoritative] = createSignal(false);
    const [visible, setVisible] = createSignal(true);
    const row = () =>
      ({
        id: DeviceId.fromParam("dv_device-1"),
        proto: "apple",
        name: "iPad",
        status: "enrolled",
        enrolledAt: "2026-06-01T00:00:00.000Z",
        lastSeenAt: "2026-06-01T00:00:00.000Z",
      }) as DeviceRow;
    const lostMode = () =>
      authoritative()
        ? {
            enabled: true,
            message: "Return to IT",
            phone: "+61 400 111 222",
            footnote: "AST-1042",
          }
        : null;

    const scope = {
      tenantId: "tenant-1",
      deviceId: "device-1",
      queryClient: client,
      enterprise: asFake<typeof enterprise>({}),
      enterpriseQueries: asFake<typeof enterpriseQueries>({}),
      toast: asFake<DeviceControllerScope["toast"]>(toastFake()),
    };

    const host = mount(client, () => {
      const lostDraft = useDeviceLostMode({
        deviceId: () => row().id,
        isPlaceholderData: () => !authoritative(),
        lostMode,
      });
      const remote = useDeviceRemoteActions(scope, async () => undefined);

      return (
        <div>
          <Button id="toggle" onClick={() => setVisible((value) => !value)}>
            toggle
          </Button>
          <Button id="arrive" onClick={() => setAuthoritative(true)}>
            arrive
          </Button>
          <Show when={visible()}>
            <LostModePanel
              lostMode={lostMode()}
              message={lostDraft.lostModeMessage()}
              phone={lostDraft.lostModePhone()}
              footnote={lostDraft.lostModeFootnote()}
              onMessageChange={lostDraft.setLostModeMessage}
              onPhoneChange={lostDraft.setLostModePhone}
              onFootnoteChange={lostDraft.setLostModeFootnote}
              supports={(action) => action === "start-lost-mode"}
              pending={false}
              error={undefined}
              onCommand={(payload) => commands(payload)}
            />
            <RemoteActionsPanel
              proto="apple"
              supports={() => true}
              pending={false}
              error={undefined}
              lockPin={null}
              manifestUrl={remote.manifestUrl()}
              osUpdateAction={remote.osUpdateAction()}
              osUpdateDeadline={remote.osUpdateDeadline()}
              onManifestUrlChange={remote.setManifestUrl}
              onOsUpdateActionChange={remote.setOsUpdateAction}
              onOsUpdateDeadlineChange={remote.setOsUpdateDeadline}
              onCommand={() => undefined}
            />
          </Show>
        </div>
      );
    });

    const message = () =>
      host.querySelector<HTMLTextAreaElement>(
        'textarea[placeholder="This device is lost. Please call the IT desk."]',
      )!;
    const phone = () =>
      host.querySelector<HTMLInputElement>('input[placeholder="+61 400 000 000"]')!;
    const footnote = () =>
      host.querySelector<HTMLInputElement>('input[placeholder="Asset AST-1042"]')!;
    const manifest = () =>
      host.querySelector<HTMLInputElement>(
        'input[placeholder="https://example.com/manifest.plist"]',
      )!;
    const button = (label: string) =>
      [...host.querySelectorAll("button")].find(
        (element) => element.textContent?.trim() === label,
      )!;

    // The list summary has no apple.lostMode, so a placeholder must not seed.
    expect(message().value).toBe("");
    expect(phone().value).toBe("");
    expect(footnote().value).toBe("");

    host.querySelector<HTMLButtonElement>("#arrive")!.click();
    flush();

    await vi.waitFor(() => expect(message().value).toBe("Return to IT"));
    expect(phone().value).toBe("+61 400 111 222");
    expect(footnote().value).toBe("AST-1042");

    const manifestInput = manifest();
    manifestInput.value = "https://example.com/manifest.plist";
    manifestInput.dispatchEvent(new Event("input", { bubbles: true }));
    flush();

    // Both panels unmount and remount; drafts live in the controllers.
    host.querySelector<HTMLButtonElement>("#toggle")!.click();
    flush();
    host.querySelector<HTMLButtonElement>("#toggle")!.click();
    flush();

    expect(message().value).toBe("Return to IT");
    expect(phone().value).toBe("+61 400 111 222");
    expect(footnote().value).toBe("AST-1042");
    expect(manifest().value).toBe("https://example.com/manifest.plist");

    button("Update message").click();
    expect(commands.calls[0]?.[0]).toMatchObject({
      action: "start-lost-mode",
      lostModeMessage: "Return to IT",
      lostModePhone: "+61 400 111 222",
      lostModeFootnote: "AST-1042",
    });
  });
});
