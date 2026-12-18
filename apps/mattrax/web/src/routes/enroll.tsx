import { useNavigate, useParams } from "@solidjs/router";
import { Button } from "@mattrax/ui";
import { createSignal, Show } from "solid-js";
import AppShell from "~/components/app-shell";
import {
  apiRequest, createRequest, errorMessage, loadSession, loginUrl, usePage,
  type Account, type DecisionStatus,
} from "~/lib/auth";
type EnrollmentContext = {
  tenant_id: string; tenant_name: string; platform: "android" | "apple"; mode: "device_owner" | "work_profile";
  key_fingerprint: string; expires_at: string; signed_in: Account; assigned_user_email: string | null;
};
function Detail(props: { label: string; children: string | null | undefined }) {
  return (
    <div class="flex justify-between gap-4">
      <dt class="text-muted-foreground">{props.label}</dt>
      <dd class="text-foreground">{props.children}</dd>
    </div>
  );
}
export default function EnrollPage() {
  const navigate = useNavigate();
  const params = useParams() as { session?: string };
  const sessionId = () => params.session ?? "";
  const [context, setContext] = createSignal<EnrollmentContext | null>(null);
  const { busy, error, setError, run } = createRequest();
  const decide = async (decision: "approve" | "deny") => {
    await run("Could not complete enrollment.", async () => {
      const response = await apiRequest<{ redirect_to: string; status: DecisionStatus }>(`/enroll/${encodeURIComponent(sessionId())}`, { method: "POST", body: { decision } });
      window.location.href = response.redirect_to;
    });
  };
  usePage("Approve enrollment · Mattrax", () => {
    void (async () => {
      await loadSession().catch(() => {});
      try {
        const info = await apiRequest<EnrollmentContext>(`/enroll/${encodeURIComponent(sessionId())}/context`);
        setContext(info);
      } catch (err) {
        if ((err as { status?: number }).status === 401) { navigate(loginUrl(), { replace: true }); return; }
        setError(errorMessage(err, "This enrollment request could not be loaded."));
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
              <Detail label="Tenant">{info().tenant_name}</Detail>
              <Detail label="Platform">{info().platform}</Detail>
              <Detail label="Mode">{info().mode}</Detail>
              <div class="space-y-1">
                <dt class="text-muted-foreground">Key fingerprint</dt>
                <dd class="break-all font-mono text-xs text-foreground">{info().key_fingerprint}</dd>
              </div>
              <Detail label="Signed in as">{info().signed_in.email}</Detail>
              <Show when={info().assigned_user_email}><Detail label="Assigned user">{info().assigned_user_email}</Detail></Show>
            </dl>
            <Show when={error()}><p role="alert" class="text-center text-sm text-destructive">{error()}</p></Show>
            <div class="space-y-2">
              <Button size="lg" class="w-full" disabled={busy()} onClick={() => void decide("approve")}>Approve enrollment</Button>
              <Button size="lg" variant="outline" class="w-full" disabled={busy()} onClick={() => void decide("deny")}>Deny</Button>
            </div>
          </div>
        )}
      </Show>
    </AppShell>
  );
}
