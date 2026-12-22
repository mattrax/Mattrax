import { createSignal, onCleanup } from "solid-js";
import type { JSX } from "@solidjs/web";
import { BRAND_URL, DOCS_URL, GET_STARTED_URL } from "~/lib/links";
import { brandAssets, copyImage, downloadBrandAssets } from "~/lib/brand";
import wordmark from "~/assets/mattrax.webp";
import { PillButton } from "./button";
import { DownloadIcon, PaletteIcon } from "./icons";

const itemClass =
  "flex min-h-11 w-full touch-manipulation items-center gap-3 rounded-md px-3 text-left text-[14px] font-medium text-ink outline-none transition-colors duration-150 ease-out hover:bg-tile focus-visible:bg-tile focus-visible:outline-2 focus-visible:outline-offset-0 focus-visible:outline-ink";

export default function Nav() {
  let logo!: HTMLAnchorElement;
  let panel!: HTMLDivElement;
  let firstItem!: HTMLButtonElement;

  // Right-clicking the wordmark opens brand shortcuts under it, instead of
  // the browser's menu for a link.
  const openBrandMenu = (event: MouseEvent) => {
    event.preventDefault();
    if (!CSS.supports("position-area: block-end")) {
      const { left, bottom } = logo.getBoundingClientRect();
      panel.style.left = `${left}px`;
      panel.style.top = `${bottom + 8}px`;
    }
    (panel.showPopover as (options?: { source?: HTMLElement }) => void)({ source: logo });
    firstItem.focus();
  };

  return (
    <header class="relative bg-canvas pb-2 before:absolute before:inset-x-0 before:bottom-full before:h-screen before:bg-canvas before:content-[''] pt-[max(0.5rem,calc(var(--edge-top-height)_+_0.25rem))]">
      <nav aria-label="Primary" class="shell flex items-center justify-between gap-2 sm:gap-4">
        <a
          ref={logo}
          href="/"
          aria-label="Mattrax home"
          onContextMenu={openBrandMenu}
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
        <div
          ref={panel}
          popover="auto"
          aria-label="Brand"
          class="brand-menu w-[min(340px,calc(100vw-2rem))] rounded-xl border border-hairline bg-canvas p-2 text-ink shadow-[0_16px_40px_-16px_rgb(10_10_10/0.3)]"
        >
          <div class="grid grid-cols-2 gap-2 border-b border-hairline pb-2">
            <CopyTile ref={(el) => (firstItem = el)} label="Copy wordmark" href={brandAssets.wordmark.href}>
              <img src={wordmark} alt="" width="354" height="54" class="h-3.5 w-auto" decoding="async" />
            </CopyTile>
            <CopyTile label="Copy icon" href={brandAssets.icon.href}>
              <img src="/icon-192.png" alt="" width="192" height="192" class="size-11 rounded-[22%]" loading="lazy" decoding="async" />
            </CopyTile>
          </div>
          <div class="flex flex-col pt-2">
            <DownloadItem onDone={() => panel.hidePopover()} />
            <a href={BRAND_URL} class={itemClass} onClick={() => panel.hidePopover()}>
              <PaletteIcon class="size-4 shrink-0 text-ink-muted" />
              Brand guidelines
            </a>
          </div>
        </div>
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

/** Shows a label for a moment, then returns to the resting one. */
function useFlash(resting: string) {
  const [label, setLabel] = createSignal(resting);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));
  const flash = (text: string) => {
    setLabel(text);
    clearTimeout(timer);
    timer = setTimeout(() => setLabel(resting), 1500);
  };
  return [label, flash] as const;
}

function CopyTile(props: { label: string; href: string; ref?: (el: HTMLButtonElement) => void; children: JSX.Element }) {
  const [label, flash] = useFlash(props.label);
  return (
    <button
      ref={props.ref}
      type="button"
      onClick={async () => flash((await copyImage(props.href)) ? "Copied" : "Couldn't copy")}
      class="group flex touch-manipulation flex-col gap-2 rounded-md p-1 text-left outline-none focus-visible:outline-2 focus-visible:outline-offset-0 focus-visible:outline-ink"
    >
      <span class="flex h-16 items-center justify-center rounded-md border border-hairline bg-tile transition-colors duration-150 ease-out group-hover:border-subtle">
        {props.children}
      </span>
      <span aria-live="polite" class="px-1 text-[13px] leading-none font-medium text-ink">
        {label()}
      </span>
    </button>
  );
}

function DownloadItem(props: { onDone: () => void }) {
  const [label, flash] = useFlash("Download brand assets");
  return (
    <button
      type="button"
      class={itemClass}
      onClick={async () => {
        try {
          await downloadBrandAssets();
          props.onDone();
        } catch {
          flash("Download failed");
        }
      }}
    >
      <DownloadIcon class="size-4 shrink-0 text-ink-muted" />
      <span aria-live="polite">{label()}</span>
    </button>
  );
}