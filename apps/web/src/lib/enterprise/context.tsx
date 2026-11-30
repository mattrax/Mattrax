import { createContext, useContext } from "solid-js";
import type { JSX } from "@solidjs/web";
import type {
  Enterprise,
  EnterpriseClientOverrides,
  EnterpriseClients,
} from "./clients";
import { composeEnterprise, createEnterpriseClients } from "./clients";
import type { EnterpriseQueries } from "./queries";
import { createEnterpriseQueries } from "./queries";

/**
 * The injection boundary for the enterprise client. Components resolve their
 * domain through this context, so a test or an embedded widget can replace one
 * domain client and keep the rest of the live implementation.
 */
export type EnterpriseServices = {
  readonly clients: EnterpriseClients;
  readonly api: Enterprise;
  readonly queries: EnterpriseQueries;
};

export const createEnterpriseServices = (
  overrides: EnterpriseClientOverrides = {},
): EnterpriseServices => {
  const clients = createEnterpriseClients(overrides);
  const api = composeEnterprise(clients);

  return { clients, api, queries: createEnterpriseQueries(api) };
};

export const defaultEnterpriseServices = createEnterpriseServices();

export const EnterpriseProvider = createContext<EnterpriseServices>(defaultEnterpriseServices);

/** The whole facade, for compatibility code that cannot take a narrower seam. */
export const useEnterprise = (): EnterpriseServices => useContext(EnterpriseProvider);

/** One domain client, which is the preferred dependency for new code. */
export const useEnterpriseClient = <K extends keyof EnterpriseClients>(
  domain: K,
): EnterpriseClients[K] => useEnterprise().clients[domain];

export type EnterpriseProviderProps = {
  readonly value?: EnterpriseServices;
  readonly overrides?: EnterpriseClientOverrides;
  readonly children?: JSX.Element;
};
