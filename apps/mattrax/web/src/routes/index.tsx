import { AppShell, ConsentCard, EmailCodeField, ErrorScreen } from "~/components";
import { Button, Input } from "@mattrax/ui";
import { useNavigate, useParams, useSearchParams } from "@solidjs/router";
import { createSignal, onCleanup, Show } from "solid-js";
import { apiRequest, createRequest, decideRequest, errorMessage, firstSearchValue, loadSession, loginUrl, looksLikeEmail, requestPath, safeNext, type Account, type AuthRequestContext, type BrowserSessionInfo, type DecisionStatus, usePage, passkeyLogin, passkeyRegister } from "~/lib/auth";

export function ConsentPage() {
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const requestId = () => firstSearchValue(searchParams.request) ?? "";
  const [context, setContext] = createSignal<AuthRequestContext | null>(null);
  const { busy, error, setError, run } = createRequest();
  const [done, setDone] = createSignal<string | null>(null);
  const decide = async (decision: "approve" | "deny") => {
    if (!context()) return;
    await run("Could not complete the request.", async () => {
      const response = await decideRequest(context()!.id, decision);
      if (response.redirect_to) window.location.href = response.redirect_to;
      else setDone(response.status === "approved" ? "Approved." : "Request denied.");
    });
  };
  usePage("Authorize application · Mattrax", () => {
    void (async () => {
      try {
        const session = await loadSession();
        if (!session.account) { navigate(loginUrl(), { replace: true }); return; }
        const info = await apiRequest<AuthRequestContext>(requestPath(requestId()));
        setContext(info);
        if (info.client_source === "built-in") await decide("approve");
      } catch (err) { setError(errorMessage(err, "This request could not be loaded.")); }
    })();
  });
  return (<AppShell title="Authorize application" subtitle="Review what this client is asking for.">
      <Show when={!error()} fallback={
        <div class="space-y-4 text-center">
          <p role="alert" class="text-sm text-destructive">{error()}</p>
          <a href="/login" class="text-sm font-medium text-foreground underline underline-offset-2">Back to sign in</a>
        </div>
      }>
        <Show when={context()} fallback={<p class="text-center text-sm text-subtle-foreground">Loading…</p>}>
          {(info) => (<Show when={!done()} fallback={<p class="text-center text-sm text-muted-foreground">{done()}</p>}>
              <ConsentCard context={info()} busy={busy()} onDecision={(decision) => void decide(decision)} />
            </Show>)}
        </Show>
      </Show>
    </AppShell>);
}
export function DevicePage() {
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const [userCode, setUserCode] = createSignal(firstSearchValue(searchParams.user_code) ?? "");
  const [context, setContext] = createSignal<AuthRequestContext | null>(null);
  const { busy, error, setError, run } = createRequest();
  const [done, setDone] = createSignal<string | null>(null);
  const lookup = async (event?: SubmitEvent) => {
    event?.preventDefault();
    const code = userCode().trim();
    if (!code) { setError("Enter the code shown on your device."); return; }
    await run("That code is not valid or has expired.", async () => {
      const info = await apiRequest<AuthRequestContext>(requestPath(code));
      if (!info.signed_in) { navigate(loginUrl(), { replace: true }); return; }
      setContext(info);
    }, (err) => { setContext(null); setError(errorMessage(err, "That code is not valid or has expired.")); });
  };
  const decide = async (decision: "approve" | "deny") => {
    if (!context()) return;
    await run("Could not complete the request.", async () => {
      const response = await decideRequest(context()!.id, decision);
      setDone(response.status === "approved" ? "Approved. You can return to your device or terminal." : "Denied. You can close this window.");
    });
  };
  usePage("Approve device · Mattrax", () => {
    void loadSession().catch(() => {});
    if (userCode()) void lookup();
  });
  return (<AppShell title="Approve device" subtitle="Enter the code shown on the device or terminal requesting access.">
      <Show when={!done()} fallback={<p class="text-center text-sm text-muted-foreground">{done()}</p>}>
        <Show when={context()} fallback={
          <form onSubmit={(event) => void lookup(event)} class="space-y-4">
            <div class="space-y-1.5">
              <label for="user_code" class="text-sm font-medium text-muted-foreground">Device code</label>
              <Input id="user_code" value={userCode()} placeholder="ABCD-EFGH" autocomplete="one-time-code" autocapitalize="characters" onInput={(event) => { setUserCode(event.currentTarget.value); setError(null); }} class="h-10 text-center font-mono uppercase" />
            </div>
            <Show when={error()}><p role="alert" class="text-sm text-destructive">{error()}</p></Show>
            <Button type="submit" size="lg" class="w-full" disabled={busy()}>Continue</Button>
          </form>
        }>
          {(info) => (<div class="space-y-3">
              <Show when={info().user_code}>
                <p class="text-center text-sm text-muted-foreground">Device code: <code class="font-mono text-foreground">{info().user_code}</code></p>
              </Show>
              <Show when={error()}><p role="alert" class="text-center text-sm text-destructive">{error()}</p></Show>
              <ConsentCard context={info()} busy={busy()} onDecision={(decision) => void decide(decision)} />
            </div>)}
        </Show>
      </Show>
    </AppShell>);
}
type Provider = { key: string; id: string; name: string; protocol: "saml" | "oidc" };
export function LoginPage() {
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const next = () => safeNext(firstSearchValue(searchParams.next), "");
  const [email, setEmail] = createSignal(firstSearchValue(searchParams.email) ?? "");
  const { busy, error, setError, run } = createRequest();
  const [providers, setProviders] = createSignal<Provider[]>([]);
  const [session, setSession] = createSignal<BrowserSessionInfo | null>(null);
  usePage("Sign in · Mattrax", () => {
    void loadSession().then((info) => { setSession(info); if (info.account && next()) navigate(next(), { replace: true }); }).catch(() => {});
  });
  const refreshProviders = async (value: string) => {
    if (!looksLikeEmail(value)) { setProviders([]); return; }
    try {
      const data = await apiRequest<{ providers: Provider[] }>(`/auth/sso/providers?email=${encodeURIComponent(value.trim())}`);
      setProviders(data.providers);
    } catch { setProviders([]); }
  };
  const continueWithEmail = async (event: SubmitEvent) => {
    event.preventDefault();
    const value = email().trim();
    if (!looksLikeEmail(value)) { setError("Enter the email address for your account."); return; }
    await run("Could not send a sign-in code.", async () => {
      const response = await apiRequest<{ login_id: string; expires_at: string }>("/auth/email/start", { method: "POST", body: { email: value } });
      const params = new URLSearchParams({ login_id: response.login_id, email: value });
      if (next()) params.set("next", next());
      navigate(`/login/code?${params.toString()}`);
    });
  };
  const signInWithPasskey = async () => {
    const value = email().trim();
    if (!looksLikeEmail(value)) { setError("Enter the email address for your account first."); return; }
    await run("Passkey sign-in failed.", async () => { await passkeyLogin(value); navigate(next() || "/passkey", { replace: true }); });
  };
  const signOut = async () => {
    try {
      await apiRequest("/auth/session", { method: "DELETE" });
      setSession((current) => (current ? { ...current, account: null, expires_at: null } : current));
    } catch { location.reload(); }
  };
  return (<AppShell title="Sign in to Mattrax" subtitle="Enter your work email to continue.">
      <Show when={!session()?.account} fallback={
        <div class="space-y-4 text-center">
          <p class="text-sm text-muted-foreground">You are signed in as <strong class="text-foreground">{session()?.account?.email}</strong>.</p>
          <Show when={next()}><Button size="lg" class="w-full" onClick={() => navigate(next())}>Continue</Button></Show>
          <Button size="lg" variant="outline" class="w-full" onClick={() => void signOut()}>Sign out</Button>
        </div>
      }>
        <form onSubmit={continueWithEmail} class="space-y-4" novalidate aria-labelledby="auth-heading">
          <div class="space-y-1.5">
            <label for="email" class="text-sm font-medium text-muted-foreground">Work email</label>
            <Input id="email" name="email" type="email" required autofocus autocomplete="username webauthn" autocapitalize="none" spellcheck={false} placeholder="you@company.com" value={email()} aria-invalid={error() ? "true" : "false"} aria-describedby={error() ? "login-email-error" : undefined} onInput={(event) => { setEmail(event.currentTarget.value); setError(null); }} onBlur={(event) => void refreshProviders(event.currentTarget.value)} class="h-10" />
          </div>
          <Show when={providers().length > 0}>
            <div class="space-y-2">
              <p class="text-xs font-medium uppercase tracking-wide text-subtle-foreground">Single sign-on</p>
              <div class="space-y-2">
                {providers().map((provider) => (
                  <a href={`/auth/sso/${encodeURIComponent(provider.key)}/start?next=${encodeURIComponent(next() || "/")}`} class="flex h-10 w-full items-center justify-center rounded-md border border-border bg-background px-4 text-sm font-medium text-foreground transition-colors hover:bg-accent">
                    Continue with {provider.name}
                  </a>))}
              </div>
            </div>
          </Show>
          <Show when={error()}>
            {(message) => <p id="login-email-error" role="alert" aria-atomic="true" class="page-enter text-sm text-destructive">{message()}</p>}
          </Show>
          <Button type="submit" size="lg" class="w-full" disabled={busy()}>Continue with email</Button>
          <Button type="button" size="lg" variant="outline" class="w-full" disabled={busy() || !looksLikeEmail(email())} onClick={() => void signInWithPasskey()}>
            Sign in with a passkey
          </Button>
        </form>
        <p class="mt-6 text-center text-xs text-subtle-foreground">Need help signing in? Contact your IT administrator.</p>
      </Show>
    </AppShell>);
}
export function LoginCodePage() {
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
  const clearCooldown = () => { clearInterval(timer); timer = undefined; };
  const startCooldown = () => {
    clearCooldown(); setCooldown(30);
    timer = setInterval(() => { setCooldown((value) => { if (value <= 1) { clearCooldown(); return 0; } return value - 1; }); }, 1000);
  };
  onCleanup(clearCooldown);
  usePage("Check your email · Mattrax", () => {
    void loadSession().catch(() => {});
    codeInput?.focus(); startCooldown();
  });
  const resend = async () => {
    if (cooldown() > 0 || !email()) return;
    setBusy(true);
    try {
      const response = await apiRequest<{ login_id: string }>("/auth/email/start", { method: "POST", body: { email: email() } });
      setLoginId(response.login_id); setCode(""); setExpired(false); setError(null);
      setNotice("A new verification code has been sent."); startCooldown(); codeInput?.focus();
    } catch (err) { setError(errorMessage(err, "Could not resend the code.")); }
    finally { setBusy(false); }
  };
  const expire = () => { setExpired(true); setError("That code has expired. Request a new code."); };
  const submit = async (event: SubmitEvent) => {
    event.preventDefault(); setNotice(null);
    if (expired()) { setError("That code has expired. Request a new code."); return; }
    if (!/^\d{6}$/.test(code())) { setError("Enter the six-digit code from the email."); return; }
    if (!loginId()) { setError("This sign-in session is missing. Go back and request a new code."); return; }
    setBusy(true);
    try {
      await apiRequest("/auth/email/verify", { method: "POST", body: { login_id: loginId(), code: code() } });
      navigate(next() || "/passkey", { replace: true });
    } catch (err) {
      const problem = (err as { problem?: { code?: string; attempts_left?: number } }).problem;
      if (problem?.code === "wrong-code") {
        const left = problem.attempts_left ?? 0;
        if (left <= 0) expire();
        else setError(`That code is invalid or has expired. ${left} ${left === 1 ? "attempt" : "attempts"} left.`);
      } else if (problem?.code === "login-gone") expire();
      else setError(errorMessage(err, "Could not verify the code."));
    } finally { setBusy(false); }
  };
  return (
    <AppShell title="Check your email" subtitle={`Enter the six-digit code we sent to ${email() || "your email address"}.`}>
      <form onSubmit={(event) => void submit(event)} class="space-y-4" novalidate aria-labelledby="auth-heading">
        <div class="space-y-1.5">
          <EmailCodeField value={code()} onInput={(value) => { setCode(value); if (error()) setError(null); }} invalid={error() !== null} describedBy={error() ? "verification-code-error" : undefined} inputRef={(input) => (codeInput = input)} />
          <div class="flex items-center justify-end">
            <Button type="button" variant="link" size="xs" onClick={() => void resend()} disabled={cooldown() > 0 || busy()}>
              {cooldown() > 0 ? `Resend code in ${cooldown()}s` : "Resend code"}
            </Button>
          </div>
        </div>
        <Show when={error()}>
          {(message) => <p id="verification-code-error" role="alert" aria-atomic="true" class="page-enter text-sm text-destructive">{message()}</p>}
        </Show>
        <Show when={notice()}>
          {(message) => <p role="status" class="page-enter text-sm text-success">{message()}</p>}
        </Show>
        <Button type="submit" size="lg" class="w-full" disabled={busy()}>Verify code</Button>
      </form>
      <p class="mt-6 text-center text-xs text-subtle-foreground">
        Wrong email?{" "}
        <a href={`/login${next() ? `?next=${encodeURIComponent(next())}` : ""}`} class="font-medium text-foreground underline underline-offset-2">Back to sign in</a>
      </p>
    </AppShell>);
}
export function PasskeyPage() {
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const next = () => safeNext(firstSearchValue(searchParams.next), "/");
  const [message, setMessage] = createSignal<string | null>(null);
  const { busy, error, run } = createRequest();
  usePage("Add a passkey · Mattrax", () => {
    void loadSession().then((info) => { if (!info.account) navigate("/login", { replace: true }); }).catch(() => navigate("/login", { replace: true }));
  });
  const register = async () => {
    await run("Could not add a passkey.", async () => { await passkeyRegister(); setMessage("Passkey added."); });
  };
  return (<AppShell title="Add a passkey" subtitle="Sign in faster next time with a passkey on this device.">
      <div class="space-y-4">
        <Show when={message()}><p role="status" class="text-center text-sm text-success">{message()}</p></Show>
        <Show when={error()}><p role="alert" class="text-center text-sm text-destructive">{error()}</p></Show>
        <Button size="lg" class="w-full" disabled={busy()} onClick={() => void register()}>Add a passkey</Button>
        <Button size="lg" variant="outline" class="w-full" onClick={() => navigate(next(), { replace: true })}>Skip for now</Button>
      </div>
    </AppShell>);
}
type EnrollmentContext = {
  tenant_id: string; tenant_name: string; platform: "android" | "apple"; mode: "device_owner" | "work_profile";
  key_fingerprint: string; expires_at: string; signed_in: Account; assigned_user_email: string | null;
};
function Detail(props: { label: string; children: string | null | undefined }) {
  return (<div class="flex justify-between gap-4">
      <dt class="text-muted-foreground">{props.label}</dt>
      <dd class="text-foreground">{props.children}</dd>
    </div>);
}
export function EnrollPage() {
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
    void (async () => { await loadSession().catch(() => {});
      try {
        const info = await apiRequest<EnrollmentContext>(`/enroll/${encodeURIComponent(sessionId())}/context`);
        setContext(info);
      } catch (err) {
        if ((err as { status?: number }).status === 401) { navigate(loginUrl(), { replace: true }); return; }
        setError(errorMessage(err, "This enrollment request could not be loaded."));
      }
    })();
  });
  return (<AppShell title="Approve device enrollment" subtitle="Only approve a device you started enrolling.">
      <Show when={context()} fallback={
        <Show when={error()} fallback={<p class="text-center text-sm text-subtle-foreground">Loading…</p>}>
          <p role="alert" class="text-center text-sm text-destructive">{error()}</p>
        </Show>
      }>
        {(info) => (<div class="space-y-5">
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
          </div>)}
      </Show>
    </AppShell>);
}
const ERRORS = {
  invalid_request: {
    title: "This sign-in request isn't valid", message: "The request is missing information, has expired, or has already been used. Return to sign in and try again.", },
  expired: { title: "This request has expired", message: "Sign-in and approval requests are short-lived. Start again to continue." }, session_expired: { title: "Your session has expired", message: "Sign in again to continue where you left off." },
  signed_out: { title: "You've been signed out", message: "You have been signed out of this browser. Sign in again to continue." }, not_found: { title: "Page not found", message: "This page doesn't exist or was moved. Head back to sign in." }, } as const;
type ErrorReason = keyof typeof ERRORS;
const isErrorReason = (value: string | undefined): value is ErrorReason => value !== undefined && value in ERRORS;
export function ErrorPageContent(props: { reason: ErrorReason }) {
  const copy = () => ERRORS[props.reason];
  return (<ErrorScreen title={copy().title} message={copy().message}>
      <Button as="a" href="/login" size="lg" class="w-full">Back to sign in</Button>
    </ErrorScreen>);
}
export function ErrorPage() {
  const [searchParams] = useSearchParams();
  const reason = () => {
    const value = firstSearchValue(searchParams.reason);
    return isErrorReason(value) ? value : "invalid_request";
  };
  usePage("Sign-in error · Mattrax");
  return <ErrorPageContent reason={reason()} />;
}
export function NotFoundPage() {
  usePage("Page not found · Mattrax");
  return <ErrorPageContent reason="not_found" />;
}