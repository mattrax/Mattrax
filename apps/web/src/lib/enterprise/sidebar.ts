import type { SidebarPreference } from "@mattrax/enterprise-domain/client";
import type { RouteParam } from "./transport";
import { endpoint, required } from "./transport";

/** The signed-in member's personal sidebar layout for one tenant. */
export const createSidebarClient = () => ({
  getSidebarPreference: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.getSidebarPreference({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  saveSidebarPreference: (tenantId: RouteParam, payload: SidebarPreference) =>
    endpoint((api) =>
      api.saveSidebarPreference({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
});
