import { isServer } from "@solidjs/web";
import { useInfiniteQuery, useQuery } from "@tanstack/solid-query";
import type { InfiniteData } from "@tanstack/solid-query";
import type { LoginAttemptInfo, LoginAttemptsResponse } from "@mattrax/enterprise-domain/client";
import { Option, Schema } from "effect";
import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { Badge, Button, Input } from "@mattrax/ui";
import { ErrorText, Panel } from "~/components/mdm/common";
import { Search } from "~/components/ui/app-icons";
import { enterprise, enterpriseKeys } from "~/lib/enterprise";
import type {
  AccountAuditEntry,
  AccountAuditSearchResponse,
  AuditSearchQuery,
} from "~/lib/enterprise";
import {
  FAILED_SIGN_IN_ACTION,
  SIGN_IN_ACTION,
  failedLoginAttemptsSince,
  loginAttemptDeviceLabel,
  loginAttemptFailureLabel,
  loginAttemptMatchesQuery,
  loginAttemptMethodLabel,
  mergeAccountActivity,
} from "~/lib/account-activity";
import type { AccountActivityEvent } from "~/lib/account-activity";
import { formatAuditAction } from "~/lib/audit-log";
import { errorPresentation } from "~/lib/errors";
import { downloadBlob } from "~/lib/download";

const PAGE_SIZE = 25;

/**
 * Actions this stream can contain. They are suggestions for the filter, not an
 * allowlist: any exact action name is accepted.
 */
const KNOWN_ACTIONS = [
  "account.sign_in",
  "account.step_up_failed",
  "account.mfa_enrolled",
  "account.mfa_disabled",
  "account.mfa_recovery_regenerated",
  "account.passkey_added",
  "account.passkey_removed",
  "account.email_change_requested",
  "account.email_change_completed",
  "account.email_change_cancelled",
  "account.api_token_created",
  "account.api_token_revoked",
  "account.mcp_oauth_granted",
  "account.mcp_oauth_scopes_changed",
  "account.mcp_oauth_revoked",
  "account.session_revoked",
  "account.sessions_revoked",
  "account.superadmin_granted",
  "account.superadmin_revoked",
  "account.recovery_requested",
  "account.recovery_approved",
  "account.recovery_completed",
  "account.recovery_cancelled",
  "account.email_delivery_failed",
  "account.deleted",
];

const selectClass =
  "h-8 rounded-lg border border-input bg-surface px-2.5 text-xs text-foreground outline-none transition-colors focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/50";

const formatDate = (value: string) => {
  const date = new Date(value);

  return Number.isNaN(date.getTime()) ? value : date.toLocaleString();
};

/** Compact one-line metadata preview; the export carries the full record. */
const summarizeMetadata = (metadata: Schema.Json | undefined) => {
  if (metadata === null || metadata === undefined) return "";

  if (Schema.is(Schema.String)(metadata)) return metadata;

  if (!Schema.is(Schema.JsonObject)(metadata)) return JSON.stringify(metadata);

  const rows = Object.entries(metadata);

  if (rows.length === 0) return "";

  return rows
    .slice(0, 3)
    .map(([key, value]) => {
      const text = Schema.is(Schema.String)(value)
        ? value
        : value === null || value === undefined
          ? "—"
          : JSON.stringify(value);

      return `${key}: ${text}`;
    })
    .join(" · ");
};

const decodeJson = Schema.decodeUnknownOption(Schema.Json);

/**
 * Account → Activity.
 *
 * The account-scoped twin of the tenant audit page. It combines the account
 * audit stream with the rejected sign-ins that only the sign-in attempt log
 * carries (successful sign-ins are already `account.sign_in` events), then
 * exposes the same action filter, free-text search and export.
 */
