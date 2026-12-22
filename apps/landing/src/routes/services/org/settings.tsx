import { Button, Field, Input, Label, LoadingState } from "@mattrax/ui";
import { useNavigate, useParams } from "@solidjs/router";
import { createSignal, Show } from "solid-js";
import { ErrorAlert, Section, ServicesHead } from "~/components/services";
import { ServicesShell } from "~/components/services/shell";
import { liveSubscription, listSubscriptions } from "~/lib/billing";
import { createAction } from "~/lib/actions";
import { createLoader } from "~/lib/loader";
import { createMemberships, membershipFor } from "~/lib/memberships";
import { authClient, authError, bumpMemberships, refreshSession } from "~/services/auth-client";
import { errorMessage, listLinks } from "~/services/client";

async function loadState(org: string) {
  const [links, subscriptions] = await Promise.all([listLinks(org), listSubscriptions(org)]);
  return { links: links.links, live: liveSubscription(subscriptions) !== undefined };
}

/** Rename, leave, and (owners only) delete the organisation. */
export default function SettingsPage() {
  const params = useParams<{ org: string }>();
  const navigate = useNavigate();
  const memberships = createMemberships();
  const state = createLoader(
    () => params.org,
    (org) => loadState(org),
  );
  const current = () => membershipFor(memberships.data(), params.org);
  const [name, setName] = createSignal<string | null>(null);
  const { busy, error, run } = createAction();

  const rename = () =>
    run("name", async () => {
      const value = (name() ?? "").trim();
      const { error: failure } = await authClient.organization.update({ organizationId: params.org, data: { name: value } });
      if (failure) throw authError(failure);
      setName(null);
      bumpMemberships();
      memberships.reload();
    });

  const leave = () => {
    if (!window.confirm(`Leave ${current()?.organization.name ?? "this organisation"}? You will lose access to its servers.`)) return;
    void run("leave", async () => {
      const { error: failure } = await authClient.organization.leave({ organizationId: params.org });
      if (failure) throw authError(failure);
      bumpMemberships();
      await refreshSession();
      navigate("/services", { replace: true });
    });
  };

  const remove = () => {
    if (!window.confirm(`Delete ${current()?.organization.name ?? "this organisation"}? This cannot be undone.`)) return;
    void run("delete", async () => {
      const { error: failure } = await authClient.organization.delete({ organizationId: params.org });
      if (failure) throw authError(failure);
      bumpMemberships();
      await refreshSession();
      navigate("/services", { replace: true });
    });
  };

  const deleteBlocked = () => {
    const loaded = state.data();
    if (!loaded) return "Checking the organisation's servers and billing.";
    if (loaded.links.length > 0) return "Remove every linked server first. Revoke self-hosted servers, and hosted servers end when their tenant is purged.";
    if (loaded.live) return "Cancel the subscription in billing first.";
    return null;
  };

  return (
    <>
      <ServicesHead title="Settings" />
      <ServicesShell page="Settings" org={params.org} title="Settings" description="Name, membership and deletion of this organisation.">
        <ErrorAlert title="Something went wrong" message={error()} />
        <Show when={current()} fallback={<LoadingState label="Loading the organisation" />}>
          {(membership) => (
            <>
              <Section
                title="Name"
                footer={
                  <Button type="button" size="sm" pending={busy() === "name"} disabled={busy() !== null || !(name() ?? "").trim() || name() === membership().organization.name} onClick={() => void rename()}>
                    Save
                  </Button>
                }
              >
                <Field>
                  <Label for="organisation-name-setting">Organisation name</Label>
                  <Input
                    id="organisation-name-setting"
                    value={name() ?? membership().organization.name}
                    disabled={membership().role === "member"}
                    onInput={(event) => setName(event.currentTarget.value)}
                  />
                </Field>
              </Section>

              <Section
                title="Leave organisation"
                description="You lose access to its servers and members. Owners must transfer ownership before leaving."
                footer={
                  <Button type="button" variant="outline" size="sm" pending={busy() === "leave"} disabled={busy() !== null || membership().role === "owner"} onClick={leave}>
                    Leave organisation
                  </Button>
                }
                footerNote={membership().role === "owner" ? "Transfer ownership to another member first." : undefined}
              />

              <Show when={membership().role === "owner"}>
                <Section
                  danger
                  title="Delete organisation"
                  description="Deletes the organisation, its members and its invitations."
                  footerNote={deleteBlocked() ?? "This cannot be undone."}
                  footer={
                    <Button
                      type="button"
                      variant="destructive"
                      size="sm"
                      pending={busy() === "delete"}
                      disabled={busy() !== null || deleteBlocked() !== null}
                      onClick={remove}
                    >
                      Delete organisation
                    </Button>
                  }
                />
              </Show>
            </>
          )}
        </Show>
        <Show when={state.error()}>
          {(cause) => <ErrorAlert title="Could not check the organisation" message={errorMessage(cause())} />}
        </Show>
      </ServicesShell>
    </>
  );
}