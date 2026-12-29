import { createSignal, onCleanup, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import wordmark from "~/assets/mattrax.webp";
import wordmarkWhite from "~/assets/mattrax-white.webp";
import { CheckIcon, CopyIcon, DownloadIcon } from "~/components/icons";
import Seo from "~/components/seo";
import { brandAssets, downloadBrandAssets } from "~/brand/brand";
import { BRAND_URL } from "~/site/links";

const DESCRIPTION =
  "Download the Mattrax wordmark and app icon, and find the colours and typefaces we use, for writing about or linking to Mattrax.";

const eyebrow = "font-mono text-[12px] leading-none tracking-[1.5px] text-ink-muted uppercase";

const colours = [
  { name: "Ink", hex: "#0A0A0A", use: "Text, the wordmark and dark surfaces", swatch: "bg-ink" },
  { name: "Canvas", hex: "#FFFFFF", use: "Page background", swatch: "bg-canvas" },
  { name: "Muted", hex: "#6B6B6B", use: "Secondary text", swatch: "bg-ink-muted" },
  { name: "Subtle", hex: "#A3A3A3", use: "Labels and dark-surface text", swatch: "bg-subtle" },
  { name: "Hairline", hex: "#E8E8E8", use: "Borders and dividers", swatch: "bg-hairline" },
  { name: "Tile", hex: "#F5F5F5", use: "Cards and panels", swatch: "bg-tile" },
];

export default function BrandPage() {
  return (
    <>
      <Seo
        title="Brand assets — Mattrax"
        description={DESCRIPTION}
        socialDescription="The Mattrax wordmark, app icon, colours and typefaces, ready to download."
        path={BRAND_URL}
      />

      <div class="shell page-enter py-14 sm:py-20 lg:py-24">
        <div class="mx-auto w-full max-w-[960px]">
          <header class="border-b border-hairline pb-8 sm:pb-10">
            <p class={eyebrow}>Brand</p>
            <h1 class="mt-5 text-[32px] leading-[1.05] font-bold tracking-[-0.045em] text-ink sm:text-[42px] lg:text-[48px]">
              Brand assets
            </h1>
            <p class="mt-4 max-w-[600px] text-[15px] leading-[1.7] text-ink-muted sm:text-[16px]">
              {DESCRIPTION}
            </p>
            <DownloadAllButton />
          </header>

          <div class="flex flex-col divide-y divide-hairline">
            <BrandSection title="Wordmark" intro="Use the black wordmark on light backgrounds and the white wordmark on dark ones.">
              <div class="grid gap-4 sm:grid-cols-2">
                <AssetCard
                  name="Wordmark, black"
                  detail="PNG · 922 × 142"
                  {...brandAssets.wordmark}
                  preview={
                    <div class="flex aspect-[16/9] items-center justify-center border-b border-hairline bg-canvas">
                      <img src={wordmark} alt="Mattrax wordmark in black" width="354" height="54" class="h-auto w-1/2" loading="lazy" decoding="async" />
                    </div>
                  }
                />
                <AssetCard
                  name="Wordmark, white"
                  detail="PNG · 922 × 142"
                  {...brandAssets.wordmarkWhite}
                  preview={
                    <div class="flex aspect-[16/9] items-center justify-center border-b border-hairline bg-ink">
                      <img src={wordmarkWhite} alt="Mattrax wordmark in white" width="354" height="54" class="h-auto w-1/2" loading="lazy" decoding="async" />
                    </div>
                  }
                />
              </div>
            </BrandSection>

            <BrandSection title="App icon" intro="The square icon, for avatars, integrations and app listings.">
              <div class="grid gap-4 sm:grid-cols-2">
                <AssetCard
                  name="App icon"
                  detail="PNG · 1024 × 1024"
                  {...brandAssets.icon}
                  preview={
                    <div class="flex aspect-[16/9] items-center justify-center border-b border-hairline bg-tile">
                      <img src="/icon-512.png" alt="Mattrax app icon" width="512" height="512" class="aspect-square h-[62%] w-auto rounded-[22%] shadow-[0_8px_24px_-12px_rgb(10_10_10/0.35)]" loading="lazy" decoding="async" />
                    </div>
                  }
                />
              </div>
            </BrandSection>

            <BrandSection title="Colour" intro="Mattrax is black and white with greys between. There is no accent colour.">
              <ul class="grid grid-cols-2 gap-4 sm:grid-cols-3">
                {colours.map((colour) => (
                  <li class="flex flex-col overflow-hidden rounded-lg border border-hairline">
                    <div class={`h-20 border-b border-hairline sm:h-24 ${colour.swatch}`} />
                    <div class="flex items-start justify-between gap-2 p-3 sm:p-4">
                      <div class="flex min-w-0 flex-col gap-1.5">
                        <span class="text-[15px] leading-none font-semibold text-ink">{colour.name}</span>
                        <span class="font-mono text-[12px] leading-none text-ink-muted">{colour.hex}</span>
                        <span class="mt-1 text-[13px] leading-[1.45] text-ink-muted">{colour.use}</span>
                      </div>
                      <CopyButton value={colour.hex} label={`Copy ${colour.name} ${colour.hex}`} />
                    </div>
                  </li>
                ))}
              </ul>
            </BrandSection>

            <BrandSection title="Typography" intro="Both typefaces are free and open source.">
              <div class="grid gap-4 sm:grid-cols-2">
                <TypeCard
                  name="Geist"
                  use="Headings and body text"
                  href="https://vercel.com/font"
                  sample={<span class="font-sans font-bold tracking-[-0.045em]">MDM without surprises.</span>}
                />
                <TypeCard
                  name="JetBrains Mono"
                  use="Code, configuration and labels"
                  href="https://www.jetbrains.com/lp/mono/"
                  sample={<span class="font-mono font-bold tracking-[-0.04em]">cameraDisabled: true</span>}
                />
              </div>
            </BrandSection>

            <BrandSection title="Usage">
              <ul class="list-disc space-y-1.5 pl-5 text-[15px] leading-[1.75] text-ink-muted marker:text-subtle sm:text-[16px]">
                <li>
                  Write the name as <span class="font-medium text-ink">Mattrax</span>, with only the M capitalised. The
                  all-caps form is for the wordmark only.
                </li>
                <li>Use the wordmark and icon as provided. Don't stretch, rotate, recolour or add effects to them.</li>
                <li>Leave clear space around the wordmark at least as tall as the wordmark itself.</li>
                <li>Don't use the assets in a way that suggests Mattrax sponsors or endorses you.</li>
              </ul>
            </BrandSection>
          </div>
        </div>
      </div>
    </>
  );
}

function BrandSection(props: { title: string; intro?: string; children: JSX.Element }) {
  return (
    <section class="py-8 first:pt-10 last:pb-0 sm:py-10 sm:first:pt-12">
      <h2 class="text-[18px] leading-snug font-semibold tracking-[-0.01em] text-ink sm:text-[19px]">{props.title}</h2>
      {props.intro && <p class="mt-2 text-[15px] leading-[1.7] text-ink-muted sm:text-[16px]">{props.intro}</p>}
      <div class="mt-5 sm:mt-6">{props.children}</div>
    </section>
  );
}

function AssetCard(props: { name: string; detail: string; href: string; filename: string; preview: JSX.Element }) {
  return (
    <div class="flex flex-col overflow-hidden rounded-lg border border-hairline">
      {props.preview}
      <div class="flex items-center justify-between gap-3 p-3 pl-4">
        <div class="flex min-w-0 flex-col gap-1.5">
          <span class="text-[15px] leading-none font-semibold text-ink">{props.name}</span>
          <span class="font-mono text-[12px] leading-none text-ink-muted">{props.detail}</span>
        </div>
        <a
          href={props.href}
          download={props.filename}
          aria-label={`Download ${props.name.toLowerCase()} (${props.detail})`}
          class="inline-flex min-h-11 shrink-0 touch-manipulation items-center gap-2 rounded-full bg-ink px-4 text-[14px] font-semibold text-white outline-none transition-[background-color,transform] duration-150 ease-[var(--ease-swift)] hover:bg-[#242424] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ink motion-safe:active:scale-[0.97]"
        >
          <DownloadIcon class="size-4 shrink-0" />
          Download
        </a>
      </div>
    </div>
  );
}

function TypeCard(props: { name: string; use: string; href: string; sample: JSX.Element }) {
  return (
    <div class="flex flex-col overflow-hidden rounded-lg border border-hairline">
      <div class="flex aspect-[16/9] items-center justify-center border-b border-hairline bg-tile px-6 text-center text-[clamp(20px,3.4vw,30px)] leading-[1.1] text-ink">
        {props.sample}
      </div>
      <div class="flex items-center justify-between gap-3 p-3 pl-4">
        <div class="flex min-w-0 flex-col gap-1.5">
          <span class="text-[15px] leading-none font-semibold text-ink">{props.name}</span>
          <span class="text-[13px] leading-none text-ink-muted">{props.use}</span>
        </div>
        <a
          href={props.href}
          target="_blank"
          rel="noopener noreferrer"
          class="footer-link inline-flex min-h-11 shrink-0 touch-manipulation items-center gap-1.5 rounded-sm px-2 text-[14px] font-medium text-ink outline-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ink"
        >
          <span class="footer-link-label">Get font</span>
          <span aria-hidden="true">↗</span>
        </a>
      </div>
    </div>
  );
}

function DownloadAllButton() {
  const [failed, setFailed] = createSignal(false);
  return (
    <button
      type="button"
      onClick={() => {
        setFailed(false);
        downloadBrandAssets().catch(() => setFailed(true));
      }}
      class="mt-6 inline-flex min-h-11 touch-manipulation items-center gap-2 rounded-full bg-ink px-5 text-[15px] font-semibold text-white outline-none transition-[background-color,transform] duration-150 ease-[var(--ease-swift)] hover:bg-[#242424] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ink motion-safe:active:scale-[0.97]"
    >
      <DownloadIcon class="size-4 shrink-0" />
      <span aria-live="polite">{failed() ? "Download failed, try again" : "Download all assets"}</span>
    </button>
  );
}

/** Copies a colour value and confirms with a tick for a moment. */
function CopyButton(props: { value: string; label: string }) {
  const [copied, setCopied] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(props.value);
    } catch {
      return;
    }
    setCopied(true);
    clearTimeout(timer);
    timer = setTimeout(() => setCopied(false), 1500);
  };

  return (
    <button
      type="button"
      aria-label={copied() ? "Copied" : props.label}
      onClick={() => void copy()}
      class="-m-2 inline-flex size-11 shrink-0 touch-manipulation items-center justify-center rounded-md text-ink-muted outline-none transition-colors duration-150 ease-out hover:bg-tile hover:text-ink focus-visible:outline-2 focus-visible:outline-offset-0 focus-visible:outline-ink"
    >
      <Show when={copied()} fallback={<CopyIcon class="size-4 shrink-0" />}>
        <CheckIcon class="size-4 shrink-0 text-ink" />
      </Show>
    </button>
  );
}