export default function AccountActivity(props: { userId: string | undefined }) {
  const [type, setType] = createSignal("");
  const [query, setQuery] = createSignal("");
  const [debouncedQuery, setDebouncedQuery] = createSignal("");
  const [exporting, setExporting] = createSignal<"csv" | "json" | null>(null);
  const [exportError, setExportError] = createSignal<unknown>();
  const [exportTruncated, setExportTruncated] = createSignal(false);

  let settleTimer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(settleTimer));
  createEffect(
    () => query(),
    (next) => {
      clearTimeout(settleTimer);
      settleTimer = setTimeout(() => setDebouncedQuery(next.trim()), 250);
    },
  );

  const showAttempts = () => type() === "" || type() === FAILED_SIGN_IN_ACTION;

  const filters = createMemo<AuditSearchQuery>(() => ({
    action: type() === "" ? undefined : type(),
    q: debouncedQuery() || undefined,
    limit: PAGE_SIZE,
  }));

  const log = useInfiniteQuery<
    AccountAuditSearchResponse,
    Error,
    InfiniteData<AccountAuditSearchResponse>,
    readonly unknown[],
    string | undefined
  >(() => ({
    queryKey: enterpriseKeys.accountActivity(filters()),
    queryFn: async ({ pageParam }) =>
      enterprise.searchAccountAuditLog({ ...filters(), cursor: pageParam }),
    initialPageParam: undefined,
    getNextPageParam: (lastPage) => lastPage.nextCursor ?? undefined,
    // The first page is client-driven: running it during SSR loses the
    // request cookie and reports an unauthenticated error.
    enabled: Boolean(props.userId) && !isServer,
  }));

  const attempts = useQuery<LoginAttemptsResponse>(() => ({
    queryKey: enterpriseKeys.loginAttempts(props.userId),
    queryFn: () => enterprise.listLoginAttempts(),
    // Only rejected sign-ins are additive, so the fetch is unnecessary while
    // an unrelated action filter is active.
    enabled: Boolean(props.userId) && !isServer && showAttempts(),
  }));

  const entries = createMemo<AccountAuditEntry[]>(
    () => log.data?.pages.flatMap((page) => page.entries) ?? [],
  );

  const events = createMemo<AccountActivityEvent[]>(() => {
    const attemptRows = showAttempts()
      ? (attempts.data?.attempts ?? []).filter((attempt) =>
          loginAttemptMatchesQuery(attempt, debouncedQuery()),
        )
      : [];

    // When the whole stream is shown, only merge attempts inside the loaded
    // audit window so "Load more" still advances newest-first.
    const since = type() === "" ? entries().at(-1)?.createdAt : undefined;

    return mergeAccountActivity(entries(), failedLoginAttemptsSince(attemptRows, since));
  });

  const activityError = () =>
    log.error ?? (showAttempts() ? attempts.error : undefined) ?? exportError();

  const exportActivity = async (format: "csv" | "json") => {
    setExporting(format);
    setExportError(undefined);
    setExportTruncated(false);

    try {
      const query = new URLSearchParams();
      const active = filters();

      if (active.action) query.set("action", active.action);
      if (active.q) query.set("q", active.q);
      query.set("format", format);

      const response = await enterprise.request(`/api/v1/account/audit/export?${query}`);

      if (!response.ok) {
        const body = Option.getOrUndefined(decodeJson(await response.json().catch(() => "")));
        const presentation = errorPresentation(body, `Export failed (${response.status})`);

        throw new Error(presentation.message);
      }

      const body = await response.text();
      setExportTruncated(response.headers.get("X-Export-Truncated") === "true");
      const type = format === "json" ? "application/json;charset=utf-8" : "text/csv;charset=utf-8";
      downloadBlob(
        new Blob([body], { type }),
        `account-activity-${new Date().toISOString().slice(0, 10)}.${format}`,
      );
    } catch (error) {
      setExportError(error);
    } finally {
      setExporting(null);
    }
  };

  return (
    <Panel
      title="Activity"
      description="Sign-ins, credential changes, sessions, API tokens and agent access for your account. Successful sign-ins appear as account events; rejected sign-ins are merged from the sign-in attempt log. These events are not tied to a tenant, so they are kept on the account itself and pruned with the same retention as the tenant audit log."
    >
      <div class="flex flex-col gap-2 xl:flex-row xl:items-end">
        <label class="relative min-w-0 flex-1">
          <span class="mb-1.5 block text-xs font-medium uppercase tracking-widest text-muted-foreground">
            Search
          </span>
          <Input
            type="search"
            aria-label="Search account activity"
            placeholder="Search action, target, actor or network…"
            value={query()}
            onInput={(event) => setQuery(event.currentTarget.value)}
            class="w-full"
          />
          <span class="pointer-events-none absolute right-2.5 bottom-2.5 text-muted-foreground">
            <Search class="size-3.5" />
          </span>
        </label>
        <div class="flex flex-wrap items-end gap-2">
          <label class="space-y-1.5">
            <span class="block text-xs font-medium uppercase tracking-widest text-muted-foreground">
              Event type
            </span>
            <select
              aria-label="Filter by event type"
              value={type()}
              onChange={(event) => setType(event.currentTarget.value)}
              class={selectClass}
            >
              <option value="">All event types</option>
              <option value={FAILED_SIGN_IN_ACTION}>Failed sign-ins</option>
              <For each={KNOWN_ACTIONS}>
                {(action) => <option value={action}>{formatAuditAction(action)}</option>}
              </For>
            </select>
          </label>
          <Button
            variant="outline"
            disabled={exporting() !== null || type() === FAILED_SIGN_IN_ACTION}
            title={
              type() === FAILED_SIGN_IN_ACTION
                ? "Rejected sign-ins are not part of the audit export."
                : undefined
            }
            onClick={() => void exportActivity("csv")}
          >
            {exporting() === "csv" ? "Exporting…" : "Export CSV"}
          </Button>
          <Button
            variant="outline"
            disabled={exporting() !== null || type() === FAILED_SIGN_IN_ACTION}
            title={
              type() === FAILED_SIGN_IN_ACTION
                ? "Rejected sign-ins are not part of the audit export."
                : undefined
            }
            onClick={() => void exportActivity("json")}
          >
            {exporting() === "json" ? "Exporting…" : "Export JSON"}
          </Button>
        </div>
      </div>

      <ErrorText error={activityError()} />

      <Show when={exportTruncated()}>
        <div
          role="status"
          class="mt-3 flex flex-wrap items-center justify-between gap-3 rounded-lg border border-warning/25 bg-warning/[0.07] px-3 py-2 text-xs text-warning-foreground"
        >
          <span>
            The export reached the 10,000-row limit and was truncated. Narrow the filters to export
            the rest.
          </span>
          <Button variant="ghost" size="sm" onClick={() => setExportTruncated(false)}>
            Dismiss
          </Button>
        </div>
      </Show>

      <Show
        when={events().length > 0}
        fallback={
          <p class="mt-4 text-xs text-muted-foreground">
            {log.isPending || (showAttempts() && attempts.isPending)
              ? "Loading activity…"
              : "No activity matches these filters."}
          </p>
        }
      >
        <ul class="mt-4 divide-y divide-border rounded-lg border border-border">
          <For each={events()}>{(event) => <ActivityEventRow event={event} />}</For>
        </ul>

        <div class="mt-3 flex items-center gap-2">
          <Show when={log.hasNextPage}>
            <Button
              variant="outline"
              disabled={log.isFetchingNextPage}
              onClick={() => void log.fetchNextPage()}
            >
              {log.isFetchingNextPage ? "Loading…" : "Load more"}
            </Button>
          </Show>
          <span class="text-xs text-muted-foreground">
            {events().length} event{events().length === 1 ? "" : "s"} loaded · newest first
          </span>
        </div>
      </Show>
    </Panel>
  );
}

