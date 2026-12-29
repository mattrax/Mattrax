import { Button, CodeInput, Input } from "@mattrax/ui";
import { onCleanup, onSettled, Show, createSignal } from "solid-js";
import { AuthDivider, AuthLabel, AuthShell, ServicesHead } from "~/components/services";
import { authClient, authError, errorText, refreshSession } from "~/services/auth/auth-client";
import { AUTH_PREFIX, servicesNextPath } from "~/services/core/paths";

const CODE_LENGTH = 8;
const RESEND_COOLDOWN_SECONDS = 30;

const looksLikeEmail = (value: string) => /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value.trim());

const nextPath = () => {
  const query = new URLSearchParams(window.location.search);
  if (query.has("sig")) return `${AUTH_PREFIX}/oauth2/authorize${window.location.search}`;
  return servicesNextPath(query.get("next"), window.location.origin);
};

const codeError = (cause: unknown) => {
  const code = cause && typeof cause === "object" && "code" in cause ? String(cause.code) : "";
  if (code === "INVALID_OTP") return "That code is wrong. Check the latest email or send a new code.";
  if (code === "OTP_EXPIRED") return "That code has expired. Send a new code.";
  if (code === "TOO_MANY_ATTEMPTS") return "Too many wrong codes. Send a new code.";
  return errorText(cause, "We could not check the code. Try again.");
};

/**
 * Sign in to Mattrax Services with an email code, or a passkey. Rendered on
 * demand, never prerendered.
 */
export default function ServicesLoginPage() {
  const [email, setEmail] = createSignal("");
  const [code, setCode] = createSignal("");
  const [codeSent, setCodeSent] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [verifying, setVerifying] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [notice, setNotice] = createSignal<string | null>(null);
  const [cooldown, setCooldown] = createSignal(0);
  let timer: ReturnType<typeof setInterval> | undefined;
  let codeInput: HTMLInputElement | undefined;
  onCleanup(() => clearInterval(timer));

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

  const passkeyAutofill = async () => {
    if (typeof PublicKeyCredential === "undefined") return;
    if (!(await PublicKeyCredential.isConditionalMediationAvailable())) return;
    const result = await authClient.signIn.passkey({ autoFill: true });
    if (!result.error) window.location.assign(nextPath());
  };

  onSettled(() => {
    void refreshSession().then((state) => {
      if (state.status === "signedIn") window.location.replace(nextPath());
    });
    void passkeyAutofill().catch(() => {});
  });

  const requestCode = async () => {
    const { error: failure } = await authClient.emailOtp.sendVerificationOtp({ email: email().trim(), type: "sign-in" });
    if (failure) throw authError(failure);
    setCode("");
    setCodeSent(true);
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
      setError(errorText(error_, "We could not send a code. Try again."));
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
      setError(errorText(error_, "We could not send a code. Try again."));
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
    const { error: failure } = await authClient.signIn.emailOtp({ email: email().trim(), otp: value });
    if (failure) {
      setError(codeError(failure));
      setCode("");
      setVerifying(false);
      setTimeout(() => codeInput?.focus());
      return;
    }
    window.location.assign(nextPath());
  };

  const signInWithPasskey = async () => {
    setBusy(true);
    setError(null);
    const { error: failure } = await authClient.signIn.passkey();
    if (failure) {
      setError(errorText(failure, "Passkey sign-in did not complete."));
      setBusy(false);
      return;
    }
    window.location.assign(nextPath());
  };

  const changeEmail = () => {
    setCodeSent(false);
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
        when={codeSent()}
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
                  autocomplete="username webauthn"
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
              <AuthDivider>or</AuthDivider>
              <Button type="button" variant="outline" size="lg" class="h-10 w-full" disabled={busy()} onClick={() => void signInWithPasskey()}>
                Sign in with a passkey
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
              expires in 5 minutes.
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