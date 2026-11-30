// @vitest-environment happy-dom

import { render } from "@solidjs/web";
import type { JSX } from "@solidjs/web";
import { createSignal, flush } from "solid-js";
import type { Navigator } from "@solidjs/router";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { installGlobals } from "../../../../../packages/config/testing/globals.ts";
import { asFake, recorder } from "../../../../../packages/config/testing/recorder.ts";
import { NavigateContext } from "~/lib/navigation";
import {
  MdmBaseTable,
  MdmPersistentColumnsTable,
  MdmSelectionTable,
  MdmServerTable,
} from "./entity-table";
import type { MdmColumn, MdmSortState } from "./entity-table";

type Row = { id: string; name: string; team: string };

const rows: Row[] = [
  { id: "row-1", name: "Alpha", team: "Platform" },
  { id: "row-2", name: "Beta", team: "Support" },
];

const columns: MdmColumn<Row>[] = [
  { id: "name", header: "Name", cell: (row) => <span>{row.name}</span>, sort: (row) => row.name },
  {
    id: "team",
    header: "Team",
    cell: (row) => <span>{row.team}</span>,
    search: (row) => row.team,
  },
];

const navigate = asFake<Navigator>(recorder((_to: string | number) => {}));

let dispose: (() => void) | undefined;
let restoreGlobals: (() => void) | undefined;

class ResizeObserverMock {
  observe = recorder<[Element], void>();
  unobserve = recorder<[Element], void>();
  disconnect = recorder<[], void>();
}

const installTableGlobals = () => {
  const media = {
    matches: true,
    addEventListener: recorder(),
    removeEventListener: recorder(),
    addListener: recorder(),
    removeListener: recorder(),
    dispatchEvent: recorder(() => true),
  };

  restoreGlobals = installGlobals({
    matchMedia: recorder(() => media),
    ResizeObserver: ResizeObserverMock,
    requestAnimationFrame: recorder(() => 1),
    cancelAnimationFrame: recorder(),
  });
};

const mount = (node: () => JSX.Element) => {
  const host = document.createElement("div");
  document.body.append(host);
  dispose = render(() => <NavigateContext value={navigate}>{node()}</NavigateContext>, host);

  return host;
};

const buttonWithText = (host: HTMLElement, text: string) =>
  [...host.querySelectorAll("button")].find((button) => button.textContent?.trim() === text);

const typeSearch = (host: HTMLElement, value: string) => {
  const input = host.querySelector<HTMLInputElement>('input[aria-label="Search table"]')!;
  input.value = value;
  input.dispatchEvent(new Event("input", { bubbles: true }));
  flush();
};

beforeEach(() => {
  installTableGlobals();
  localStorage.clear();
});

afterEach(() => {
  dispose?.();
  dispose = undefined;
  restoreGlobals?.();
  restoreGlobals = undefined;
  document.body.replaceChildren();
});

describe("MdmBaseTable", () => {
  it("renders a read-only table with local search, sort and empty state", () => {
    const host = mount(() => (
      <MdmBaseTable<Row>
        rows={rows}
        columns={columns}
        empty={<div>No rows here</div>}
        caption="Team members"
      />
    ));
    flush();

    // The base seam has no selection controls.
    expect(host.querySelector('button[role="checkbox"]')).toBeNull();
    expect(host.textContent).toContain("Alpha");
    expect(host.textContent).toContain("Beta");
    expect(host.querySelector("caption")?.textContent).toBe("Team members");

    typeSearch(host, "support");
    expect(host.textContent).toContain("Beta");
    expect(host.textContent).not.toContain("Alpha");

    typeSearch(host, "does-not-exist");
    expect(host.textContent).toContain("No matches for “does-not-exist”");
    expect(host.textContent).not.toContain("No rows here");

    typeSearch(host, "");
    buttonWithText(host, "Name")!.click();
    flush();

    const headers = [...host.querySelectorAll<HTMLTableCellElement>("th[data-column-id]")];
    expect(headers[0]?.getAttribute("aria-sort")).toBe("ascending");
    const bodyRows = [...host.querySelectorAll("tbody tr[data-row-id]")];
    expect(bodyRows[0]?.getAttribute("data-row-id")).toBe("row-1");

    buttonWithText(host, "Name")!.click();
    flush();
    expect(headers[0]?.getAttribute("aria-sort")).toBe("descending");
  });
});

describe("MdmPersistentColumnsTable", () => {
  it("keeps a persisted hidden column hidden and a persisted shown column visible", () => {
    localStorage.setItem(
      "mattrax:table:composition:columns",
      JSON.stringify({ team: true, name: false }),
    );

    const host = mount(() => (
      <MdmPersistentColumnsTable<Row>
        rows={rows}
        columns={[
          { id: "name", header: "Name", cell: (row) => <span>{row.name}</span> },
          {
            id: "team",
            header: "Team",
            cell: (row) => <span>{row.team}</span>,
            defaultHidden: true,
          },
        ]}
        empty={<div>No rows here</div>}
        storageKey="composition"
      />
    ));
    flush();

    expect(host.querySelector('th[data-column-id="name"]')).not.toBeNull();
    expect(host.querySelector('th[data-column-id="team"]')).toBeNull();
    expect(host.querySelector('button[role="checkbox"]')).toBeNull();
  });
});

describe("MdmSelectionTable", () => {
  it("reports controlled selection and renders the bulk action bar", () => {
    const [selected, setSelected] = createSignal<ReadonlySet<string>>(new Set());
    const host = mount(() => (
      <MdmSelectionTable<Row>
        rows={rows}
        columns={columns}
        empty={<div>No rows here</div>}
        selectedIds={selected}
        onSelectedChange={setSelected}
        actions={(selectedRows, _clear, _select, selection) => (
          <span>
            Archive {selectedRows.length} of {selection.total}
          </span>
        )}
        total={2}
      />
    ));
    flush();

    const boxes = host.querySelectorAll<HTMLButtonElement>(
      'tbody tr[data-row-id] button[role="checkbox"]',
    );
    expect(boxes).toHaveLength(2);

    boxes[0]!.click();
    flush();

    expect([...selected()]).toEqual(["row-1"]);
    expect(host.textContent).toContain("1 selected");
    expect(host.textContent).toContain("Archive 1 of 2");

    const selectAll = host.querySelector<HTMLButtonElement>('thead button[role="checkbox"]')!;
    selectAll.click();
    flush();

    expect([...selected()]).toEqual(["row-1", "row-2"]);
    expect(host.textContent).toContain("2 selected");
  });
});

describe("MdmServerTable", () => {
  it("hands search and sort to the parent and pages a server total", () => {
    const search = recorder<[string], void>();
    const sort = recorder<[MdmSortState], void>();
    const loadMore = recorder<[], void>();
    const host = mount(() => (
      <MdmServerTable<Row>
        rows={rows}
        columns={columns}
        empty={<div>No rows here</div>}
        total={50}
        searchValue=""
        onSearchChange={search}
        sortValue={null}
        onSortChange={sort}
        hasMore
        onLoadMore={loadMore}
      />
    ));
    flush();

    expect(host.textContent).toContain("2 of 50");

    typeSearch(host, "alpha");
    expect(search.calls).toEqual([["alpha"]]);
    // Server mode leaves filtering to the parent.
    expect(host.textContent).toContain("Alpha");
    expect(host.textContent).toContain("Beta");

    buttonWithText(host, "Name")!.click();
    flush();
    expect(sort.calls).toEqual([[{ id: "name", dir: "asc" }]]);

    buttonWithText(host, "Load more")!.click();
    expect(loadMore.calls).toHaveLength(1);
  });
});