function ActivityEventRow(props: { event: AccountActivityEvent }) {
  return props.event.kind === "audit" ? (
    <AuditActivityRow entry={props.event.entry} />
  ) : (
    <FailedSignInRow attempt={props.event.attempt} />
  );
}

function AuditActivityRow(props: { entry: AccountAuditEntry }) {
  const summary = () => summarizeMetadata(Option.getOrUndefined(decodeJson(props.entry.metadata)));

  return (
    <li class="px-3 py-2.5">
      <div class="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
        <p class="flex flex-wrap items-center gap-2 text-xs font-medium text-foreground">
          <span>{formatAuditAction(props.entry.action)}</span>
          <Show when={props.entry.action === SIGN_IN_ACTION}>
            <Badge variant="success">Succeeded</Badge>
          </Show>
        </p>
        <time
          class="text-xs text-muted-foreground"
          datetime={props.entry.createdAt}
          title={new Date(props.entry.createdAt).toISOString()}
        >
          {formatDate(props.entry.createdAt)}
        </time>
      </div>
      <Show when={summary()}>
        {(text) => (
          <p class="mt-0.5 break-words text-xs leading-relaxed text-muted-foreground">{text()}</p>
        )}
      </Show>
      <Show when={props.entry.targetType}>
        <p class="mt-0.5 text-xs text-muted-foreground">
          {props.entry.targetType}
          <Show when={props.entry.targetId}> · {props.entry.targetId}</Show>
        </p>
      </Show>
    </li>
  );
}

function FailedSignInRow(props: { attempt: LoginAttemptInfo }) {
  return (
    <li class="px-3 py-2.5">
      <div class="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
        <p class="flex flex-wrap items-center gap-2 text-xs font-medium text-foreground">
          <span>Failed sign-in</span>
          <Badge variant="destructive">Failed</Badge>
        </p>
        <time
          class="text-xs text-muted-foreground"
          datetime={props.attempt.createdAt}
          title={new Date(props.attempt.createdAt).toISOString()}
        >
          {formatDate(props.attempt.createdAt)}
        </time>
      </div>
      <p class="mt-0.5 break-words text-xs leading-relaxed text-muted-foreground">
        {loginAttemptMethodLabel(props.attempt)}
        {" · "}
        {loginAttemptDeviceLabel(props.attempt)}
        <Show when={props.attempt.ip}>
          {(ip) => (
            <>
              {" · "}
              Network {ip()}
            </>
          )}
        </Show>
        <Show when={loginAttemptFailureLabel(props.attempt.failureReason)}>
          {(reason) => (
            <>
              {" · "}
              <span class="text-destructive">{reason()}</span>
            </>
          )}
        </Show>
      </p>
    </li>
  );
}
