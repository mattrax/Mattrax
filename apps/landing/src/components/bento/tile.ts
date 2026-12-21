/** Shared Tailwind classes for the bento tiles. */
export const tileClass =
  "group relative flex min-w-0 flex-col gap-4 overflow-clip rounded-2xl bg-tile p-5 text-ink outline outline-1 outline-offset-[-0.5px] outline-transparent [-webkit-tap-highlight-color:transparent] [transition:outline-color_150ms_ease-out,box-shadow_160ms_ease-out,translate_160ms_var(--ease-swift),scale_110ms_ease-out] sm:p-7 [@media(hover:hover)_and_(pointer:fine)]:hover:outline-hairline [@media(hover:hover)_and_(pointer:fine)]:hover:shadow-[0_18px_40px_-32px_rgb(10_10_10/0.28)] motion-safe:active:scale-[0.996] motion-safe:[@media(hover:hover)_and_(pointer:fine)]:hover:-translate-y-0.5 [&:focus:not(:focus-visible)]:outline-none [&:focus-visible]:outline-2 [&:focus-visible]:outline-offset-2 [&:focus-visible]:outline-ink [&:has(:focus-visible)]:outline-2 [&:has(:focus-visible)]:outline-offset-2 [&:has(:focus-visible)]:outline-ink";

export const kickerClass =
  "m-0 font-mono text-[12px] leading-none font-normal tracking-[0.5px] uppercase text-ink-muted";

export const titleClass =
  "m-0 font-sans text-[24px] leading-[28px] font-semibold tracking-[-0.6px] text-ink text-pretty";

export const bodyClass = "m-0 font-sans text-[14.5px] leading-[22px] text-ink-muted";
