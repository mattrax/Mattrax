import { Button } from "@mattrax/ui";
import { createSignal, For, onSettled, Show } from "solid-js";
import { useNavigate } from "@solidjs/router";
import AuthCard from "~/components/auth-card";
import { ErrorText } from "~/components/layout";
import { api, signInForm } from "~/lib/api";
import type { ProviderOption, Session } from "~/lib/api";
import { setShell } from "~/lib/shell";

export default function LoginPage() {
  const navigate = useNavigate();
  const [providers, setProviders] = createSignal<ProviderOption[] | undefined>(undefined);
  const [session, setSession] = createSignal<Session | null | undefined>(undefined);
  const [error, setError] = createSignal<unknown>(null);
  const [busy, setBusy] = createSignal(false);

  onSettled(() => {
    document.title = "Sign in · Mattrax";
    api.session().then(setSession, () => setSession(null));
    api.providers().then((response) => setProviders(response.providers), setError);
  });

  const signOut = async () => {
    setBusy(true);
    try {
      await api.endSession();
      setShell(null);
      setSession(null);
    } catch (error_) {
      setError(error_);
    } finally {
      setBusy(false);
    }
  };

  return (
    <AuthCard title="Sign in to Mattrax" subtitle="Use your work account to continue.">
      <Show
        when={!session()}
        fallback={
          <div class="space-y-4 text-center">
            <p class="text-sm text-muted-foreground">
              You are signed in as{" "}
              <strong class="text-foreground">{session()?.email ?? session()?.subject}</strong>.
            </p>
            <Show
              when={session()?.can_create_tenants}
              fallback={
                <p class="text-sm text-muted-foreground">
                  This server only lets its administrators create tenants here. Use your
                  organisation's sign-in link to manage a tenant.
                </p>
              }
            >
              <Button size="lg" class="w-full" onClick={() => navigate("/")}>
                Continue
              </Button>
            </Show>
            <Button
              size="lg"
              variant="outline"
              class="w-full"
              disabled={busy()}
              onClick={() => void signOut()}
            >
              Sign out
            </Button>
          </div>
        }
      >
        <div class="space-y-3">
          <ErrorText error={error()} />
          <Show when={providers()?.length === 0}>
            <p class="text-sm text-muted-foreground">
              No sign-in provider is set up on this server.
            </p>
          </Show>
          <For each={providers() ?? []}>
            {(provider) => (
              <Button
                size="lg"
                class="w-full"
                onClick={() => signInForm({ provider: provider.id, return_to: "/" })}
              >
                Sign in with {provider.name}
              </Button>
            )}
          </For>
        </div>
      </Show>
    </AuthCard>
  );
}
