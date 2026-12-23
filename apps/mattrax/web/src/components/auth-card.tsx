import type { JSX } from "@solidjs/web";
import { Show } from "solid-js";
import BrandLogo from "./brand-logo";

/** The centred card for sign-in, approval, enrollment and error pages. */
export default function AuthCard(props: {
  title?: string;
  subtitle?: string;
  children: JSX.Element;
}) {
  return (
    <main class="auth-page flex min-h-svh items-center justify-center bg-background px-4 py-10 text-foreground">
      <div class="w-full max-w-sm">
        <div class="mb-8 text-center">
          <a href="/login" class="mb-6 inline-flex items-center gap-2">
            <BrandLogo class="h-4" />
          </a>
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
      </div>
    </main>
  );
}
