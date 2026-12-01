import { For, Show, createSignal } from "solid-js";
import { Button } from "@mattrax/ui";
import { X } from "~/components/ui/app-icons";
import DashboardIcon, { DASHBOARD_ICON_PRESETS } from "~/components/dashboard/dashboard-icon";
import { LOGO_UPLOAD_MAX_BYTES, readLogoDataUrl } from "~/lib/logo-upload";
import { cn } from "~/lib/utils";

export type DashboardIconValue = {
  readonly icon: (typeof DASHBOARD_ICON_PRESETS)[number]["id"] | null;
  readonly iconUrl: string | null;
};

/** Preset artwork and an upload control for a dashboard's sidebar icon. */
export default function DashboardIconPicker(props: {
  value: DashboardIconValue;
  disabled?: boolean;
  onChange: (value: DashboardIconValue) => void;
}) {
  const [error, setError] = createSignal<string | null>(null);
  let fileInput: HTMLInputElement | undefined;

  const upload = async (event: Event & { currentTarget: HTMLInputElement }) => {
    const file = event.currentTarget.files?.[0];
    event.currentTarget.value = "";

    if (!file) return;

    setError(null);

    try {
      props.onChange({ icon: null, iconUrl: await readLogoDataUrl(file) });
    } catch (error_) {
      setError(error_ instanceof Error ? error_.message : "Could not read that image.");
    }
  };

  return (
    <div class="flex flex-wrap items-center gap-1.5">
      <span class="mr-1 text-xs font-medium text-muted-foreground">Icon</span>
      <For each={DASHBOARD_ICON_PRESETS}>
        {(preset) => {
          const active = () => !props.value.iconUrl && props.value.icon === preset.id;

          return (
            <Button
              type="button"
              size="xs"
              variant={active() ? "secondary" : "ghost"}
              aria-pressed={active() ? "true" : "false"}
              aria-label={`${preset.label} icon`}
              disabled={props.disabled}
              onClick={() => {
                setError(null);
                props.onChange({ icon: preset.id, iconUrl: null });
              }}
            >
              <preset.icon class="size-3.5" aria-hidden="true" />
              <span class="hidden sm:inline">{preset.label}</span>
            </Button>
          );
        }}
      </For>

      <Show when={props.value.iconUrl}>
        <span class="inline-flex items-center gap-1.5 rounded-md border border-border bg-card px-1.5 py-1">
          <DashboardIcon iconUrl={props.value.iconUrl} class="size-4" />
          <span class="text-xs text-muted-foreground">Custom</span>
          <Button
            type="button"
            size="icon-sm"
            variant="ghost"
            aria-label="Remove custom icon"
            disabled={props.disabled}
            onClick={() => {
              setError(null);
              props.onChange({ icon: null, iconUrl: null });
            }}
          >
            <X class="size-3" />
          </Button>
        </span>
      </Show>

      <input
        ref={(element) => {
          fileInput = element;
        }}
        type="file"
        accept="image/png,image/jpeg,image/gif,image/webp,image/svg+xml"
        class="sr-only"
        aria-label="Upload a dashboard icon"
        onChange={(event) => void upload(event)}
      />
      <Button
        type="button"
        size="xs"
        variant="outline"
        disabled={props.disabled}
        onClick={() => fileInput?.click()}
      >
        Upload
      </Button>
      <span
        class={cn("text-xs text-muted-foreground", error() && "text-destructive")}
        role={error() ? "alert" : undefined}
      >
        {error() ?? `Up to ${LOGO_UPLOAD_MAX_BYTES / 1024} KB`}
      </span>
    </div>
  );
}
