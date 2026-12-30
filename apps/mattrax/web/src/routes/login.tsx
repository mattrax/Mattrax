import { Button, Input } from "@mattrax/ui";
import { createSignal, For, onSettled, Show } from "solid-js";
import { useNavigate } from "@solidjs/router";
import AuthCard from "~/components/auth-card";
import { ErrorText } from "~/components/layout";
import { deleteSession, getAuthProviders, getSession, signInForm } from "~/lib/api/api";
import type { SessionInfo, SignInProvider, SignInProvidersResponse } from "~/lib/api/api";
import { MATTRAX_PROVIDER } from "~/lib/creation/creation";
import { setShell } from "~/lib/ui/shell";

export default function LoginPage() {
  const navigate = useNavigate();
  const [page, setPage] = createSignal<SignInProvidersResponse | undefined>(undefined);
  const [session, setSession] = createSignal<SessionInfo | null | undefined>(undefined);
  const [error, setError] = createSignal<unknown>(null);
  const [email, setEmail] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [lookingUp, setLookingUp] = createSignal(false);
  const [searched, setSearched] = createSignal(false);
  const mattrax = () =>
    page()?.providers.find((provider) => provider.id === MATTRAX_PROVIDER);
  const tenantId = () => page()?.tenant_id;

  onSettled(() => {
    document.title = "Sign in · Mattrax";
    getSession().then(setSession, () => setSession(null));
    getAuthProviders().then(setPage, setError);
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

  const lookup = async () => {
    const address = email().trim();
    if (!address) return;
    setLookingUp(true);
    setError(null);
    try {
      setPage(await getAuthProviders({ query: { email: address } }));
      setSearched(true);
    } catch (error_) {
      setError(error_);
    } finally {
      setLookingUp(false);
    }
  };

  const providerButtons = (providers: SignInProvider[]) => (
    <For each={providers}>
      {(provider) => (
        <Button
          size="lg"
          class="w-full"
          onClick={() =>
            signInForm({
              provider: provider.id,
              tenant: tenantId() ?? undefined,
              return_to: tenantId() ? `/t/${tenantId()}` : "/",
            })
          }
        >
          Sign in with {provider.name}
        </Button>
      )}
    </For>
  );

  return (
    <AuthCard
      title={tenantId() ? "Sign in" : "Sign in to Mattrax"}
      subtitle={tenantId() ? "Choose how your organisation signs you in." : "Use your work account to continue."}
      branding={page()?.tenant ?? null}
    >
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
        <div class="space-y-4">
          <ErrorText error={error()} />
          <form
            class="space-y-3"
            onSubmit={(event) => {
              event.preventDefault();
              void lookup();
            }}
          >
            <label class="grid gap-1.5 text-left text-sm">
              <span class="text-xs font-medium text-foreground/90">Work email</span>
              <Input
                class="h-10"
                type="email"
                name="email"
                autocomplete="email"
                placeholder="you@organisation.com"
                value={email()}
                onInput={(event) => setEmail(event.currentTarget.value)}
              />
            </label>
            <Button
              size="lg"
              type="submit"
              class="w-full"
              disabled={lookingUp() || email().trim() === ""}
            >
              {lookingUp() ? "Looking up…" : "Continue"}
            </Button>
          </form>
          <Show when={tenantId()}>
            <Show
              when={page()?.providers.length}
              fallback={
                <p class="text-sm text-muted-foreground">
                  This organisation has no sign-in options for this server.
                </p>
              }
            >
              <div class="space-y-3">{providerButtons(page()?.providers ?? [])}</div>
            </Show>
          </Show>
          <Show when={!tenantId()}>
            <Show when={searched()}>
              <p class="text-sm text-muted-foreground">
                We couldn't find an organisation for that email domain on this server.
              </p>
            </Show>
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
