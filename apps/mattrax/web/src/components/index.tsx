import { Button, Input, cn } from "@mattrax/ui";
import type { JSX } from "@solidjs/web";
import { For, Show, onSettled } from "solid-js";
import { redirectOrigin, type AuthRequestContext } from "~/lib/auth";

export function AppErrorFallback(props: { error: unknown; reset: () => void }) {
  onSettled(() => { console.error("Mattrax auth UI error", props.error); });
  return (<ErrorScreen title="Something went wrong" message="This page hit an unexpected error. Try again or reload the page.">
      <Button size="lg" class="w-full" onClick={() => props.reset()}>Try again</Button>
      <Button size="lg" variant="outline" class="w-full" onClick={() => { if (typeof location !== "undefined") location.reload(); }}>
        Reload page
      </Button>
    </ErrorScreen>);
}
export function AppShell(props: { title?: string; subtitle?: string; children: JSX.Element }) {
  return (<main class="auth-page flex min-h-svh items-center justify-center bg-background px-4 py-10 text-foreground">
      <div class="w-full max-w-sm">
        <div class="mb-8 text-center">
          <a href="/login" class="mb-6 inline-flex items-center gap-2"><BrandLogo class="h-4" /></a>
          <Show when={props.title}>{(title) => <h1 id="auth-heading" class="text-2xl font-semibold text-foreground">{title()}</h1>}</Show>
          <Show when={props.subtitle}>{(subtitle) => <p class="mt-1 text-sm text-subtle-foreground">{subtitle()}</p>}</Show>
        </div>
        {props.children}
      </div>
    </main>);
}
export function BrandLogo(props: { class?: string; mark?: boolean }) {
  const sizing = () => props.class ?? "h-4";
  if (props.mark) {
    return (
      <span aria-hidden="true" class={`inline-flex items-center justify-center font-sans font-bold leading-none tracking-tighter text-foreground ${props.class ?? "text-lg"}`}>M</span>);
  }
  return (<span class="inline-flex items-center">
      <img src="/assets/brand/mattrax.png" alt="Mattrax" width="208" height="32" decoding="async" class={cn("w-auto dark:hidden", sizing())} />
      <img src="/assets/brand/mattrax-white-208.png" alt="Mattrax" width="208" height="32" decoding="async" class={cn("hidden w-auto dark:block", sizing())} />
    </span>);
}
export function ConsentCard(props: {
  context: AuthRequestContext; busy?: boolean; onDecision: (decision: "approve" | "deny") => void;
}) {
  return (<div class="space-y-5">
      <div class="rounded-lg border border-border bg-card p-4 text-left">
        <div class="flex items-center gap-3">
          <Show when={props.context.logo_uri}>
            <img src={props.context.logo_uri ?? undefined} alt="" class="size-10 rounded-md object-contain" />
          </Show>
          <div class="min-w-0">
            <p class="truncate text-sm font-semibold text-foreground">{props.context.client_name}</p>
            <p class="truncate text-xs text-subtle-foreground">{props.context.client_id}</p>
          </div>
        </div>
        <Show when={props.context.client_source !== "built-in"}>
          <p class="mt-3 rounded-md border border-destructive/25 bg-destructive/10 p-2.5 text-xs leading-relaxed text-destructive">
            This application was not created by Mattrax ({props.context.client_source === "cimd" ? "client metadata document" : "dynamically registered client"}). Only continue if you trust it.
          </p>
        </Show>
        <Show when={redirectOrigin(props.context.redirect_uri)}>
          {(origin) => (<p class="mt-3 text-xs text-muted-foreground">
              You will be returned to <code class="rounded bg-muted px-1 py-0.5 text-foreground">{origin()}</code>
            </p>)}
        </Show>
        <Show when={props.context.signed_in}>
          <p class="mt-2 text-xs text-muted-foreground">
            Signed in as <span class="font-medium text-foreground">{props.context.signed_in?.email}</span>
          </p>
        </Show>
      </div>
      <div class="space-y-2 text-left">
        <p class="text-sm font-medium text-foreground">This will allow it to:</p>
        <Show when={props.context.scopes.length > 0} fallback={<p class="text-sm text-muted-foreground">Access your Mattrax account.</p>}>
          <ul class="space-y-1.5">
            <For each={props.context.scopes}>
              {(scope) => (<li class="text-sm text-muted-foreground">
                  <span class="text-foreground">{scope.description}</span>{" "}
                  <code class="text-xs text-subtle-foreground">({scope.name})</code>
                </li>)}
            </For>
          </ul>
        </Show>
      </div>
      <div class="space-y-2">
        <Button size="lg" class="w-full" disabled={props.busy} onClick={() => props.onDecision("approve")}>Approve</Button>
        <Button size="lg" variant="outline" class="w-full" disabled={props.busy} onClick={() => props.onDecision("deny")}>Deny</Button>
      </div>
    </div>);
}
export function EmailCodeField(props: {
  value: string; onInput: (value: string) => void; invalid?: boolean;
  describedBy?: string; inputRef?: (input: HTMLInputElement) => void;
}) {
  return (<div class="space-y-1.5">
      <label for="verification-code" class="text-sm font-medium text-muted-foreground">Verification code</label>
      <Input id="verification-code" ref={props.inputRef} type="text" inputmode="numeric" autocomplete="one-time-code" pattern="[0-9]{6}" maxlength="6" required placeholder="000000" aria-invalid={props.invalid ? "true" : undefined} aria-describedby={props.describedBy} value={props.value} onInput={(event) => props.onInput(event.currentTarget.value.replaceAll(/\D/g, "").slice(0, 6))} class="h-10 w-full text-center" />
    </div>);
}
export function ErrorScreen(props: { title: string; message: string; children?: JSX.Element }) {
  return (<AppShell>
      <div class="space-y-5 text-center">
        <span aria-hidden="true" class="mx-auto flex size-10 items-center justify-center rounded-full border border-destructive/25 bg-destructive/10 text-destructive">
          <CircleAlert class="size-4" />
        </span>
        <div class="space-y-1.5">
          <h1 class="text-2xl font-semibold text-foreground">{props.title}</h1>
          <p role="alert" aria-live="assertive" class="text-sm leading-relaxed text-subtle-foreground">{props.message}</p>
        </div>
        <Show when={props.children}><div class="space-y-3">{props.children}</div></Show>
      </div>
    </AppShell>);
}
type IconProps = JSX.SvgSVGAttributes<SVGSVGElement>;
export function CircleAlert(props: IconProps) {
  return (
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" {...props}>
      <circle cx="12" cy="12" r="10" />
      <line x1="12" x2="12" y1="8" y2="12" />
      <line x1="12" x2="12.01" y1="16" y2="16" />
    </svg>);
}