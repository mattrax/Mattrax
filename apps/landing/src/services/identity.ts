import { Effect } from "effect";
import { sendInvitationEmail, sendSignInCodeEmail } from "./email";
import { LinkStore } from "./link-store";
import { ServicesConfig } from "./platform";
import type { AppServices } from "./runtime";

export const sendSignInCode = (email: string, code: string) => sendSignInCodeEmail(email, code) satisfies Effect.Effect<void, never, AppServices>;

export const notifyInvitation = (data: {
  readonly email: string;
  readonly invitation: { readonly id: string };
  readonly inviter: { readonly user: { readonly name: string } };
  readonly organization: { readonly name: string };
}) =>
  Effect.gen(function* () {
    const config = yield* ServicesConfig;
    yield* sendInvitationEmail(data.email, {
      organization: data.organization.name,
      inviter: data.inviter.user.name,
      url: `${config.publicUrl}/services/invitations/${data.invitation.id}`,
    });
  }).pipe(Effect.orDie) satisfies Effect.Effect<void, never, AppServices>;

export const assertOrganizationDeletable = (organizationId: string) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const active = yield* links.activeLinksOf(organizationId);
    return active.length > 0 ? "Remove or revoke its servers before deleting this organisation." : null;
  }) satisfies Effect.Effect<string | null, never, AppServices>;
