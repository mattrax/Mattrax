import { Show } from "solid-js";
import { Button } from "@mattrax/ui";
import { Pin } from "~/components/ui/app-icons";
import { toast } from "~/components/toast";
import { isDashboardPinned, togglePinnedDashboard } from "~/lib/sidebar-preference";
import { cn } from "~/lib/utils";

/**
 * Pin control shared by the dashboard list and a dashboard's own header.
 * The pin is stored on the member's account; see `~/lib/sidebar-preference`.
 */
export default function PinDashboardButton(props: {
  tenantId: string;
  dashboardId: string;
  name: string;
  icon?: string | null;
  iconUrl?: string | null;
  size?: "xs" | "sm";
  compact?: boolean;
  class?: string;
}) {
  const pinned = () => isDashboardPinned(props.tenantId, props.dashboardId);
  const label = () => (pinned() ? "Unpin from sidebar" : "Pin to sidebar");

  return (
    <Button
      size={props.size ?? "xs"}
      variant={pinned() ? "secondary" : "outline"}
      aria-pressed={pinned() ? "true" : "false"}
      aria-label={`${label()}: ${props.name}`}
      title={label()}
      onClick={() => {
        void togglePinnedDashboard({
          tenantId: props.tenantId,
          dashboardId: props.dashboardId,
          name: props.name,
          icon: props.icon,
          iconUrl: props.iconUrl,
        }).then((saved) => {
          if (!saved)
            toast.error("Could not update the sidebar", {
              description: "Your previous dashboard pins were kept.",
            });
        });
      }}
    >
      <Pin class={cn("size-3.5", pinned() && "")} />
      <Show when={!props.compact}>{pinned() ? "Pinned" : "Pin"}</Show>
    </Button>
  );
}
