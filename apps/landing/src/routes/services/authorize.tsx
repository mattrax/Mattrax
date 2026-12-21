import { Alert, Button, Card, CardContent, CardDescription, CardHeader, CardTitle, Field, Input, Label, LoadingState, TriangleAlert } from "@mattrax/ui";
import { Meta, Title } from "@solidjs/meta";
import { createSignal, onSettled, Show } from "solid-js";
import SurfaceEdges from "~/components/surface-edges";
import { errorMessage, formatDate, redirectToLogin, ServicesError, servicesFetch } from "~/services/client";
import { ACCOUNT_PAGE_PATH, AUTH_SESSION_PATH, TENANT_LINKS_PATH } from "~/services/paths";

interface LinkSummary {
  readonly link_id: string;
  readonly tenant_name: string;
  readonly server_origin: string;
  readonly fingerprint: string;
  readonly expires_at: number;
  readonly approved: boolean;
}

const FREE_DAYS = 30;

/**
 * Where an admin approves linking a self-hosted tenant, from the URL that
 * `mttx services link` opens. Approving sends them to Stripe Checkout.
 * Rendered on demand, never prerendered.
 */
export default function ServicesAuthorizePage() {
  const [summary, setSummary] = createSignal<LinkSummary | null>(null);
  const [missing, setMissing] = createSignal(false);
  const [code, setCode] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [denied, setDenied] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const linkId = () => window.location.pathname.split("/").pop() ?? "";

  onSettled(() => {
    void (async () => {
      const session = await fetch(AUTH_SESSION_PATH);
      if (session.status === 401) return redirectToLogin();
      try {
        setSummary(await servicesFetch<LinkSummary>(`${TENANT_LINKS_PATH}/${encodeURIComponent(linkId())}/summary`));
      } catch (error_) {
        if (error_ instanceof ServicesError && error_.status === 404) setMissing(true);
        else setError(errorMessage(error_));
      }
    })();
  });

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (error_) {
      if (error_ instanceof ServicesError && error_.code === "link_not_found") setMissing(true);
      else setError(errorMessage(error_));
    } finally {
      setBusy(false);
    }
  };

  const approve = (event?: SubmitEvent) => {
    event?.preventDefault();
    void run(async () => {
      const body = summary()?.approved ? {} : { user_code: code() };
      const result = await servicesFetch<{ checkout_url: string }>(`${TENANT_LINKS_PATH}/${encodeURIComponent(linkId())}/approve`, {
        method: "POST",
        body,
      });
      window.location.assign(result.checkout_url);
    });
  };

  const deny = () =>
    void run(async () => {
      const body = summary()?.approved ? {} : { user_code: code() };
      await servicesFetch(`${TENANT_LINKS_PATH}/${encodeURIComponent(linkId())}/deny`, { method: "POST", body });
      setDenied(true);
    });

  const freeUntil = () => formatDate(Math.floor(Date.now() / 1000) + FREE_DAYS * 24 * 60 * 60);

  return (
    <>
      <Title>Link a tenant — Mattrax Services</Title>
      <Meta name="robots" content="noindex, nofollow" />
      <Meta name="referrer" content="no-referrer" />

      <SurfaceEdges />
      <div class="shell page-enter flex justify-center py-14 sm:py-20">
        <div class="w-full max-w-md space-y-4 text-foreground">
          <div class="mb-8 text-center">
            <h1 class="text-2xl font-semibold">Link a tenant to Mattrax Services</h1>
            <p class="mt-1 text-sm text-subtle-foreground">APNs certificate signing and email for your self-hosted server.</p>
          </div>

          <Show
            when={!missing()}
            fallback={
              <Card>
                <CardHeader>
                  <CardTitle>This link is no longer valid</CardTitle>
                  <CardDescription>
                    It was denied, has expired or is already linked. Run <code>mttx services link</code> again to start over.
                  </CardDescription>
                </CardHeader>
                <CardContent>
                  <Button as="a" href={ACCOUNT_PAGE_PATH} variant="outline" class="w-full">
                    Go to your account
                  </Button>
                </CardContent>
              </Card>
            }
          >
            <Show
              when={summary()}
              fallback={<Show when={!error()}>{<LoadingState label="Loading the tenant" />}</Show>}
            >
              {(link) => (
                <Show
                  when={!denied()}
                  fallback={
                    <Card>
                      <CardHeader>
                        <CardTitle>Denied</CardTitle>
                        <CardDescription>{link().tenant_name} was not linked. You can close this page.</CardDescription>
                      </CardHeader>
                    </Card>
                  }
                >
                  <Card>
                    <CardHeader>
                      <CardTitle>{link().tenant_name}</CardTitle>
                      <CardDescription>Check these match what mttx showed you.</CardDescription>
                    </CardHeader>
                    <CardContent class="space-y-4">
                      <dl class="space-y-2 text-sm">
                        <div>
                          <dt class="text-xs text-muted-foreground">Server</dt>
                          <dd class="break-all">{link().server_origin}</dd>
                        </div>
                        <div>
                          <dt class="text-xs text-muted-foreground">Key fingerprint</dt>
                          <dd class="font-mono text-xs break-all">{link().fingerprint}</dd>
                        </div>
                      </dl>
                      <p class="text-sm text-muted-foreground">
                        $10 per month for this tenant, free until {freeUntil()}. Stripe asks for a payment method next.
                      </p>
                      <form class="space-y-4" onSubmit={approve}>
                        <Show when={!link().approved}>
                          <Field>
                            <Label for="code">Code shown by mttx</Label>
                            <Input
                              id="code"
                              autocomplete="off"
                              autocapitalize="characters"
                              spellcheck={false}
                              maxlength={12}
                              required
                              value={code()}
                              onInput={(event) => setCode(event.currentTarget.value)}
                            />
                          </Field>
                        </Show>
                        <Button type="submit" class="w-full" pending={busy()} disabled={busy() || (!link().approved && !code())}>
                          {link().approved ? "Continue to payment details" : "Approve"}
                        </Button>
                        <Button
                          type="button"
                          variant="ghost"
                          class="w-full"
                          disabled={busy() || (!link().approved && !code())}
                          onClick={deny}
                        >
                          Deny
                        </Button>
                      </form>
                    </CardContent>
                  </Card>
                </Show>
              )}
            </Show>
          </Show>

          <Show when={error()}>
            {(message) => (
              <Alert tone="destructive" icon={<TriangleAlert />} title="Could not link the tenant">
                {message()}
              </Alert>
            )}
          </Show>
        </div>
      </div>
    </>
  );
}