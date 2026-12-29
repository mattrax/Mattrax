import { Button } from "@mattrax/ui";
import { createSignal, For, onSettled, Show } from "solid-js";
import { useParams } from "@solidjs/router";
import AuthCard from "~/components/auth-card";
import { ErrorText, errorMessage } from "~/components/layout";
import { getAuthProviders, signInForm } from "~/lib/api/api";
import type { SignInProvider, TenantBranding } from "~/lib/api/api";

export default function TenantLoginPage() {
  const params = useParams<{ tenant: string }>();
  const [providers, setProviders] = createSignal<SignInProvider[] | undefined>(undefined);
  const [branding, setBranding] = createSignal<TenantBranding | null>(null);
  const [error, setError] = createSignal<unknown>(null);

  onSettled(() => {
    document.title = "Sign in · Mattrax";
    getAuthProviders({ query: { tenant: params.tenant } }).then((response) => {
      setProviders(response.providers);
      setBranding(response.tenant);
    }, setError);
  });

  return (
    <AuthCard
      title="Sign in"
      subtitle="Choose how your organisation signs you in."
      branding={branding()}
    >
      <div class="space-y-3">
        <ErrorText error={error()} />
        <Show when={error() === null && providers()?.length === 0}>
          <p class="text-sm text-muted-foreground">
            This organisation has no sign-in options for this server.
          </p>
        </Show>
        <Show when={error()}>
          <p class="text-xs text-muted-foreground">{errorMessage(error())}</p>
        </Show>
        <For each={providers() ?? []}>
          {(provider) => (
            <Button
              size="lg"
              class="w-full"
              onClick={() =>
                signInForm({
                  provider: provider.id,
                  tenant: params.tenant,
                  return_to: `/t/${params.tenant}`,
                })
              }
            >
              Sign in with {provider.name}
            </Button>
          )}
        </For>
      </div>
    </AuthCard>
  );
}
