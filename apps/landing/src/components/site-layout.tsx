import { useLocation } from "@solidjs/router";
import { createEffect, Show } from 'solid-js';
import type { ParentProps } from 'solid-js';
import Footer from "./footer";
import Nav from "./nav";

/**
 * The frame every route renders inside. The nav and footer live here rather
 * than in each page so they are the same elements, in the same place, on
 * every page, and stay mounted across client-side navigation.
 */
export default function SiteLayout(props: ParentProps) {
  const location = useLocation();
  let initial = true;
  // Page entrance animations are for client-side navigation only; the first
  // page is prerendered and must paint without waiting on a fade.
  createEffect(
    () => location.pathname,
    () => {
      if (initial) initial = false;
      else document.documentElement.dataset.navigated = "";
    },
  );

  return (
    <Show when={!location.pathname.startsWith("/services")} fallback={props.children}>
      <div class="edge-strip" aria-hidden="true" />
      <a href="#main" class="skip-link">
        Skip to content
      </a>
      <Nav />
      <main id="main" tabindex="-1" class="flex flex-col">
        {props.children}
      </main>
      <Footer />
    </Show>
  );
}
