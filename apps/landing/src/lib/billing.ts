import { authClient } from "~/services/auth-client";

/** Billing is one subscription per organisation, referenced by the organisation's ID. */
export const billingReference = (org: string) => ({ referenceId: org, customerType: "organization" as const });

export async function listSubscriptions(org: string) {
  const { data, error } = await authClient.subscription.list({ query: billingReference(org) });
  if (error) throw new Error(error.message ?? "Could not load billing. Try again.");
  return data ?? [];
}

/** The subscription that counts for the organisation: live, or still in its free period. */
export const liveSubscription = <T extends { status: string }>(subscriptions: readonly T[]) =>
  subscriptions.find((subscription) => ["active", "trialing", "past_due"].includes(subscription.status));
