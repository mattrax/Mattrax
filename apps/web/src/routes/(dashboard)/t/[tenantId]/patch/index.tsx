import { useParams } from "@solidjs/router";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { useQuery } from "@tanstack/solid-query";
import { For, Show } from "solid-js";
import {
  EmptyState,
  LinkButton,
  Page,
  PageHeader,
  Panel,
  QueryError,
} from "~/components/mdm/common";
import { Badge } from "@mattrax/ui";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import {
  PATCH_POLICY_ACTION_LABELS,
  PATCH_POLICY_DELIVERY_LABELS,
} from "@mattrax/enterprise-domain/client";
import { AccessDenied, useCan } from "~/lib/permissions";
import { preloadPageWithPermissions } from "~/lib/route-preload";
import { queryClient } from "~/lib/query-client";
import { routes } from "~/lib/routes";

export const route = {
  preload: (args: RoutePreloadFuncArgs) =>
    preloadPageWithPermissions(args, [
      {
        permission: "applications.read" as const,
        load: () =>
          queryClient.ensureQueryData(enterpriseQueries.patchPolicies(args.params.tenantId)),
      },
    ]),
};

const settled = <T,>(query: { readonly isSuccess: boolean; readonly data: T | undefined }) =>
  query.isSuccess ? query.data : undefined;

const percentage = (part: number, total: number) =>
  total === 0 ? 0 : Math.round((part / total) * 100);

export default function PatchManagementPage() {
  const params = useParams();
  const { can } = useCan();
  const policies = useQuery(() => enterpriseQueries.patchPolicies(params.tenantId));
  const data = () => settled(policies);

  return (
    <Show when={can("applications.read")} fallback={<AccessDenied />}>
      <Page>
        <PageHeader
          title="Patch management"
          description="Keep third-party apps at the version you choose. Compliance comes from the same installed-application inventory as the applications page."
          actions={
            <Show when={can("applications.write")}>
              <LinkButton href={routes.tenant(params.tenantId).patchPolicy("new")}>
                New patch policy
              </LinkButton>
            </Show>
          }
        />

        <Show when={policies.isError}>
          <QueryError error={policies.error} onRetry={() => void policies.refetch()} />
        </Show>

        <Show when={data()} fallback={<div class="h-32 animate-pulse rounded-xl bg-muted/40" />}>
          {(result) => (
            <Show
              when={result().policies.length > 0}
              fallback={
                <EmptyState
                  title="No patch policies yet"
                  description="Create a policy to require a minimum version for a catalogue app, choose a deferral window and see which devices are behind."
                  action={
                    <Show when={can("applications.write")}>
                      <LinkButton href={routes.tenant(params.tenantId).patchPolicy("new")}>
                        Create a patch policy
                      </LinkButton>
                    </Show>
                  }
                />
              }
            >
              <div class="space-y-3">
                <For each={result().policies}>
                  {(policy) => {
                    const counts = policy.counts;

                    return (
                      <Panel>
                        <div class="flex flex-wrap items-start justify-between gap-4">
                          <div class="min-w-0">
                            <div class="flex flex-wrap items-center gap-2">
                              <a
                                class="truncate text-sm font-semibold text-foreground hover:underline"
                                href={routes.tenant(params.tenantId).patchPolicy(policy.id)}
                              >
                                {policy.name}
                              </a>
                              <Badge variant="outline">{policy.applicationName}</Badge>
                              <Badge variant="outline">
                                {PATCH_POLICY_ACTION_LABELS[policy.action]}
                              </Badge>
                              <Badge variant="outline">
                                {PATCH_POLICY_DELIVERY_LABELS[policy.delivery]}
                              </Badge>
                              <Show when={!policy.enabled}>
                                <Badge variant="outline">Disabled</Badge>
                              </Show>
                            </div>
                            <p class="mt-1 text-xs text-muted-foreground">
                              Target {policy.effectiveTargetVersion ?? "not set"}
                              {policy.minimumVersion ? ` · minimum ${policy.minimumVersion}` : ""}
                              {counts.total > 0
                                ? ` · ${percentage(counts.compliant, counts.total)}% compliant`
                                : " · no devices in scope"}
                            </p>
                            <Show when={!policy.targetReachable}>
                              <p class="mt-1 text-xs text-warning-foreground">
                                {policy.targetReachableDetail}
                              </p>
                            </Show>
                          </div>

                          <div class="flex flex-wrap items-center gap-1.5 text-xs">
                            <Badge variant="outline">{counts.total} devices</Badge>
                            <Badge variant="outline">{counts.current} up to date</Badge>
                            <Badge variant="outline">{counts.updateAvailable} update</Badge>
                            <Badge variant="outline">{counts.belowMinimum} below min</Badge>
                            <Show when={counts.unknown + counts.notInstalled > 0}>
                              <Badge variant="outline">
                                {counts.unknown + counts.notInstalled} unknown
                              </Badge>
                            </Show>
                          </div>
                        </div>
                      </Panel>
                    );
                  }}
                </For>
              </div>
            </Show>
          )}
        </Show>
      </Page>
    </Show>
  );
}
