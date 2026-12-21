import { useNavigate, useSearchParams } from "@solidjs/router";
import { Button } from "@mattrax/ui";
import { createSignal, onCleanup, onSettled, Show } from "solid-js";
import AppShell from "~/components/app-shell";
import EmailCodeField from "~/components/email-code-field";
import { apiRequest, firstSearchValue, loadSession, safeNext } from "~/lib/auth";

export default function LoginCodePage() {
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const email = () => firstSearchValue(searchParams.email)?.trim() ?? "";
  const next = () => safeNext(firstSearchValue(searchParams.next), "");
  const [loginId, setLoginId] = createSignal(firstSearchValue(searchParams.login_id) ?? "");
  const [code, setCode] = createSignal("");
  const [error, setError] = createSignal<string | null>(null);
  const [expired, setExpired] = createSignal(false);
  const [notice, setNotice] = createSignal<string | null>("A verification code is on its way.");
  const [cooldown, setCooldown] = createSignal(0);
  const [busy, setBusy] = createSignal(false);

  let timer: ReturnType<typeof setInterval> | undefined;
  let codeInput: HTMLInputElement | undefined;

  const clearCooldown = () => {
    clearInterval(timer);
    timer = undefined;
  };
  const startCooldown = () => {
    clearCooldown();
    setCooldown(30);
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
    void loadSession().catch(() => {});
    codeInput?.focus();
    startCooldown();
  });

  const resend = async () => {
    if (cooldown() > 0 || !email()) return;
    setBusy(true);
    try {
      const response = await apiRequest<{ login_id: string }>("/auth/email/start", {
        method: "POST",
        body: { email: email() },
      });
      setLoginId(response.login_id);
      setCode("");
      setExpired(false);
      setError(null);
      setNotice("A new verification code has been sent.");
      startCooldown();
      codeInput?.focus();
    } catch (error_) {
      setError(error_ instanceof Error ? error_.message : "Could not resend the code.");
    } finally {
      setBusy(false);
    }
  };

  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    setNotice(null);
    if (expired()) {
      setError("That code has expired. Request a new code.");
      return;
    }
    if (!/^\d{6}$/.test(code())) {
      setError("Enter the six-digit code from the email.");
      return;
    }
    if (!loginId()) {
      setError("This sign-in session is missing. Go back and request a new code.");
      return;
    }
    setBusy(true);
    try {
      await apiRequest("/auth/email/verify", {
        method: "POST",
        body: { login_id: loginId(), code: code() },
      });
      navigate(next() || "/passkey", { replace: true });
    } catch (error_) {
      const problem = (error_ as { problem?: { code?: string; attempts_left?: number } }).problem;
      if (problem?.code === "wrong-code") {
        const left = problem.attempts_left ?? 0;
        if (left <= 0) {
          setExpired(true);
          setError("That code has expired. Request a new code.");
        } else {
          setError(`That code is invalid or has expired. ${left} ${left === 1 ? "attempt" : "attempts"} left.`);
        }
      } else if (problem?.code === "login-gone") {
        setExpired(true);
        setError("That code has expired. Request a new code.");
      } else {
        setError(error_ instanceof Error ? error_.message : "Could not verify the code.");
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <AppShell
      title="Check your email"
      subtitle={`Enter the six-digit code we sent to ${email() || "your email address"}.`}
    >
      <form onSubmit={(event) => void submit(event)} class="space-y-4" novalidate aria-labelledby="auth-heading">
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
            <Button type="button" variant="link" size="xs" onClick={() => void resend()} disabled={cooldown() > 0 || busy()}>
              {cooldown() > 0 ? `Resend code in ${cooldown()}s` : "Resend code"}
            </Button>
          </div>
        </div>
        <Show when={error()}>
          {(message) => (
            <p id="verification-code-error" role="alert" aria-atomic="true" class="page-enter text-sm text-destructive">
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
        <Button type="submit" size="lg" class="w-full" disabled={busy()}>
          Verify code
        </Button>
      </form>
      <p class="mt-6 text-center text-xs text-subtle-foreground">
        Wrong email?{" "}
        <a href={`/login${next() ? `?next=${encodeURIComponent(next())}` : ""}`} class="font-medium text-foreground underline underline-offset-2">
          Back to sign in
        </a>
      </p>
    </AppShell>
  );
}