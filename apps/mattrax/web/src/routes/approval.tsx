import { Button, Input } from "@mattrax/ui";
import { createSignal, For, onSettled, Show } from "solid-js";
import { useParams } from "@solidjs/router";
import AuthCard from "~/components/auth-card";
import { ErrorText, errorMessage } from "~/components/layout";
import { getApproval, isCode, postApproval, signInForm } from "~/lib/api";
import type { ApprovalContext, DeviceOwnership } from "~/lib/api";

type Outcome = "approved" | "denied" | "wrong-code";

function requestLine(approval: ApprovalContext) {
  if (approval.subject.kind === "android") {
    const details = [approval.subject.model, approval.subject.os].filter(Boolean).join(", ");
    const device = details ? ` (${details})` : "";
    return `Enroll a device${device}${approval.tenant ? ` in ${approval.tenant.name}` : ""}.`;
  }
  return `This signs a terminal in to ${window.location.host} as you${approval.tenant ? ` for ${approval.tenant.name}` : ""}.`;
}

export default function ApprovalPage() {
  const params = useParams<{ id: string }>();
  const [approval, setApproval] = createSignal<ApprovalContext | null | undefined>(undefined);
  const [loadError, setLoadError] = createSignal<unknown>(null);
  const [code, setCode] = createSignal("");
  const [deviceUser, setDeviceUser] = createSignal<DeviceOwnership>("self");
  const [confirmShared, setConfirmShared] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<unknown>(null);
  const [outcome, setOutcome] = createSignal<Outcome | null>(null);

  const load = () =>
    getApproval({ path: { approval: params.id } }).then(setApproval, (error_: unknown) => {
      if (isCode(error_, "approval-not-found", "approval-finished")) setApproval(null);
      else setLoadError(error_);
    });

  onSettled(() => {
    document.title = "Approve · Mattrax";
    void load();
  });

  const decide = async (decision: "approve" | "deny") => {
    setBusy(true);
    setError(null);
    try {
      const result = await postApproval({
        path: { approval: params.id },
        body: {
          decision,
          user_code: code().trim(),
          ownership: approval()?.subject.kind === "android" ? deviceUser() : undefined,
        },
      });
      setOutcome(decision === "approve" && result === "denied" ? "wrong-code" : result);
    } catch (error_) {
      setError(error_);
      await load();
    } finally {
      setBusy(false);
    }
  };

  const shareBlocked = () => deviceUser() === "shared" && !confirmShared();

  const subtitle = () => {
    const current = approval();
    return current ? requestLine(current) : undefined;
  };

  return (
    <AuthCard title="Approve a request" subtitle={subtitle()}>
      <Show when={!loadError()} fallback={<ErrorText error={loadError()} />}>
        <Show
          when={approval() !== null}
          fallback={
            <div class="space-y-2 text-center">
              <p class="text-sm text-muted-foreground">
                This request has expired or was already handled. Start again from your terminal or
                device.
              </p>
            </div>
          }
        >
          <Show
            when={outcome()}
            fallback={
              <Show
                when={approval()}
                fallback={<p class="text-center text-sm text-muted-foreground">Loading…</p>}
              >
                {(current) => (
                  <div class="space-y-5">
                    <Show
                      when={current().signed_in}
                      fallback={
                        <div class="space-y-3">
                          <p class="text-sm text-muted-foreground">
                            Sign in to continue. Only continue if you started this yourself on the
                            terminal or device in front of you.
                          </p>
                          <For each={current().providers}>
                            {(provider) => (
                              <Button
                                size="lg"
                                class="w-full"
                                onClick={() =>
                                  signInForm({
                                    provider: provider.id,
                                    tenant: current().tenant?.id,
                                    approval: params.id,
                                    return_to: `/approvals/${params.id}`,
                                  })
                                }
                              >
                                Sign in with {provider.name}
                              </Button>
                            )}
                          </For>
                        </div>
                      }
                    >
                      {(identity) => (
                        <div class="space-y-5">
                          <p class="text-sm text-muted-foreground">
                            Signed in as{" "}
                            <strong class="text-foreground">
                              {identity().email ?? identity().subject}
                            </strong>
                            .
                          </p>

                          <Show when={current().subject.kind === "android"}>
                            <fieldset class="grid gap-2 text-sm">
                              <legend class="mb-1 text-xs font-medium text-foreground/90">
                                Who uses this device?
                              </legend>
                              <label class="flex items-center gap-2">
                                <Input
                                  type="radio"
                                  name="device-user"
                                  checked={deviceUser() === "self"}
                                  onChange={() => setDeviceUser("self")}
                                />
                                My device
                              </label>
                              <label class="flex items-center gap-2">
                                <Input
                                  type="radio"
                                  name="device-user"
                                  checked={deviceUser() === "shared"}
                                  onChange={() => setDeviceUser("shared")}
                                />
                                Shared device
                              </label>
                              <Show when={deviceUser() === "shared"}>
                                <label class="flex items-start gap-2 text-xs text-muted-foreground">
                                  <Input
                                    type="checkbox"
                                    checked={confirmShared()}
                                    onChange={(event) =>
                                      setConfirmShared(event.currentTarget.checked)
                                    }
                                  />
                                  This device is shared by several people, and its settings apply to
                                  all of them.
                                </label>
                              </Show>
                            </fieldset>
                          </Show>

                          <label class="grid gap-1.5 text-sm">
                            <span class="text-xs font-medium text-foreground/90">
                              Code shown on the terminal or device
                            </span>
                            <Input
                              class="h-10 font-mono uppercase tracking-widest"
                              value={code()}
                              autocomplete="off"
                              spellcheck={false}
                              onInput={(event) => setCode(event.currentTarget.value)}
                            />
                          </label>

                          <p class="text-xs leading-5 text-muted-foreground">
                            {requestLine(current())}
                          </p>
                          <ErrorText error={error()} />
                          <div class="grid grid-cols-2 gap-3">
                            <Button
                              size="lg"
                              disabled={busy() || code().trim() === "" || shareBlocked()}
                              onClick={() => void decide("approve")}
                            >
                              Approve
                            </Button>
                            <Button
                              size="lg"
                              variant="outline"
                              disabled={busy()}
                              onClick={() => void decide("deny")}
                            >
                              Deny
                            </Button>
                          </div>
                        </div>
                      )}
                    </Show>
                  </div>
                )}
              </Show>
            }
          >
            {(result) => (
              <p class="text-center text-sm text-muted-foreground">
                {result() === "approved"
                  ? "Approved. You can return to your terminal or device now."
                  : result() === "wrong-code"
                    ? "The code didn't match, so the request was denied. Start again from your terminal or device."
                    : "Denied. Nothing was enrolled or signed in."}
              </p>
            )}
          </Show>
        </Show>
      </Show>
      <Show when={error() && !loadError() && approval() === null}>
        <p class="text-center text-xs text-muted-foreground">{errorMessage(error())}</p>
      </Show>
    </AuthCard>
  );
}
