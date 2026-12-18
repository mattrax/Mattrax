import type { ComponentProps } from "@solidjs/web";
import { splitProps } from "./lib/solid";
import { cn } from "./lib/cn";
export default function Spinner(props: ComponentProps<"span"> & { class?: string }) {
  const [local, others] = splitProps(props, ["class"]);
  return <span role="status" aria-label="Loading" data-slot="spinner"
    class={cn("inline-block size-4 shrink-0 animate-spin rounded-full border-2 border-current border-r-transparent align-middle", local.class)} {...others} />;
}
