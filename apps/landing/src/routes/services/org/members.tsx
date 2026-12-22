import { Badge, Button, Field, Input, Label, LoadingState, NativeSelect } from "@mattrax/ui";
import { useParams } from "@solidjs/router";
import { createSignal, For, Show } from "solid-js";
import { CommandBlock, ErrorAlert, Section, ServicesHead } from "~/components/services";
import { ServicesShell } from "~/components/services/shell";
import { createLoader } from "~/lib/loader";
import { createMemberships, membershipFor } from "~/lib/memberships";
import { authClient, authError, bumpMemberships, errorText } from "~/services/auth-client";
import { canManage } from "~/services/client";
import type { Role } from "~/services/client";

type Member = { id: string; role: string; user: { id: string; name: string; email: string } };
type Invitation = { id: string; email: string; role: string; status: string };

async function loadPeople(org: string) {
  const [full, invitations] = await Promise.all([
    authClient.organization.getFullOrganization({ query: { organizationId: org } }),
    authClient.organization.listInvitations({ query: { organizationId: org } }),
  ]);
  if (full.error) throw authError(full.error);
  if (invitations.error) throw authError(invitations.error);
  return {
    members: (full.data?.members ?? []) as Member[],
    invitations: ((invitations.data ?? []) as Invitation[]).filter((invitation) => invitation.status === "pending"),
  };
}

