import { SELF_HOSTING_URL } from "~/lib/links";
import { ArrowRightIcon, DockerIcon } from "../icons";
import { bodyClass, kickerClass, tileClass, titleClass } from "./tile";

export default function SelfHostTile() {
  return (
    <article
      class={`${tileClass} reveal md:col-span-2 min-[1180px]:col-auto`}
      data-tile="self-host"
      aria-labelledby="bento-self-host-title"
    >
      <p class={kickerClass}>Cloud or self-hosted</p>
      <h3 id="bento-self-host-title" class={titleClass}>
        We run it, or you do.
      </h3>
      <p class={bodyClass}>
        Mattrax Cloud takes care of hosting for you. When compliance means your data has to stay
        in-house, run the same open-source server on your own infrastructure.
      </p>

      <a
        class="group mt-auto flex w-full min-w-0 items-center gap-3 rounded-[10px] bg-white p-3 px-3.5 text-ink no-underline outline outline-1 outline-offset-[-0.5px] outline-hairline [transition:outline-color_150ms_ease-out,background-color_140ms_ease-out] hover:bg-[#fcfcfc] hover:outline-[#cfcfcf] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ink"
        href={SELF_HOSTING_URL}
        target="_self"
      >
        <span
          class="inline-flex size-[34px] flex-none items-center justify-center rounded-lg bg-tile text-ink"
          aria-hidden="true"
        >
          <DockerIcon class="size-5" />
        </span>
        <span class="flex min-w-0 flex-auto flex-col gap-1">
          <span class="font-mono text-[11px] leading-none tracking-[0.5px] uppercase text-ink-muted">
            Self-hosting guide
          </span>
          <code class="overflow-hidden font-mono text-[12.5px] leading-[1.2] text-ink text-ellipsis whitespace-nowrap">
            ghcr.io/mattrax/mattrax:latest
          </code>
        </span>
        <ArrowRightIcon class="size-4 flex-none text-ink-muted [transition:color_140ms_ease-out,transform_160ms_var(--ease-swift)] motion-reduce:[transition:color_140ms_ease-out] [@media(hover:hover)_and_(pointer:fine)]:group-hover:text-ink motion-safe:[@media(hover:hover)_and_(pointer:fine)]:group-hover:[transform:translateX(2px)]" />
      </a>
    </article>
  );
}
