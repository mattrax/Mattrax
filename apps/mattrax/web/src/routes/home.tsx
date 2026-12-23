import { useNavigate } from "@solidjs/router";
import { onSettled, Show } from "solid-js";
import { EmptyState } from "~/components/layout";
import DashboardShell from "~/components/dashboard-shell";
import { homeTarget, readLastTenant } from "~/lib/tenants";
import { shell } from "~/lib/shell";

/** The signed-in root: goes to the last tenant, else the first one, else creation, else an empty state. */
function targetFor() {
  const current = shell();
  if (!current) return undefined;
  return homeTarget({
    tenants: current.tenants,
    lastTenant: readLastTenant(),
    canCreateTenants: current.session.can_create_tenants,
  });
}

function HomeRedirect() {
  const navigate = useNavigate();

  onSettled(() => {
    const target = targetFor();
    if (target) navigate(target, { replace: true });
  });

  return (
    <Show when={targetFor() === null}>
      <EmptyState
        title="You don't have access to any tenants yet"
        description="Ask an administrator of your organisation to give you access, then sign in again."
      />
    </Show>
  );
}

export default function HomePage() {
  return (
    <DashboardShell page="Home">
      <HomeRedirect />
    </DashboardShell>
  );
}
