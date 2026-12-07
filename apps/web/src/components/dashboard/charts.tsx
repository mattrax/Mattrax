import { For, Show, createMemo, createSignal } from "solid-js";
import { cn } from "~/lib/utils";

/**
 * The violet family used for neutral categories. The overview overrides these
 * slots with its monochrome ramp, so the same components follow whichever page
 * they render on. Status tones are deliberately not part of this ramp: a chart
 * only leaves the brand family when the label itself carries meaning.
 */
export const CHART_COLORS = [
  "var(--chart-1)",
  "var(--chart-6)",
  "var(--chart-7)",
  "var(--chart-8)",
  "var(--chart-9)",
  "var(--chart-muted)",
] as const;

const STATUS_TONES: ReadonlyArray<{ readonly pattern: RegExp; readonly tone: string }> = [
  {
    pattern: /(critical|over[- ]allocated|failed|error|blocked|expired)/i,
    tone: "var(--chart-negative)",
  },
  {
    pattern: /(attention|warning|unused|expiring|below minimum|at risk|outdated|unmanaged|disabled)/i,
    tone: "var(--chart-caution)",
  },
  {
    pattern: /(missing|unknown|inactive|never seen|not reported|pending|other)/i,
    tone: "var(--chart-muted)",
  },
  {
    pattern: /(healthy|active|compliant|managed|up to date|enabled|on target|secure)/i,
    tone: "var(--chart-positive)",
  },
];

const semanticTone = (label: string | undefined): string | undefined =>
  STATUS_TONES.find((tone) => tone.pattern.test(label ?? ""))?.tone;

/** The colour for a category in a neutral chart. */
export const chartColor = (index: number, label?: string): string =>
  semanticTone(label) ?? CHART_COLORS[index % CHART_COLORS.length] ?? CHART_COLORS[0];

/** A text-safe accent for chips; neutral categories use the chart accent ink. */
export const chartAccent = (label: string | undefined): string =>
  semanticTone(label) ?? "var(--chart-accent-ink)";

/** The fill for a bar: neutral bars keep one accent, status bars take a tone. */
export const chartTone = (label: string | undefined): string =>
  semanticTone(label) ?? "var(--chart-1)";

/** Deterministic thousands separators; avoids locale drift under SSR. */
export const formatCount = (value: number): string => {
  if (!Number.isFinite(value)) return "0";

  return String(Math.round(value)).replaceAll(/\B(?=(\d{3})+(?!\d))/g, ",");
};

export const formatPercent = (value: number): string => {
  if (!Number.isFinite(value) || value <= 0) return "0%";
  if (value < 10) return `${value.toFixed(1)}%`;

  return `${Math.round(value)}%`;
};

type Bucket = { readonly label: string; readonly value: number };

type Slice = Bucket & {
  readonly color: string;
  readonly percent: number;
  readonly start: number;
  readonly length: number;
};

const DONUT_RADIUS = 37;
const DONUT_CIRCUMFERENCE = 2 * Math.PI * DONUT_RADIUS;

/** Enough segments to compare, few enough to stay legible in a small card. */
const MAX_SEGMENTS = 7;

const rankedBuckets = (buckets: ReadonlyArray<Bucket>, limit: number): Bucket[] => {
  const positive = buckets
    .filter((bucket) => bucket.value > 0)
    .sort((left, right) => right.value - left.value);

  if (positive.length <= limit) return positive;

  const head = positive.slice(0, limit - 1);
  const other = positive.slice(limit - 1).reduce((sum, bucket) => sum + bucket.value, 0);

  return [...head, { label: "Other", value: other }];
};

/** A compact axis label: the platform prefix is already obvious from the chart. */
const axisLabel = (label: string) => label.replaceAll(/^(macOS|Windows|Android|iOS)\s+/gi, "");

const totalOf = (buckets: ReadonlyArray<Bucket>, fallback: number): number => {
  // The server's total covers every matching row, while the bucket list may be
  // capped. Percentages and headlines must agree with the query total.
  if (fallback > 0) return fallback;

  return buckets.reduce((total, bucket) => total + bucket.value, 0);
};

const chartSummary = (buckets: ReadonlyArray<Slice>, total: number): string =>
  buckets
    .map(
      (bucket) =>
        `${bucket.label}: ${formatCount(bucket.value)} (${formatPercent((bucket.value / Math.max(total, 1)) * 100)})`,
    )
    .join(", ");

/**
 * A ring chart with a hover/focus readout in the middle.
 *
 * The card stays useful at a glance (total, colour-coded legend) and reveals
 * one category at a time on demand, which is how compact dashboard charts earn
 * their space. Segments are strokes on one SVG circle, so gaps stay crisp at
 * every card width.
 */
