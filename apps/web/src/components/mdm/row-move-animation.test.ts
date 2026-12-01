import { describe, expect, it } from "vitest";
import { planRowMoveAnimation } from "./row-move-animation";

const input = (overrides: Partial<Parameters<typeof planRowMoveAnimation>[0]> = {}) => ({
  rendered: true,
  rowCount: 20,
  captured: true,
  pageChanged: false,
  reducedMotion: false,
  ...overrides,
});

describe("planRowMoveAnimation", () => {
  it("animates a reorder when a previous frame exists", () => {
    expect(planRowMoveAnimation(input())).toBe("animate");
  });

  it("only captures the first render, never measuring in the frame callback", () => {
    expect(planRowMoveAnimation(input({ captured: false }))).toBe("capture");
  });

  it("captures a new page instead of animating rows across it", () => {
    expect(planRowMoveAnimation(input({ pageChanged: true }))).toBe("capture");
  });

  it("reads no geometry when the animation cannot run", () => {
    expect(planRowMoveAnimation(input({ reducedMotion: true }))).toBe("skip");
    expect(planRowMoveAnimation(input({ rowCount: 201 }))).toBe("skip");
    expect(planRowMoveAnimation(input({ rowCount: 0 }))).toBe("skip");
    expect(planRowMoveAnimation(input({ rendered: false }))).toBe("skip");
  });

  it("honours a caller-specific row budget", () => {
    expect(planRowMoveAnimation(input({ rowCount: 50, maxRows: 40 }))).toBe("skip");
    expect(planRowMoveAnimation(input({ rowCount: 40, maxRows: 40 }))).toBe("animate");
  });
});
