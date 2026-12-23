import { EmptyState, LoadingState } from "@mattrax/ui";
import { useNavigate } from "@solidjs/router";
import { createSignal, onSettled, Show } from "solid-js";
import { AuthShell, ServicesHead } from "~/components/services";
import { refreshSession } from "~/services/auth-client";
import { listMemberships, redirectToLogin } from "~/services/client";
import { orgPagePath } from "~/services/paths";

/** Sends a signed-in person to their active organisation, or their personal one. */
export default function ServicesIndexPage() {
  const navigate = useNavigate();
  const [failure, setFailure] = createSignal<string | null>(null);

  onSettled(() => {
    void (async () => {
      const state = await refreshSession();
      if (state.status === "signedOut") return redirectToLogin();
      const activeOrganizationId = state.status === "signedIn" ? state.activeOrganizationId : null;
      try {
        const memberships = await listMemberships();
        const target =
          memberships.find((membership) => membership.organization.id === activeOrganizationId) ??
          memberships.find((membership) => membership.role === "owner") ??
          memberships[0];
        if (!target) {
          setFailure("You are not a member of any organisation yet.");
          return;
        }
        navigate(orgPagePath(target.organization.id), { replace: true });
      } catch {
        setFailure("We could not load your organisations. Reload the page to try again.");
      }
    })();
  });

  return (
    <>
      <ServicesHead title="Organisations" />
      <Show
        when={!failure()}
        fallback={
          <AuthShell title="No organisation">
            <EmptyState title={failure() ?? ""} />
          </AuthShell>
        }
      >
        <div class="flex min-h-svh items-center justify-center bg-background">
          <LoadingState label="Opening your organisation" />
        </div>
      </Show>
    </>
  );
}