export function DonutChart(props: {
  buckets: ReadonlyArray<Bucket>;
  total: number;
  /** What the total counts, e.g. "devices". */
  noun: string;
  class?: string;
}) {
  const [active, setActive] = createSignal<number | null>(null);

  const series = createMemo(() => rankedBuckets(props.buckets, MAX_SEGMENTS));

  const total = createMemo(() => totalOf(series(), props.total));

  const slices = createMemo<Slice[]>(() => {
    const buckets = series();
    const sum = total();
    let cursor = 0;

    return buckets.map((bucket, index) => {
      const share = sum > 0 ? bucket.value / sum : 0;
      const length = share * DONUT_CIRCUMFERENCE;
      const slice = {
        ...bucket,
        color: chartColor(index, bucket.label),
        percent: share * 100,
        start: cursor,
        length,
      };

      cursor += length;

      return slice;
    });
  });

  const selected = createMemo(() => {
    const index = active();

    return index === null ? undefined : slices()[index];
  });

  const segmentGap = createMemo(() => (slices().length > 1 ? DONUT_CIRCUMFERENCE * 0.018 : 0));

  return (
    <Show
      when={slices().length > 0}
      fallback={
        <div class="flex h-full items-center justify-center text-xs text-muted-foreground">
          No data to chart.
        </div>
      }
    >
      <div class={cn("flex h-full min-h-0 items-center gap-4", props.class)}>
        <figure
          class="relative size-28 shrink-0"
          role="img"
          aria-label={`${props.noun} by category. ${chartSummary(slices(), total())}`}
          onPointerLeave={() => setActive(null)}
        >
          <svg viewBox="0 0 100 100" class="size-full -rotate-90" aria-hidden="true">
            <circle
              cx="50"
              cy="50"
              r={DONUT_RADIUS}
              fill="none"
              stroke="var(--border)"
              stroke-width="9"
              opacity="0.45"
            />
            <circle
              cx="50"
              cy="50"
              r="46"
              fill="none"
              stroke="var(--border)"
              stroke-width="0.5"
              stroke-dasharray="0.5 3.5"
              opacity="0.9"
            />
            <For each={slices()}>
              {(slice, index) => (
                <g
                  class={cn(
                    "cursor-default transition-opacity duration-150",
                    active() !== null && active() !== index() && "opacity-30",
                  )}
                >
                  <circle
                    cx="50"
                    cy="50"
                    r={DONUT_RADIUS}
                    fill="none"
                    stroke={slice.color}
                    stroke-width={active() === index() ? 11 : 9}
                    stroke-linecap="round"
                    stroke-dasharray={`${Math.max(slice.length - segmentGap(), 0.4)} ${DONUT_CIRCUMFERENCE}`}
                    stroke-dashoffset={-slice.start}
                    class="transition-all duration-150"
                  />
                  <circle
                    cx="50"
                    cy="50"
                    r={DONUT_RADIUS}
                    fill="none"
                    stroke="transparent"
                    stroke-width="20"
                    stroke-dasharray={`${Math.max(slice.length - segmentGap(), 0.4)} ${DONUT_CIRCUMFERENCE}`}
                    stroke-dashoffset={-slice.start}
                    pointer-events="stroke"
                    onPointerEnter={() => setActive(index())}
                  />
                </g>
              )}
            </For>
          </svg>
          <div class="pointer-events-none absolute inset-0 flex flex-col items-center justify-center px-5 text-center">
            <span class="label-caps w-full truncate">
              {selected()?.label ?? "total"}
            </span>
            <span class="mt-0.5 text-xl font-semibold leading-none tracking-tighter tabular-nums text-foreground">
              {formatCount(selected()?.value ?? total())}
            </span>
            <span class="mt-0.5 w-full truncate text-xs text-muted-foreground">
              {selected() ? formatPercent(selected()!.percent) : props.noun}
            </span>
          </div>
        </figure>
        <ul class="min-w-0 flex-1 space-y-1 overflow-auto pr-0.5">
          <For each={slices()}>
            {(slice, index) => (
              <li
                class={cn(
                  "flex items-center gap-2 rounded px-1 py-0.5 text-xs transition-colors duration-150",
                  active() === index() ? "bg-hover" : "bg-transparent",
                )}
                onPointerEnter={() => setActive(index())}
              >
                <span
                  class="h-1.5 w-3 shrink-0 rounded-full bg-(--chart-color)"
                  style={{ "--chart-color": slice.color }}
                  aria-hidden="true"
                />
                <span class="min-w-0 flex-1 truncate text-muted-foreground" title={slice.label}>
                  {slice.label}
                </span>
                <span class="shrink-0 tabular-nums text-foreground">
                  {formatCount(slice.value)}
                </span>
                <span class="w-9 shrink-0 text-right tabular-nums text-muted-foreground">
                  {formatPercent(slice.percent)}
                </span>
              </li>
            )}
          </For>
        </ul>
      </div>
    </Show>
  );
}

/**
 * A compact column chart for categorical distributions.
 *
 * It leads with the same large metric the rest of a dashboard card does, then
 * ranks categories in a fixed axis so the shape is comparable at a glance.
 * Hovering a column swaps the headline for that category; the values stay
 * printed above each column so nothing is hover-only.
 */
