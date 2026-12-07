import { Show } from "solid-js";
import { Button } from "@mattrax/ui";

/**
 * The panel shown when a dashboard has no widgets.
 *
 * Only writers get the call to action: a reader who opened the widget editor
 * would only fail at the API on save, so they get an explanation instead.
 */
export default function DashboardEmptyState(props: { writable: boolean; onAdd: () => void }) {
  return (
    <div class="flex min-h-48 flex-col items-center justify-center rounded-lg border border-dashed border-border bg-surface px-6 text-center">
      <p class="text-xs font-medium">This dashboard is empty</p>
      <p class="mt-1 text-xs text-muted-foreground">
        Add a table, donut, bar chart, count or markdown note.
      </p>
      <Show
        when={props.writable}
        fallback={
          <p class="mt-3 text-xs text-muted-foreground">
            Ask a dashboard administrator to add the first widget.
          </p>
        }
      >
        <Button size="sm" class="mt-3" onClick={() => props.onAdd()}>
          Add the first widget
        </Button>
      </Show>
    </div>
  );
}
