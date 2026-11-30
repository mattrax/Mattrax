import { useParams } from "@solidjs/router";
import { queryOptions, useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { isServer } from "@solidjs/web";
import { createMemo, createSignal, For, Show } from "solid-js";
import { Option, Schema } from "effect";
import { ErrorText, Field, Panel } from "~/components/mdm/common";
import { Button, Input, LoadingState } from "@mattrax/ui";
import { ChevronDown } from "~/components/ui/app-icons";
import { DEPLOYMENT_ID, SERVER_VERSION } from "~/lib/deployment";
import { isCloudDeployment } from "~/lib/deployment-config-store";
import { resolveTenantId } from "~/lib/tenant";
import {
  deploymentUpdateToneClass,
  describeDeploymentUpdate,
  loadDeploymentUpdate,
} from "~/lib/deployment-update";

/**
 * Settings → About: what this deployment is running and what it ships.
 *
 * The build id comes from the same constant every asset URL is keyed by, so it
 * matches what `GET /version` reports for this tab. The server version is the
 * API's package version, read over the same `/api` proxy the rest of the
 * dashboard uses. The open-source inventory stays collapsed until it is
 * expanded; `apps/web/scripts/generate-licences.ts` writes
 * `public/licenses.json` on every build, and the notices are a static asset so
 * the settings bundle never carries them.
 */

const ServerVersion = Schema.Struct({ version: Schema.String });

const loadServerVersion = async (): Promise<string> => {
  const response = await fetch("/api/version", { headers: { accept: "application/json" } });

  if (!response.ok) throw new Error(`Server version is unavailable (${response.status})`);

  const decoded = Option.getOrUndefined(
    Schema.decodeUnknownOption(ServerVersion)(await response.json()),
  );

  if (!decoded) throw new Error("Server version has an unexpected shape");

  return decoded.version;
};

const serverVersionQueryOptions = () =>
  queryOptions({
    queryKey: ["server-version"] as const,
    queryFn: loadServerVersion,
    // The build stamp is in the first frame; the API is a confirmation, not a
    // reason to show "Checking…" or to fetch before hydration.
    initialData: SERVER_VERSION,
    // The build stamp paints the first frame, but the API is authoritative
    // (it can receive a runtime version override). Treat the seed as stale so
    // the client confirms it immediately instead of never fetching.
    initialDataUpdatedAt: 0,
    staleTime: Number.POSITIVE_INFINITY,
    enabled: !isServer,
    retry: false,
  });

const deploymentUpdateQueryOptions = (tenantId: string) =>
  queryOptions({
    queryKey: ["deployment-update", tenantId] as const,
    queryFn: () => loadDeploymentUpdate(tenantId, false),
    // Hosted deployments do not own the image, so the block is not rendered and
    // the request is never made there. The server already decided this.
    enabled: !isServer && !isCloudDeployment() && tenantId.length > 0,
    staleTime: 5 * 60 * 1_000,
    retry: false,
  });

const LicencePackage = Schema.Struct({
  name: Schema.String,
  version: Schema.String,
  license: Schema.String,
  repository: Schema.optional(Schema.String),
  text: Schema.optional(Schema.String),
});

const LicenceBundle = Schema.Struct({
  packages: Schema.Array(LicencePackage),
  texts: Schema.Record(Schema.String, Schema.String),
});

type LicencePackage = typeof LicencePackage.Type;

type LicenceBundle = typeof LicenceBundle.Type;

const loadLicences = async (): Promise<LicenceBundle> => {
  const response = await fetch("/licenses.json", { headers: { accept: "application/json" } });

  if (!response.ok) throw new Error(`Licence inventory is unavailable (${response.status})`);

  const decoded = Option.getOrUndefined(
    Schema.decodeUnknownOption(LicenceBundle)(await response.json()),
  );

  if (!decoded) throw new Error("Licence inventory has an unexpected shape");

  return decoded;
};

const licenceSummary = (packages: ReadonlyArray<LicencePackage>, limit = 6): string => {
  const counts = new Map<string, number>();

  for (const entry of packages) counts.set(entry.license, (counts.get(entry.license) ?? 0) + 1);

  const sorted = [...counts.entries()].sort(
    (left, right) => right[1] - left[1] || left[0].localeCompare(right[0]),
  );

  const shown = sorted
    .slice(0, limit)
    .map(([license, count]) => `${license} (${count})`)
    .join(", ");

  const remaining = sorted.length - limit;

  return remaining > 0 ? `${shown}, +${remaining} more` : shown;
};

type LicenceInventoryState =
  | { status: "idle" }
  | { status: "loading" }
  | { status: "ready"; bundle: LicenceBundle }
  | { status: "error"; error: unknown };

export default function AboutSettingsPage() {
  const params = useParams();
  const queryClient = useQueryClient();
  const [noticesOpen, setNoticesOpen] = createSignal(false);
  const serverVersion = useQuery(serverVersionQueryOptions);
  const tenantId = () => resolveTenantId(params.tenantId) ?? params.tenantId ?? "";
  const deploymentUpdate = useQuery(() => deploymentUpdateQueryOptions(tenantId()));
  const checkForUpdates = useMutation(() => ({
    mutationFn: () => loadDeploymentUpdate(tenantId(), true),
    onSuccess: (result) => {
      queryClient.setQueryData(["deployment-update", tenantId()], result);
    },
    meta: { inlineError: true },
  }));
  const [licences, setLicences] = createSignal<LicenceInventoryState>({ status: "idle" });

  const [query, setQuery] = createSignal("");

  /**
   * Load the inventory on the first expand, not on page mount. A disabled
   * TanStack query at the page root would park its pending-idle read on a
   * promise and hold the settings pane inside its Loading boundary forever.
   */
  const setNotices = (open: boolean) => {
    setNoticesOpen(open);

    const state = licences();

    if (!open || state.status === "loading" || state.status === "ready") return;

    setLicences({ status: "loading" });
    void loadLicences()
      .then((bundle) => setLicences({ status: "ready", bundle }))
      .catch((error: unknown) => setLicences({ status: "error", error }));
  };

  const bundle = () => {
    const state = licences();

    return state.status === "ready" ? state.bundle : undefined;
  };

  const licenceError = () => {
    const state = licences();

    return state.status === "error" ? state.error : undefined;
  };

  const packages = () => bundle()?.packages ?? [];

  const filtered = createMemo(() => {
    const needle = query().trim().toLowerCase();

    if (!needle) return packages();

    return packages().filter(
      (entry) =>
        entry.name.toLowerCase().includes(needle) || entry.license.toLowerCase().includes(needle),
    );
  });

  const textFor = (entry: LicencePackage): string | undefined => {
    const texts = bundle()?.texts;

    return entry.text && texts ? texts[entry.text] : undefined;
  };

  const update = () => deploymentUpdate.data;

  const updateView = () =>
    describeDeploymentUpdate(update(), {
      pending: checkForUpdates.isPending,
      failed: deploymentUpdate.isError || checkForUpdates.isError,
    });

  return (
    <div class="space-y-5">
      <Panel
        title="This deployment"
        description="The builds serving this tab, and where the source lives."
      >
        <dl class="divide-y divide-border">
          <div class="flex flex-wrap items-center justify-between gap-2 py-2">
            <dt class="text-xs text-muted-foreground">Mattrax build</dt>
            <dd class="font-mono text-xs text-foreground">{DEPLOYMENT_ID}</dd>
          </div>
          <div class="flex flex-wrap items-center justify-between gap-2 py-2">
            <dt class="text-xs text-muted-foreground">Mattrax Server version</dt>
            <dd class="font-mono text-xs text-foreground">
              <Show
                when={deploymentUpdate.data?.current ?? serverVersion.data}
                fallback={
                  <span class="text-muted-foreground">
                    {serverVersion.isError ? "Unavailable" : "Checking…"}
                  </span>
                }
              >
                {(version) => version()}
              </Show>
            </dd>
          </div>
          <Show when={!isCloudDeployment()}>
            <div class="flex flex-wrap items-center justify-between gap-2 py-2">
              <dt class="text-xs text-muted-foreground">Latest version</dt>
              <dd class="font-mono text-xs text-foreground">
                <Show
                  when={update()?.latest}
                  fallback={
                    <span class="text-muted-foreground">
                      {deploymentUpdate.isLoading ? "Checking…" : "Unknown"}
                    </span>
                  }
                >
                  {(latest) => latest()}
                </Show>
              </dd>
            </div>
          </Show>
        </dl>

        <Show when={!isCloudDeployment()}>
          <div class="mt-4 border-t border-border pt-4">
            <div class="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
              <div class="min-w-0">
                <p class="text-xs font-medium text-foreground">Server updates</p>
                <p
                  class={`mt-0.5 text-xs ${deploymentUpdateToneClass(updateView().tone)}`}
                  role="status"
                  aria-live="polite"
                >
                  {updateView().label}
                </p>
                <Show when={update()?.updateAvailable === true && update()?.notesUrl}>
                  {(notesUrl) => (
                    <a
                      class="mt-1 inline-block text-xs text-muted-foreground underline underline-offset-2 hover:text-foreground"
                      href={notesUrl()}
                      target="_blank"
                      rel="noreferrer"
                    >
                      Release notes
                    </a>
                  )}
                </Show>
              </div>
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={checkForUpdates.isPending || tenantId().length === 0}
                aria-busy={checkForUpdates.isPending ? "true" : undefined}
                onClick={() => checkForUpdates.mutate()}
              >
                {checkForUpdates.isPending ? "Checking…" : "Check for updates"}
              </Button>
            </div>
            <ErrorText error={checkForUpdates.error ?? deploymentUpdate.error} />
          </div>
        </Show>

        <div class="mt-3">
          <Button
            as="a"
            href="https://github.com/oscartbeaumont/mattraxe"
            target="_blank"
            rel="noreferrer"
            variant="outline"
            size="sm"
          >
            View source on GitHub
          </Button>
        </div>
      </Panel>

      <Panel
        title="Legal notices"
        description="Licences and notices for the third-party software Mattrax ships. Hidden until opened; the inventory is generated from the production dependency graph on every build."
      >
        <details
          class="group"
          open={noticesOpen()}
          onToggle={(event) => setNotices(event.currentTarget.open)}
        >
          <summary class="flex cursor-pointer list-none items-center gap-2 rounded-xs text-xs font-medium text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring [&::-webkit-details-marker]:hidden">
            <span class="disclosure-chevron inline-flex text-muted-foreground">
              <ChevronDown class="size-3.5 shrink-0" />
            </span>
            {noticesOpen() ? "Hide" : "Show"} open-source licences
          </summary>

          <div class="mt-4">
            <Show when={licenceError()}>{(error) => <ErrorText error={error()} />}</Show>

            <Show
              when={bundle()}
              fallback={<LoadingState label="Loading licence inventory…" size={16} />}
            >
              {(bundle) => (
                <div class="space-y-4">
                  <p class="text-xs text-muted-foreground">
                    {bundle().packages.length} packages · {Object.keys(bundle().texts).length}{" "}
                    licence texts · {licenceSummary(bundle().packages)}
                  </p>

                  <div class="max-w-sm">
                    <Field label="Filter packages">
                      <Input
                        type="search"
                        placeholder="Package name or licence"
                        value={query()}
                        onInput={(event) => setQuery(event.currentTarget.value)}
                      />
                    </Field>
                  </div>

                  <ul class="divide-y divide-border border-y border-border">
                    <For each={filtered()}>
                      {(entry) => {
                        const text = () => textFor(entry);

                        return (
                          <li>
                            <details class="group py-2">
                              <summary class="flex cursor-pointer list-none items-center gap-2 rounded-xs text-xs outline-none focus-visible:ring-2 focus-visible:ring-ring [&::-webkit-details-marker]:hidden">
                                <span class="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2 gap-y-1">
                                  <span class="font-medium text-foreground">{entry.name}</span>
                                  <span class="text-muted-foreground transition-colors duration-150 ease-swift group-hover:text-foreground">
                                    {entry.version}
                                  </span>
                                  <span class="rounded-full border border-border px-2 py-px text-xs uppercase tracking-wide text-muted-foreground">
                                    {entry.license}
                                  </span>
                                </span>
                                <span class="disclosure-chevron inline-flex text-muted-foreground">
                                  <ChevronDown class="size-3.5 shrink-0" />
                                </span>
                              </summary>
                              <div class="mt-2 space-y-2 pb-2 pl-1">
                                <Show when={entry.repository}>
                                  {(repository) => (
                                    <a
                                      class="text-xs text-muted-foreground underline underline-offset-2 hover:text-foreground"
                                      href={repository()}
                                      rel="noreferrer"
                                      target="_blank"
                                    >
                                      {repository()}
                                    </a>
                                  )}
                                </Show>
                                <Show
                                  when={text()}
                                  fallback={
                                    <p class="text-xs text-muted-foreground">
                                      No licence file was bundled with this package. Its declared
                                      licence is {entry.license}.
                                    </p>
                                  }
                                >
                                  {(content) => (
                                    <pre class="max-h-80 overflow-auto whitespace-pre-wrap rounded-md border border-border bg-hover/40 p-3 text-xs leading-relaxed text-muted-foreground">
                                      {content()}
                                    </pre>
                                  )}
                                </Show>
                              </div>
                            </details>
                          </li>
                        );
                      }}
                    </For>
                  </ul>

                  <Show when={filtered().length === 0}>
                    <p class="text-xs text-muted-foreground">No package matches that filter.</p>
                  </Show>
                </div>
              )}
            </Show>
          </div>
        </details>
      </Panel>
    </div>
  );
}
