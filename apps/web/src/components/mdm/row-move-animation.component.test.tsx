// @vitest-environment happy-dom

import { render } from "@solidjs/web";
import { createSignal, flush } from "solid-js";
import type { Navigator } from "@solidjs/router";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { installGlobals } from "../../../../../packages/config/testing/globals.ts";
import { asFake, recorder } from "../../../../../packages/config/testing/recorder.ts";
import { NavigateContext } from "~/lib/navigation";
import { MdmTable } from "./entity-table";
import type { MdmColumn } from "./entity-table";

type Row = { id: string; name: string };

const ROW_HEIGHT = 36;

class ResizeObserverMock {
  observe = recorder<[Element], void>();
  unobserve = recorder<[Element], void>();
  disconnect = recorder<[], void>();
}

const makeRows = (count: number): Row[] =>
  Array.from({ length: count }, (_, index) => ({ id: `row-${index}`, name: `Row ${index}` }));

const makeColumns = (): MdmColumn<Row>[] => [
  { id: "name", header: "Name", cell: (row: Row) => <span>{row.name}</span> },
];

const matchMedia = recorder((query: string): MediaQueryList =>
  asFake<MediaQueryList>({
    media: query,
    matches: false,
    onchange: null,
    addEventListener: recorder(),
    removeEventListener: recorder(),
    addListener: recorder(),
    removeListener: recorder(),
    dispatchEvent: recorder(() => true),
  }),
);

const navigate = asFake<Navigator>(recorder((_to: string | number) => {}));

let dispose: (() => void) | undefined;
let restoreGlobals: (() => void) | undefined;
let restoreElementPrototype: (() => void) | undefined;

let order: string[] = [];
let frames: FrameRequestCallback[] = [];
let idle: Array<(deadline: IdleDeadline) => void> = [];
let animations: Array<{ element: Element; keyframes: Keyframe[] }> = [];

const runFrames = () => {
  const queued = frames;
  frames = [];

  for (const callback of queued) callback(performance.now());
};

const runIdle = () => {
  const queued = idle;
  idle = [];

  for (const callback of queued)
    callback({ didTimeout: false, timeRemaining: () => 50 } as IdleDeadline);
};

const installAnimationGlobals = () => {
  restoreGlobals = installGlobals({
    matchMedia,
    ResizeObserver: ResizeObserverMock,
    requestAnimationFrame: (callback: FrameRequestCallback) => {
      frames.push(callback);

      return frames.length;
    },
    cancelAnimationFrame: (handle: number) => {
      frames[handle - 1] = () => {};
    },
    requestIdleCallback: (callback: (deadline: IdleDeadline) => void) => {
      idle.push(callback);

      return idle.length;
    },
    cancelIdleCallback: (handle: number) => {
      idle[handle - 1] = () => {};
    },
  });

  const previousRect = Element.prototype.getBoundingClientRect;
  const previousAnimate = Element.prototype.animate;

  Element.prototype.getBoundingClientRect = function () {
    // The table is the reference origin; rows report their position in the
    // current order so a reorder produces a measurable delta.
    const id = (this as HTMLElement).dataset?.rowId;
    const top = id ? Math.max(0, order.indexOf(id)) * ROW_HEIGHT : 0;

    return asFake<DOMRect>({
      top,
      bottom: top + ROW_HEIGHT,
      left: 0,
      right: 0,
      width: 0,
      height: ROW_HEIGHT,
      x: 0,
      y: top,
      toJSON: () => ({}),
    });
  };

  Element.prototype.animate = function (keyframes) {
    animations.push({ element: this, keyframes: keyframes as Keyframe[] });

    return asFake<Animation>({
      cancel: recorder(),
      finished: Promise.resolve(),
    });
  };

  restoreElementPrototype = () => {
    Element.prototype.getBoundingClientRect = previousRect;
    Element.prototype.animate = previousAnimate;
  };
};

beforeEach(() => {
  order = makeRows(5).map((row) => row.id);
  frames = [];
  idle = [];
  animations = [];
});

afterEach(() => {
  dispose?.();
  dispose = undefined;
  restoreGlobals?.();
  restoreGlobals = undefined;
  restoreElementPrototype?.();
  restoreElementPrototype = undefined;
  document.body.replaceChildren();
});

describe("MdmTable row-move animation", () => {
  it("captures on idle and animates the next reorder from that frame", () => {
    installAnimationGlobals();

    const [rows, setRows] = createSignal(makeRows(5));
    const container = document.createElement("div");
    document.body.append(container);

    dispose = render(
      () => (
        <NavigateContext value={navigate}>
          <MdmTable rows={rows()} columns={makeColumns()} empty={<div>No rows</div>} />
        </NavigateContext>
      ),
      container,
    );
    flush();

    // The first render schedules a capture instead of measuring in the frame
    // callback. Running the idle callback records the starting positions.
    runFrames();
    expect(idle.length).toBeGreaterThan(0);
    runIdle();

    // Reorder: reverse the list. Every row's previous top is now a real move.
    order = [...order].reverse();
    setRows([...makeRows(5)].reverse());
    flush();
    runFrames();

    expect(animations.length).toBeGreaterThan(0);
    expect(
      animations.some((animation) =>
        animation.keyframes.some((frame) =>
          String(frame.transform ?? "").startsWith("translateY("),
        ),
      ),
    ).toBe(true);
  });
});
