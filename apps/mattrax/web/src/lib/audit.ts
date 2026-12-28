import type { BadgeProps } from "@mattrax/ui";
import type { AuditActor, AuditEvent, AuditQueryIssue, Outcome, RequestOrigin } from "~/lib/api";

export type BadgeVariant = NonNullable<BadgeProps["variant"]>;

export type Field = { label: string; value: string; mono?: boolean };

export const AUDIT_PAGE_SIZE = 100;

export const AUDIT_KEYS: readonly string[] = [
  "kind",
  "outcome",
  "actor",
  "actor.provider",
  "actor.subject",
  "actor.email",
  "actor.kind",
  "credential",
  "device",
  "platform",
  "deployment",
  "command",
  "secret",
  "ip",
  "country",
  "after",
  "before",
];

export const AUDIT_EXAMPLES: ReadonlyArray<{ label: string; query: string }> = [
  { label: "Failures in the last 24h", query: "outcome:failure after:-24h" },
  { label: "Sign-ins", query: "kind:auth.sign*" },
  { label: "Device check-ins", query: "kind:device.checkin" },
  { label: "Denied", query: "outcome:denied" },
];

export function assertNever(value: never): never {
  throw new Error(`unhandled audit value ${JSON.stringify(value)}`);
}

const FAMILIES: Record<string, { label: string; variant: BadgeVariant }> = {
  auth: { label: "Sign-in", variant: "outline" },
  apns: { label: "Apple push", variant: "info" },
  device: { label: "Device", variant: "secondary" },
  device_action: { label: "Device action", variant: "secondary" },
  deployment: { label: "Deployment", variant: "brand" },
  domain: { label: "Domain", variant: "info" },
  file: { label: "File", variant: "subtle" },
  handoff: { label: "Handoff", variant: "outline" },
  secret: { label: "Secret", variant: "warning" },
  tenant: { label: "Tenant", variant: "info" },
};

export function kindFamily(kind: AuditEvent["kind"]): { label: string; variant: BadgeVariant } {
  const family = kind.split(".")[0];
  return FAMILIES[family] ?? { label: family, variant: "outline" };
}

export type OutcomeView = {
  tone: "success" | "failure" | "denied";
  label: string;
  variant: BadgeVariant;
  detail: string | null;
};

export function outcomeView(outcome: Outcome): OutcomeView {
  switch (outcome.type) {
    case "success":
      return { tone: "success", label: "Succeeded", variant: "success", detail: null };
    case "failure":
      return {
        tone: "failure",
        label: "Failed",
        variant: "destructive",
        detail: `${outcome.code}: ${outcome.message}`,
      };
    case "denied":
      return { tone: "denied", label: "Denied", variant: "warning", detail: outcome.reason };
    default:
      return assertNever(outcome);
  }
}

export function credentialLabel(
  credential: "cookie" | "dpop" | "bearer" | "mattrax_token",
): string {
  switch (credential) {
    case "cookie":
      return "Browser session";
    case "dpop":
      return "CLI token";
    case "bearer":
      return "Bearer token";
    case "mattrax_token":
      return "Mattrax account token";
    default:
      return assertNever(credential);
  }
}

export function platformLabel(platform: "android" | "apple"): string {
  switch (platform) {
    case "android":
      return "Android";
    case "apple":
      return "Apple";
    default:
      return assertNever(platform);
  }
}

export function taskLabel(
  task: "purge" | "sweep" | "allowance_refresh" | "genesis" | "approval",
): string {
  switch (task) {
    case "purge":
      return "Purge";
    case "sweep":
      return "Sweep";
    case "allowance_refresh":
      return "Allowance refresh";
    case "genesis":
      return "Genesis";
    case "approval":
      return "Approval";
    default:
      return assertNever(task);
  }
}

export type ActorView = {
  title: string;
  subtitle: string;
  icon: "browser" | "token" | "device" | "system";
};

export function actorView(actor: AuditActor): ActorView {
  switch (actor.type) {
    case "identity":
      return {
        title: actor.email ?? actor.subject,
        subtitle: credentialLabel(actor.credential),
        icon: actor.credential === "cookie" ? "browser" : "token",
      };
    case "device":
      return {
        title: actor.device,
        subtitle: `${platformLabel(actor.platform)} device`,
        icon: "device",
      };
    case "system":
      return { title: taskLabel(actor.task), subtitle: "Background task", icon: "system" };
    default:
      return assertNever(actor);
  }
}

