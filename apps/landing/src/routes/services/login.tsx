import { Button, CodeInput, Input } from "@mattrax/ui";
import { createSignal, onCleanup, onSettled, Show } from "solid-js";
import { AuthLabel, AuthShell, ServicesHead } from "~/components/services";
import { ServicesError, servicesFetch } from "~/services/client";
import { AUTH_SESSION_PATH, AUTH_START_PATH, AUTH_VERIFY_PATH, servicesNextPath } from "~/services/paths";

const CODE_LENGTH = 8;
const RESEND_COOLDOWN_SECONDS = 30;

const looksLikeEmail = (value: string) => /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value.trim());

const messageFor = (error: unknown, fallback: string) => {
  if (error instanceof ServicesError) {
    if (error.code === "code_invalid") return "That code is wrong or has expired. Check the latest email or send a new code.";
    return error.message;
  }
  return fallback;
};

/**
 * Sign in to a Mattrax Services account with a code sent by email. Rendered
 * on demand, never prerendered.
 */
export default function ServicesLoginPage() {
  const [email, setEmail] = createSignal("");
  const [code, setCode] = createSignal("");
  const [loginId, setLoginId] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [verifying, setVerifying] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [notice, setNotice] = createSignal<string | null>(null);
  const [cooldown, setCooldown] = createSignal(0);
  let codeInput: HTMLInputElement | undefined;
  let timer: ReturnType<typeof setInterval> | undefined;

  const next = () => servicesNextPath(new URLSearchParams(window.location.search).get("next"), window.location.origin);

  onSettled(() => {
    // Already signed in: skip the form.
    void fetch(AUTH_SESSION_PATH).then((response) => {
      if (response.ok) window.location.replace(next());
    });
  });

  const startCooldown = () => {
    clearInterval(timer);
    setCooldown(RESEND_COOLDOWN_SECONDS);
    timer = setInterval(() => {
      setCooldown((value) => {
        if (value > 1) return value - 1;
        clearInterval(timer);
        return 0;
      });
    }, 1000);
  };
  onCleanup(() => clearInterval(timer));

  const requestCode = async () => {
    const result = await servicesFetch<{ login_id: string }>(AUTH_START_PATH, { method: "POST", body: { email: email().trim() } });
    setCode("");
    setLoginId(result.login_id);
    startCooldown();
  };

  const sendCode = async (event: SubmitEvent) => {
    event.preventDefault();
    if (busy()) return;
    if (!looksLikeEmail(email())) {
      setError("Enter your email address.");
      return;
    }
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await requestCode();
    } catch (error_) {
      setError(messageFor(error_, "We could not send a code. Try again."));
    } finally {
      setBusy(false);
    }
  };

  const resend = async () => {
    if (busy() || cooldown() > 0) return;
    setBusy(true);
    setError(null);
    try {
      await requestCode();
      setNotice("A new code is on its way. Earlier codes no longer work.");
    } catch (error_) {
      setError(messageFor(error_, "We could not send a code. Try again."));
    } finally {
      setBusy(false);
    }
  };

  const verify = async (value: string) => {
    if (busy() || verifying()) return;
    if (value.length !== CODE_LENGTH) {
      setError(`Enter the ${CODE_LENGTH}-digit code from the email.`);
      return;
    }
    setVerifying(true);
    setError(null);
    setNotice(null);
    try {
      await servicesFetch(AUTH_VERIFY_PATH, { method: "POST", body: { login_id: loginId(), code: value } });
      window.location.assign(next());
    } catch (error_) {
      setError(messageFor(error_, "We could not check the code. Try again."));
      if (error_ instanceof ServicesError && error_.code === "code_invalid") setCode("");
      setVerifying(false);
      // The field is disabled until this update renders.
      setTimeout(() => codeInput?.focus());
    }
  };

  const changeEmail = () => {
    setLoginId(null);
    setCode("");
    setError(null);
    setNotice(null);
    clearInterval(timer);
    setCooldown(0);
  };

  return (
    <>
      <ServicesHead title="Sign in" />
      <Show
        when={loginId()}
        fallback={
          <AuthShell
            title="Sign in to Mattrax Services"
            description="Link self-hosted Mattrax servers and manage their billing."
            footer={
              <>
                Managing devices? Sign in on your own Mattrax server instead.
                <br />
                Mattrax Services is only for linking servers and billing.
              </>
            }
          >
            <form class="space-y-4" onSubmit={(event) => void sendCode(event)} novalidate aria-labelledby="auth-heading">
              <div class="space-y-1.5">
                <AuthLabel for="email">Email</AuthLabel>
                <Input
                  autofocus
                  id="email"
                  name="email"
                  type="email"
                  autocomplete="email"
                  autocapitalize="none"
                  spellcheck={false}
                  placeholder="you@company.com"
                  required
                  value={email()}
                  aria-invalid={error() ? "true" : undefined}
                  aria-describedby={error() ? "login-error" : undefined}
                  onInput={(event) => {
                    setEmail(event.currentTarget.value);
                    setError(null);
                  }}
                  class="h-10 text-sm"
                />
              </div>
              <Show when={error()}>
                {(message) => (
                  <p id="login-error" role="alert" class="page-enter text-sm text-destructive">
                    {message()}
                  </p>
                )}
              </Show>
              <Button type="submit" size="lg" class="h-10 w-full" pending={busy()}>
                Continue with email
              </Button>
            </form>
          </AuthShell>
        }
      >
        <AuthShell
          title="Check your email"
          description={
            <>
              Enter the {CODE_LENGTH}-digit code we sent to <span class="font-medium text-foreground">{email().trim()}</span>. It
              expires in 10 minutes.
            </>
          }
          footer={
            <>
              Wrong address?{" "}
              <button type="button" class="font-medium text-foreground underline underline-offset-2" onClick={changeEmail}>
                Use a different email
              </button>
            </>
          }
        >
          <form
            class="space-y-4"
            novalidate
            aria-labelledby="auth-heading"
            onSubmit={(event) => {
              event.preventDefault();
              void verify(code());
            }}
          >
            <div class="flex flex-col items-center gap-2">
              <span id="code-label" class="sr-only">
                Sign-in code
              </span>
              <CodeInput
                ref={(element) => (codeInput = element)}
                autofocus
                length={CODE_LENGTH}
                groupSize={4}
                value={code()}
                disabled={verifying()}
                invalid={error() !== null}
                aria-labelledby="code-label"
                aria-describedby={error() ? "code-error" : undefined}
                onValueChange={(value) => {
                  setCode(value);
                  setError(null);
                }}
                onComplete={(value) => void verify(value)}
              />
              <Button
                type="button"
                variant="link"
                size="xs"
                class="text-muted-foreground"
                disabled={busy() || verifying() || cooldown() > 0}
                onClick={() => void resend()}
              >
                {cooldown() > 0 ? `Send a new code in ${cooldown()}s` : "Send a new code"}
              </Button>
            </div>
            <Show when={error()}>
              {(message) => (
                <p id="code-error" role="alert" class="page-enter text-center text-sm text-destructive">
                  {message()}
                </p>
              )}
            </Show>
            <Show when={notice()}>
              {(message) => (
                <p role="status" class="page-enter text-center text-sm text-success">
                  {message()}
                </p>
              )}
            </Show>
            <Button type="submit" size="lg" class="h-10 w-full" pending={verifying()} disabled={code().length !== CODE_LENGTH}>
              Sign in
            </Button>
          </form>
        </AuthShell>
      </Show>
    </>
  );
}