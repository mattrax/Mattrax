import { Alert, Button, Card, CardContent, CardDescription, CardHeader, CardTitle, Field, Input, Label, TriangleAlert } from "@mattrax/ui";
import { Meta, Title } from "@solidjs/meta";
import { createSignal, onSettled, Show } from "solid-js";
import SurfaceEdges from "~/components/surface-edges";
import { AUTH_SESSION_PATH, AUTH_START_PATH, AUTH_VERIFY_PATH, servicesNextPath } from "~/services/paths";

/** POST JSON to a Services endpoint; throws the server's message on failure. */
async function post<T>(path: string, body: unknown): Promise<T> {
  const response = await fetch(path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  const data = (await response.json().catch(() => null)) as (T & { message?: string }) | null;
  if (!response.ok) throw new Error(data?.message ?? "Something went wrong. Try again.");
  return data as T;
}

/**
 * Sign in to a Mattrax Services account with a code sent by email. Rendered
 * on demand, never prerendered.
 */
export default function ServicesLoginPage() {
  const [email, setEmail] = createSignal("");
  const [code, setCode] = createSignal("");
  const [loginId, setLoginId] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);

  const next = () => servicesNextPath(new URLSearchParams(window.location.search).get("next"), window.location.origin);

  onSettled(() => {
    // Already signed in: skip the form.
    void fetch(AUTH_SESSION_PATH).then((response) => {
      if (response.ok) window.location.replace(next());
    });
  });

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (error_) {
      setError(error_ instanceof Error ? error_.message : "Something went wrong. Try again.");
    } finally {
      setBusy(false);
    }
  };

  const sendCode = (event: SubmitEvent) => {
    event.preventDefault();
    void run(async () => {
      const result = await post<{ login_id: string }>(AUTH_START_PATH, { email: email() });
      setCode("");
      setLoginId(result.login_id);
    });
  };

  const verify = (event: SubmitEvent) => {
    event.preventDefault();
    void run(async () => {
      await post(AUTH_VERIFY_PATH, { login_id: loginId(), code: code() });
      window.location.assign(next());
    });
  };

  return (
    <>
      <Title>Sign in — Mattrax Services</Title>
      <Meta name="robots" content="noindex, nofollow" />
      <Meta name="referrer" content="no-referrer" />

      <SurfaceEdges />
      <div class="shell page-enter flex justify-center py-14 sm:py-20">
        <div class="w-full max-w-md space-y-4 text-foreground">
          <div class="mb-8 text-center">
            <h1 class="text-2xl font-semibold">Sign in to Mattrax Services</h1>
            <p class="mt-1 text-sm text-subtle-foreground">Link self-hosted tenants and manage their billing.</p>
          </div>

          <Card>
            <Show
              when={loginId()}
              fallback={
                <>
                  <CardHeader>
                    <CardTitle>Email</CardTitle>
                    <CardDescription>We will email you a sign-in code.</CardDescription>
                  </CardHeader>
                  <CardContent>
                    <form class="space-y-4" onSubmit={sendCode}>
                      <Field>
                        <Label for="email">Email address</Label>
                        <Input
                          id="email"
                          type="email"
                          autocomplete="email"
                          required
                          value={email()}
                          onInput={(event) => setEmail(event.currentTarget.value)}
                        />
                      </Field>
                      <Button type="submit" class="w-full" pending={busy()} disabled={busy() || !email()}>
                        Send code
                      </Button>
                    </form>
                  </CardContent>
                </>
              }
            >
              <CardHeader>
                <CardTitle>Check your email</CardTitle>
                <CardDescription>
                  If {email()} can receive email, a code is on its way. It expires in 10 minutes.
                </CardDescription>
              </CardHeader>
              <CardContent>
                <form class="space-y-4" onSubmit={verify}>
                  <Field>
                    <Label for="code">8-digit code</Label>
                    <Input
                      id="code"
                      inputmode="numeric"
                      autocomplete="one-time-code"
                      pattern="[0-9 ]*"
                      maxlength={9}
                      required
                      value={code()}
                      onInput={(event) => setCode(event.currentTarget.value)}
                    />
                  </Field>
                  <Button type="submit" class="w-full" pending={busy()} disabled={busy() || !code()}>
                    Sign in
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    class="w-full"
                    disabled={busy()}
                    onClick={() => {
                      setLoginId(null);
                      setError(null);
                    }}
                  >
                    Use a different email
                  </Button>
                </form>
              </CardContent>
            </Show>
          </Card>

          <Show when={error()}>
            {(message) => (
              <Alert tone="destructive" icon={<TriangleAlert />} title="Could not sign in">
                {message()}
              </Alert>
            )}
          </Show>
        </div>
      </div>
    </>
  );
}