import { Alert, Button, Check, TriangleAlert } from "@mattrax/ui";
import { useSearchParams } from "@solidjs/router";
import { For, Show } from "solid-js";
import { AuthShell, ErrorAlert, ServerIdentity, ServicesHead } from "~/components/services";
import { RequireSession } from "~/components/services/shell";
import { createAction } from "~/lib/actions";
import { hostOf, isServerOrigin, MATTRAX_CLOUD_ORIGIN, originOf } from "~/site/server-origin";
import { authClient, authError } from "~/services/auth/auth-client";

const text = (value: unknown) => (typeof value === "string" ? value : Array.isArray(value) && typeof value[0] === "string" ? value[0] : "");

const scopeLabels: Record<string, string> = {
  openid: "Confirm who you are",
  email: "Your email address",
  profile: "Your name",
  offline_access: "Stay signed in on this server",
};

/**
 * Mattrax SSO consent: a server, identified by its key and labelled by the
 * origin its redirect URI is on, asks to sign its administrators in with the
 * Mattrax Services account. Names of tenants from the server
 * are never shown, because a self-hosted origin is unverified. Rendered on
 * demand, never prerendered.
 */
export default function ConsentPage() {
  const [search] = useSearchParams();
  const serverKey = () => text(search.client_id);
  const origin = () => originOf(text(search.redirect_uri));
  const valid = () => isServerOrigin(origin()) && /^sha256:[0-9a-f]{64}$/.test(serverKey());
  const cloud = () => origin() === MATTRAX_CLOUD_ORIGIN;
  const scopes = () => text(search.scope).split(" ").filter(Boolean);
  const { busy, error, run } = createAction();

  const decide = (accept: boolean) =>
    run(accept ? "allow" : "deny", async () => {
      const { data, error: failure } = await authClient.oauth2.consent({ accept, oauth_query: window.location.search });
      if (failure) throw authError(failure);
      if (data?.url) window.location.assign(data.url);
    });

  return (
    <>
      <ServicesHead title="Allow sign-in" />
      <RequireSession>
        <AuthShell
          wide
          title={cloud() ? "Sign in to Mattrax Cloud" : "Allow a Mattrax server to sign you in"}
          description="Your Mattrax Services account is used to sign in to the server below."
        >
          <div class="space-y-5">
            <ErrorAlert title="Something went wrong" message={error()} />
            <Show
              when={valid()}
              fallback={
                <Alert tone="destructive" icon={<TriangleAlert />} title="This request is not valid">
                  The server did not send a valid address. Deny the request and start again from the server.
                </Alert>
              }
            >
              <ServerIdentity hosted={cloud()} title={hostOf(origin())} detail={origin()} serverKey={serverKey()} />
              <Show when={scopes().length > 0}>
                <div class="space-y-2">
                  <h2 class="text-xs font-medium text-subtle-foreground">It will be able to</h2>
                  <ul class="space-y-2">
                    <For each={scopes()}>
                      {(scope) => (
                        <li class="flex items-center gap-2 text-sm text-muted-foreground">
                          <Check class="size-3.5 text-success" />
                          {scopeLabels[scope] ?? scope}
                        </li>
                      )}
                    </For>
                  </ul>
                </div>
              </Show>
              <p class="text-xs leading-5 text-subtle-foreground">
                Allowing sign-in shares your name and email with this server. You'll be asked again only if the server changes what it asks for.
              </p>
            </Show>
            <div class="grid gap-2 sm:grid-cols-2">
              <Button type="button" variant="outline" size="lg" class="h-10" pending={busy() === "deny"} disabled={busy() !== null} onClick={() => void decide(false)}>
                Deny
              </Button>
              <Button type="button" size="lg" class="h-10" pending={busy() === "allow"} disabled={busy() !== null || !valid()} onClick={() => void decide(true)}>
                Allow
              </Button>
            </div>
          </div>
        </AuthShell>
      </RequireSession>
    </>
  );
}