/** Members, their roles, and pending invitations. Owners and admins manage them. */
export default function MembersPage() {
  const params = useParams<{ org: string }>();
  const memberships = createMemberships();
  const people = createLoader(
    () => params.org,
    (org) => loadPeople(org),
  );
  const [email, setEmail] = createSignal("");
  const [inviteRole, setInviteRole] = createSignal<"member" | "admin">("member");
  const [busy, setBusy] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [notice, setNotice] = createSignal<string | null>(null);

  const myRole = () => membershipFor(memberships.data(), params.org)?.role;
  const manage = () => canManage(myRole());

  const run = async (label: string, action: () => Promise<void>, done: string) => {
    if (busy()) return;
    setBusy(label);
    setError(null);
    setNotice(null);
    try {
      await action();
      setNotice(done);
      people.reload();
    } catch (error_) {
      setError(errorText(error_));
    } finally {
      setBusy(null);
    }
  };

  const invite = (event: SubmitEvent) => {
    event.preventDefault();
    const address = email().trim();
    if (!address) return;
    void run(
      "invite",
      async () => {
        const { error: failure } = await authClient.organization.inviteMember({ email: address, role: inviteRole(), organizationId: params.org });
        if (failure) throw authError(failure);
        setEmail("");
      },
      `Invitation sent to ${address}.`,
    );
  };

  const changeRole = (member: Member, role: Role) =>
    run(
      `role-${member.id}`,
      async () => {
        const { error: failure } = await authClient.organization.updateMemberRole({ memberId: member.id, role, organizationId: params.org });
        if (failure) throw authError(failure);
      },
      `${member.user.name || member.user.email} is now ${role}.`,
    );

  const remove = (member: Member) => {
    if (!window.confirm(`Remove ${member.user.email} from this organisation?`)) return;
    void run(
      `remove-${member.id}`,
      async () => {
        const { error: failure } = await authClient.organization.removeMember({ memberIdOrEmail: member.id, organizationId: params.org });
        if (failure) throw authError(failure);
        bumpMemberships();
      },
      `${member.user.email} was removed.`,
    );
  };

  const cancel = (invitation: Invitation) =>
    run(
      `cancel-${invitation.id}`,
      async () => {
        const { error: failure } = await authClient.organization.cancelInvitation({ invitationId: invitation.id });
        if (failure) throw authError(failure);
      },
      `The invitation to ${invitation.email} was cancelled.`,
    );

  return (
    <>
      <ServicesHead title="Members" />
      <ServicesShell page="Members" org={params.org} title="Members" description="Who can see and manage this organisation and its servers.">
        <ErrorAlert title="Something went wrong" message={error()} />
        <Show when={notice()}>
          {(message) => (
            <p role="status" class="text-sm text-success">
              {message()}
            </p>
          )}
        </Show>

        <Show when={people.data()} fallback={<Show when={!people.error()}><LoadingState label="Loading members" /></Show>}>
          {(list) => (
            <>
              <Section
                title="Members"
                description="Roles reach every linked server within 5 minutes, because each server reads them from its sign-in."
              >
                <ul class="divide-y divide-border">
                  <For each={list().members}>
                    {(member) => (
                      <li class="flex flex-wrap items-center gap-3 py-3">
                        <span class="min-w-0 flex-1">
                          <span class="block truncate text-sm font-medium text-foreground">{member.user.name || member.user.email}</span>
                          <span class="block truncate text-xs text-muted-foreground">{member.user.email}</span>
                        </span>
                        <Show
                          when={manage() && member.role !== "owner"}
                          fallback={<Badge variant="outline" class="capitalize">{member.role}</Badge>}
                        >
                          <NativeSelect
                            aria-label={`Role of ${member.user.email}`}
                            value={member.role}
                            disabled={busy() !== null}
                            onChange={(event) => void changeRole(member, event.currentTarget.value as Role)}
                            class="h-8 w-32 text-xs"
                          >
                            <option value="admin">Admin</option>
                            <option value="member">Member</option>
                          </NativeSelect>
                          <Button type="button" variant="ghost" size="sm" disabled={busy() !== null} onClick={() => remove(member)}>
                            Remove
                          </Button>
                        </Show>
                        <Show when={member.role === "owner"}>
                          <Badge variant="outline" class="capitalize">Owner</Badge>
                        </Show>
                      </li>
                    )}
                  </For>
                </ul>
              </Section>

              <Show when={manage()}>
                <Section
                  title="Invite someone"
                  description="They get an email. Sign-in uses the verified address they accept with."
                  footer={
                    <Button type="submit" form="invite-form" size="sm" pending={busy() === "invite"} disabled={busy() !== null || !email().trim()}>
                      Send invitation
                    </Button>
                  }
                >
                  <form id="invite-form" class="grid gap-3 sm:grid-cols-[1fr_9rem]" onSubmit={invite} novalidate>
                    <Field>
                      <Label for="invite-email">Email</Label>
                      <Input id="invite-email" type="email" autocomplete="off" value={email()} onInput={(event) => setEmail(event.currentTarget.value)} />
                    </Field>
                    <Field>
                      <Label for="invite-role">Role</Label>
                      <NativeSelect id="invite-role" value={inviteRole()} onChange={(event) => setInviteRole(event.currentTarget.value as "member" | "admin")}>
                        <option value="member">Member</option>
                        <option value="admin">Admin</option>
                      </NativeSelect>
                    </Field>
                  </form>
                </Section>

                <Show when={list().invitations.length > 0}>
                  <Section title="Pending invitations">
                    <ul class="divide-y divide-border">
                      <For each={list().invitations}>
                        {(invitation) => (
                          <li class="flex items-center gap-3 py-3">
                            <span class="min-w-0 flex-1">
                              <span class="block truncate text-sm text-foreground">{invitation.email}</span>
                              <span class="block text-xs capitalize text-muted-foreground">{invitation.role}</span>
                            </span>
                            <Button type="button" variant="ghost" size="sm" disabled={busy() !== null} onClick={() => void cancel(invitation)}>
                              Cancel
                            </Button>
                          </li>
                        )}
                      </For>
                    </ul>
                  </Section>
                </Show>
              </Show>
            </>
          )}
        </Show>
        <Show when={people.error()}>
          <CommandBlock command="mttx services link" />
        </Show>
      </ServicesShell>
    </>
  );
}