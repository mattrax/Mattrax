import { membershipsRevision, session } from "~/services/auth-client";
import { listMemberships } from "~/services/client";
import type { Membership } from "~/services/client";
import { createLoader } from "./loader";

/** The signed-in person's organisations and roles. Reloads after changes; empty while signed out. */
export function createMemberships() {
  return createLoader(
    () => (session().status === "signedIn" ? membershipsRevision() : -1),
    (revision) => (revision < 0 ? Promise.resolve<Membership[]>([]) : listMemberships()),
  );
}

export const membershipFor = (memberships: readonly Membership[] | undefined, org: string | undefined) =>
  org ? memberships?.find((membership) => membership.organization.id === org) : undefined;
