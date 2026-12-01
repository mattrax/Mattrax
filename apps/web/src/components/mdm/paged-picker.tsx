import { createMemo, createSignal, For, Show } from "solid-js";
import type { Accessor } from "solid-js";
import { createDebounced } from "@solid-primitives/scheduled";
import type { JSX } from "@solidjs/web";
import { Badge, Button, Input } from "@mattrax/ui";
import { Search } from "~/components/ui/app-icons";
import { QueryError } from "./common";
import VirtualSelectionList from "./virtual-selection-list";

/** How long a search box waits before the query key changes. */
export const PICKER_SEARCH_DEBOUNCE_MS = 250;

/**
 * Debounce a picker search term so typing one name issues one request.
 *
 * The initial value is available immediately; only later changes wait for the
 * debounce window, so opening a picker never pauses on the timer.
 */
export function createDebouncedSignal(
  source: Accessor<string>,
  delay = PICKER_SEARCH_DEBOUNCE_MS,
): Accessor<string> {
  // The initial value is available synchronously; later values land after the
  // trailing edge, and the timer is cleared with the component that owns it.
  return createDebounced(source, delay);
}

/**
 * One row a picker renders. Every surface maps its own search row to this
 * shape so the paging, search and selection chrome stays identical.
 */
export type PickerOption = {
  readonly id: string;
  readonly name: string;
  /** Secondary text such as an email address or serial number. */
  readonly detail?: string;
  /** A short trailing label such as a platform or source. */
  readonly badge?: string;
  /** Set on an assigned/selected row merged in from outside the current page. */
  readonly pinned?: boolean;
};

export type PickerOptionIndex = ReturnType<typeof createPickerOptionIndex>;

/**
 * Remembers the display fields of rows the operator has seen or that the
 * detail payload already assigned. Pagination drops earlier pages from the
 * infinite query, so a selected id with no cached row would otherwise have to
 * render as a bare id.
 */
export function createPickerOptionIndex() {
  const [known, setKnown] = createSignal<ReadonlyMap<string, PickerOption>>(new Map());

  const remember = (options: ReadonlyArray<PickerOption>) =>
    setKnown((current) => {
      let next: Map<string, PickerOption> | undefined;

      for (const option of options) {
        if (current.get(option.id) === option) continue;
        next ??= new Map(current);
        next.set(option.id, option);
      }

      return next ?? current;
    });

  return { known, remember };
}

/**
 * Put already-assigned rows back at the top of the current page.
 *
 * A selection is keyed by id and survives paging and searching; the assigned
 * detail payload supplies the names, so an off-page selection is still shown
 * (and can be unselected) without another request.
 */
export const mergePickerOptions = (
  options: ReadonlyArray<PickerOption>,
  selectedIds: ReadonlySet<string>,
  known: ReadonlyMap<string, PickerOption>,
): PickerOption[] => {
  const seen = new Set<string>();
  const page = options.filter((option) => {
    if (seen.has(option.id)) return false;
    seen.add(option.id);

    return true;
  });
  const selected: PickerOption[] = [];

  for (const id of selectedIds) {
    if (seen.has(id)) continue;
    const option = known.get(id);

    selected.push({
      id,
      name: option?.name ?? id,
      detail: option?.detail,
      badge: option?.badge,
      pinned: true,
    });
  }

  selected.sort((left, right) => left.name.localeCompare(right.name));

  return [...selected, ...page];
};

/** Read-only rendering of the assigned/selected rows. */
export function PickerSelectionSummary(props: {
  readonly options: ReadonlyArray<PickerOption>;
  readonly empty: string;
}) {
  return (
    <Show
      when={props.options.length > 0}
      fallback={<p class="text-xs text-muted-foreground">{props.empty}</p>}
    >
      <ul class="divide-y divide-border/60 rounded-lg border border-border">
        <For each={props.options}>
          {(option) => (
            <li class="flex items-center gap-2 px-2.5 py-1.5 text-xs">
              <span class="min-w-0 flex-1 truncate">{option.name}</span>
              <Show when={option.detail}>
                <span class="shrink-0 text-xs text-muted-foreground">{option.detail}</span>
              </Show>
              <Show when={option.badge}>
                <Badge variant="outline" class="shrink-0">
                  {option.badge}
                </Badge>
              </Show>
            </li>
          )}
        </For>
      </ul>
    </Show>
  );
}

/**
 * A bounded, searchable selection list.
 *
 * The parent owns the query and the selection state; this component owns the
 * search box, the load-more affordance and the empty/loading/error states so
 * every picker behaves the same. `VirtualSelectionList` keeps the DOM bounded
 * once the loaded page set grows.
 */
