import { describe, expect, it } from "vitest";
import { decodeApiRuntime, decodeWebRuntime } from "./runtimeBundle.ts";

const fetch = async () => new Response("ok");
const scheduled = async () => {};

describe("staged runtime bundles", () => {
  it("decodes the API bundle shape", () => {
    expect(decodeApiRuntime({ fetch, scheduled })).toMatchObject({ fetch, scheduled });
  });

  it("decodes the API bundle background-task reporters", () => {
    const backgroundTasks = { idle: async () => {}, drain: async () => "drained" as const };

    expect(decodeApiRuntime({ fetch, scheduled, backgroundTasks })).toHaveProperty(
      "backgroundTasks.drain",
    );
  });

  it("decodes the dashboard bundle shape", () => {
    const listener = () => {};

    expect(decodeWebRuntime({ listener })).toEqual({ listener });
  });

  it.each([
    ["a default-only module", { default: { fetch, scheduled } }],
    ["a missing scheduled export", { fetch }],
    ["a non-function listener", { listener: "listener" }],
    [
      "an incomplete background reporter",
      { fetch, scheduled, backgroundTasks: { idle: async () => {} } },
    ],
  ])("rejects %s", (_name, value) => {
    expect(() => decodeApiRuntime(value)).toThrow();
  });

  it("rejects a dashboard bundle without a listener", () => {
    expect(() => decodeWebRuntime({ default: {} })).toThrow();
  });
});
