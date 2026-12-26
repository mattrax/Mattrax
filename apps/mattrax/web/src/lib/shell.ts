import { createSignal } from "solid-js";
import { api, isStatus } from "~/lib/api";
import type {
  ProviderOption,
  ServicesHealth,
  Session,
  TenantCreation,
  TenantSummary,
} from "~/lib/api";
import { MATTRAX_PROVIDER, servicesUrl } from "~/lib/creation";
import { installTheme } from "~/lib/theme";

export type Shell = {
  session: Session;
  tenants: TenantSummary[];
  services: ServicesHealth;
  tenantCreation: TenantCreation;
  mattrax: ProviderOption | null;
  servicesUrl: string | null;
};

/** undefined: not loaded yet. null: signed out. */
export const [shell, setShell] = createSignal<Shell | null | undefined>(undefined);

export async function loadShell(): Promise<Shell | null> {
  try {
    const [session, tenants, health, providers] = await Promise.all([
      api.session(),
      api.tenants(),
      api.health(),
      api.providers(),
    ]);
    const mattrax =
      providers.providers.find((provider) => provider.id === MATTRAX_PROVIDER) ?? null;
    const next: Shell = {
      session,
      tenants,
      services: health.services,
      tenantCreation: health.tenant_creation,
      mattrax,
      servicesUrl: servicesUrl(mattrax),
    };
    installTheme(session.actor.subject);
    setShell(next);
    return next;
  } catch (error) {
    if (isStatus(error, 401)) {
      setShell(null);
      return null;
    }
    throw error;
  }
}
