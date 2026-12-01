// @vitest-environment happy-dom

import type { JSX } from "@solidjs/web";
import { render } from "@solidjs/web";
import { flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { formatDate, formatDeviceDate, relativeAge, relativeDuration } from "./mdm/common";
import TimeHoverCard, { TimeCard } from "./time-hover-card";

let dispose: (() => void) | undefined;
let container: HTMLElement | undefined;

afterEach(() => {
  dispose?.();
  dispose = undefined;
  container?.remove();
  container = undefined;
  vi.useRealTimers();
  document.body.replaceChildren();
});

const renderInto = (component: () => JSX.Element) => {
  container = document.createElement("div");
  document.body.appendChild(container);
  dispose = render(component, container);
  flush();
  return container;
};

const content = () => document.querySelector<HTMLElement>('[role="tooltip"]');

const openByHover = async (trigger: HTMLElement) => {
  const event = new Event("pointerenter");
  Object.defineProperty(event, "pointerType", { value: "mouse" });
  trigger.dispatchEvent(event);
  await vi.advanceTimersByTimeAsync(400);
  flush();
};

const openByFocus = async (trigger: HTMLElement) => {
  // A real Tab sets the keyboard modality the primitive requires before focus
  // is allowed to open the card.
  document.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
  trigger.focus();
  await vi.advanceTimersByTimeAsync(400);
  flush();
};

describe("TimeHoverCard", () => {
  it("shows only the relative age until the card is opened", () => {
    const value = new Date(Date.now() - 2 * 60 * 60 * 1000).toISOString();
    const el = renderInto(() => <TimeHoverCard label="Updated" value={value} class="text-xs" />);
    const trigger = el.querySelector<HTMLTimeElement>('[data-slot="hover-card-trigger"]')!;

    expect(trigger.tagName).toBe("TIME");
    expect(trigger.getAttribute("datetime")).toBe(value);
    expect(trigger.textContent).toBe(relativeAge(value));
    expect(trigger.tabIndex).toBe(0);
    expect(trigger.className).toContain("w-full");
    // The full instant is in the accessible name; the card only adds detail.
    expect(trigger.getAttribute("aria-label")).toContain(relativeDuration(value));
    expect(trigger.getAttribute("aria-label")).toContain(formatDate(value));
    expect(trigger.getAttribute("aria-label")).toContain(`UTC ${formatDeviceDate(value)}`);
    expect(trigger.getAttribute("aria-label")).toContain(`ISO ${value}`);
    // A closed card leaves no description pointing at an unmounted element.
    expect(trigger.getAttribute("aria-describedby")).toBeNull();
    expect(content()).toBeNull();
  });

  it("opens on hover with a described tooltip that is not tab-reachable", async () => {
    vi.useFakeTimers();
    const value = new Date(Date.now() - 2 * 60 * 60 * 1000).toISOString();
    const el = renderInto(() => <TimeHoverCard label="Updated" value={value} />);
    const trigger = el.querySelector<HTMLTimeElement>('[data-slot="hover-card-trigger"]')!;

    await openByHover(trigger);

    const card = content()!;
    expect(card).not.toBeNull();
    expect(card.getAttribute("role")).toBe("tooltip");
    expect(trigger.getAttribute("aria-describedby")).toBe(card.id);
    // Nothing inside is a tab stop, so the card never enters the tab order.
    expect(card.tabIndex).toBe(-1);
    expect(
      card.querySelectorAll('a[href], button, input, select, textarea, [tabindex="0"]'),
    ).toHaveLength(0);
  });

  it("opens on keyboard focus and closes on Escape", async () => {
    vi.useFakeTimers();
    const el = renderInto(() => <TimeHoverCard label="Updated" value="2026-11-29T14:32:05.000Z" />);
    const trigger = el.querySelector<HTMLTimeElement>('[data-slot="hover-card-trigger"]')!;

    await openByFocus(trigger);
    const card = content()!;
    expect(card).not.toBeNull();
    expect(document.activeElement).toBe(trigger);

    trigger.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    flush();

    expect(content()).toBeNull();
    expect(trigger.getAttribute("aria-describedby")).toBeNull();
  });

  it("closes when Tab moves focus off the trigger", async () => {
    vi.useFakeTimers();
    const el = renderInto(() => <TimeHoverCard label="Updated" value="2026-11-29T14:32:05.000Z" />);
    const trigger = el.querySelector<HTMLTimeElement>('[data-slot="hover-card-trigger"]')!;

    await openByFocus(trigger);
    expect(content()).not.toBeNull();

    // A real browser moves focus to the next tab stop after Tab; the primitive
    // closes the preview when focus leaves the trigger.
    trigger.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
    const next = document.createElement("button");
    el.appendChild(next);
    next.focus();
    flush();

    expect(content()).toBeNull();
  });

  it("can read as local or UTC time in place", () => {
    const value = "2026-11-29T14:32:05.000Z";
    const local = renderInto(() => <TimeHoverCard label="Updated" value={value} display="local" />);
    expect(local.querySelector("time")?.textContent).toBe(formatDate(value));

    const utc = renderInto(() => <TimeHoverCard label="Last seen" value={value} display="utc" />);
    expect(utc.querySelector("time")?.textContent).toBe(formatDeviceDate(value));
  });

  it("accepts Date and epoch milliseconds and rejects out-of-range numbers", () => {
    const millis = Date.now() - 60_000;
    const el = renderInto(() => <TimeHoverCard label="Added" value={millis} display="local" />);
    expect(el.querySelector("time")?.getAttribute("datetime")).toBe(new Date(millis).toISOString());

    const date = renderInto(() => (
      <TimeHoverCard label="Created" value={new Date(millis)} display="local" />
    ));
    expect(date.querySelector("time")?.getAttribute("datetime")).toBe(
      new Date(millis).toISOString(),
    );

    // 1e20 is finite but outside the Date range; it must not throw.
    const invalid = renderInto(() => (
      <TimeHoverCard label="Invalid" value={1e20} fallback="Unknown" />
    ));
    expect(invalid.querySelector("time")).toBeNull();
    expect(invalid.textContent).toBe("Unknown");

    const missing = renderInto(() => (
      <TimeHoverCard label="Last seen" value={undefined} fallback="Never" />
    ));
    expect(missing.querySelector("time")).toBeNull();
    expect(missing.textContent).toBe("Never");
  });

  it("can be removed from the tab order for dense table cells", () => {
    const el = renderInto(() => (
      <TimeHoverCard label="Updated" value="2026-11-29T14:32:05.000Z" focusable={false} />
    ));
    expect(el.querySelector("time")?.getAttribute("tabindex")).toBe("-1");
  });

  it("spells long intervals with two units in the card", () => {
    const value = new Date(Date.now() - (34 * 60 + 5) * 60_000).toISOString();
    const el = renderInto(() => <TimeCard label="Updated" value={value} />);

    expect(el.textContent).toContain("1 day 10 hours ago");
  });

  it("reads future values as time remaining", () => {
    const value = new Date(Date.now() + (6 * 24 + 2) * 60 * 60_000).toISOString();
    const el = renderInto(() => <TimeCard label="Expires" value={value} />);

    expect(el.textContent).toContain("in 6 days");
  });

  it("spells the instant out in local, UTC and ISO forms", () => {
    const value = "2026-11-29T14:32:05.000Z";
    const el = renderInto(() => <TimeCard label="Updated" value={value} />);
    const local = formatDate(value);

    expect(el.textContent).toContain("Updated");
    expect(el.textContent).toContain(relativeDuration(value));
    expect(el.textContent).toContain(local);
    expect(el.textContent).toContain(formatDeviceDate(value));
    expect(el.textContent).toContain(value);
    // The local rendering is not clipped to make the card narrower.
    expect(el.querySelector("dd.truncate")).toBeNull();
    expect(el.textContent).toContain(local);
  });
});
