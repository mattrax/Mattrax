import { useNavigate, useSearchParams } from "@solidjs/router";
import { Button, Input } from "@mattrax/ui";
import { createSignal, onSettled, Show } from "solid-js";
import AppShell from "~/components/app-shell";
import { firstSearchValue, looksLikeEmail } from "~/lib/auth-stub";

export default function LoginPage() {
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const [email, setEmail] = createSignal(firstSearchValue(searchParams.email) ?? "");
  const [error, setError] = createSignal<string | null>(null);

  onSettled(() => {
    document.title = "Sign in · Mattrax";
  });

  const continueWithEmail = (event: SubmitEvent) => {
    event.preventDefault();
    const value = email().trim();

    if (!looksLikeEmail(value)) {
      setError("Enter the email address for your account.");

      return;
    }

    setEmail(value);
    setError(null);
    navigate(`/login/code?email=${encodeURIComponent(value)}`);
  };

  return (
    <AppShell title="Sign in to Mattrax" subtitle="Enter your work email to continue.">
      <form onSubmit={continueWithEmail} class="space-y-4" novalidate aria-labelledby="auth-heading">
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
            class="h-10"
          />
        </div>
        <Show when={error()}>
          {(message) => (
            <p
              id="login-email-error"
              role="alert"
              aria-atomic="true"
              class="page-enter text-sm text-destructive"
            >
              {message()}
            </p>
          )}
        </Show>
        <Button type="submit" size="lg" class="w-full">
          Continue
        </Button>
      </form>

      <p class="mt-6 text-center text-xs text-subtle-foreground">
        Need help signing in? Contact your tenant administrator.
      </p>
    </AppShell>
  );
}
