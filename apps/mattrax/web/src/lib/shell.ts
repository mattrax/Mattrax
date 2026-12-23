import { createSignal } from "solid-js";
import { api, isStatus } from "~/lib/api";
import type { ServicesMode, Session, TenantSummary } from "~/lib/api";
import { installTheme } from "~/lib/theme";

export type Shell = {
  session: Session;
  tenants: TenantSummary[];
  services: ServicesMode;
};

/** undefined: not loaded yet. null: signed out. */
export const [shell, setShell] = createSignal<Shell | null | undefined>(undefined);

export async function loadShell(): Promise<Shell | null> {
  try {
    const [session, tenants, health] = await Promise.all([
      api.session(),
      api.tenants(),
      api.health(),
    ]);
    const next: Shell = { session, tenants, services: health.services };
    installTheme(session.subject);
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
