import { Alert, Button, LoadingState, TriangleAlert } from "@mattrax/ui";
import { useParams } from "@solidjs/router";
import { createSignal, Show } from "solid-js";
import { AuthShell, ServicesHead } from "~/components/services";
import { RequireSession } from "~/components/services/shell";
import { createAction } from "~/lib/actions";
import { createLoader } from "~/lib/loader";
import { authClient, authError, bumpMemberships, refreshSession, session } from "~/services/auth-client";
import { errorMessage } from "~/services/client";
import { orgPagePath } from "~/services/paths";

type Invitation = { id: string; organizationId: string; organizationName: string; email: string; role: string; status: string };

/** Accept or decline an invitation, as the invited, verified email address. */
export default function InvitationPage() {
  const params = useParams<{ id: string }>();
  const invitation = createLoader(
    () => params.id,
    async (id): Promise<Invitation> => {
      const { data, error } = await authClient.organization.getInvitation({ query: { id } });
      if (error) throw authError(error);
      return data;
    },
  );
  const { busy, error, run } = createAction();
  const [declined, setDeclined] = createSignal(false);

  const signedInEmail = () => {
    const state = session();
    return state.status === "signedIn" ? state.user.email : "";
  };
  const summary = () => {
    const current = invitation.data();
    return current ? `Join ${current.organizationName} as ${current.role}.` : undefined;
  };
  const forThisAddress = () => {
    const current = invitation.data();
    return current !== undefined && current.email.toLowerCase() === signedInEmail().toLowerCase();
  };

  const accept = () =>
    run("accept", async () => {
      const current = invitation.data();
      if (!current) return;
      const { error: failure } = await authClient.organization.acceptInvitation({ invitationId: params.id });
      if (failure) throw authError(failure);
      await authClient.organization.setActive({ organizationId: current.organizationId });
      await refreshSession();
      bumpMemberships();
      window.location.assign(orgPagePath(current.organizationId));
    });

  const decline = () =>
    run("decline", async () => {
      const { error: failure } = await authClient.organization.rejectInvitation({ invitationId: params.id });
      if (failure) throw authError(failure);
      setDeclined(true);
    });

  const signOut = async () => {
    await authClient.signOut();
    window.location.replace(`/services/login?next=${encodeURIComponent(window.location.pathname)}`);
  };

  return (
    <>
      <ServicesHead title="Invitation" />
      <RequireSession>
        <AuthShell
          title={declined() ? "Invitation declined" : "Organisation invitation"}
          description={
            declined() ? "You are not a member of that organisation." : summary()
          }
        >
          <Show when={!declined()} fallback={<Button as="a" href="/services" variant="outline" size="lg" class="h-10 w-full">Go to your organisations</Button>}>
            <Show
              when={invitation.data()}
              fallback={
                <Show when={invitation.error()} fallback={<LoadingState label="Loading the invitation" />}>
                  <Alert tone="destructive" icon={<TriangleAlert />} title="This invitation can't be used">
                    {errorMessage(invitation.error())} It may have expired, been cancelled or already been accepted.
                  </Alert>
                </Show>
              }
            >
              {(current) => (
                <div class="space-y-4">
                  <Show
                    when={current().status === "pending"}
                    fallback={<p class="text-center text-sm text-muted-foreground">This invitation is {current().status}.</p>}
                  >
                    <Show
                      when={forThisAddress()}
                      fallback={
                        <Alert tone="warning" icon={<TriangleAlert />} title="Wrong account">
                          This invitation is for {current().email}. You are signed in as {signedInEmail()}. Sign out and sign in with the invited
                          address.
                        </Alert>
                      }
                    >
                      <div class="flex gap-2">
                        <Button type="button" variant="outline" size="lg" class="h-10 flex-1" pending={busy() === "decline"} disabled={busy() !== null} onClick={() => void decline()}>
                          Decline
                        </Button>
                        <Button type="button" size="lg" class="h-10 flex-1" pending={busy() === "accept"} disabled={busy() !== null} onClick={() => void accept()}>
                          Accept
                        </Button>
                      </div>
                    </Show>
                  </Show>
                  <Show when={error()}>
                    {(message) => (
                      <p role="alert" class="text-center text-sm text-destructive">
                        {message()}
                      </p>
                    )}
                  </Show>
                  <Show when={!forThisAddress()}>
                    <Button type="button" variant="ghost" size="sm" class="w-full" onClick={() => void signOut()}>
                      Sign out
                    </Button>
                  </Show>
                </div>
              )}
            </Show>
          </Show>
        </AuthShell>
      </RequireSession>
    </>
  );
}