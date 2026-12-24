import { authClient, authError } from "~/services/auth-client";

export const tenantReference = (server: string, tenant: string) => `${server}/${tenant}`;

export async function startCheckout(referenceId: string, returnUrl: string) {
  const { data, error } = await authClient.subscription.upgrade({ plan: "services", referenceId, successUrl: returnUrl, cancelUrl: returnUrl });
  if (error) throw authError(error);
  if (data?.url) window.location.assign(data.url);
}

export async function openBillingPortal(referenceId: string, returnUrl: string) {
  const { data, error } = await authClient.subscription.billingPortal({ referenceId, returnUrl });
  if (error) throw authError(error);
  if (data?.url) window.location.assign(data.url);
}

export const isLiveSubscription = (status: string | undefined) => status !== undefined && ["active", "trialing", "past_due"].includes(status);
