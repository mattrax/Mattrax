import { cn } from "@mattrax/ui";

/**
 * The Mattrax wordmark in both theme variants.
 *
 * The brand ships a white and a dark lockup. Rendering both and letting the
 * theme class pick one keeps the logo correct under an explicit light/dark
 * choice, which `prefers-color-scheme` media queries cannot express.
 */
export default function BrandLogo(props: { class?: string; mark?: boolean }) {
  const sizing = () => props.class ?? "h-4";

  if (props.mark) {
    return (
      <span
        aria-hidden="true"
        class={`inline-flex items-center justify-center font-sans font-bold leading-none tracking-tighter text-foreground ${props.class ?? "text-lg"}`}
      >
        M
      </span>
    );
  }

  return (
    <span class="inline-flex items-center">
      <img
        src="/assets/brand/mattrax.png"
        alt="Mattrax"
        width="208"
        height="32"
        decoding="async"
        class={cn("w-auto dark:hidden", sizing())}
      />
      <img
        src="/assets/brand/mattrax-white-208.png"
        alt="Mattrax"
        width="208"
        height="32"
        decoding="async"
        class={cn("hidden w-auto dark:block", sizing())}
      />
    </span>
  );
}
