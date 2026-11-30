import { Show, createEffect, createSignal, untrack } from "solid-js";
import type { DeviceActionName } from "@mattrax/enterprise-domain/client";
import { Button, Input, Textarea } from "@mattrax/ui";
import TimeHoverCard from "~/components/time-hover-card";
import { useDevicePageDeps } from "../../device-page-deps";
import { DetailCard } from "../device-detail-ui";
import type { DeviceCommandPayload } from "../command-payload";

export type LostModeState = {
  enabled?: boolean;
  acknowledgedAt?: string | null;
  location?: {
    latitude: number;
    longitude: number;
    horizontalAccuracy?: string | null;
    reportedAt?: string | null;
  } | null;
  message?: string | null;
  phone?: string | null;
  footnote?: string | null;
} | null;

/**
 * Lost Mode draft and commands. Form state is local to the card and seeded once
 * per device, so a background refetch does not overwrite an edit.
 */
export default function LostModePanel(props: {
  deviceId: string;
  lostMode: LostModeState;
  supports: (action: DeviceActionName) => boolean;
  pending: boolean;
  error: unknown;
  onCommand: (payload: DeviceCommandPayload) => void;
}) {
  const { ErrorText, Field } = useDevicePageDeps().common;
  const [message, setMessage] = createSignal("");
  const [phone, setPhone] = createSignal("");
  const [footnote, setFootnote] = createSignal("");
  let seededDeviceId: string | undefined;

  createEffect(
    () => props.deviceId,
    (deviceId) => {
      if (seededDeviceId === deviceId) return;
      seededDeviceId = deviceId;
      const mode = untrack(() => props.lostMode);
      setMessage(mode?.message ?? "");
      setPhone(mode?.phone ?? "");
      setFootnote(mode?.footnote ?? "");
    },
  );

  return (
    <DetailCard
      title="Lost Mode"
      description="Locks a lost iPhone or iPad and shows a return message. Apple reports its location while Lost Mode is active."
    >
      <div class="space-y-3">
        <Show when={props.lostMode?.enabled}>
          <div class="rounded-lg bg-warning/[0.07] px-3 py-2 text-xs text-warning">
            This device is in Lost Mode
            <Show when={props.lostMode?.acknowledgedAt}>
              {" since "}
              <TimeHoverCard
                label="Lost Mode acknowledged"
                value={props.lostMode!.acknowledgedAt}
                display="utc"
                class="inline w-auto"
              />
            </Show>
            .
          </div>
          <Show
            when={props.lostMode?.location}
            fallback={
              <p class="text-xs text-muted-foreground">
                No location has been reported yet. Apple sends it from a separate location request
                after Lost Mode is acknowledged.
              </p>
            }
          >
            {(location) => (
              <div class="space-y-1 rounded-lg bg-surface px-3 py-2 text-xs">
                <p class="font-medium text-foreground">
                  {location().latitude.toFixed(5)}, {location().longitude.toFixed(5)}
                </p>
                <p class="text-muted-foreground">
                  {location().horizontalAccuracy
                    ? `±${location().horizontalAccuracy} m`
                    : "Accuracy not reported"}
                  <Show when={location().reportedAt}>
                    {" · reported "}
                    <TimeHoverCard
                      label="Location reported"
                      value={location().reportedAt}
                      display="utc"
                      class="inline w-auto"
                    />
                  </Show>
                </p>
                <a
                  class="text-xs text-primary underline underline-offset-2"
                  href={`https://maps.apple.com/?ll=${location().latitude},${location().longitude}&q=${location().latitude},${location().longitude}`}
                  target="_blank"
                  rel="noreferrer"
                >
                  Open in Maps
                </a>
              </div>
            )}
          </Show>
        </Show>
        <Field label="Message">
          <Textarea
            value={message()}
            placeholder="This device is lost. Please call the IT desk."
            onInput={(event) => setMessage(event.currentTarget.value)}
          />
        </Field>
        <div class="grid grid-cols-2 gap-2">
          <Field label="Phone number">
            <Input
              value={phone()}
              placeholder="+61 400 000 000"
              onInput={(event) => setPhone(event.currentTarget.value)}
            />
          </Field>
          <Field label="Footnote">
            <Input
              value={footnote()}
              placeholder="Asset AST-1042"
              onInput={(event) => setFootnote(event.currentTarget.value)}
            />
          </Field>
        </div>
        <div class="grid grid-cols-2 gap-2">
          <Show when={props.supports("start-lost-mode")}>
            <Button
              variant="outline"
              size="sm"
              disabled={props.pending}
              onClick={() =>
                props.onCommand({
                  action: "start-lost-mode",
                  lostModeMessage: message().trim() || undefined,
                  lostModePhone: phone().trim() || undefined,
                  lostModeFootnote: footnote().trim() || undefined,
                })
              }
            >
              {props.lostMode?.enabled ? "Update message" : "Start lost mode"}
            </Button>
          </Show>
          <Show when={props.lostMode?.enabled && props.supports("play-lost-mode-sound")}>
            <Button
              variant="outline"
              size="sm"
              disabled={props.pending}
              onClick={() => props.onCommand({ action: "play-lost-mode-sound" })}
            >
              Play sound
            </Button>
          </Show>
          <Show when={props.lostMode?.enabled && props.supports("stop-lost-mode")}>
            <Button
              variant="destructive"
              size="sm"
              class="col-span-2"
              disabled={props.pending}
              onClick={() => props.onCommand({ action: "stop-lost-mode" })}
            >
              End lost mode
            </Button>
          </Show>
        </div>
        <ErrorText error={props.error} />
      </div>
    </DetailCard>
  );
}
