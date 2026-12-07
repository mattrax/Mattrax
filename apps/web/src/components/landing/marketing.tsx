import { isServer } from "@solidjs/web";
import type { JSX } from "@solidjs/web";
import { Show } from "solid-js";
import { authClient } from "~/lib/auth";
import { publicPrimaryCta } from "~/lib/public-auth-cta";

/** True when this is a browser that has not asked for reduced motion. */
export function motionAllowed(): boolean {
  if (isServer) return false;

  return !window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/**
 * Run `tick` every `ms` while the returned ref's element is in the document
 * and the tab is visible, for decorative motion only. Nothing runs during SSR
 * or under reduced motion, so the server markup is the resting state.
 *
 * The interval stops itself once the element leaves the document rather than
 * registering `onCleanup`: route components can be created inside a settled
 * scope during hydration, where cleanup registration is not allowed.
 */
export function useTicker(ms: number, tick: () => void): (element: HTMLElement) => void {
  return (element) => {
    if (!motionAllowed()) return;

    let started = false;
    const id = window.setInterval(() => {
      if (!element.isConnected) {
        // The ref fires before insertion, so only stop once it has been attached.
        if (started) window.clearInterval(id);

        return;
      }

      started = true;

      if (document.visibilityState === "visible") tick();
    }, ms);
  };
}

export function ArrowIcon(props: { class?: string }) {
  return (
    <svg
      class={props.class}
      viewBox="0 0 24 24"
      width="14"
      height="14"
      aria-hidden="true"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
    >
      <path d="M5 12h14m-7-7 7 7-7 7" />
    </svg>
  );
}

export function TextLink(props: { href: string; children: JSX.Element }) {
  return (
    <a href={props.href} target="_self" class="lp-link">
      <span>{props.children}</span>
      <ArrowIcon />
    </a>
  );
}

/**
 * The orange primary action. Session state is unknown on the first client
 * pass, so it renders a skeleton until it can choose between Start free and
 * Open dashboard. Clients without JavaScript get a real Start free anchor.
 */
export function PrimaryCta(props: { class?: string }) {
  const session = authClient.useSession();
  const cta = () => publicPrimaryCta(session().isPending, Boolean(session().data?.user));

  return (
    <>
      <Show
        when={cta()}
        fallback={<span data-js-pending class="lp-btn-skeleton" aria-hidden="true" />}
      >
        {(action) => (
          <a href={action().href} class={`lp-btn lp-btn-primary ${props.class ?? ""}`}>
            <span>{action().label}</span>
            <span class="lp-btn-orb" aria-hidden="true">
              <ArrowIcon />
            </span>
          </a>
        )}
      </Show>
      <a href="/register" data-no-js-only class={`lp-btn lp-btn-primary ${props.class ?? ""}`}>
        <span>Start free</span>
        <span class="lp-btn-orb" aria-hidden="true">
          <ArrowIcon />
        </span>
      </a>
    </>
  );
}

type IconName = "laptop" | "phone" | "tablet" | "monitor" | "android" | "cloud" | "move" | "server";

// Functions, not elements: JSX built at module scope would be created once,
// outside any render or hydration context, and shared between every use.
const iconPaths: Record<IconName, () => JSX.Element> = {
  laptop: () => (
    <>
      <rect x="4" y="5" width="16" height="11" rx="2" />
      <path d="M2 19h20" />
    </>
  ),
  phone: () => (
    <>
      <rect x="7" y="2.5" width="10" height="19" rx="2.5" />
      <path d="M11 18.5h2" />
    </>
  ),
  tablet: () => (
    <>
      <rect x="4.5" y="2.5" width="15" height="19" rx="2.5" />
      <path d="M11 18.5h2" />
    </>
  ),
  monitor: () => (
    <>
      <rect x="2.5" y="3.5" width="19" height="13" rx="2" />
      <path d="M8 20.5h8M12 16.5v4" />
    </>
  ),
  android: () => (
    <>
      <rect x="6" y="2.5" width="12" height="19" rx="2.5" />
      <path d="M6 6h12M6 17.5h12" />
    </>
  ),
  cloud: () => <path d="M17.5 19a4.5 4.5 0 1 0-1.4-8.78A6 6 0 0 0 4.5 13.5 3 3 0 0 0 6 19z" />,
  move: () => <path d="M4 7h13m0 0-3-3m3 3-3 3M20 17H7m0 0 3-3m-3 3 3 3" />,
  server: () => (
    <>
      <rect x="3" y="4" width="18" height="7" rx="2" />
      <rect x="3" y="13" width="18" height="7" rx="2" />
      <path d="M7 7.5h.01M7 16.5h.01" />
    </>
  ),
};

export function Icon(props: { name: IconName; class?: string; size?: number }) {
  return (
    <svg
      class={props.class}
      viewBox="0 0 24 24"
      width={props.size ?? 16}
      height={props.size ?? 16}
      aria-hidden="true"
      fill="none"
      stroke="currentColor"
      stroke-width="1.8"
      stroke-linecap="round"
      stroke-linejoin="round"
    >
      {iconPaths[props.name]()}
    </svg>
  );
}

/** A line of highlighted code: `[className, text]` pairs. */
export type CodeLine = ReadonlyArray<readonly [string, string]>;

export function Code(props: { lines: readonly CodeLine[] }) {
  return (
    <pre class="lp-code">
      <code>
        {props.lines.map((line, index) => (
          <span class="lp-code-line">
            <span class="lp-code-ln" aria-hidden="true">
              {index + 1}
            </span>
            <span>
              {line.length === 0
                ? "​"
                : line.map(([cls, text]) => (cls ? <span class={cls}>{text}</span> : text))}
            </span>
          </span>
        ))}
      </code>
    </pre>
  );
}
