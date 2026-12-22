import { useNavigate, useSearchParams } from "@solidjs/router";
import { Button, Input } from "@mattrax/ui";
import { createSignal, onSettled, Show } from "solid-js";
import AppShell from "~/components/app-shell";
import { apiRequest, firstSearchValue, loadSession, looksLikeEmail, safeNext } from '~/lib/auth';
import type { BrowserSessionInfo } from '~/lib/auth';
import { passkeyLogin } from "~/lib/webauthn";

type Provider = { key: string; id: string; name: string; protocol: "saml" | "oidc" };

export default function LoginPage() {
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const next = () => safeNext(firstSearchValue(searchParams.next), "");
  const [email, setEmail] = createSignal(firstSearchValue(searchParams.email) ?? "");
  const [error, setError] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [providers, setProviders] = createSignal<Provider[]>([]);
  const [session, setSession] = createSignal<BrowserSessionInfo | null>(null);

  onSettled(() => {
    document.title = "Sign in · Mattrax";
    if (email()) void refreshProviders(email());
    void loadSession()
      .then((info) => {
        setSession(info);
        if (info.account && next()) navigate(next(), { replace: true });
      })
      .catch(() => {});
  });

  const refreshProviders = async (value: string) => {
    if (!looksLikeEmail(value)) {
      setProviders([]);
      return;
    }
    try {
      const data = await apiRequest<{ providers: Provider[] }>(
        `/auth/sso/providers?email=${encodeURIComponent(value.trim())}`,
      );
      setProviders(data.providers);
    } catch {
      setProviders([]);
    }
  };

  const continueWithEmail = async (event: SubmitEvent) => {
    event.preventDefault();
    const value = email().trim();
    if (!looksLikeEmail(value)) {
      setError("Enter the email address for your account.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const response = await apiRequest<{ login_id: string; expires_at: string }>("/auth/email/start", {
        method: "POST",
        body: { email: value },
      });
      const params = new URLSearchParams({
        login_id: response.login_id,
        email: value,
      });
      if (next()) params.set("next", next());
      navigate(`/login/code?${params.toString()}`);
    } catch (error_) {
      setError(error_ instanceof Error ? error_.message : "Could not send a sign-in code.");
    } finally {
      setBusy(false);
    }
  };

  const signInWithPasskey = async () => {
    const value = email().trim();
    if (!looksLikeEmail(value)) {
      setError("Enter the email address for your account first.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await passkeyLogin(value);
      navigate(next() || "/passkey", { replace: true });
    } catch (error_) {
      setError(error_ instanceof Error ? error_.message : "Passkey sign-in failed.");
    } finally {
      setBusy(false);
    }
  };

  const signOut = async () => {
    try {
      await apiRequest("/auth/session", { method: "DELETE" });
      setSession((current) => current ? { ...current, account: null, expires_at: null } : current);
    } catch {
      location.reload();
    }
  };

  return (
    <AppShell title="Sign in to Mattrax" subtitle="Enter your work email to continue.">
      <Show
        when={!session()?.account}
        fallback={
          <div class="space-y-4 text-center">
            <p class="text-sm text-muted-foreground">
              You are signed in as <strong class="text-foreground">{session()?.account?.email}</strong>.
            </p>
            <Show when={next()}>
              <Button size="lg" class="w-full" onClick={() => navigate(next())}>
                Continue
              </Button>
            </Show>
            <Button size="lg" variant="outline" class="w-full" onClick={() => void signOut()}>
              Sign out
            </Button>
          </div>
        }
      >
        <form
          onSubmit={(event) => {
            void continueWithEmail(event);
          }}
          class="space-y-4"
          novalidate
          aria-labelledby="auth-heading"
        >
          <div class="space-y-1.5">
            <label for="email" class="text-sm font-medium text-muted-foreground">
              Work email
            </label>
            <Input
              id="email"
              name="email"
              type="email"
              required
              autofocus
              autocomplete="username webauthn"
              autocapitalize="none"
              spellcheck={false}
              placeholder="you@company.com"
              value={email()}
              aria-invalid={error() ? "true" : "false"}
              aria-describedby={error() ? "login-email-error" : undefined}
              onInput={(event) => {
                setEmail(event.currentTarget.value);
                setError(null);
              }}
              onBlur={(event) => void refreshProviders(event.currentTarget.value)}
              class="h-10"
            />
          </div>
          <Show when={providers().length > 0}>
            <div class="space-y-2">
              <p class="text-xs font-medium uppercase tracking-wide text-subtle-foreground">Single sign-on</p>
              <div class="space-y-2">
                {providers().map((provider) => (
                  <a
                    href={`/auth/sso/${encodeURIComponent(provider.key)}/start?${new URLSearchParams({ next: next() || "/", login_hint: email().trim() }).toString()}`}
                    class="flex h-10 w-full items-center justify-center rounded-md border border-border bg-background px-4 text-sm font-medium text-foreground transition-colors hover:bg-accent"
                  >
                    Continue with {provider.name}
                  </a>
                ))}
              </div>
            </div>
          </Show>
          <Show when={error()}>
            {(message) => (
              <p id="login-email-error" role="alert" aria-atomic="true" class="page-enter text-sm text-destructive">
                {message()}
              </p>
            )}
          </Show>
          <Button type="submit" size="lg" class="w-full" disabled={busy()}>
            Continue with email
          </Button>
          <Button
            type="button"
            size="lg"
            variant="outline"
            class="w-full"
            disabled={busy() || !looksLikeEmail(email())}
            onClick={() => void signInWithPasskey()}
          >
            Sign in with a passkey
          </Button>
        </form>
        <p class="mt-6 text-center text-xs text-subtle-foreground">
          Need help signing in? Contact your IT administrator.
        </p>
      </Show>
    </AppShell>
  );
}