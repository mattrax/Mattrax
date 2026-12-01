import { Show } from "solid-js";
import type { DeviceActionName } from "@mattrax/enterprise-domain/client";
import { Button, Input, NativeSelect } from "@mattrax/ui";
import { useDevicePageDeps } from "../../device-page-deps";
import { DetailCard } from "../device-detail-ui";
import type { DeviceCommandPayload } from "../command-payload";

/**
 * Remote command surface. The page controller owns the mutation and the draft
 * fields, so switching tabs does not discard a manifest URL or OS-update
 * choice.
 */
export default function RemoteActionsPanel(props: {
  proto: string | undefined;
  supports: (action: DeviceActionName) => boolean;
  pending: boolean;
  error: unknown;
  lockPin: string | null;
  manifestUrl: string;
  osUpdateAction: "InstallASAP" | "InstallLater" | "NotifyOnly";
  osUpdateDeadline: string;
  onManifestUrlChange: (value: string) => void;
  onOsUpdateActionChange: (value: "InstallASAP" | "InstallLater" | "NotifyOnly") => void;
  onOsUpdateDeadlineChange: (value: string) => void;
  onCommand: (payload: DeviceCommandPayload) => void;
}) {
  const { ErrorText, Field } = useDevicePageDeps().common;

  return (
    <DetailCard
      title="Remote actions"
      description={
        props.proto === "android"
          ? "Commands are sent to the device through Android Management."
          : "Commands are queued and delivered on the device's next check-in."
      }
    >
      <div class="space-y-3">
        <div class="grid grid-cols-2 gap-2">
          <Show when={props.supports("lock")}>
            <Button
              variant="outline"
              size="sm"
              disabled={props.pending}
              onClick={() => props.onCommand({ action: "lock" })}
            >
              Lock
            </Button>
          </Show>
          <Show when={props.supports("restart")}>
            <Button
              variant="outline"
              size="sm"
              disabled={props.pending}
              onClick={() => props.onCommand({ action: "restart" })}
            >
              Restart
            </Button>
          </Show>
          <Show when={props.supports("shutdown")}>
            <Button
              variant="outline"
              size="sm"
              disabled={props.pending}
              onClick={() => props.onCommand({ action: "shutdown" })}
            >
              Shut down
            </Button>
          </Show>
          <Show when={props.supports("clear-passcode")}>
            <Button
              variant="outline"
              size="sm"
              disabled={props.pending}
              onClick={() => props.onCommand({ action: "clear-passcode" })}
            >
              Clear passcode
            </Button>
          </Show>
          {/* Lost Mode has its own card for Apple platforms, including the
              return message. Repeating the same commands here puts two
              identical buttons on the page. */}
          <Show when={props.supports("reset-password")}>
            <Button
              variant="destructive"
              size="sm"
              class="col-span-2"
              disabled={props.pending}
              onClick={() => {
                if (
                  window.confirm(
                    "Reset the device password? Android Device Policy sets a new temporary password and locks the device. Mattrax never stores or displays the password.",
                  )
                )
                  props.onCommand({ action: "reset-password" });
              }}
            >
              Reset password
            </Button>
          </Show>
          <Show when={props.supports("request-device-info")}>
            <Button
              variant="destructive"
              size="sm"
              class="col-span-2"
              disabled={props.pending}
              onClick={() => props.onCommand({ action: "request-device-info" })}
            >
              Request device info
            </Button>
          </Show>
          <Show when={props.supports("clear-app-data")}>
            <Button
              variant="destructive"
              size="sm"
              class="col-span-2"
              disabled={props.pending}
              onClick={() => {
                if (
                  window.confirm(
                    "Clear work-profile app data? Data stored by every managed app on this device is erased. Personal apps and data are not affected.",
                  )
                )
                  props.onCommand({ action: "clear-app-data" });
              }}
            >
              Clear app data
            </Button>
          </Show>
          <Show when={props.supports("relinquish-ownership")}>
            <Button
              variant="destructive"
              size="sm"
              class="col-span-2"
              disabled={props.pending}
              onClick={() => {
                if (
                  window.confirm(
                    "Relinquish ownership of this device? The work profile and all policies are removed, the device leaves the organisation, and Google deletes it from the enterprise once it acknowledges the command. Personal apps and data are kept.",
                  )
                )
                  props.onCommand({ action: "relinquish-ownership" });
              }}
            >
              Relinquish ownership
            </Button>
          </Show>
          <Show when={props.supports("return-to-service")}>
            <Button
              variant="destructive"
              size="sm"
              class="col-span-2"
              disabled={props.pending}
              onClick={() => {
                if (
                  window.confirm(
                    "Return this device to service? It will erase, rejoin the assigned Wi-Fi network and enrol itself again. Apps and data are removed.",
                  )
                )
                  props.onCommand({ action: "return-to-service" });
              }}
            >
              Return to service
            </Button>
          </Show>
          <Show when={props.supports("fresh-start")}>
            <Button
              variant="destructive"
              size="sm"
              class="col-span-2"
              disabled={props.pending}
              onClick={() => {
                if (
                  window.confirm(
                    "Fresh Start (keep user files) removes OEM and user-installed applications but keeps files. Continue?",
                  )
                )
                  props.onCommand({ action: "fresh-start", freshStartRetainUserData: true });
              }}
            >
              Fresh Start · keep files
            </Button>
          </Show>
          <Show when={props.supports("fresh-start")}>
            <Button
              variant="destructive"
              size="sm"
              class="col-span-2"
              disabled={props.pending}
              onClick={() => {
                if (
                  window.confirm(
                    "Fresh Start (remove everything) returns this device to the out-of-box experience and erases user files and applications. It must be enrolled again afterwards. Continue?",
                  )
                )
                  props.onCommand({ action: "fresh-start", freshStartRetainUserData: false });
              }}
            >
              Fresh Start · remove everything
            </Button>
          </Show>
          <Show when={props.supports("collect-diagnostics")}>
            <Button
              variant="destructive"
              size="sm"
              class="col-span-2"
              disabled={props.pending}
              onClick={() => props.onCommand({ action: "collect-diagnostics" })}
            >
              Collect diagnostics
            </Button>
          </Show>
          <Show when={props.supports("selective-wipe")}>
            <Button
              variant="destructive"
              size="sm"
              class="col-span-2"
              disabled={props.pending}
              onClick={() => {
                if (
                  window.confirm(
                    "Selectively wipe this device? Only organisation data is removed: managed apps and their data on an Apple User Enrollment, or the Android work profile. Personal photos, apps and accounts stay. Removed work data cannot be recovered, and the device must be enrolled again to use work apps.",
                  )
                )
                  props.onCommand({ action: "selective-wipe" });
              }}
            >
              Selective wipe · remove work data
            </Button>
          </Show>
          <Show when={props.supports("wipe")}>
            <Button
              variant="destructive"
              size="sm"
              class="col-span-2"
              disabled={props.pending}
              onClick={() => {
                if (
                  window.confirm("Erase this device? This cannot be undone and will wipe all data.")
                )
                  props.onCommand({ action: "wipe" });
              }}
            >
              Erase device
            </Button>
          </Show>
        </div>
        <Show when={props.supports("install-app")}>
          <Field label="Install app from manifest URL">
            <div class="flex gap-2">
              <Input
                class="h-7"
                value={props.manifestUrl}
                placeholder="https://example.com/manifest.plist"
                onInput={(event) => props.onManifestUrlChange(event.currentTarget.value)}
              />
              <Button
                variant="outline"
                size="sm"
                disabled={props.pending || !props.manifestUrl}
                onClick={() =>
                  props.onCommand({ action: "install-app", manifestUrl: props.manifestUrl })
                }
              >
                Install
              </Button>
            </div>
          </Field>
        </Show>
        <Show when={props.supports("schedule-os-update")}>
          <div class="rounded-lg border border-border p-3">
            <p class="text-xs font-medium text-foreground">OS update command</p>
            <p class="mt-1 text-xs leading-relaxed text-muted-foreground">
              Sends Apple's <code class="font-mono">ScheduleOSUpdate</code> command. It runs on the
              next check-in and may restart the device. Apple has no absolute deadline;{" "}
              <em>Install later</em> lets the user postpone it. iOS/iPadOS 17+ normally receive the
              tenant policy through Apple's DDM declaration instead, so this command is only
              advertised when DDM is unavailable (below 17 or legacy delivery).
            </p>
            <div class="mt-2 grid gap-2 sm:grid-cols-2">
              <Field label="Install action">
                <NativeSelect
                  value={props.osUpdateAction}
                  onChange={(event) => {
                    const value = event.currentTarget.value;

                    if (
                      value === "InstallASAP" ||
                      value === "InstallLater" ||
                      value === "NotifyOnly"
                    )
                      props.onOsUpdateActionChange(value);
                  }}
                >
                  <option value="InstallASAP">Install immediately</option>
                  <option value="InstallLater">Install later (user can defer)</option>
                  <option value="NotifyOnly">Notify only</option>
                </NativeSelect>
              </Field>
              <Show when={props.osUpdateAction === "InstallLater"}>
                <Field label="Deadline" hint="Converted into a bounded deferral count.">
                  <Input
                    type="date"
                    value={props.osUpdateDeadline}
                    onInput={(event) => props.onOsUpdateDeadlineChange(event.currentTarget.value)}
                  />
                </Field>
              </Show>
            </div>
            <Button
              variant="outline"
              size="sm"
              class="mt-2"
              disabled={props.pending}
              onClick={() => {
                const deadline = props.osUpdateDeadline;

                if (
                  window.confirm(
                    "Request the latest OS update on this device? The command is delivered on its next check-in and may restart it.",
                  )
                )
                  props.onCommand({
                    action: "schedule-os-update",
                    osUpdateInstallAction: props.osUpdateAction,
                    ...(props.osUpdateAction === "InstallLater" && deadline
                      ? {
                          osUpdateDeadline: new Date(`${deadline}T23:59:59.000Z`).toISOString(),
                        }
                      : {}),
                  });
              }}
            >
              Request OS update
            </Button>
          </div>
        </Show>
        <Show when={props.lockPin}>
          {(pin) => (
            <p class="rounded-lg bg-warning/[0.07] p-3 text-xs text-warning">
              Device lock PIN: <strong class="font-mono">{pin()}</strong>
            </p>
          )}
        </Show>
        <ErrorText error={props.error} />
      </div>
    </DetailCard>
  );
}
