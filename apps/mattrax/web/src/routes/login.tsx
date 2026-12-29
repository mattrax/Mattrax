import { Button } from "@mattrax/ui";
import { createSignal, onSettled, Show } from "solid-js";
import { useNavigate } from "@solidjs/router";
import AuthCard from "~/components/auth-card";
import { ErrorText } from "~/components/layout";
import { deleteSession, getAuthProviders, getSession, signInForm } from "~/lib/api/api";
import type { SessionInfo, SignInProvider } from "~/lib/api/api";
import { MATTRAX_PROVIDER } from "~/lib/creation/creation";
import { setShell } from "~/lib/ui/shell";

export default function LoginPage() {
  const navigate = useNavigate();
  const [providers, setProviders] = createSignal<SignInProvider[] | undefined>(undefined);
  const [session, setSession] = createSignal<SessionInfo | null | undefined>(undefined);
  const [error, setError] = createSignal<unknown>(null);
  const [busy, setBusy] = createSignal(false);
  const mattrax = () => providers()?.find((provider) => provider.id === MATTRAX_PROVIDER);

  onSettled(() => {
    document.title = "Sign in · Mattrax";
    getSession().then(setSession, () => setSession(null));
    getAuthProviders().then((response) => setProviders(response.providers), setError);
  });

  const signOut = async () => {
    setBusy(true);
    try {
      await deleteSession();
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
              <strong class="text-foreground">{session()?.actor.email ?? session()?.actor.subject}</strong>.
            </p>
            <Button size="lg" class="w-full" onClick={() => navigate("/")}>
              Continue
            </Button>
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
          <Show when={providers()}>
            <Show
              when={mattrax()}
              fallback={
                <p class="text-sm text-muted-foreground">
                  Sign in starts at your organisation's sign-in link, which looks like{" "}
                  <code class="font-mono text-xs">
                    {window.location.origin}/login/&lt;tenant&gt;
                  </code>
                  . Ask an administrator of your organisation for it.
                </p>
              }
            >
              <Button
                size="lg"
                class="w-full"
                onClick={() => signInForm({ provider: MATTRAX_PROVIDER, return_to: "/" })}
              >
                Sign in with Mattrax
              </Button>
            </Show>
          </Show>
        </div>
      </Show>
    </AuthCard>
  );
}
