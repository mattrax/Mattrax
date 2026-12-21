import { useNavigate, useSearchParams } from "@solidjs/router";
import { createSignal, onSettled, Show } from "solid-js";
import AppShell from "~/components/app-shell";
import ConsentCard from "~/components/consent-card";
import { apiRequest, currentPathWithQuery, firstSearchValue, loadSession } from '~/lib/auth';
import type { AuthRequestContext, DecisionStatus } from '~/lib/auth';

export default function ConsentPage() {
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const requestId = () => firstSearchValue(searchParams.request) ?? "";
  const [context, setContext] = createSignal<AuthRequestContext | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [done, setDone] = createSignal<string | null>(null);

  const decide = async (decision: "approve" | "deny") => {
    const current = context();
    if (!current) return;
    setBusy(true);
    setError(null);
    try {
      const response = await apiRequest<{ redirect_to: string | null; status: DecisionStatus }>(
        `/auth/requests/${encodeURIComponent(current.id)}`,
        { method: "POST", body: { decision } },
      );
      if (response.redirect_to) {
        window.location.href = response.redirect_to;
      } else {
        setDone(response.status === "approved" ? "Approved." : "Request denied.");
      }
    } catch (error_) {
      setError(error_ instanceof Error ? error_.message : "Could not complete the request.");
    } finally {
      setBusy(false);
    }
  };

  onSettled(() => {
    document.title = "Authorize application · Mattrax";
    void (async () => {
      try {
        const session = await loadSession();
        if (!session.account) {
          navigate(`/login?next=${encodeURIComponent(currentPathWithQuery())}`, { replace: true });
          return;
        }
        const info = await apiRequest<AuthRequestContext>(
          `/auth/requests/${encodeURIComponent(requestId())}`,
        );
        setContext(info);
        if (info.client_source === "built-in") {
          await decide("approve");
        }
      } catch (error_) {
        setError(error_ instanceof Error ? error_.message : "This request could not be loaded.");
      }
    })();
  });

  return (
    <AppShell title="Authorize application" subtitle="Review what this client is asking for.">
      <Show
        when={!error()}
        fallback={
          <div class="space-y-4 text-center">
            <p role="alert" class="text-sm text-destructive">{error()}</p>
            <a href="/login" class="text-sm font-medium text-foreground underline underline-offset-2">
              Back to sign in
            </a>
          </div>
        }
      >
        <Show when={context()} fallback={<p class="text-center text-sm text-subtle-foreground">Loading…</p>}>
          {(info) => (
            <Show
              when={!done()}
              fallback={<p class="text-center text-sm text-muted-foreground">{done()}</p>}
            >
              <ConsentCard
                context={info()}
                busy={busy()}
                onDecision={(decision) => void decide(decision)}
              />
            </Show>
          )}
        </Show>
      </Show>
    </AppShell>
  );
}