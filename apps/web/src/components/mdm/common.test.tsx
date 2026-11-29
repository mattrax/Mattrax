// @vitest-environment happy-dom

import { render } from "@solidjs/web";
import { flush } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import { formatIsoDate, PageHeader, relativeAge, relativeDuration } from "./common";

let dispose: (() => void) | undefined;
let container: HTMLElement | undefined;

afterEach(() => {
  dispose?.();
  dispose = undefined;
  container?.remove();
  container = undefined;
});

const renderPageHeader = (props: { title: string; description?: string }) => {
  container = document.createElement("div");
  document.body.appendChild(container);
  dispose = render(() => <PageHeader {...props} />, container);
  flush();
  return container;
};

describe("PageHeader", () => {
  it("renders the title with no above-title eyebrow subtitle", () => {
    const el = renderPageHeader({ title: "Devices", description: "Manage enrolled devices." });

    const title = el.querySelector('[data-slot="page-title"]');
    expect(title?.textContent).toBe("Devices");
    // No subtitle sits above the title; the title is first in the header body.
    expect(title?.previousElementSibling).toBeNull();
    expect(el.querySelector(".label-caps")).toBeNull();
  });

  it("still renders the below-title description", () => {
    const el = renderPageHeader({ title: "Devices", description: "Manage enrolled devices." });

    expect(el.querySelector('[data-slot="page-description"]')?.textContent).toBe(
      "Manage enrolled devices.",
    );
  });
});

describe("time formatters", () => {
  const daysAgo = (days: number) => new Date(Date.now() - days * 86_400_000).toISOString();

  it("normalises an offset timestamp to UTC ISO 8601", () => {
    expect(formatIsoDate("2026-11-29T15:32:05+01:00")).toBe("2026-11-29T14:32:05.000Z");
  });

  it("passes through values that are not dates", () => {
    expect(formatIsoDate("not a date")).toBe("not a date");
    expect(formatIsoDate(null)).toBe("Unknown");
    expect(formatIsoDate(undefined)).toBe("Unknown");
  });

  it("keeps ages older than a month relative", () => {
    expect(relativeAge(daysAgo(45))).toBe("2mo ago");
    expect(relativeAge(daysAgo(400))).toBe("1y ago");
  });

  it("reads future timestamps as time remaining", () => {
    const daysFromNow = (days: number) => new Date(Date.now() + days * 86_400_000).toISOString();

    expect(relativeAge(new Date(Date.now() + 10_000).toISOString())).toBe("in a moment");
    expect(relativeAge(daysFromNow(6))).toBe("in 6d");
    expect(relativeAge(daysFromNow(400))).toBe("in 1y");
  });

  it("spells a duration with its two largest units", () => {
    const now = Date.parse("2026-11-30T12:00:00.000Z");

    expect(relativeDuration("2026-11-29T02:00:00.000Z", now)).toBe("1 day 10 hours ago");
    expect(relativeDuration("2026-12-02T00:00:00.000Z", now)).toBe("in 1 day 12 hours");
    expect(relativeDuration("2026-11-30T10:30:00.000Z", now)).toBe("1 hour 30 minutes ago");
    expect(relativeDuration("2026-11-30T11:59:30.000Z", now)).toBe("Just now");
  });
});
