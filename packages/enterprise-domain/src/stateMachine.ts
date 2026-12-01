/**
 * Explicit state-machine vocabulary for long-lived rows.
 *
 * Invitations, ownership transfers and recovery ceremonies each move through a
 * fixed set of states, but the rules used to be spread across
 * `if (row.status === ...)` checks in handlers, sweeps and the dashboard. A
 * reader could not tell which moves were legal, and a writer could move a row
 * somewhere no reader expected.
 *
 * Declaring the states and the allowed moves in one table makes the lifecycle
 * reviewable and lets every writer check the same rule. This is intentionally
 * smaller than a general statechart library: these machines are database rows
 * whose events are server calls and timers, not in-memory workflow objects.
 */

export type TransitionTable<State extends string> = Readonly<Record<State, readonly State[]>>;

/** Whether `from -> to` is one of the declared moves. */
export const canTransition = <State extends string>(
  table: TransitionTable<State>,
  from: State,
  to: State,
): boolean => table[from].includes(to);

/** Every state reachable in one step from `from`. */
export const transitionTargets = <State extends string>(
  table: TransitionTable<State>,
  from: State,
): readonly State[] => table[from];

/** A terminal state has no outgoing moves; it is the end of the lifecycle. */
export const isTerminalState = <State extends string>(
  table: TransitionTable<State>,
  state: State,
): boolean => table[state].length === 0;

/** States that may move directly to `to`. Useful for conditional writes. */
export const statesWithTransitionTo = <State extends string>(
  table: TransitionTable<State>,
  to: State,
): readonly State[] => (Object.keys(table) as State[]).filter((state) => table[state].includes(to));
