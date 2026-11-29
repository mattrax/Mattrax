// @vitest-environment happy-dom
import { render } from "@solidjs/web";
import type { JSX } from "@solidjs/web";
import { flush } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import { recorder } from "../../../../../packages/config/testing/recorder.ts";
import DashboardEmptyState from "./empty-state";

const cleanups: Array<() => void> = [];

const mount = (view: () => JSX.Element) => {
  const container = document.createElement("div");

  document.body.append(container);
  cleanups.push(render(view, container));
  flush();

  return container;
};

const button = (container: HTMLElement, label: string) =>
  [...container.querySelectorAll("button")].find(
    (candidate) => candidate.textContent?.trim() === label,
  );

afterEach(() => {
  for (const dispose of cleanups.splice(0).reverse()) dispose();

  document.body.replaceChildren();
});

describe("dashboard empty state", () => {
  it("offers the widget editor to writers", () => {
    const onAdd = recorder();
    const container = mount(() => DashboardEmptyState({ writable: true, onAdd }));

    button(container, "Add the first widget")?.click();

    expect(onAdd).toHaveBeenCalledTimes(1);
    expect(container.textContent).not.toContain("Ask a dashboard administrator");
  });

  it("hides the widget editor from read-only members", () => {
    const onAdd = recorder();
    const container = mount(() => DashboardEmptyState({ writable: false, onAdd }));

    expect(button(container, "Add the first widget")).toBeUndefined();
    expect(container.textContent).toContain("Ask a dashboard administrator to add the first widget.");
    expect(onAdd).not.toHaveBeenCalled();
  });
});
