import { Button } from "@mattrax/ui";
import { For, Show } from "solid-js";
import type { AuthRequestContext } from "~/lib/auth";

export default function ConsentCard(props: {
  context: AuthRequestContext;
  busy?: boolean;
  onDecision: (decision: "approve" | "deny") => void;
  signedInEmail?: string | null;
}) {
  const context = () => props.context;
  return (
    <div class="space-y-5">
      <div class="rounded-lg border border-border bg-card p-4 text-left">
        <div class="flex items-center gap-3">
          <Show when={context().logo_uri}>
            <img src={context().logo_uri ?? undefined} alt="" class="size-10 rounded-md object-contain" />
          </Show>
          <div class="min-w-0">
            <p class="truncate text-sm font-semibold text-foreground">{context().client_name}</p>
            <p class="truncate text-xs text-subtle-foreground">{context().client_id}</p>
          </div>
        </div>
        <Show when={!context().is_builtin || context().client_source !== "built-in"}>
          <p class="mt-3 rounded-md border border-destructive/25 bg-destructive/10 p-2.5 text-xs leading-relaxed text-destructive">
            This application was not created by Mattrax (
            {context().client_source === "cimd"
              ? "client metadata document"
              : context().client_source === "dcr"
                ? "dynamically registered client"
                : context().client_source}
            ). Only continue if you trust it.
          </p>
        </Show>
        <Show when={context().redirect_origin}>
          <p class="mt-3 text-xs text-muted-foreground">
            You will be returned to{" "}
            <code class="rounded bg-muted px-1 py-0.5 text-foreground">{context().redirect_origin}</code>
          </p>
        </Show>
        <Show when={props.signedInEmail || context().signed_in}>
          <p class="mt-2 text-xs text-muted-foreground">
            Signed in as{" "}
            <span class="font-medium text-foreground">
              {props.signedInEmail || context().signed_in?.email}
            </span>
          </p>
        </Show>
      </div>

      <div class="space-y-2 text-left">
        <p class="text-sm font-medium text-foreground">This will allow it to:</p>
        <Show
          when={context().scopes.length > 0}
          fallback={<p class="text-sm text-muted-foreground">Access your Mattrax account.</p>}
        >
          <ul class="space-y-1.5">
            <For each={context().scopes}>
              {(scope) => (
                <li class="text-sm text-muted-foreground">
                  <span class="text-foreground">{scope.description}</span>{" "}
                  <code class="text-xs text-subtle-foreground">({scope.name})</code>
                </li>
              )}
            </For>
          </ul>
        </Show>
      </div>

      <div class="space-y-2">
        <Button size="lg" class="w-full" disabled={props.busy} onClick={() => props.onDecision("approve")}>
          Approve
        </Button>
        <Button
          size="lg"
          variant="outline"
          class="w-full"
          disabled={props.busy}
          onClick={() => props.onDecision("deny")}
        >
          Deny
        </Button>
      </div>
    </div>
  );
}