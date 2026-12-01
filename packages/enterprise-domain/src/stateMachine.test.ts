import { describe, expect, it } from "vitest";
import {
  canTransition,
  isTerminalState,
  statesWithTransitionTo,
  transitionTargets,
} from "./stateMachine";

type State = "a" | "b" | "c" | "done";

const table = {
  a: ["b", "c"],
  b: ["done"],
  c: ["done"],
  done: [],
} as const satisfies Record<State, readonly State[]>;

describe("stateMachine", () => {
  it("answers whether a move is declared", () => {
    expect(canTransition(table, "a", "b")).toBe(true);
    expect(canTransition(table, "a", "done")).toBe(false);
    expect(transitionTargets(table, "b")).toEqual(["done"]);
  });

  it("finds terminal states", () => {
    expect(isTerminalState(table, "done")).toBe(true);
    expect(isTerminalState(table, "a")).toBe(false);
  });

  it("finds the states that may move to a target", () => {
    expect(statesWithTransitionTo(table, "done")).toEqual(["b", "c"]);
  });
});
