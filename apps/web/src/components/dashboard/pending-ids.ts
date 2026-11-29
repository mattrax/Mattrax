import { createSignal } from "solid-js";

/**
 * Track which rows have a request in flight.
 *
 * One mutation backs every row of a list, so its shared `isPending` cannot
 * say which row started the request. Recording ids keeps a single click from
 * blanking or disabling the other rows' controls.
 */
export function createPendingIds() {
  const [ids, setIds] = createSignal<ReadonlySet<string>>(new Set());

  const mark = (id: string, pending: boolean) =>
    setIds((current) => {
      if (current.has(id) === pending) return current;

      const next = new Set(current);

      if (pending) next.add(id);
      else next.delete(id);

      return next;
    });

  return {
    pending: (id: string) => ids().has(id),
    begin: (id: string) => mark(id, true),
    end: (id: string) => mark(id, false),
  };
}
