import { For, Show } from "solid-js";
import { errorPresentation, raisedFailure } from "~/lib/errors";

/**
 * Structured recovery context shared by inline errors, query errors and the
 * global banner. `errorPresentation` folds the precondition winner, teardown
 * step and any other backend detail into `details`.
 */
export default function ErrorDetails(props: { error: unknown; class?: string }) {
  const details = () => errorPresentation(raisedFailure(props.error)).details ?? [];

  return (
    <Show when={details().length > 0}>
      <ul class={props.class ?? "mt-1 space-y-0.5 text-xs leading-relaxed"}>
        <For each={details()}>{(detail) => <li>{detail}</li>}</For>
      </ul>
    </Show>
  );
}
