import { useParams } from "@solidjs/router";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { useNavigate } from "~/lib/navigation";
import { useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { Show } from "solid-js";
import { Page, PageHeader, Panel } from "~/components/mdm/common";
import { ScriptEditor } from "~/components/mdm/script-editor";
import type { ScriptDraftValues } from "~/components/mdm/script-editor";
import { toast } from "~/components/toast";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import { preloadPageWithPermissions } from "~/lib/route-preload";
import { AccessDenied, useCan } from "~/lib/permissions";
import { queryClient } from "~/lib/query-client";

export const route = {
  preload: (args: RoutePreloadFuncArgs) => {
    const { tenantId } = args.params;

    return preloadPageWithPermissions(args, [
      {
        permission: "scripts.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.scripts(tenantId)),
      },
    ]);
  },
};

export default function NewScriptPage() {
  const params = useParams();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { can } = useCan();
  const scripts = useQuery(() => enterpriseQueries.scripts(params.tenantId));

  const create = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (values: ScriptDraftValues) =>
      enterprise.createScript(params.tenantId, {
        ...values,
        description: values.description || null,
        environment: values.environment.filter((entry) => entry.name.trim()),
      }),
    onSuccess: async ({ id }) => {
      // The list is refreshed in the background; navigating first avoids a
      // pending form while the new detail route loads.
      navigate(`/t/${params.tenantId}/scripts/${id}`);
      void qc.invalidateQueries({ queryKey: enterpriseKeys.scripts(params.tenantId) });
      toast.success("Script created", {
        description: "Assign it to devices or groups to deliver it.",
      });
    },
  }));

  return (
    <Show when={can("scripts.write")} fallback={<AccessDenied />}>
      <Page>
        <PageHeader
          title="New script"
          description="Scripts execute arbitrary code on managed devices. Editing one later requires a fresh confirmation."
        />
        <Show when={scripts.data && !scripts.data.enabled}>
          <Panel title="Scripts are disabled">
            <p class="text-xs text-muted-foreground">
              Enable scripts on the Scripts page before creating one.
            </p>
          </Panel>
        </Show>
        <Panel title="Script">
          <ScriptEditor
            submitLabel="Create script"
            saving={create.isPending}
            error={create.error}
            disabled={scripts.data?.enabled === false}
            onSubmit={(values) => create.mutate(values)}
            onCancel={() => navigate(`/t/${params.tenantId}/scripts`)}
          />
        </Panel>
      </Page>
    </Show>
  );
}
