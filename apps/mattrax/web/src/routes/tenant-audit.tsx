import {
  Badge,
  Button,
  KeyRound,
  LoadingState,
  Server,
  Sheet,
  SheetContent,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  cn,
} from "@mattrax/ui";
import { Dynamic } from "@solidjs/web";
import { useNavigate, useParams, useSearchParams } from "@solidjs/router";
import { createEffect, createSignal, For, onSettled, Show } from "solid-js";
import AuditDetail from "~/components/audit-detail";
import AuditQueryBox from "~/components/audit-query-box";
import DashboardShell from "~/components/dashboard-shell";
import { Monitor, History } from "~/components/icons";
import { EmptyState, ErrorText, Page, PageHeader } from "~/components/layout";
import { firstSearchValue } from "~/lib/auth";
import { getTenant, isStatus, listAuditEvents } from "~/lib/api";
import type { AuditActor, AuditEvent, AuditQueryIssue, TenantView } from "~/lib/api";
import {
  actorView,
  appendTerm,
  applySuggestion,
  AUDIT_PAGE_SIZE,
  kindFamily,
  liveStatusText,
  mergeEvents,
  outcomeView,
  relativeTime,
  absoluteTime,
  failureMessage,
} from "~/lib/audit";
import type { ActorView, LiveStatus } from "~/lib/audit";
import { openAuditStream } from "~/lib/audit-stream";

type Scope = { tenant: string; q: string };

const ACTOR_ICON = { browser: Monitor, token: KeyRound, device: Server, system: History } as const;

const OUTCOME_DOT = { success: "success", failure: "destructive", denied: "warning" } as const;

function queryIssueOf(error: unknown): AuditQueryIssue | undefined {
  if (!isStatus(error, 400, "invalid-audit-query")) return undefined;
  return (error.body as { query?: AuditQueryIssue } | undefined)?.query;
}

function streamUrl(scope: Scope): string {
  const path = `/api/v1/tenants/${encodeURIComponent(scope.tenant)}/audit/stream`;
  return scope.q ? `${path}?q=${encodeURIComponent(scope.q)}` : path;
}

function ActorCell(props: { actor: AuditActor }) {
  const view = (): ActorView => actorView(props.actor);
  return (
    <div class="flex min-w-0 items-center gap-2">
      <Dynamic
        component={ACTOR_ICON[view().icon]}
        class="size-3.5 shrink-0 text-muted-foreground"
      />
      <div class="min-w-0">
        <p class="truncate font-mono text-xs text-foreground">{view().title}</p>
        <p class="truncate text-xs text-muted-foreground">{view().subtitle}</p>
      </div>
    </div>
  );
}

function AuditRow(props: { event: AuditEvent; now: number; onOpen: () => void }) {
  const family = () => kindFamily(props.event.kind);
  const outcome = () => outcomeView(props.event.outcome);
  return (
    <TableRow
      class="h-14 cursor-pointer"
      data-outcome={outcome().tone}
      onClick={() => props.onOpen()}
    >
      <TableCell class="whitespace-nowrap text-muted-foreground">
        <time datetime={props.event.at} title={absoluteTime(props.event.at)}>
          {relativeTime(props.event.at, props.now)}
        </time>
      </TableCell>
      <TableCell>
        <div class="flex items-center gap-2">
          <Badge variant={family().variant}>{family().label}</Badge>
          <span class="font-mono text-xs text-muted-foreground">{props.event.kind}</span>
        </div>
      </TableCell>
      <TableCell>
        <Badge
          variant={outcome().variant}
          dot={OUTCOME_DOT[outcome().tone]}
          title={outcome().detail ?? undefined}
        >
          {outcome().label}
        </Badge>
      </TableCell>
      <TableCell class="w-56 max-w-0 overflow-hidden">
        <ActorCell actor={props.event.actor} />
      </TableCell>
      <TableCell class="w-full max-w-0 overflow-hidden">
        <button
          type="button"
          class="block w-full truncate text-left text-foreground outline-none hover:underline focus-visible:underline"
        >
          {props.event.summary}
        </button>
      </TableCell>
    </TableRow>
  );
}

