import { Alert, Button, Check, cn, Copy, Server, Skeleton, TriangleAlert } from "@mattrax/ui";
import { Meta, Title } from "@solidjs/meta";
import type { JSX } from "@solidjs/web";
import { createSignal, onCleanup, Show } from "solid-js";
import wordmark from "~/assets/mattrax.webp";
import wordmarkWhite from "~/assets/mattrax-white.webp";
import { hostOf, shortKey } from "~/site/server-origin";
import type { Server as ServerRecord } from "~/services/edge/client";

/** The title and crawler rules every Services page shares. */
export function ServicesHead(props: { title: string }) {
  return (
    <>
      <Title>{`${props.title} · Mattrax Services`}</Title>
      <Meta name="robots" content="noindex, nofollow" />
      <Meta name="referrer" content="no-referrer" />
    </>
  );
}

export function SkipLink() {
  return (
    <a
      href="#main"
      class="sr-only focus:not-sr-only focus:fixed focus:left-3 focus:top-3 focus:z-50 rounded-lg bg-primary px-3 py-2 text-xs font-medium text-primary-foreground"
    >
      Skip to content
    </a>
  );
}

export function Wordmark(props: { class?: string }) {
  return (
    <>
      <img src={wordmark} alt="Mattrax" class={cn("w-auto dark:hidden", props.class ?? "h-3.5")} />
      <img src={wordmarkWhite} alt="Mattrax" class={cn("hidden w-auto dark:block", props.class ?? "h-3.5")} />
    </>
  );
}

export const initials = (name: string) =>
  name
    .split(/\s+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((part) => part[0])
    .join("")
    .toUpperCase() || "?";

export function TenantTile(props: { name: string; size?: "sm" | "lg" }) {
  const lg = () => props.size === "lg";
  return (
    <span
      aria-hidden="true"
      class={cn(
        "flex shrink-0 items-center justify-center bg-surface font-semibold text-foreground/80 ring-1 ring-inset ring-border",
        lg() ? "size-11 rounded-lg text-sm" : "size-8 rounded-md text-[11px]",
      )}
    >
      {initials(props.name)}
    </span>
  );
}

function CloudIcon(props: { class?: string }) {
  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
      class={props.class}
    >
      <path d="M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9Z" />
    </svg>
  );
}

export function ServerIcon(props: { hosted: boolean; size?: "sm" | "lg" }) {
  const lg = () => props.size === "lg";
  return (
    <span
      class={cn(
        "flex shrink-0 items-center justify-center",
        lg() ? "size-11 rounded-lg" : "size-7 rounded-md",
        props.hosted
          ? "bg-brand-muted text-brand ring-1 ring-inset ring-brand/20"
          : "bg-card text-muted-foreground ring-1 ring-inset ring-border",
      )}
    >
      <Show when={props.hosted} fallback={<Server class={lg() ? "size-5" : "size-3.5"} />}>
        <CloudIcon class={lg() ? "size-5" : "size-3.5"} />
      </Show>
    </span>
  );
}

export function StatusDot(props: { connected: boolean }) {
  return (
    <span class="inline-flex items-center gap-1.5 text-xs text-muted-foreground">
      <span
        aria-hidden="true"
        class={cn(
          "size-1.5 rounded-full",
          props.connected ? "bg-success ring-[3px] ring-success/15" : "bg-subtle-foreground/50",
        )}
      />
      {props.connected ? "Connected" : "Offline"}
    </span>
  );
}

export function serverLabel(server: ServerRecord) {
  if (server.status === "connected" && server.hosted) return "Mattrax Cloud";
  return server.origin === null ? "Mattrax server" : hostOf(server.origin);
}

export function accessSummary(permissions: readonly string[]) {
  if (permissions.length === 1 && permissions[0] === "devices:self-enroll") return "Self-enrollment only";
  return `${permissions.length} ${permissions.length === 1 ? "permission" : "permissions"}`;
}

export function AuthDivider(props: { children: JSX.Element }) {
  return (
    <div class="flex items-center gap-3 text-xs text-subtle-foreground before:h-px before:flex-1 before:bg-border after:h-px after:flex-1 after:bg-border">
      {props.children}
    </div>
  );
}

