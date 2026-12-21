import { Meta, Title } from "@solidjs/meta";
import { PillButton } from "~/components/button";
import SearchParty from "~/components/search-party";
import SurfaceEdges from "~/components/surface-edges";

/** Rendered for every unknown path and prerendered to `404.html`. */
export default function NotFoundPage() {
  return (
    <>
      <Title>Page not found — Mattrax</Title>
      <Meta name="description" content="This page doesn't exist. Head back to the Mattrax home page." />
      <Meta name="robots" content="noindex" />

      <SurfaceEdges />

      <div class="shell page-enter flex flex-1 flex-col items-center justify-center gap-6 py-12 text-center sm:gap-7 sm:py-16">
        <SearchParty />
        <div class="flex max-w-[640px] flex-col items-center gap-3">
          <h1 class="text-[24px] leading-[1.15] font-semibold tracking-[-0.02em] text-ink text-balance sm:text-[28px]">
            Page not found.
          </h1>
          <p class="text-[16px] leading-[1.55] text-ink-muted text-pretty sm:text-[17px]">
            We asked every device in the fleet. None of them have it.
          </p>
        </div>
        <PillButton href="/" arrow class="mt-2">
          Back to home
        </PillButton>
      </div>
    </>
  );
}
