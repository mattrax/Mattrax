import { Show, createComponent } from "solid-js";
import {
  Building2,
  HardDrive,
  LayoutDashboard,
  MonitorSmartphone,
  School,
} from "~/components/ui/app-icons";
import { cn } from "~/lib/utils";

/** Preset artwork offered for a dashboard; the stored value is the id. */
export const DASHBOARD_ICON_PRESETS = [
  {
    id: "devices",
    label: "Devices",
    icon: MonitorSmartphone,
  },
  {
    id: "it",
    label: "IT",
    icon: HardDrive,
  },
  {
    id: "school",
    label: "School",
    icon: School,
  },
  {
    id: "business",
    label: "Business",
    icon: Building2,
  },
] as const;

export type DashboardIconPreset = (typeof DASHBOARD_ICON_PRESETS)[number]["id"];

const presetFor = (id: string | null | undefined) =>
  DASHBOARD_ICON_PRESETS.find((preset) => preset.id === id)?.icon ?? LayoutDashboard;

/**
 * A dashboard's artwork. A custom upload wins over the preset, and both fall
 * back to the generic dashboard glyph so the sidebar rail is never blank.
 */
export default function DashboardIcon(props: {
  icon?: string | null;
  iconUrl?: string | null;
  class?: string;
  label?: string;
}) {
  const custom = () => props.iconUrl?.trim();

  return (
    <Show
      when={custom()}
      fallback={createComponent(presetFor(props.icon), {
        class: cn("shrink-0", props.class),
        "aria-hidden": "true",
      })}
    >
      {(src) => (
        <img
          src={src()}
          alt={props.label ?? ""}
          class={cn("shrink-0 rounded-xs object-cover", props.class)}
          decoding="async"
          loading="lazy"
        />
      )}
    </Show>
  );
}
