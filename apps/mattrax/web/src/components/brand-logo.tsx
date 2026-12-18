import { cn } from "@mattrax/ui";
export default function BrandLogo(props: { class?: string; mark?: boolean }) {
  const sizing = () => props.class ?? "h-4";
  if (props.mark) {
    return (
      <span aria-hidden="true" class={`inline-flex items-center justify-center font-sans font-bold leading-none tracking-tighter text-foreground ${props.class ?? "text-lg"}`}>M</span>
    );
  }
  return (
    <span class="inline-flex items-center">
      <img src="/assets/brand/mattrax.png" alt="Mattrax" width="208" height="32" decoding="async" class={cn("w-auto dark:hidden", sizing())} />
      <img src="/assets/brand/mattrax-white-208.png" alt="Mattrax" width="208" height="32" decoding="async" class={cn("hidden w-auto dark:block", sizing())} />
    </span>
  );
}
