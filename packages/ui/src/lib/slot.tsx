import { Dynamic } from "@solidjs/web";
import type { ComponentProps, JSX } from "@solidjs/web";
import { cn } from "./cn";
import { splitProps } from "./solid";
type ClassProps = { class?: string };
type IntrinsicTag = "div" | "span" | "p" | "label" | "h1" | "thead" | "tbody" | "tr" | "th" | "td" | "caption" | "kbd";
export function slotElement<K extends IntrinsicTag>(tag: K, slot: string | undefined, base: string, fixed?: Record<string, unknown>) {
  return (props: ComponentProps<K>) => {
    const [local, others] = splitProps(props as ComponentProps<K> & ClassProps, ["class"]);
    return <Dynamic component={tag as "div"} data-slot={slot} class={cn(base, local.class)} {...(fixed as ComponentProps<"div">)} {...(others as ComponentProps<"div">)} />;
  };
}
export const divSlot = (slot: string | undefined, base: string) => slotElement("div", slot, base);
export function classed<C extends (props: any) => JSX.Element>(component: C, base: string, defaults?: Partial<Parameters<C>[0]>): (props: Parameters<C>[0]) => JSX.Element {
  return (props: Parameters<C>[0]) => {
    const [local, others] = splitProps(props as Parameters<C>[0] & ClassProps, ["class"]);
    const Component = component as any;
    return <Component {...(defaults as any)} {...(others as any)} class={cn(base, local.class)} />;
  };
}
