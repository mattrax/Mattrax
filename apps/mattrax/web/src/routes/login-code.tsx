import { useSearchParams } from "@solidjs/router";
import { Button } from "@mattrax/ui";
import { createSignal, onCleanup, onSettled, Show } from "solid-js";
import AppShell from "~/components/app-shell";
import EmailCodeField from "~/components/email-code-field";
import { firstSearchValue, STUB_AUTH } from "~/lib/auth-stub";

export default function LoginCodePage() {
  const [searchParams] = useSearchParams();
  const email = () => firstSearchValue(searchParams.email)?.trim() ?? "";

  const [code, setCode] = createSignal("");
  const [attempts, setAttempts] = createSignal<number>(STUB_AUTH.maxAttempts);
  const [expired, setExpired] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [notice, setNotice] = createSignal<string | null>(STUB_AUTH.sendNotice);
  const [cooldown, setCooldown] = createSignal(0);

  let timer: ReturnType<typeof setInterval> | undefined;
  let codeInput: HTMLInputElement | undefined;

  const clearCooldown = () => {
    clearInterval(timer);
    timer = undefined;
  };

  const startCooldown = () => {
    clearCooldown();
    setCooldown(STUB_AUTH.resendCooldownSeconds);
    timer = setInterval(() => {
      setCooldown((value) => {
        if (value <= 1) {
          clearCooldown();

          return 0;
        }

        return value - 1;
      });
    }, 1000);
  };

  onCleanup(clearCooldown);

  onSettled(() => {
    document.title = "Check your email · Mattrax";
    codeInput?.focus();
    startCooldown();
  });

  const resend = () => {
    if (cooldown() > 0) return;

    setCode("");
    setAttempts(STUB_AUTH.maxAttempts);
    setExpired(false);
    setError(null);
    setNotice(STUB_AUTH.resendNotice);
    startCooldown();
    codeInput?.focus();
  };

  const submitCode = (value: string) => {
    setNotice(null);

    if (expired()) {
      setError("That code has expired. Request a new code.");

      return;
    }

    if (!/^\d{6}$/.test(value)) {
      setError("Enter the six-digit code from the email.");

      return;
    }

    // Static stub until Part B wires the email-code verification endpoint:
    // every attempt consumes one try so the attempts-left and expired states
    // can be reviewed without a server.
    if (attempts() <= 1) {
      setAttempts(0);
      setExpired(true);
      setError("That code has expired. Request a new code.");

      return;
    }

    const remaining = attempts() - 1;
    setAttempts(remaining);
    setError(
      `That code is invalid or has expired. ${remaining} ${remaining === 1 ? "attempt" : "attempts"} left.`,
    );
  };

  const submit = (event: SubmitEvent) => {
    event.preventDefault();
    submitCode(code());
  };

  return (
    <AppShell
      title="Check your email"
      subtitle={`Enter the six-digit code we sent to ${email() || "your email address"}.`}
    >
      <form onSubmit={submit} class="space-y-4" novalidate aria-labelledby="auth-heading">
        <div class="space-y-1.5">
          <EmailCodeField
            value={code()}
            onInput={(value) => {
              setCode(value);
              if (error()) setError(null);
            }}
            invalid={error() !== null}
            describedBy={error() ? "verification-code-error" : undefined}
            inputRef={(input) => (codeInput = input)}
          />
          <div class="flex items-center justify-end">
            <Button
              type="button"
              variant="link"
              size="xs"
              onClick={resend}
              disabled={cooldown() > 0}
            >
              {cooldown() > 0 ? `Resend code in ${cooldown()}s` : "Resend code"}
            </Button>
          </div>
        </div>

        <Show when={error()}>
          {(message) => (
            <p
              id="verification-code-error"
              role="alert"
              aria-atomic="true"
              class="page-enter text-sm text-destructive"
            >
              {message()}
            </p>
          )}
        </Show>
        <Show when={notice()}>
          {(message) => (
            <p role="status" class="page-enter text-sm text-success">
              {message()}
            </p>
          )}
        </Show>

        <Button type="submit" size="lg" class="w-full">
          Verify code
        </Button>
      </form>

      <p class="mt-6 text-center text-xs text-subtle-foreground">
        Wrong email?{" "}
        <a
          href="/login"
          class="font-medium text-foreground underline underline-offset-2 transition-colors duration-hover ease-swift hover:text-muted-foreground"
        >
          Use a different address
        </a>
      </p>
    </AppShell>
  );
}