export function BucketColumns(props: {
  buckets: ReadonlyArray<Bucket>;
  total: number;
  noun: string;
  class?: string;
}) {
  const [active, setActive] = createSignal<number | null>(null);

  const series = createMemo(() => rankedBuckets(props.buckets, 6));

  const total = createMemo(() => totalOf(series(), props.total));

  const max = createMemo(() => Math.max(1, ...series().map((bucket) => bucket.value)));

  const top = createMemo(() => series()[0]);

  const selected = createMemo(() => {
    const index = active();

    return index === null ? undefined : series()[index];
  });

  const percentOf = (value: number) => (total() > 0 ? (value / total()) * 100 : 0);

  return (
    <Show
      when={series().length > 0}
      fallback={
        <div class="flex h-full items-center justify-center text-xs text-muted-foreground">
          No data to chart.
        </div>
      }
    >
      <figure
        class={cn("flex h-full min-h-0 flex-col", props.class)}
        role="img"
        aria-label={`${props.noun} by category. ${series()
          .map(
            (bucket) =>
              `${bucket.label}: ${formatCount(bucket.value)} (${formatPercent(percentOf(bucket.value))})`,
          )
          .join(", ")}`}
        onPointerLeave={() => setActive(null)}
      >
        <div class="flex items-baseline justify-between gap-2 pb-2">
          <div class="flex min-w-0 items-baseline gap-1.5">
            <span class="text-2xl font-semibold leading-none tracking-tighter tabular-nums text-foreground">
              {formatCount(selected()?.value ?? total())}
            </span>
            <span class="truncate text-xs text-muted-foreground">
              {selected()?.label ?? props.noun}
            </span>
          </div>
          <Show when={selected() ?? top()}>
            {(bucket) => (
              <span
                class="dashboard-tone-chip inline-flex max-w-3/5 shrink-0 items-center gap-1 rounded-full px-2 py-0.5 text-xs font-medium"
                style={{ "--chip-tone": chartAccent(bucket().label) }}
              >
                <span class="tabular-nums">{formatPercent(percentOf(bucket().value))}</span>
                <span class="truncate">{bucket().label}</span>
              </span>
            )}
          </Show>
        </div>
        <div class="relative min-h-0 flex-1 pt-4">
          <div class="pointer-events-none absolute inset-x-0 bottom-0 top-4" aria-hidden="true">
            <For each={[25, 50, 75]}>
              {(position) => (
                <span
                  class="absolute inset-x-0 bottom-(--guide-position) border-t border-dashed border-border/70"
                  style={{ "--guide-position": `${position}%` }}
                />
              )}
            </For>
            <span class="absolute inset-x-0 bottom-0 border-t border-border" />
          </div>
          <div class="relative flex h-full items-end gap-1.5">
            <For each={series()}>
              {(bucket, index) => (
                <div
                  class="group relative flex h-full min-w-0 flex-1 items-end justify-center"
                  onPointerEnter={() => setActive(index())}
                  title={`${bucket.label}: ${formatCount(bucket.value)} (${formatPercent(percentOf(bucket.value))})`}
                >
                  <span class="label-caps absolute inset-x-0 -top-4 text-center tabular-nums">
                    {formatCount(bucket.value)}
                  </span>
                  <div
                    class="dashboard-chart-bar h-(--bar-height) w-full max-w-9 rounded-t-xs opacity-(--bar-opacity) transition-all duration-150 ease-swift"
                    style={{
                      "--bar-height": `${Math.max((bucket.value / max()) * 100, 1.5)}%`,
                      "--bar-tone": chartTone(bucket.label),
                      "--bar-opacity":
                        active() === null ? 0.82 : (active() === index() ? 1 : 0.3),
                    }}
                  />
                </div>
              )}
            </For>
          </div>
        </div>
        <div class="mt-1 flex gap-1.5">
          <For each={series()}>
            {(bucket) => (
              <span
                class="min-w-0 flex-1 truncate text-center text-xs text-muted-foreground"
                title={bucket.label}
              >
                {axisLabel(bucket.label)}
              </span>
            )}
          </For>
        </div>
      </figure>
    </Show>
  );
}

/**
 * A one-line distribution used under a count so a KPI can show composition
 * without the height cost of a full chart. Segments are decorative; the
 * headline pill names the largest slice.
 */
export function DistributionStrip(props: { buckets: ReadonlyArray<Bucket>; total: number }) {
  const series = createMemo(() => {
    const positive = rankedBuckets(props.buckets, 5);
    const total = totalOf(positive, props.total);

    return positive.map((bucket, index) => ({
      ...bucket,
      color: chartColor(index, bucket.label),
      percent: total > 0 ? (bucket.value / total) * 100 : 0,
    }));
  });

  return (
    <Show when={series().length > 0}>
      <div
        class="flex h-1.5 w-full gap-0.5 overflow-hidden rounded-full"
        role="img"
        aria-label={series()
          .map((bucket) => `${bucket.label}: ${formatPercent(bucket.percent)}`)
          .join(", ")}
      >
        <For each={series()}>
          {(bucket) => (
            <span
              class="h-full w-(--segment-width) rounded-full bg-(--chart-color)"
              style={{
                "--segment-width": `${Math.max(bucket.percent, 1.5)}%`,
                "--chart-color": bucket.color,
              }}
            />
          )}
        </For>
      </div>
    </Show>
  );
}
