import { useParams } from "@solidjs/router";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { useNavigate } from "~/lib/navigation";
import { useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, Show } from "solid-js";
import { Page, PageHeader, Panel } from "~/components/mdm/common";
import { ScriptEditor } from "~/components/mdm/script-editor";
import type { ScriptDraftValues } from "~/components/mdm/script-editor";
import { toast } from "~/components/toast";
import { enterprise, enterpriseKeys, enterpriseQueries } from "~/lib/enterprise";
import { errorMessage, raisedFailure } from "~/lib/errors";
import { preloadPageWithPermissions } from "~/lib/route-preload";
import { AccessDenied, useCan } from "~/lib/permissions";
import { queryClient } from "~/lib/query-client";
import { ScopeTagSelect } from "~/components/scope-tags/scope-tag-select";

export const route = {
  preload: (args: RoutePreloadFuncArgs) => {
    const { tenantId } = args.params;

    return preloadPageWithPermissions(args, [
      {
        permission: "scripts.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.scripts(tenantId)),
      },
      {
        permission: "scope_tags.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.scopeTags(tenantId)),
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
  const [scopeTags, setScopeTags] = createSignal<Array<string>>([]);

  const create = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (values: ScriptDraftValues) =>
      enterprise.createScript(params.tenantId, {
        ...values,
        description: values.description || null,
        environment: values.environment.filter((entry) => entry.name.trim()),
      }),
    onSuccess: async ({ id }) => {
      // Tagging is a second request. If it fails, keep the created resource
      // and let the detail page's tag editor retry rather than leaving the
      // form ready to create a duplicate on the next click.
      if (scopeTags().length > 0) {
        try {
          await enterprise.setScopeTagAssignments(params.tenantId, {
            resourceType: "script",
            resourceIds: [id],
            tagIds: scopeTags(),
          });
        } catch (error) {
          // The resource exists, so keep it. Say that tagging failed instead
          // of silently creating a tenant-wide resource.
          toast.warning("Script created without scope tags", {
            description: errorMessage(
              raisedFailure(error),
              "Could not apply the selected scope tags. Set them from the script page.",
            ),
          });
        }
      }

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
          <div class="mb-5">
            <ScopeTagSelect
              tenantId={params.tenantId!}
              value={scopeTags()}
              onChange={setScopeTags}
            />
          </div>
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
