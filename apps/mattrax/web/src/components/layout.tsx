import type { JSX } from "@solidjs/web";
import { Show } from "solid-js";
import { Alert, Card, cn, EmptyState as UIEmptyState } from "@mattrax/ui";
import { ApiError } from "~/lib/api/api";
import { CircleAlert } from "~/components/icons";

export function Page(props: { children: JSX.Element; class?: string }) {
  return (
    <div class={cn("page-enter mx-auto w-full max-w-5xl space-y-6 p-4 sm:p-6", props.class)}>
      {props.children}
    </div>
  );
}

export function PageHeader(props: {
  title: string;
  description?: JSX.Element;
  actions?: JSX.Element;
}) {
  return (
    <div class="flex flex-wrap items-start justify-between gap-3">
      <div class="min-w-0">
        <h1 class="text-xl font-semibold tracking-tight text-foreground">{props.title}</h1>
        <Show when={props.description}>
          <p class="mt-1 text-sm leading-6 text-muted-foreground">{props.description}</p>
        </Show>
      </div>
      <Show when={props.actions}>
        <div class="flex shrink-0 items-center gap-2">{props.actions}</div>
      </Show>
    </div>
  );
}

export function Panel(props: {
  children: JSX.Element;
  title?: string;
  description?: string;
  actions?: JSX.Element;
  class?: string;
}) {
  return (
    <Card class={cn("relative overflow-hidden", props.class)}>
      <Show when={props.title}>
        <div class="flex flex-wrap items-start justify-between gap-3 border-b border-border px-4 py-3.5">
          <div class="min-w-0 flex-1 basis-0">
            <h2 class="text-sm font-semibold leading-5 tracking-tight text-foreground">
              {props.title}
            </h2>
            <Show when={props.description}>
              <p class="mt-1 text-xs leading-5 text-muted-foreground">{props.description}</p>
            </Show>
          </div>
          <Show when={props.actions}>
            <div class="flex shrink-0 items-center gap-2">{props.actions}</div>
          </Show>
        </div>
      </Show>
      <div class="p-4">{props.children}</div>
    </Card>
  );
}

export function Field(props: { label: string; children: JSX.Element; hint?: string }) {
  return (
    <div class="grid gap-1.5 text-sm">
      <label class="grid gap-1.5">
        <span class="text-xs font-medium text-foreground/90">{props.label}</span>
        {props.children}
      </label>
      <Show when={props.hint}>
        <span class="text-xs leading-relaxed text-muted-foreground">{props.hint}</span>
      </Show>
    </div>
  );
}

const PROBLEM_MESSAGES: Record<string, string> = {
  "device-limit-reached":
    "This tenant has reached its device limit, so new devices can't enroll. On Mattrax Cloud, subscribing on Mattrax lets it enroll more than its free devices.",
  "services-unavailable": "Mattrax Cloud Services is having an issue, try again.",
};

/** The message for a failed request. Problems carry a code the user can act on. */
export function errorMessage(error: unknown): string {
  if (error instanceof ApiError)
    return (error.code && PROBLEM_MESSAGES[error.code]) || error.message;
  if (error instanceof Error) return error.message;
  return "Something went wrong. Try again.";
}

export function ErrorText(props: { error: unknown }) {
  return (
    <Show when={props.error}>
      <Alert tone="destructive" role="alert">
        {errorMessage(props.error)}
      </Alert>
    </Show>
  );
}

export function EmptyState(props: { title: string; description: string; action?: JSX.Element }) {
  return (
    <UIEmptyState
      class="min-h-0"
      icon={<CircleAlert class="size-4" />}
      title={props.title}
      description={props.description}
      action={props.action}
    />
  );
}
