import { servicesFetch } from "~/services/client";
import { tenantBillingPath } from "~/services/paths";

export async function openTenantBilling(server: string, tenant: string) {
  const session = await servicesFetch<{ kind: "checkout" | "portal"; url: string }>(tenantBillingPath(server, tenant), { method: "POST" });
  window.location.assign(session.url);
}
