import { useNavigate, useSearchParams } from "@solidjs/router";
import { Button, Input } from "@mattrax/ui";
import { createSignal, onSettled, Show } from "solid-js";
import AppShell from "~/components/app-shell";
import ConsentCard from "~/components/consent-card";
import { apiRequest, currentPathWithQuery, firstSearchValue, loadSession } from '~/lib/auth';
import type { AuthRequestContext, DecisionStatus } from '~/lib/auth';

export default function DevicePage() {
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const [userCode, setUserCode] = createSignal(firstSearchValue(searchParams.user_code) ?? "");
  const [context, setContext] = createSignal<AuthRequestContext | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [done, setDone] = createSignal<string | null>(null);

  const lookup = async (event?: SubmitEvent) => {
    event?.preventDefault();
    const code = userCode().trim();
    if (!code) {
      setError("Enter the code shown on your device.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const info = await apiRequest<AuthRequestContext>(
        `/auth/requests/${encodeURIComponent(code)}`,
      );
      if (!info.signed_in) {
        navigate(`/login?next=${encodeURIComponent(currentPathWithQuery())}`, { replace: true });
        return;
      }
      setContext(info);
    } catch (error_) {
      setContext(null);
      setError(error_ instanceof Error ? error_.message : "That code is not valid or has expired.");
    } finally {
      setBusy(false);
    }
  };

  const decide = async (decision: "approve" | "deny") => {
    const current = context();
    if (!current) return;
    setBusy(true);
    setError(null);
    try {
      const response = await apiRequest<{ status: DecisionStatus }>(
        `/auth/requests/${encodeURIComponent(current.id)}`,
        { method: "POST", body: { decision } },
      );
      setDone(
        response.status === "approved"
          ? "Approved. You can return to your device or terminal."
          : "Denied. You can close this window.",
      );
    } catch (error_) {
      setError(error_ instanceof Error ? error_.message : "Could not complete the request.");
    } finally {
      setBusy(false);
    }
  };

  onSettled(() => {
    document.title = "Approve device · Mattrax";
    void loadSession().catch(() => {});
    if (userCode()) void lookup();
  });

  return (
    <AppShell
      title="Approve device"
      subtitle="Enter the code shown on the device or terminal requesting access."
    >
      <Show
        when={!done()}
        fallback={<p class="text-center text-sm text-muted-foreground">{done()}</p>}
      >
        <Show
          when={context()}
          fallback={
            <form onSubmit={(event) => void lookup(event)} class="space-y-4">
              <div class="space-y-1.5">
                <label for="user_code" class="text-sm font-medium text-muted-foreground">
                  Device code
                </label>
                <Input
                  id="user_code"
                  value={userCode()}
                  placeholder="ABCD-EFGH"
                  autocomplete="one-time-code"
                  autocapitalize="characters"
                  onInput={(event) => {
                    setUserCode(event.currentTarget.value);
                    setError(null);
                  }}
                  class="h-10 text-center font-mono uppercase"
                />
              </div>
              <Show when={error()}>
                <p role="alert" class="text-sm text-destructive">{error()}</p>
              </Show>
              <Button type="submit" size="lg" class="w-full" disabled={busy()}>
                Continue
              </Button>
            </form>
          }
        >
          {(info) => (
            <div class="space-y-3">
              <Show when={info().user_code}>
                <p class="text-center text-sm text-muted-foreground">
                  Device code: <code class="font-mono text-foreground">{info().user_code}</code>
                </p>
              </Show>
              <Show when={error()}>
                <p role="alert" class="text-center text-sm text-destructive">{error()}</p>
              </Show>
              <ConsentCard
                context={info()}
                busy={busy()}
                onDecision={(decision) => void decide(decision)}
              />
            </div>
          )}
        </Show>
      </Show>
    </AppShell>
  );
}