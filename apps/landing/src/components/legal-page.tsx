import { Meta, Title } from "@solidjs/meta";
import type { JSX } from "@solidjs/web";
import Footer from "./footer";
import Nav from "./nav";
import SurfaceEdges from "./surface-edges";

export interface LegalPageProps {
  metaTitle: string;
  title: string;
  eyebrow?: string;
  description: string;
  intro?: string;
  lastUpdated?: string;
  backHref?: string;
  backLabel?: string;
  children: JSX.Element;
}

export function LegalPage(props: LegalPageProps) {
  return (
    <>
      <Title>{props.metaTitle}</Title>
      <Meta name="description" content={props.description} />
      <Meta property="og:title" content={props.metaTitle} />
      <Meta property="og:description" content={props.description} />

      <SurfaceEdges />
      <a href="#main" class="skip-link">
        Skip to content
      </a>
      <Nav />
      <main id="main" tabindex="-1" class="flex-1">
        <div class="shell page-enter py-14 sm:py-20 lg:py-24">
          <div class="mx-auto w-full max-w-[760px]">
            <a
              href={props.backHref ?? "/"}
              class="group mb-6 inline-flex min-h-11 touch-manipulation items-center gap-1.5 rounded-sm font-mono text-[12px] leading-none tracking-[1.5px] text-muted uppercase outline-none transition-colors duration-150 ease-out hover:text-ink focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-ink sm:mb-8"
            >
              <span
                aria-hidden="true"
                class="inline-block transition-transform duration-150 ease-out motion-safe:group-hover:-translate-x-0.5"
              >
                ←
              </span>
              {props.backLabel ?? "Back to home"}
            </a>
            <header class="border-b border-hairline pb-8 sm:pb-10">
              <p class="font-mono text-[12px] leading-none tracking-[1.5px] text-subtle uppercase">
                {props.eyebrow ?? "Legal"}
              </p>
              <h1 class="mt-5 text-[32px] leading-[1.05] font-bold tracking-[-0.045em] text-ink sm:text-[42px] lg:text-[48px]">
                {props.title}
              </h1>
              {props.intro && (
                <p class="mt-4 max-w-[600px] text-[15px] leading-[1.7] text-muted sm:text-[16px]">
                  {props.intro}
                </p>
              )}
              {props.lastUpdated && (
                <p class="mt-4 text-[14px] leading-none text-muted">
                  Last updated {props.lastUpdated}
                </p>
              )}
            </header>

            <div class="flex flex-col divide-y divide-hairline">{props.children}</div>
          </div>
        </div>
      </main>
      <Footer />
    </>
  );
}

export function LegalSection(props: { title: string; children: JSX.Element }) {
  return (
    <section class="py-8 first:pt-10 last:pb-0 sm:py-10 sm:first:pt-12">
      <h2 class="text-[18px] leading-snug font-semibold tracking-[-0.01em] text-ink sm:text-[19px]">
        {props.title}
      </h2>
      <div class="mt-3 flex flex-col gap-2.5 text-[15px] leading-[1.75] text-muted sm:mt-4 sm:text-[16px]">
        {props.children}
      </div>
    </section>
  );
}

export function LegalLink(props: { href: string; children: JSX.Element }) {
  return (
    <a
      href={props.href}
      class="font-medium text-ink underline decoration-hairline underline-offset-[3px] transition-colors duration-150 ease-out hover:decoration-ink focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-ink"
    >
      {props.children}
    </a>
  );
}

export function LegalList(props: { children: JSX.Element }) {
  return <ul class="list-disc space-y-1.5 pl-5 marker:text-subtle">{props.children}</ul>;
}

export interface LegalDocumentLinkProps {
  href: string;
  title: string;
  description: string;
  lastUpdated: string;
}

export function LegalDocumentLink(props: LegalDocumentLinkProps) {
  return (
    <a
      href={props.href}
      class="group flex items-start justify-between gap-6 py-6 outline-none first:pt-10 last:pb-0 focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-ink sm:py-8"
    >
      <span class="flex max-w-[640px] flex-col gap-2">
        <span class="text-[18px] leading-snug font-semibold tracking-[-0.01em] text-ink decoration-hairline underline-offset-4 transition-colors duration-150 ease-out group-hover:underline group-hover:decoration-ink sm:text-[19px]">
          {props.title}
        </span>
        <span class="text-[15px] leading-[1.75] text-muted sm:text-[16px]">
          {props.description}
        </span>
        <span class="mt-1 font-mono text-[11px] leading-none tracking-[1.5px] text-subtle uppercase">
          Last updated {props.lastUpdated}
        </span>
      </span>
      <span
        aria-hidden="true"
        class="mt-1 shrink-0 text-[20px] leading-none text-subtle transition-[color,transform] duration-150 ease-out group-hover:translate-x-0.5 group-hover:text-ink motion-reduce:transition-none"
      >
        →
      </span>
    </a>
  );
}