export function actorFields(actor: AuditActor): Field[] {
  switch (actor.type) {
    case "identity":
      return [
        { label: "Account", value: actor.email ?? "No verified email", mono: actor.email === null },
        { label: "Subject", value: actor.subject, mono: true },
        { label: "Provider", value: actor.provider, mono: true },
        { label: "Credential", value: credentialLabel(actor.credential) },
        { label: "Session", value: actor.session ?? "None", mono: true },
      ];
    case "device":
      return [
        { label: "Device", value: actor.device, mono: true },
        { label: "Platform", value: platformLabel(actor.platform) },
      ];
    case "system":
      return [{ label: "Task", value: taskLabel(actor.task) }];
    default:
      return assertNever(actor);
  }
}

export function originFields(origin: RequestOrigin | null): Field[] {
  if (origin === null) return [{ label: "Request", value: "None, such as background work" }];
  const place = [origin.location?.city, origin.location?.region, origin.location?.country]
    .filter((part): part is string => Boolean(part))
    .join(", ");
  return [
    { label: "Address", value: origin.ip, mono: true },
    { label: "Location", value: place || "Unknown" },
    { label: "User agent", value: origin.user_agent ?? "None", mono: true },
  ];
}

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

export function absoluteTime(at: string): string {
  return new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "medium" }).format(
    new Date(at),
  );
}

export function relativeTime(at: string, now: number): string {
  const elapsed = now - Date.parse(at);
  if (elapsed < MINUTE) return "just now";
  if (elapsed < HOUR) return `${Math.floor(elapsed / MINUTE)}m ago`;
  if (elapsed < DAY) return `${Math.floor(elapsed / HOUR)}h ago`;
  if (elapsed < 30 * DAY) return `${Math.floor(elapsed / DAY)}d ago`;
  return absoluteTime(at);
}

const encoder = new TextEncoder();

export function caretIndex(query: string, byteOffset: number): number {
  let bytes = 0;
  let index = 0;
  for (const char of query) {
    if (bytes >= byteOffset) return index;
    bytes += encoder.encode(char).length;
    index += 1;
  }
  return index;
}

const isBreak = (char: string) => /\s/.test(char) || char === "(" || char === ")";

function tokenEnd(chars: readonly string[], start: number): number {
  let end = Math.min(start + 1, chars.length);
  while (end < chars.length && !isBreak(chars[end])) end += 1;
  return end;
}

export function issueSpan(
  query: string,
  issue: AuditQueryIssue,
): { before: string; bad: string; after: string; column: number } {
  const chars = Array.from(query);
  const start = caretIndex(query, issue.position);
  const end = tokenEnd(chars, start);
  return {
    before: chars.slice(0, start).join(""),
    bad: chars.slice(start, end).join(""),
    after: chars.slice(end).join(""),
    column: start,
  };
}

export function applySuggestion(query: string, issue: AuditQueryIssue): string | undefined {
  if (issue.suggestion === undefined) return undefined;
  const suggestion = issue.suggestion;
  const chars = Array.from(query);
  const start = caretIndex(query, issue.position);
  const end = tokenEnd(chars, start);
  const token = chars.slice(start, end).join("");
  const colon = token.indexOf(":");
  const replacement =
    colon === -1
      ? suggestion
      : AUDIT_KEYS.includes(token.slice(0, colon))
        ? `${token.slice(0, colon)}:${suggestion}`
        : `${suggestion}${token.slice(colon)}`;
  return chars.slice(0, start).join("") + replacement + chars.slice(end).join("");
}

export function quoteValue(value: string): string {
  if (/^[^\s()"\\-][^\s()"\\]*$/.test(value)) return value;
  return `"${value.replaceAll(/["\\]/g, String.raw`\$&`)}"`;
}

export function filterTerm(
  key: "actor" | "command" | "deployment" | "device" | "kind" | "secret",
  value: string,
): string {
  return `${key}:${quoteValue(value)}`;
}

export function appendTerm(query: string, term: string): string {
  const current = query.trim();
  if (` ${current} `.includes(` ${term} `)) return current;
  return current === "" ? term : `${current} ${term}`;
}

export type FilterAction = { label: string; term: string };

type Subjects = {
  actor?: string;
  command?: string;
  deployment?: string;
  device?: string;
  secret?: string;
};

