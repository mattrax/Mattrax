import { DOCS_URL, GET_STARTED_URL } from "~/lib/links";
import wordmark from "~/assets/mattrax.webp";
import { PillButton } from "./button";

export default function Nav() {
  return (
    <header class="relative bg-canvas pb-2 before:absolute before:inset-x-0 before:bottom-full before:h-screen before:bg-canvas before:content-[''] pt-[max(0.5rem,calc(var(--edge-top-height)_+_0.25rem))]">
      <nav aria-label="Primary" class="shell flex items-center justify-between gap-2 sm:gap-4">
        <a
          href="/"
          aria-label="Mattrax home"
          class="inline-flex min-h-11 shrink-0 touch-manipulation items-center rounded-sm outline-none transition-opacity duration-150 ease-out hover:opacity-70 active:opacity-60 focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-ink"
        >
          <img
            src={wordmark}
            alt="Mattrax"
            width="354"
            height="54"
            class="h-4 w-auto sm:h-[18px]"
            fetchpriority="high"
            decoding="async"
          />
        </a>
        <div class="flex shrink-0 items-center gap-2 sm:gap-3">
          <a
            href={DOCS_URL}
            target="_self"
            class="footer-link inline-flex min-h-11 touch-manipulation items-center rounded-sm px-1.5 text-[14px] font-medium text-ink outline-none transition-opacity duration-150 ease-out hover:opacity-70 active:opacity-60 focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-ink sm:px-2"
          >
            <span class="footer-link-label">Docs</span>
          </a>
          <PillButton
            href={GET_STARTED_URL}
            size="sm"
            class="max-sm:px-3"
            disabled
            tooltip="Launching soon"
          >
            Get Started
          </PillButton>
        </div>
      </nav>
    </header>
  );
}
