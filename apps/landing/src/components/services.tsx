import { Alert, Badge, Breadcrumb, Button, Check, cn, Copy, TriangleAlert } from "@mattrax/ui";
import { Meta, Title } from "@solidjs/meta";
import type { JSX } from "@solidjs/web";
import { createSignal, onCleanup, Show } from "solid-js";
import SurfaceEdges from "~/components/surface-edges";

/** The title and crawler rules every Services page shares. */
export function ServicesHead(props: { title: string }) {
  return (
    <>
      <Title>{`${props.title} · Mattrax Services`}</Title>
      <Meta name="robots" content="noindex, nofollow" />
      <Meta name="referrer" content="no-referrer" />
      <SurfaceEdges />
    </>
  );
}

/** The narrow, centred column for signing in and one-off decisions. */
export function AuthShell(props: {
  title: string;
  description?: JSX.Element;
  children: JSX.Element;
  footer?: JSX.Element;
  wide?: boolean;
}) {
  return (
    <div class="shell page-enter flex justify-center py-16 sm:py-24">
      <div class={cn("w-full text-foreground", props.wide ? "max-w-md" : "max-w-sm")}>
        <div class="mb-8 text-center">
          <h1 id="auth-heading" class="text-2xl font-semibold tracking-tight text-balance">
            {props.title}
          </h1>
          <Show when={props.description}>
            <p class="mt-2 text-sm leading-6 text-pretty text-subtle-foreground">{props.description}</p>
          </Show>
        </div>
        {props.children}
        <Show when={props.footer}>
          <div class="mt-8 text-center text-xs leading-5 text-subtle-foreground">{props.footer}</div>
        </Show>
      </div>
    </div>
  );
}

/** A signed-in page: breadcrumbs, a heading row and stacked sections. */
export function ServicesShell(props: {
  breadcrumbs?: { label: string; href?: string }[];
  title: JSX.Element;
  description?: JSX.Element;
  actions?: JSX.Element;
  children: JSX.Element;
}) {
  return (
    <div class="shell page-enter flex justify-center py-12 sm:py-16">
      <div class="w-full max-w-3xl text-foreground">
        <Show when={props.breadcrumbs}>{(items) => <Breadcrumb items={items()} class="mb-4" />}</Show>
        <header class="mb-8 flex flex-wrap items-end justify-between gap-4">
          <div class="min-w-0">
            <h1 class="flex flex-wrap items-center gap-2.5 text-2xl font-semibold tracking-tight">{props.title}</h1>
            <Show when={props.description}>
              <div class="mt-1.5 text-sm text-subtle-foreground">{props.description}</div>
            </Show>
          </div>
          <Show when={props.actions}>
            <div class="flex shrink-0 items-center gap-2">{props.actions}</div>
          </Show>
        </header>
        <div class="space-y-6">{props.children}</div>
      </div>
    </div>
  );
}

/**
 * One settings section: a title and explanation over its content, with an
 * optional footer for the section's action. `danger` marks irreversible actions.
 */
export function Section(props: {
  title: JSX.Element;
  description?: JSX.Element;
  badge?: JSX.Element;
  children?: JSX.Element;
  footer?: JSX.Element;
  footerNote?: JSX.Element;
  danger?: boolean;
}) {
  return (
    <section
      class={cn(
        "overflow-hidden rounded-xl border bg-card shadow-card",
        props.danger ? "border-destructive/30" : "border-border",
      )}
    >
      <div class="p-5">
        <h2 class="flex items-center gap-2 text-sm font-semibold tracking-tight">
          {props.title}
          {props.badge}
        </h2>
        <Show when={props.description}>
          <p class="mt-1 max-w-prose text-sm leading-6 text-muted-foreground">{props.description}</p>
        </Show>
      </div>
      <div class="-mt-1 px-5 pb-5 empty:hidden">{props.children}</div>
      <Show when={props.footer}>
        <div
          class={cn(
            "flex flex-wrap items-center justify-between gap-3 border-t px-5 py-3",
            props.danger ? "border-destructive/20 bg-destructive/[0.03]" : "border-border bg-surface",
          )}
        >
          <p class="min-w-0 text-xs leading-5 text-muted-foreground">{props.footerNote}</p>
          <div class="ml-auto flex shrink-0 items-center gap-2">{props.footer}</div>
        </div>
      </Show>
    </section>
  );
}

