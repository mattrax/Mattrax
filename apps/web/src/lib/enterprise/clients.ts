import { createAccountClient } from "./account";
import { createAccessClient } from "./access";
import { createApplicationsClient } from "./applications";
import { createBillingClient } from "./billing";
import { createDashboardsClient } from "./dashboards";
import { createDevicesClient } from "./devices";
import { createDirectoryClient } from "./directory";
import { createEnrollmentClient } from "./enrollment";
import { createGroupsClient } from "./groups";
import { createPoliciesClient } from "./policies";
import { createSearchClient } from "./search";
import { createSecurityClient } from "./security";
import { createSidebarClient } from "./sidebar";
import { createSoftwareClient } from "./software";
import { createTenantsClient } from "./tenants";
import { createSelfServiceClient } from "./self-service";
import { createWebhooksClient } from "./webhooks";

/**
 * The domain clients are separate objects so a consumer can import one domain
 * and a test can replace that domain without fabricating the other thirteen.
 * Every client shares the transport module for headers, step-up and retries.
 */
const clientFactories = {
  account: createAccountClient,
  tenants: createTenantsClient,
  search: createSearchClient,
  sidebar: createSidebarClient,
  dashboards: createDashboardsClient,
  devices: createDevicesClient,
  groups: createGroupsClient,
  policies: createPoliciesClient,
  software: createSoftwareClient,
  security: createSecurityClient,
  directory: createDirectoryClient,
  applications: createApplicationsClient,
  enrollment: createEnrollmentClient,
  access: createAccessClient,
  webhooks: createWebhooksClient,
  billing: createBillingClient,
  selfService: createSelfServiceClient,
} as const;

export type EnterpriseClients = {
  readonly [K in keyof typeof clientFactories]: ReturnType<(typeof clientFactories)[K]>;
};

/** Replace any subset of any domain; untouched methods keep the live client. */
export type EnterpriseClientOverrides = {
  readonly [K in keyof EnterpriseClients]?: Partial<EnterpriseClients[K]>;
};

/**
 * Merge a partial override without letting an explicit undefined erase a live
 * method: callers often spread optional fields into an override.
 */
const merge = <T extends object>(base: T, override?: Partial<T>): T => {
  const merged = { ...base };

  for (const [key, value] of Object.entries(override ?? {}))
    if (value !== undefined) Object.assign(merged, { [key]: value });

  return merged;
};

export const createEnterpriseClients = (
  overrides: EnterpriseClientOverrides = {},
): EnterpriseClients => ({
  account: merge(createAccountClient(), overrides.account),
  tenants: merge(createTenantsClient(), overrides.tenants),
  search: merge(createSearchClient(), overrides.search),
  sidebar: merge(createSidebarClient(), overrides.sidebar),
  dashboards: merge(createDashboardsClient(), overrides.dashboards),
  devices: merge(createDevicesClient(), overrides.devices),
  groups: merge(createGroupsClient(), overrides.groups),
  policies: merge(createPoliciesClient(), overrides.policies),
  software: merge(createSoftwareClient(), overrides.software),
  security: merge(createSecurityClient(), overrides.security),
  directory: merge(createDirectoryClient(), overrides.directory),
  applications: merge(createApplicationsClient(), overrides.applications),
  enrollment: merge(createEnrollmentClient(), overrides.enrollment),
  access: merge(createAccessClient(), overrides.access),
  webhooks: merge(createWebhooksClient(), overrides.webhooks),
  billing: merge(createBillingClient(), overrides.billing),
  selfService: merge(createSelfServiceClient(), overrides.selfService),
});

/**
 * Flatten the domains into the historical flat client. Existing callers import
 * it through the compatibility module; new code should import the domain
 * module it needs.
 */
type UnionToIntersection<U> = (U extends unknown ? (key: U) => void : never) extends (
  key: infer I,
) => void
  ? I
  : never;

/**
 * The flat facade type, expressed as an intersection of the domain clients.
 * Building it from the domains keeps method inference in query helpers rather
 * than degrading through the large spread object.
 */
export type Enterprise = UnionToIntersection<EnterpriseClients[keyof EnterpriseClients]>;

export const composeEnterprise = (clients: EnterpriseClients): Enterprise => ({
  ...clients.account,
  ...clients.tenants,
  ...clients.search,
  ...clients.sidebar,
  ...clients.dashboards,
  ...clients.devices,
  ...clients.groups,
  ...clients.policies,
  ...clients.software,
  ...clients.security,
  ...clients.directory,
  ...clients.applications,
  ...clients.enrollment,
  ...clients.access,
  ...clients.webhooks,
  ...clients.billing,
  ...clients.selfService,
});

export const defaultEnterpriseClients = createEnterpriseClients();

export const enterprise = composeEnterprise(defaultEnterpriseClients);