function subjectsOf(event: AuditEvent): Subjects {
  switch (event.kind) {
    case "deployment.created":
    case "deployment.committed":
    case "deployment.approved":
    case "deployment.approval_rejected":
    case "deployment.config_read":
      return { deployment: event.data.deployment };
    case "secret.version_created":
    case "secret.deleted":
    case "secret.read":
      return { secret: event.data.name };
    case "device.enrolled":
    case "device.unenrolled":
    case "device.deleted":
    case "device.checkin":
    case "device.sync":
    case "device.declaration_status":
      return { device: event.data.device };
    case "device.command_delivered":
    case "device.command_result":
      return { device: event.data.device, command: event.data.command };
    case "device_action.created":
    case "device_action.cancelled":
    case "device_action.pin_read":
      return { device: event.data.device, command: event.data.action };
    case "tenant.created":
    case "tenant.deleted":
    case "tenant.restored":
    case "tenant.allowance_changed":
    case "apns.request_started":
    case "apns.certificate_imported":
    case "domain.verified":
    case "domain.changed":
    case "file.downloaded":
    case "auth.signed_in":
    case "auth.sign_in_failed":
    case "auth.session_used":
    case "auth.session_revoked":
    case "auth.access_denied":
    case "handoff.confirmed":
    case "handoff.denied":
      return {};
    default:
      return assertNever(event);
  }
}

export function filterActions(event: AuditEvent): FilterAction[] {
  const subjects = subjectsOf(event);
  const actions: FilterAction[] = [];
  if (subjects.device)
    actions.push({
      label: `Device ${subjects.device}`,
      term: filterTerm("device", subjects.device),
    });
  if (subjects.deployment)
    actions.push({
      label: `Deployment ${subjects.deployment}`,
      term: filterTerm("deployment", subjects.deployment),
    });
  if (subjects.secret)
    actions.push({
      label: `Secret ${subjects.secret}`,
      term: filterTerm("secret", subjects.secret),
    });
  if (subjects.command)
    actions.push({
      label: `Command ${subjects.command}`,
      term: filterTerm("command", subjects.command),
    });
  if (event.actor.type === "identity") {
    const who = event.actor.email ?? event.actor.subject;
    actions.push({ label: `Actor ${who}`, term: filterTerm("actor", who) });
  }
  actions.push({ label: `Kind ${event.kind}`, term: filterTerm("kind", event.kind) });
  return actions;
}

const newestFirst = (a: AuditEvent, b: AuditEvent) =>
  Date.parse(b.at) - Date.parse(a.at) || (a.id < b.id ? 1 : a.id > b.id ? -1 : 0);

export function mergeEvents(
  current: readonly AuditEvent[],
  incoming: readonly AuditEvent[],
): AuditEvent[] {
  const seen = new Set<string>();
  const merged: AuditEvent[] = [];
  for (const event of [...current, ...incoming]) {
    if (seen.has(event.id)) continue;
    seen.add(event.id);
    merged.push(event);
  }
  return merged.sort(newestFirst);
}

export function parseStreamEvent(data: string): AuditEvent | undefined {
  try {
    const parsed: unknown = JSON.parse(data);
    return typeof parsed === "object" && parsed !== null ? (parsed as AuditEvent) : undefined;
  } catch {
    return undefined;
  }
}

export function failureMessage(data: string): string {
  const fallback = "The stream stopped.";
  let problem: unknown;
  try {
    problem = JSON.parse(data);
  } catch {
    return fallback;
  }
  if (typeof problem !== "object" || problem === null) return fallback;
  const { detail, title, code } = problem as { detail?: unknown; title?: unknown; code?: unknown };
  for (const value of [detail, title, code]) {
    if (typeof value === "string" && value !== "") return value;
  }
  return fallback;
}

export type LiveStatus = "off" | "connecting" | "live" | "reconnecting" | "stopped";

export function liveStatusText(status: LiveStatus, reason: string | null): string {
  switch (status) {
    case "off":
      return "Live updates are off";
    case "connecting":
      return "Connecting…";
    case "live":
      return "Live. New events appear at the top.";
    case "reconnecting":
      return "Connection lost. Reconnecting…";
    case "stopped":
      return `Stopped: ${reason ?? "the connection closed"}`;
    default:
      return assertNever(status);
  }
}
