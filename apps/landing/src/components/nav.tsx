import { createSignal, onCleanup } from "solid-js";
import type { JSX } from "@solidjs/web";
import { BRAND_URL, DOCS_URL, GET_STARTED_URL } from "~/site/links";
import { brandAssets, copyImage, downloadBrandAssets } from "~/brand/brand";
import wordmark from "~/assets/mattrax.webp";
import { PillButton } from "./button";
import { DownloadIcon, PaletteIcon } from "./icons";

const itemClass =
  "flex min-h-11 w-full touch-manipulation items-center gap-3 rounded-md px-3 text-left text-[14px] font-medium text-ink outline-none transition-colors duration-150 ease-out hover:bg-tile focus-visible:bg-tile focus-visible:outline-2 focus-visible:outline-offset-0 focus-visible:outline-ink";

export default function Nav() {
  let logo!: HTMLAnchorElement;
  let panel!: HTMLDivElement;
  let firstItem!: HTMLButtonElement;

  // Right-clicking or long-pressing the wordmark opens brand shortcuts under
  // it, instead of the browser's menu or link preview. The panel is a manual
  // popover with its own dismissal: an auto popover would light-dismiss on
  // the pointerup that ends the long press.
  const closeBrandMenu = () => {
    document.removeEventListener("pointerdown", dismissOutside, true);
    document.removeEventListener("keydown", dismissOnEscape);
    panel.removeEventListener("focusout", dismissOnFocusOut);
    if (panel.matches(":popover-open")) panel.hidePopover();
  };
  const dismissOutside = (event: PointerEvent) => {
    if (!panel.contains(event.target as Node)) closeBrandMenu();
  };
  const dismissOnEscape = (event: KeyboardEvent) => {
    if (event.key !== "Escape") return;
    closeBrandMenu();
    logo.focus();
  };
  // Only focus moving to another element closes the panel. iOS blurs to
  // nothing when a touch ends, which must leave it open.
  const dismissOnFocusOut = (event: FocusEvent) => {
    const next = event.relatedTarget as Node | null;
    if (next && !panel.contains(next)) closeBrandMenu();
  };

  /** Opens the panel; keyboard and mouse openings move focus into it, touch ones do not. */
  const openBrandMenu = (focusFirst: boolean) => {
    if (panel.matches(":popover-open")) return;
    if (!CSS.supports("position-area: block-end")) {
      const { left, bottom } = logo.getBoundingClientRect();
      panel.style.left = `${left}px`;
      panel.style.top = `${bottom + 8}px`;
    }
    panel.showPopover({ source: logo });
    document.addEventListener("pointerdown", dismissOutside, true);
    document.addEventListener("keydown", dismissOnEscape);
    panel.addEventListener("focusout", dismissOnFocusOut);
    if (focusFirst) firstItem.focus();
  };

  // iOS Safari fires no contextmenu event for a long press on a link, so
  // touches time the press themselves. Android fires both; opening twice is
  // a no-op.
  let pressTimer: ReturnType<typeof setTimeout> | undefined;
  let pressStart = { x: 0, y: 0 };
  let longPressed = false;
  const cancelPress = () => clearTimeout(pressTimer);
  onCleanup(() => {
    cancelPress();
    if (typeof document !== "undefined") closeBrandMenu();
  });

  const onPointerDown = (event: PointerEvent) => {
    longPressed = false;
    if (event.pointerType !== "touch") return;
    pressStart = { x: event.clientX, y: event.clientY };
    cancelPress();
    pressTimer = setTimeout(() => {
      longPressed = true;
      openBrandMenu(false);
    }, 450);
  };
  const onPointerMove = (event: PointerEvent) => {
    if (Math.hypot(event.clientX - pressStart.x, event.clientY - pressStart.y) > 10) cancelPress();
  };
  // Releasing a long press must not follow the link home, nor send the
  // emulated mouse events that move focus and dismiss the panel. Cancelling
  // touchend stops both; the click check covers browsers that click anyway.
  const onTouchEnd = (event: TouchEvent) => {
    cancelPress();
    if (longPressed && event.cancelable) event.preventDefault();
  };
  const onClick = (event: MouseEvent) => {
    if (longPressed) event.preventDefault();
    longPressed = false;
  };

  return (
    <header class="relative bg-canvas pb-2 before:absolute before:inset-x-0 before:bottom-full before:h-screen before:bg-canvas before:content-[''] pt-[max(0.5rem,calc(var(--edge-top-height)_+_0.25rem))]">
      <nav aria-label="Primary" class="shell flex items-center justify-between gap-2 sm:gap-4">
        <a
          ref={(el) => {
            logo = el;
            el.addEventListener("touchend", onTouchEnd, { passive: false });
          }}
          href="/"
          aria-label="Mattrax home"
          onContextMenu={(event) => {
            event.preventDefault();
            openBrandMenu((event as PointerEvent).pointerType !== "touch");
          }}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={cancelPress}
          onPointerCancel={cancelPress}
          onClick={onClick}
          class="inline-flex min-h-11 shrink-0 touch-manipulation items-center rounded-sm select-none [-webkit-touch-callout:none] outline-none transition-opacity duration-150 ease-out hover:opacity-70 active:opacity-60 focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-ink"
        >
          <img
            src={wordmark}
            alt="Mattrax"
            width="354"
            height="54"
            class="pointer-events-none h-4 w-auto sm:h-[18px]"
            draggable={false}
            fetchpriority="high"
            decoding="async"
          />
        </a>
        <div
          ref={panel}
          popover="manual"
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
            <DownloadItem onDone={closeBrandMenu} />
            <a href={BRAND_URL} class={itemClass} onClick={closeBrandMenu}>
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
      onClick={() => void copyImage(props.href).then((copied) => flash(copied ? "Copied" : "Couldn't copy"))}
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
      onClick={() => {
        downloadBrandAssets().then(props.onDone, () => flash("Download failed"));
      }}
    >
      <DownloadIcon class="size-4 shrink-0 text-ink-muted" />
      <span aria-live="polite">{label()}</span>
    </button>
  );
}