/** A label and value row inside a definition list. */
export function DetailRow(props: { label: string; children: JSX.Element; copy?: string; mono?: boolean }) {
  return (
    <div class="grid gap-1 py-3 first:pt-0 last:pb-0 sm:grid-cols-[10rem_1fr] sm:gap-4">
      <dt class="text-sm text-muted-foreground">{props.label}</dt>
      <dd class="flex min-w-0 items-start justify-between gap-2">
        <span class={cn("min-w-0 break-all text-sm text-foreground", props.mono && "font-mono text-xs leading-5")}>
          {props.children}
        </span>
        <Show when={props.copy}>{(value) => <CopyButton value={value()} label={`Copy ${props.label.toLowerCase()}`} />}</Show>
      </dd>
    </div>
  );
}

export function DetailList(props: { children: JSX.Element }) {
  return <dl class="divide-y divide-border">{props.children}</dl>;
}

/** Copies a value and confirms with a tick for a moment. */
export function CopyButton(props: { value: string; label?: string }) {
  const [copied, setCopied] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(props.value);
    } catch {
      return;
    }
    setCopied(true);
    clearTimeout(timer);
    timer = setTimeout(() => setCopied(false), 1500);
  };

  return (
    <Button
      type="button"
      variant="ghost"
      size="icon-xs"
      aria-label={copied() ? "Copied" : (props.label ?? "Copy")}
      onClick={() => void copy()}
    >
      <Show when={copied()} fallback={<Copy />}>
        <Check class="text-success" />
      </Show>
    </Button>
  );
}

/** A command to run on a server, with a copy button. */
export function CommandBlock(props: { command: string }) {
  return (
    <div class="flex items-start gap-2 rounded-lg border border-border bg-surface py-2 pr-2 pl-3">
      <code class="min-w-0 flex-1 py-0.5 font-mono text-xs leading-5 break-all text-foreground">
        <span class="text-subtle-foreground select-none">$ </span>
        {props.command}
      </code>
      <CopyButton value={props.command} label="Copy command" />
    </div>
  );
}

const linkStatus = {
  active: { variant: "success", dot: "success", label: "Active" },
  pending: { variant: "warning", dot: "warning", label: "Pending" },
  revoked: { variant: "subtle", dot: "neutral", label: "Revoked" },
} as const;

export function LinkStatusBadge(props: { status: "pending" | "active" | "revoked" }) {
  const style = () => linkStatus[props.status];
  return (
    <Badge variant={style().variant} dot={style().dot}>
      {style().label}
    </Badge>
  );
}

const billingStyles: Record<string, { variant: "success" | "warning" | "destructive" | "subtle"; label: string }> = {
  trialing: { variant: "success", label: "Free period" },
  active: { variant: "success", label: "Paid" },
  past_due: { variant: "warning", label: "Payment failed" },
  unpaid: { variant: "destructive", label: "Unpaid" },
  incomplete: { variant: "warning", label: "Incomplete" },
  canceled: { variant: "subtle", label: "Cancelled" },
};

export function BillingBadge(props: { status: string }) {
  const style = () => billingStyles[props.status] ?? { variant: "subtle" as const, label: "No subscription" };
  return <Badge variant={style().variant}>{style().label}</Badge>;
}

export function ErrorAlert(props: { title: string; message: string | null }) {
  return (
    <Show when={props.message}>
      {(message) => (
        <Alert tone="destructive" icon={<TriangleAlert />} title={props.title} class="page-enter">
          {message()}
        </Alert>
      )}
    </Show>
  );
}

/** The label above a field on the auth pages. */
export function AuthLabel(props: { for?: string; id?: string; children: JSX.Element }) {
  return (
    <label for={props.for} id={props.id} class="text-sm font-medium text-muted-foreground">
      {props.children}
    </label>
  );
}