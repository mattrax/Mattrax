import { useNavigate } from "@solidjs/router";
import { Button } from "@mattrax/ui";
import { onSettled, Show } from "solid-js";
import { EmptyState } from "~/components/layout";
import DashboardShell from "~/components/dashboard-shell";
import { homeTarget, readLastTenant } from "~/lib/session/tenants";
import { shell } from "~/lib/ui/shell";

/** The signed-in root: goes to the last tenant, else the first one, else creation when every account may create, else an empty state. */
function targetFor() {
  const current = shell();
  if (!current) return undefined;
  return homeTarget({
    tenants: current.tenants,
    lastTenant: readLastTenant(),
    autoCreate: current.tenantCreation.any_account,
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
        action={
          shell()?.tenantCreation.services ? (
            <Button as="a" size="sm" href="/new">
              Create tenant
            </Button>
          ) : undefined
        }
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
