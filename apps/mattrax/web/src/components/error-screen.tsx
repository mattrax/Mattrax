import type { JSX } from "@solidjs/web";
import { Show } from "solid-js";
import AuthCard from "./auth-card";
import { CircleAlert } from "./icons";

/** The shared full-page error presentation for auth failures. */
export default function ErrorScreen(props: {
  title: string;
  message: string;
  children?: JSX.Element;
}) {
  return (
    <AuthCard>
      <div class="space-y-5 text-center">
        <span
          aria-hidden="true"
          class="mx-auto flex size-10 items-center justify-center rounded-full border border-destructive/25 bg-destructive/10 text-destructive"
        >
          <CircleAlert class="size-4" />
        </span>
        <div class="space-y-1.5">
          <h1 class="text-2xl font-semibold text-foreground">{props.title}</h1>
          <p
            role="alert"
            aria-live="assertive"
            class="text-sm leading-relaxed text-subtle-foreground"
          >
            {props.message}
          </p>
        </div>
        <Show when={props.children}>
          <div class="space-y-3">{props.children}</div>
        </Show>
      </div>
    </AuthCard>
  );
}