export default function PagedPicker(props: {
  readonly options: ReadonlyArray<PickerOption>;
  readonly total?: number;
  readonly search: string;
  readonly onSearch: (value: string) => void;
  readonly label: string;
  readonly placeholder?: string;
  readonly loading?: boolean;
  readonly fetching?: boolean;
  readonly error?: unknown;
  readonly onRetry?: () => void;
  readonly hasMore?: boolean;
  readonly loadingMore?: boolean;
  readonly loadMoreError?: boolean;
  readonly onLoadMore?: () => void;
  /** Shown when a search returns no rows. */
  readonly empty?: JSX.Element;
  /** Shown when the search box is empty and there are no rows. */
  readonly emptyIdle?: JSX.Element;
  readonly viewportHeight?: number;
  readonly rowHeight?: number;
  readonly footer?: JSX.Element;
  /**
   * False for rows whose only control is a select: the pinned badge then stays
   * informational instead of pretending it can toggle the row.
   */
  readonly pinnedInteractive?: boolean;
  readonly children: (option: PickerOption) => JSX.Element;
}) {
  const options = createMemo(() => {
    const seen = new Set<string>();

    return props.options.filter((option) => {
      if (seen.has(option.id)) return false;
      seen.add(option.id);

      return true;
    });
  });
  const shown = createMemo(() => options().length);
  const total = createMemo(() => props.total ?? 0);
  const filtered = createMemo(() => props.search.trim().length > 0);
  const togglePinned = (event: MouseEvent | KeyboardEvent) => {
    if (event instanceof KeyboardEvent && event.key !== "Enter" && event.key !== " ") return;
    event.preventDefault();
    const row = (event.currentTarget as HTMLElement).closest("[data-selection-index]");
    row?.querySelector<HTMLInputElement>('input[type="checkbox"], input[type="radio"]')?.click();
  };

  return (
    <div class="space-y-2">
      <div class="relative">
        <Search class="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2" />
        <div class="pl-8">
          <Input
            value={props.search}
            onInput={(event) => props.onSearch(event.currentTarget.value)}
            placeholder={props.placeholder ?? "Search…"}
            aria-label={props.label}
            class="h-8"
          />
        </div>
      </div>

      <Show when={props.error}>
        <QueryError error={props.error} onRetry={props.onRetry} />
      </Show>

      <Show
        when={!props.loading || shown() > 0}
        fallback={<div class="h-24 animate-pulse rounded-lg bg-muted/40" />}
      >
        <Show when={shown() > 0 || !props.error}>
          <div class="rounded-lg border border-border">
            <VirtualSelectionList
              items={options()}
              viewportHeight={props.viewportHeight}
              rowHeight={props.rowHeight}
              empty={
                filtered()
                  ? (props.empty ?? (
                      <p class="px-2.5 py-3 text-xs text-muted-foreground">
                        No matches for that search.
                      </p>
                    ))
                  : (props.emptyIdle ?? (
                      <p class="px-2.5 py-3 text-xs text-muted-foreground">
                        Nothing to choose from yet.
                      </p>
                    ))
              }
            >
              {(option) => (
                <div class="flex w-full items-center gap-2">
                  <div class="min-w-0 flex-1">{props.children(option)}</div>
                  <Show when={option.pinned}>
                    <Badge
                      variant="outline"
                      role={props.pinnedInteractive === false ? undefined : "button"}
                      tabindex={props.pinnedInteractive === false ? undefined : "0"}
                      class={
                        props.pinnedInteractive === false
                          ? "mr-2 shrink-0 text-xs"
                          : "mr-2 shrink-0 cursor-pointer text-xs"
                      }
                      onClick={props.pinnedInteractive === false ? undefined : togglePinned}
                      onKeyDown={props.pinnedInteractive === false ? undefined : togglePinned}
                    >
                      Selected
                    </Badge>
                  </Show>
                </div>
              )}
            </VirtualSelectionList>
          </div>
          <div class="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
            <span aria-live="polite">
              {shown()} shown
              <Show when={total() > shown()}> of {total()}</Show>
              <Show when={props.fetching && !props.loadingMore}>
                <span class="ml-1.5">Searching…</span>
              </Show>
            </span>
            <Show when={props.hasMore}>
              <Button
                size="xs"
                variant="outline"
                disabled={props.loadingMore}
                onClick={() => props.onLoadMore?.()}
              >
                {props.loadingMore ? "Loading…" : props.loadMoreError ? "Retry" : "Load more"}
              </Button>
            </Show>
          </div>
          <Show when={props.loadMoreError}>
            <p class="text-xs text-destructive">Could not load more rows. Try again.</p>
          </Show>
          {props.footer}
        </Show>
      </Show>
    </div>
  );
}
