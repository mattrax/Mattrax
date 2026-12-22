import { useNavigate, useParams, useSearchParams } from "@solidjs/router";
import { Button } from "@mattrax/ui";
import { createSignal, onSettled, Show } from "solid-js";
import AppShell from "~/components/app-shell";
import { apiRequest, currentPathWithQuery, firstSearchValue, loadSession } from '~/lib/auth';
import type { Account, DecisionStatus } from '~/lib/auth';

type EnrollmentContext = {
  tenant_id: string;
  tenant_name: string;
  platform: "android" | "apple";
  mode: "device_owner" | "work_profile";
  key_fingerprint: string;
  expires_at: string;
  signed_in: Account;
  assigned_user_email: string | null;
  requested_email: string | null;
};

export default function EnrollPage() {
  const navigate = useNavigate();
  const params = useParams<{ session?: string }>();
  const [searchParams] = useSearchParams();
  const sessionId = () => params.session ?? "";
  const [context, setContext] = createSignal<EnrollmentContext | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(false);

  const decide = async (decision: "approve" | "deny") => {
    setBusy(true);
    setError(null);
    try {
      const response = await apiRequest<{ redirect_to: string; status: DecisionStatus }>(
        `/enroll/${encodeURIComponent(sessionId())}`,
        { method: "POST", body: { decision } },
      );
      window.location.href = response.redirect_to;
    } catch (error_) {
      setError(error_ instanceof Error ? error_.message : "Could not complete enrollment.");
    } finally {
      setBusy(false);
    }
  };

  onSettled(() => {
    document.title = "Approve enrollment · Mattrax";
    void (async () => {
      await loadSession().catch(() => {});
      try {
        const info = await apiRequest<EnrollmentContext>(
          `/enroll/${encodeURIComponent(sessionId())}/context`,
        );
        setContext(info);
      } catch (error_) {
        const status = (error_ as { status?: number }).status;
        if (status === 401) {
          const login = new URLSearchParams({ next: currentPathWithQuery() });
          const hint = firstSearchValue(searchParams.login_hint);
          if (hint) login.set("email", hint);
          navigate(`/login?${login.toString()}`, { replace: true });
          return;
        }
        setError(error_ instanceof Error ? error_.message : "This enrollment request could not be loaded.");
      }
    })();
  });

  return (
    <AppShell title="Approve device enrollment" subtitle="Only approve a device you started enrolling.">
      <Show when={context()} fallback={
        <Show when={error()} fallback={<p class="text-center text-sm text-subtle-foreground">Loading…</p>}>
          <p role="alert" class="text-center text-sm text-destructive">{error()}</p>
        </Show>
      }>
        {(info) => (
          <div class="space-y-5">
            <dl class="space-y-2 rounded-lg border border-border bg-card p-4 text-left text-sm">
              <div class="flex justify-between gap-4">
                <dt class="text-muted-foreground">Tenant</dt>
                <dd class="font-medium text-foreground">{info().tenant_name}</dd>
              </div>
              <div class="flex justify-between gap-4">
                <dt class="text-muted-foreground">Platform</dt>
                <dd class="text-foreground">{info().platform}</dd>
              </div>
              <div class="flex justify-between gap-4">
                <dt class="text-muted-foreground">Mode</dt>
                <dd class="text-foreground">{info().mode}</dd>
              </div>
              <div class="space-y-1">
                <dt class="text-muted-foreground">Key fingerprint</dt>
                <dd class="break-all font-mono text-xs text-foreground">{info().key_fingerprint}</dd>
              </div>
              <div class="flex justify-between gap-4">
                <dt class="text-muted-foreground">Signed in as</dt>
                <dd class="text-foreground">{info().signed_in.email}</dd>
              </div>
              <div class="flex justify-between gap-4">
                <dt class="text-muted-foreground">Assigned user</dt>
                <dd class="text-foreground">{info().assigned_user_email ?? "None"}</dd>
              </div>
            </dl>
            <Show when={
              (info().requested_email?.toLowerCase() ?? null) !== null &&
              info().assigned_user_email != null &&
              info().requested_email?.toLowerCase() !== info().assigned_user_email?.toLowerCase()
            }>
              <p role="status" class="rounded-lg border border-border bg-card p-3 text-sm text-muted-foreground">
                This device was set up for <strong class="text-foreground">{info().requested_email}</strong>, but you are signed in as <strong class="text-foreground">{info().assigned_user_email}</strong>. If you approve, the device will be assigned to you.
              </p>
            </Show>
            <Show when={error()}>
              <p role="alert" class="text-center text-sm text-destructive">{error()}</p>
            </Show>
            <div class="space-y-2">
              <Button size="lg" class="w-full" disabled={busy()} onClick={() => void decide("approve")}>
                Approve enrollment
              </Button>
              <Button size="lg" variant="outline" class="w-full" disabled={busy()} onClick={() => void decide("deny")}>
                Deny
              </Button>
            </div>
          </div>
        )}
      </Show>
    </AppShell>
  );
}