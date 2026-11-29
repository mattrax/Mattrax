// @vitest-environment happy-dom

import { render } from "@solidjs/web";
import { flush } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import { formatDateUtc, formatIsoDate, PageHeader } from "./common";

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
  const value = "2026-11-29T14:32:05.000Z";

  it("formats the same instant in UTC and ISO 8601", () => {
    expect(formatDateUtc(value)).toBe(
      new Date(value).toLocaleString(undefined, {
        dateStyle: "medium",
        timeStyle: "short",
        timeZone: "UTC",
      }),
    );
    expect(formatIsoDate(value)).toBe(value);
  });

  it("passes through values that are not dates", () => {
    expect(formatDateUtc("not a date")).toBe("not a date");
    expect(formatIsoDate("not a date")).toBe("not a date");
    expect(formatDateUtc(null)).toBe("Unknown");
    expect(formatIsoDate(undefined)).toBe("Unknown");
  });
});