export function ServerIdentity(props: { hosted: boolean; title: string; detail?: string; serverKey?: string }) {
  return (
    <div class="flex items-start gap-3 rounded-lg border border-border bg-surface/60 p-3">
      <ServerIcon hosted={props.hosted} size="sm" />
      <div class="min-w-0">
        <p class="text-sm font-semibold break-all">{props.title}</p>
        <Show when={props.detail}>
          <p class="text-xs text-muted-foreground break-all">{props.detail}</p>
        </Show>
        <Show when={props.serverKey}>
          {(key) => <p class="mt-1 font-mono text-[11px] text-subtle-foreground">Key {shortKey(key())}</p>}
        </Show>
      </div>
    </div>
  );
}

const authCardClass =
  "mt-8 rounded-2xl border border-border bg-card p-5 shadow-[0_1px_2px_rgb(0_0_0/0.04),0_24px_48px_-32px_rgb(0_0_0/0.35)] sm:p-6";

function AuthFrame(props: { wide?: boolean; children: JSX.Element }) {
  return (
    <div data-services-root class="relative flex min-h-svh flex-col overflow-hidden bg-page text-foreground">
      <SkipLink />
      <div
        aria-hidden="true"
        class="pointer-events-none absolute inset-x-0 top-0 h-[32rem] bg-[radial-gradient(40rem_22rem_at_50%_-6rem,color-mix(in_oklab,var(--brand-solid)_16%,transparent),transparent_70%)]"
      />
      <main id="main" tabindex="-1" class="relative flex flex-1 flex-col bg-transparent outline-none">
        <div
          class={cn(
            "page-enter relative mx-auto w-full px-4 pt-14 pb-10 sm:pt-20",
            props.wide ? "max-w-md" : "max-w-sm",
          )}
        >
          <a href="/" aria-label="Mattrax home" class="mb-8 flex justify-center">
            <Wordmark class="h-4" />
          </a>
          {props.children}
        </div>
      </main>
      <nav aria-label="Legal" class="relative mt-auto flex justify-center gap-5 pb-6 text-xs text-subtle-foreground">
        <a href="/docs" class="transition-colors hover:text-foreground">
          Docs
        </a>
        <a href="/legal/privacy" class="transition-colors hover:text-foreground">
          Privacy
        </a>
        <a href="/legal/terms" class="transition-colors hover:text-foreground">
          Terms
        </a>
      </nav>
    </div>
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
    <AuthFrame wide={props.wide}>
      <h1 id="auth-heading" class="text-center text-2xl font-semibold tracking-tight text-balance">
        {props.title}
      </h1>
      <Show when={props.description}>
        <p class="mt-2 text-center text-sm leading-6 text-pretty text-muted-foreground">{props.description}</p>
      </Show>
      <div class={authCardClass}>{props.children}</div>
      <Show when={props.footer}>
        <div class="mt-6 text-center text-xs leading-5 text-subtle-foreground">{props.footer}</div>
      </Show>
    </AuthFrame>
  );
}

export function AuthShellSkeleton() {
  return (
    <AuthFrame>
      <p role="status" class="sr-only">
        Checking your session
      </p>
      <Skeleton class="mx-auto h-7 w-64" />
      <Skeleton class="mx-auto mt-3 h-4 w-48" />
      <div class={authCardClass}>
        <div class="space-y-4">
          <Skeleton class="h-4 w-24" />
          <Skeleton class="h-10 w-full" />
          <Skeleton class="h-10 w-full" />
        </div>
      </div>
    </AuthFrame>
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
      <div class="px-5 pt-5 pb-4">
        <h2 class="flex items-center gap-2 text-sm font-semibold tracking-tight">
          {props.title}
          {props.badge}
        </h2>
        <Show when={props.description}>
          <p class="mt-1 max-w-prose text-[13px] leading-5 text-muted-foreground">{props.description}</p>
        </Show>
      </div>
      <div class="px-5 pb-5 empty:hidden">{props.children}</div>
      <Show when={props.footer}>
        <div
          class={cn(
            "flex flex-wrap items-center justify-between gap-3 border-t px-5 py-3",
            props.danger ? "border-destructive/20 bg-destructive/[0.03]" : "border-border bg-surface/60",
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
    <div class="grid min-h-12 gap-1 py-2.5 first:pt-0 last:pb-0 sm:grid-cols-[10rem_1fr] sm:items-center sm:gap-4">
      <dt class="text-sm text-muted-foreground">{props.label}</dt>
      <dd class="-my-1 flex min-w-0 items-center justify-between gap-2">
        <span class={cn("min-w-0 break-all text-sm text-foreground", props.mono && "font-mono text-xs leading-5")}>
          {props.children}
        </span>
        <Show when={props.copy}>
          {(value) => <CopyButton value={value()} label={`Copy ${props.label.toLowerCase()}`} />}
        </Show>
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
      size="icon-sm"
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
