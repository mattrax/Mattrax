import { createSignal } from "solid-js";
import { getAuthProviders, getSession, health, isStatus, listTenants } from "~/lib/api/api";
import type {
  ServicesHealth,
  SessionInfo,
  SignInProvider,
  TenantCreation,
  TenantEntry,
} from "~/lib/api/api";
import { MATTRAX_PROVIDER, servicesUrl } from "~/lib/creation/creation";
import { installTheme } from "~/lib/ui/theme";

export type Shell = {
  session: SessionInfo;
  tenants: TenantEntry[];
  services: ServicesHealth;
  tenantCreation: TenantCreation;
  mattrax: SignInProvider | null;
  servicesUrl: string | null;
};

/** undefined: not loaded yet. null: signed out. */
export const [shell, setShell] = createSignal<Shell | null | undefined>(undefined);

export async function loadShell(): Promise<Shell | null> {
  try {
    const [session, tenants, status, providers] = await Promise.all([
      getSession(),
      listTenants().then((list) => list.items),
      health(),
      getAuthProviders(),
    ]);
    const mattrax =
      providers.providers.find((provider) => provider.id === MATTRAX_PROVIDER) ?? null;
    const next: Shell = {
      session,
      tenants,
      services: status.services,
      tenantCreation: status.tenant_creation,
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
