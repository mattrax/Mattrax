// @vitest-environment happy-dom

import type { JSX } from "@solidjs/web";
import { render } from "@solidjs/web";
import { flush } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import { formatDate, formatDateUtc, relativeTime } from "./mdm/common";
import TimeHoverCard, { TimeCard } from "./time-hover-card";

let dispose: (() => void) | undefined;
let container: HTMLElement | undefined;

afterEach(() => {
  dispose?.();
  dispose = undefined;
  container?.remove();
  container = undefined;
});

const renderInto = (component: () => JSX.Element) => {
  container = document.createElement("div");
  document.body.appendChild(container);
  dispose = render(component, container);
  flush();
  return container;
};

describe("TimeHoverCard", () => {
  it("shows only the relative time until the card is opened", () => {
    const value = new Date(Date.now() - 2 * 60 * 60 * 1000).toISOString();
    const el = renderInto(() => <TimeHoverCard label="Updated" value={value} class="text-xs" />);
    const trigger = el.querySelector<HTMLElement>('[data-slot="hover-card-trigger"]')!;

    expect(trigger.textContent).toBe(relativeTime(value));
    expect(trigger.tabIndex).toBe(0);
    // The full instant is in the accessible name; the card only adds detail.
    expect(trigger.getAttribute("aria-label")).toContain(relativeTime(value));
    expect(trigger.getAttribute("aria-label")).toContain(formatDate(value));
    // A closed card leaves no description pointing at an unmounted element.
    expect(trigger.getAttribute("aria-describedby")).toBeNull();
    expect(el.querySelector('[role="tooltip"]')).toBeNull();
  });

  it("spells the instant out in local, UTC and ISO forms", () => {
    const value = "2026-11-29T14:32:05.000Z";
    const el = renderInto(() => <TimeCard label="Updated" value={value} />);

    expect(el.textContent).toContain("Updated");
    expect(el.textContent).toContain(relativeTime(value));
    expect(el.textContent).toContain(formatDate(value));
    expect(el.textContent).toContain(formatDateUtc(value));
    expect(el.textContent).toContain(value);
  });
});
