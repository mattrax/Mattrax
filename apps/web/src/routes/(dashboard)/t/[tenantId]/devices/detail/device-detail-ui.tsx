import type { JSX } from "@solidjs/web";
import type {
  DeviceGroupRelation,
  DeviceHealthLevel,
  DeviceRow,
} from "@mattrax/enterprise-domain/client";
import { Show } from "solid-js";
import { Badge } from "@mattrax/ui";
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from "@mattrax/ui";

export type ChipTone = "success" | "warning" | "danger" | "brand" | "muted";

/**
 * A device's group membership row. This is the group relation the API already
 * returns; the detail page only reads it, so it stays the domain shape.
 */
export type GroupMembership = DeviceGroupRelation;

export type GroupMembershipState = {
  resolved: boolean;
  groups: readonly GroupMembership[];
};

const chipVariants: Record<ChipTone, "success" | "warning" | "destructive" | "brand" | "outline"> =
  {
    success: "success",
    warning: "warning",
    danger: "destructive",
    brand: "brand",
    muted: "outline",
  };

export function Chip(props: { tone?: ChipTone; children: JSX.Element }) {
  return <Badge variant={chipVariants[props.tone ?? "muted"]}>{props.children}</Badge>;
}

/** Certificate/enrollment faults block a device; policy and check-in ones degrade it. */
export const windowsFailureTone = (phase: string): ChipTone =>
  phase === "wstep" || phase === "enrollment" ? "danger" : phase === "policy" ? "warning" : "muted";

const statusMeta = {
  enrolled: { variant: "success", dot: "success" },
  enrolling: { variant: "brand", dot: "info" },
  unenrolling: { variant: "warning", dot: "warning" },
  unenrolled: { variant: "outline", dot: "neutral" },
} as const satisfies Record<DeviceRow["status"], { variant: string; dot: string }>;

const healthMeta = {
  healthy: { variant: "success", dot: "success", label: "Healthy" },
  attention: { variant: "warning", dot: "warning", label: "Attention" },
  missing: { variant: "info", dot: "info", label: "MIA" },
  critical: { variant: "destructive", dot: "destructive", label: "Critical" },
  unknown: { variant: "outline", dot: "neutral", label: "Unknown" },
} as const satisfies Record<DeviceHealthLevel, { variant: string; dot: string; label: string }>;

const isStatus = (value: string): value is keyof typeof statusMeta => value in statusMeta;

const isHealthLevel = (value: string): value is keyof typeof healthMeta => value in healthMeta;

/** Status earns colour; every other badge stays quiet. */
export function DeviceStatusTag(props: { status: string }) {
  const meta = () => (isStatus(props.status) ? statusMeta[props.status] : statusMeta.unenrolled);

  return (
    <Badge variant={meta().variant} dot={meta().dot}>
      <span class="capitalize">{props.status}</span>
    </Badge>
  );
}

export function DeviceHealthTag(props: { level: DeviceHealthLevel }) {
  const meta = () => (isHealthLevel(props.level) ? healthMeta[props.level] : healthMeta.unknown);

  return (
    <Badge variant={meta().variant} dot={meta().dot}>
      {meta().label}
    </Badge>
  );
}

/**
 * The one card used by the device page: title, optional supporting line and a
 * right-aligned action, then the body. No nested surfaces inside.
 */
export function DetailCard(props: {
  title: string;
  description?: JSX.Element;
  action?: JSX.Element;
  flush?: boolean;
  children: JSX.Element;
}) {
  return (
    <Card>
      <CardHeader>
        {/* The card title is the section heading on this page. The primitive
            renders a div, so state the role without changing its layout. */}
        <CardTitle role="heading" aria-level={2}>
          {props.title}
        </CardTitle>
        <Show when={props.description}>
          <CardDescription>{props.description}</CardDescription>
        </Show>
        <Show when={props.action}>
          <CardAction>{props.action}</CardAction>
        </Show>
      </CardHeader>
      <CardContent>
        <div class={props.flush ? "-mx-4 -my-4" : undefined}>{props.children}</div>
      </CardContent>
    </Card>
  );
}

/** A stacked label/value row used across the detail panels. */
export function MetaRow(props: { label: string; children: JSX.Element }) {
  return (
    <div class="flex items-baseline justify-between gap-4 border-b border-border py-2 last:border-0">
      <dt class="shrink-0 text-xs text-muted-foreground">{props.label}</dt>
      <dd class="min-w-0 break-words text-right text-xs text-foreground">{props.children}</dd>
    </div>
  );
}

export const formatArchiveBytes = (value?: number | null) =>
  value === null || value === undefined
    ? "—"
    : new Intl.NumberFormat(undefined, {
        style: "unit",
        unit: "megabyte",
        maximumFractionDigits: 1,
      }).format(value / 1024 / 1024);
