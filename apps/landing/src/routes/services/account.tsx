import { Button, Card, CardContent, CardDescription, CardHeader, CardTitle, LoadingState } from "@mattrax/ui";
import { Meta, Title } from "@solidjs/meta";
import { createSignal, onSettled, Show } from "solid-js";
import SurfaceEdges from "~/components/surface-edges";
import { ACCOUNT_PAGE_PATH, ACCOUNT_PATH, AUTH_LOGOUT_PATH, LOGIN_PAGE_PATH } from "~/services/paths";

interface Account {
  readonly id: string;
  readonly email: string;
}

const loginUrl = () => `${LOGIN_PAGE_PATH}?next=${encodeURIComponent(ACCOUNT_PAGE_PATH)}`;

/** The signed-in Services account. Rendered on demand, never prerendered. */
export default function ServicesAccountPage() {
  const [account, setAccount] = createSignal<Account | null>(null);
  const [failed, setFailed] = createSignal(false);
  const [busy, setBusy] = createSignal(false);

  onSettled(() => {
    void fetch(ACCOUNT_PATH)
      .then(async (response) => {
        if (response.status === 401) return window.location.replace(loginUrl());
        if (!response.ok) throw new Error(String(response.status));
        setAccount((await response.json()) as Account);
      })
      .catch(() => setFailed(true));
  });

  const logout = async () => {
    setBusy(true);
    try {
      await fetch(AUTH_LOGOUT_PATH, { method: "POST" });
    } finally {
      window.location.replace(LOGIN_PAGE_PATH);
    }
  };

  return (
    <>
      <Title>Account — Mattrax Services</Title>
      <Meta name="robots" content="noindex, nofollow" />
      <Meta name="referrer" content="no-referrer" />

      <SurfaceEdges />
      <div class="shell page-enter flex justify-center py-14 sm:py-20">
        <div class="w-full max-w-md space-y-4 text-foreground">
          <div class="mb-8 text-center">
            <h1 class="text-2xl font-semibold">Mattrax Services</h1>
          </div>

          <Show
            when={account()}
            fallback={
              <Show when={failed()} fallback={<LoadingState label="Loading your account" />}>
                <p role="alert" class="text-center text-sm text-destructive">
                  Could not load your account. Reload the page to try again.
                </p>
              </Show>
            }
          >
            {(current) => (
              <Card>
                <CardHeader>
                  <CardTitle>Account</CardTitle>
                  <CardDescription>Signed in as {current().email}</CardDescription>
                </CardHeader>
                <CardContent>
                  <Button type="button" variant="outline" class="w-full" pending={busy()} disabled={busy()} onClick={logout}>
                    Sign out
                  </Button>
                </CardContent>
              </Card>
            )}
          </Show>
        </div>
      </div>
    </>
  );
}