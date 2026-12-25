import { servicesFetch } from "~/services/client";
import { LIVE_SUBSCRIPTION_STATUSES } from "~/services/constants";
import { tenantBillingPath } from "~/services/paths";

export const isLiveSubscription = (status: string | null) => status !== null && LIVE_SUBSCRIPTION_STATUSES.includes(status);

export async function openTenantBilling(server: string, tenant: string) {
  const session = await servicesFetch<{ kind: "checkout" | "portal"; url: string }>(tenantBillingPath(server, tenant), { method: "POST" });
  window.location.assign(session.url);
}
