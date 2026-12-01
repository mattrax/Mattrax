// @vitest-environment happy-dom
import { render } from "@solidjs/web";
import { flush } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import CommandHistoryPanel from "./command-history-panel";

const at = "2026-11-30T00:00:00.000Z";

const rows = [
  {
    id: "command-1",
    requestType: "DeviceLock",
    status: "succeeded" as const,
    statusLabel: "Succeeded",
    createdAt: at,
    updatedAt: at,
  },
  {
    id: "command-2",
    requestType: "DeviceWipe",
    status: "failed" as const,
    statusLabel: "Failed",
    createdAt: at,
    updatedAt: at,
    resultStatus: "Error",
    resultDetail: "Device offline",
  },
];

let dispose: (() => void) | undefined;

const mount = () => {
  const host = document.createElement("div");
  document.body.append(host);
  let shownOlder = 0;
  dispose = render(
    () => (
      <CommandHistoryPanel
        rows={rows}
        total={2}
        isError={false}
        error={undefined}
        onRetry={() => undefined}
        hasOlder
        truncated
        fetchLimit={200}
        onShowOlder={() => {
          shownOlder += 1;
        }}
      />
    ),
    host,
  );
  flush();

  return { host, shownOlder: () => shownOlder };
};

afterEach(() => {
  dispose?.();
  dispose = undefined;
  document.body.replaceChildren();
});

describe("CommandHistoryPanel", () => {
  it("renders command rows, paging copy and calls the paging callback", () => {
    const { host, shownOlder } = mount();

    expect(host.textContent).toContain("Command history");
    expect(host.textContent).toContain("DeviceLock");
    expect(host.textContent).toContain("Succeeded");
    expect(host.textContent).toContain("DeviceWipe");
    expect(host.textContent).toContain("Device offline");
    expect(host.textContent).toContain("2 of 2+ commands");
    expect(host.textContent).toContain("Showing the newest 200 commands");

    const showOlder = [...host.querySelectorAll("button")].find(
      (button) => button.textContent?.trim() === "Show older commands",
    )!;
    expect(showOlder).toBeDefined();
    showOlder.click();

    expect(shownOlder()).toBe(1);
  });
});
