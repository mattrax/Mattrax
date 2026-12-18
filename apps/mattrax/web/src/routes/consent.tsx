import { useNavigate, useSearchParams } from "@solidjs/router";
import { createSignal, Show } from "solid-js";
import AppShell from "~/components/app-shell";
import ConsentCard from "~/components/consent-card";
import {
  apiRequest, createRequest, errorMessage, firstSearchValue, loadSession, loginUrl,
  usePage, type AuthRequestContext, type DecisionStatus,
} from "~/lib/auth";
export default function ConsentPage() {
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const requestId = () => firstSearchValue(searchParams.request) ?? "";
  const [context, setContext] = createSignal<AuthRequestContext | null>(null);
  const { busy, error, setError, run } = createRequest();
  const [done, setDone] = createSignal<string | null>(null);
  const decide = async (decision: "approve" | "deny") => {
    if (!context()) return;
    await run("Could not complete the request.", async () => {
      const response = await apiRequest<{ redirect_to: string | null; status: DecisionStatus }>(
        `/auth/requests/${encodeURIComponent(context()!.id)}`, { method: "POST", body: { decision } },
      );
      if (response.redirect_to) window.location.href = response.redirect_to;
      else setDone(response.status === "approved" ? "Approved." : "Request denied.");
    });
  };
  usePage("Authorize application · Mattrax", () => {
    void (async () => {
      try {
        const session = await loadSession();
        if (!session.account) { navigate(loginUrl(), { replace: true }); return; }
        const info = await apiRequest<AuthRequestContext>(`/auth/requests/${encodeURIComponent(requestId())}`);
        setContext(info);
        if (info.client_source === "built-in") await decide("approve");
      } catch (err) { setError(errorMessage(err, "This request could not be loaded.")); }
    })();
  });
  return (
    <AppShell title="Authorize application" subtitle="Review what this client is asking for.">
      <Show when={!error()} fallback={
        <div class="space-y-4 text-center">
          <p role="alert" class="text-sm text-destructive">{error()}</p>
          <a href="/login" class="text-sm font-medium text-foreground underline underline-offset-2">Back to sign in</a>
        </div>
      }>
        <Show when={context()} fallback={<p class="text-center text-sm text-subtle-foreground">Loading…</p>}>
          {(info) => (
            <Show when={!done()} fallback={<p class="text-center text-sm text-muted-foreground">{done()}</p>}>
              <ConsentCard context={info()} busy={busy()} onDecision={(decision) => void decide(decision)} />
            </Show>
          )}
        </Show>
      </Show>
    </AppShell>
  );
}
