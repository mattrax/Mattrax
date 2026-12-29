import type { JSX } from "@solidjs/web";
import { Show } from "solid-js";
import type { TenantBranding } from "~/lib/api/api";
import BrandLogo from "./brand-logo";

/**
 * The centred card for sign-in, handoff, enrollment and error pages. With
 * `branding`, it shows the tenant's icon and name, and its support contact.
 */
export default function AuthCard(props: {
  title?: string;
  subtitle?: string;
  branding?: TenantBranding | null;
  children: JSX.Element;
}) {
  return (
    <main class="auth-page flex min-h-svh items-center justify-center bg-background px-4 py-10 text-foreground">
      <div class="w-full max-w-sm">
        <div class="mb-8 text-center">
          <a href="/login" class="mb-6 inline-flex items-center gap-2">
            <BrandLogo class="h-4" />
          </a>
          <Show when={props.branding}>
            {(branding) => (
              <div class="mb-6 flex flex-col items-center gap-2">
                <Show when={branding().icon_url}>
                  {(url) => <img src={url()} alt="" class="size-12 rounded-md object-contain" />}
                </Show>
                <p class="text-sm font-medium text-foreground">{branding().name}</p>
              </div>
            )}
          </Show>
          <Show when={props.title}>
            {(title) => (
              <h1 id="auth-heading" class="text-2xl font-semibold text-foreground">
                {title()}
              </h1>
            )}
          </Show>
          <Show when={props.subtitle}>
            {(subtitle) => <p class="mt-1 text-sm text-subtle-foreground">{subtitle()}</p>}
          </Show>
        </div>
        {props.children}
        <Show when={props.branding?.support}>
          {(support) => (
            <p class="mt-8 text-center text-xs text-muted-foreground">
              Need help? Contact {support().name} at{" "}
              <a href={`mailto:${support().email}`} class="underline underline-offset-2">
                {support().email}
              </a>
              .
            </p>
          )}
        </Show>
      </div>
    </main>
  );
}