export default function TenantAuditPage() {
  const params = useParams<{ tenant: string }>();
  const navigate = useNavigate();
  const [searchParams, setSearchParams] = useSearchParams();
  const applied = () => firstSearchValue(searchParams.q)?.trim() ?? "";
  const [draft, setDraft] = createSignal(() => applied());
  const [tenant, setTenant] = createSignal<TenantView | undefined>(undefined);
  const [tenantError, setTenantError] = createSignal<unknown>(null);
  const [events, setEvents] = createSignal<AuditEvent[]>([]);
  const [cursor, setCursor] = createSignal<string | null>(null);
  const [loading, setLoading] = createSignal(false);
  const [error, setError] = createSignal<unknown>(null);
  const [selected, setSelected] = createSignal<AuditEvent | undefined>(undefined);
  const [liveOn, setLiveOn] = createSignal(false);
  const [liveStatus, setLiveStatus] = createSignal<LiveStatus>("off");
  const [stopReason, setStopReason] = createSignal<string | null>(null);
  const [now, setNow] = createSignal(Date.now());

  const canRead = () => tenant()?.permissions.includes("audit:read") ?? false;
  const issue = () => queryIssueOf(error());
  const fix = () => {
    const current = issue();
    return current ? applySuggestion(applied(), current) : undefined;
  };
  const scope = (): Scope => ({ tenant: params.tenant, q: applied() });

  let generation = 0;

  const fetchPage = (target: Scope, from?: string) =>
    listAuditEvents({
      path: { tenant: target.tenant },
      query: { q: target.q || undefined, cursor: from, limit: AUDIT_PAGE_SIZE },
    });

  const failed = (current: number, error_: unknown) => {
    if (current !== generation) return;
    if (isStatus(error_, 401))
      navigate(`/login/${encodeURIComponent(params.tenant)}`, { replace: true });
    else setError(error_);
  };

  const reload = (target: Scope) => {
    const current = ++generation;
    setEvents([]);
    setCursor(null);
    setError(null);
    setLoading(true);
    fetchPage(target)
      .then(
        (page) => {
          if (current !== generation) return;
          setEvents((existing) => mergeEvents(existing, page.items));
          setCursor(page.next_cursor);
        },
        (error_: unknown) => failed(current, error_),
      )
      .finally(() => {
        if (current === generation) setLoading(false);
      });
  };

  const loadMore = () => {
    const from = cursor();
    if (!from || loading()) return;
    const current = generation;
    const target = scope();
    setLoading(true);
    fetchPage(target, from)
      .then(
        (page) => {
          if (current !== generation) return;
          setEvents((existing) => mergeEvents(existing, page.items));
          setCursor(page.next_cursor);
        },
        (error_: unknown) => failed(current, error_),
      )
      .finally(() => {
        if (current === generation) setLoading(false);
      });
  };

  const runQuery = (query: string) => {
    setDraft(query);
    setSearchParams({ q: query || undefined });
  };

  const submit = () => runQuery(draft().trim());

  const applyFix = () => {
    const next = fix();
    if (next !== undefined) runQuery(next);
  };

  const addFilter = (term: string) => {
    setSelected(undefined);
    runQuery(appendTerm(applied(), term));
  };

  const toggleLive = () => setLiveOn(!liveOn());

  createEffect(
    () => params.tenant,
    (id) => {
      if (!id) return;
      setTenant(undefined);
      setTenantError(null);
      getTenant({ path: { tenant: id } }).then(setTenant, (error_: unknown) => {
        if (isStatus(error_, 401)) navigate(`/login/${encodeURIComponent(id)}`, { replace: true });
        else setTenantError(error_);
      });
    },
  );

  createEffect(
    () => (canRead() ? { tenant: params.tenant, q: applied() } : undefined),
    (target) => {
      if (target) reload(target);
    },
  );

  createEffect(
    () =>
      liveOn() && canRead() && issue() === undefined
        ? { tenant: params.tenant, q: applied() }
        : undefined,
    (target) => {
      if (!target) {
        if (!liveOn()) {
          setLiveStatus("off");
          setStopReason(null);
        } else if (issue()) {
          setLiveStatus("stopped");
          setStopReason("the query isn't valid");
        } else {
          setLiveStatus("connecting");
        }
        return;
      }
      setLiveStatus("connecting");
      setStopReason(null);
      const close = openAuditStream(streamUrl(target), {
        onOpen: () => setLiveStatus("live"),
        onEvent: (event) => setEvents((existing) => mergeEvents(existing, [event])),
        onReconnecting: () => setLiveStatus("reconnecting"),
        onFailure: (data) => {
          setStopReason(failureMessage(data));
          setLiveStatus("stopped");
        },
        onClosed: () => {
          setStopReason(null);
          setLiveStatus("stopped");
        },
      });
      return () => close();
    },
  );

  onSettled(() => {
    const timer = setInterval(() => setNow(Date.now()), 30_000);
    return () => clearInterval(timer);
  });

  return (
    <DashboardShell tenantId={params.tenant} page="Audit log">
      <Page class="max-w-6xl">
        <Show
          when={!isStatus(tenantError(), 403, "no-access")}
          fallback={
            <EmptyState
              title="You don't have access to this tenant"
              description="Your sign-in doesn't grant any permission in it. Ask an administrator for access."
            />
          }
        >
          <ErrorText error={tenantError()} />
          <Show
            when={tenant()}
            fallback={
              <Show when={!tenantError()}>
                <p class="text-sm text-muted-foreground">Loading…</p>
              </Show>
            }
          >
            {(current) => (
              <Show
                when={current().permissions.includes("audit:read")}
                fallback={
                  <EmptyState
                    title="You can't read this tenant's audit log"
                    description="Your sign-in needs the audit:read permission in this tenant. Ask an administrator for it."
                  />
                }
              >
                <PageHeader
                  title="Audit log"
                  description="Changes, sign-ins, sensitive reads and device check-ins in this tenant, newest first."
                  actions={
                    <Button
                      type="button"
                      size="sm"
                      variant={liveOn() ? "default" : "outline"}
                      aria-pressed={liveOn() ? "true" : "false"}
                      onClick={toggleLive}
                    >
                      <span
                        aria-hidden="true"
                        class={cn(
                          "size-1.5 rounded-full",
                          liveStatus() === "live" ? "bg-success" : "bg-muted-foreground",
                        )}
                      />
                      Live
                    </Button>
                  }
                />

                <AuditQueryBox
                  value={draft()}
                  applied={applied()}
                  issue={issue()}
                  fix={fix()}
                  onInput={setDraft}
                  onSubmit={submit}
                  onExample={runQuery}
                  onFix={applyFix}
                />

                <p role="status" class="text-xs text-muted-foreground">
                  {liveStatusText(liveStatus(), stopReason())}
                </p>

                <ErrorText error={issue() ? null : error()} />

                <Show when={events().length > 0 || !error()}>
                  <Table aria-label="Audit events">
                    <TableHeader>
                      <TableRow>
                        <TableHead>Time</TableHead>
                        <TableHead>Kind</TableHead>
                        <TableHead>Outcome</TableHead>
                        <TableHead>Actor</TableHead>
                        <TableHead>Summary</TableHead>
                      </TableRow>
                    </TableHeader>
                    <TableBody>
                      <For each={events()}>
                        {(event) => (
                          <AuditRow event={event} now={now()} onOpen={() => setSelected(event)} />
                        )}
                      </For>
                    </TableBody>
                  </Table>
                </Show>

                <Show when={loading() && events().length === 0}>
                  <LoadingState label="Loading events" />
                </Show>

                <Show when={!loading() && events().length === 0 && !error()}>
                  <EmptyState
                    title={applied() ? "No events match this query" : "No events yet"}
                    description={
                      applied()
                        ? "Try a broader query, or clear the query to see every event."
                        : "Events appear here as people and devices act in this tenant."
                    }
                  />
                </Show>

                <Show when={cursor()}>
                  <div class="flex justify-center">
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      disabled={loading()}
                      onClick={loadMore}
                    >
                      {loading() ? "Loading…" : "Load more"}
                    </Button>
                  </div>
                </Show>
              </Show>
            )}
          </Show>
        </Show>
      </Page>

      <Sheet
        open={selected() !== undefined}
        onOpenChange={(open) => !open && setSelected(undefined)}
      >
        <SheetContent side="right" class="max-w-xl">
          <Show when={selected()}>
            {(event) => <AuditDetail event={event()} onFilter={addFilter} />}
          </Show>
        </SheetContent>
      </Sheet>
    </DashboardShell>
  );
}
