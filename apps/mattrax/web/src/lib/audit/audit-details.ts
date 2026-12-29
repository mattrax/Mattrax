import type {
  AuditActor,
  AuditEvent,
  CheckinMessage,
  DeclarationChange,
  DeviceActionType,
  DeviceError,
  Issue,
} from "~/lib/api/api";
import type { Field } from "~/lib/audit/audit";
import { assertNever, platformLabel } from "~/lib/audit/audit";

export type ListItem = { primary: string; secondary: string[] };

export type DetailBlock =
  | { type: "fields"; title: string | null; fields: Field[] }
  | { type: "list"; title: string; empty: string; items: ListItem[] }
  | { type: "note"; text: string };

const or = (value: string | null | undefined, fallback = "None") => value ?? fallback;

const field = (label: string, value: string, mono = false): Field => ({ label, value, mono });

const fields = (title: string | null, entries: Field[]): DetailBlock => ({
  type: "fields",
  title,
  fields: entries,
});

const list = (title: string, empty: string, items: ListItem[]): DetailBlock => ({
  type: "list",
  title,
  empty,
  items,
});

const note = (text: string): DetailBlock => ({ type: "note", text });

function issueItems(issues: Issue[]): ListItem[] {
  return issues.map((issue) => ({
    primary: `${issue.severity}: ${issue.code}`,
    secondary: [issue.message, `at ${issue.pointer}`],
  }));
}

function errorLabel(error: DeviceError): string {
  return (
    [error.domain, error.code].filter((part): part is string => Boolean(part)).join(" ") || "Error"
  );
}

function errorItems(errors: DeviceError[]): ListItem[] {
  return errors.map((error) => ({ primary: errorLabel(error), secondary: [error.message] }));
}

function checkinLabel(message: CheckinMessage): string {
  switch (message.type) {
    case "apple_authenticate":
      return "Apple: authenticate";
    case "apple_token_update":
      return "Apple: token update";
    case "apple_check_out":
      return "Apple: check out";
    case "apple_idle":
      return "Apple: idle";
    case "apple_declarative_management":
      return `Apple: declarative management (${message.endpoint})`;
    case "apple_user_authenticate":
      return "Apple: user authenticate";
    case "apple_other":
      return `Apple: ${message.message_type}`;
    case "windows_sync":
      return "Windows: sync";
    case "android_sync":
      return "Android: sync";
    case "android_event":
      return `Android: ${message.event}`;
    default:
      return assertNever(message);
  }
}

function actionLabel(action: DeviceActionType): string {
  switch (action.type) {
    case "sync":
      return "Sync";
    case "restart":
      return "Restart";
    case "shutdown":
      return "Shut down";
    case "lock":
      return "Lock";
    case "wipe":
      return "Wipe";
    case "unenroll":
      return "Unenroll";
    case "clear_passcode":
      return "Clear passcode";
    case "enable_lost_mode":
      return "Enable lost mode";
    case "disable_lost_mode":
      return "Disable lost mode";
    case "play_lost_mode_sound":
      return "Play lost mode sound";
    default:
      return assertNever(action);
  }
}

function declarationItems(changes: DeclarationChange[]): ListItem[] {
  return changes.map((change) => ({
    primary: change.identifier,
    secondary: [
      `active: ${change.active === null ? "unknown" : String(change.active)}`,
      `valid: ${or(change.valid, "unknown")}`,
      ...change.reasons.map((reason) => `${errorLabel(reason)}: ${reason.message}`),
    ],
  }));
}

export function describeEvent(event: AuditEvent): DetailBlock[] {
  return withoutActorRepeats(describeData(event), event.actor);
}

function withoutActorRepeats(blocks: DetailBlock[], actor: AuditActor): DetailBlock[] {
  if (actor.type !== "device") return blocks;
  return blocks.flatMap((block): DetailBlock[] => {
    if (block.type !== "fields") return [block];
    const sameDevice = block.fields.some(
      (item) => item.label === "Device" && item.value === actor.device,
    );
    const repeats = (item: Field) =>
      sameDevice &&
      (item.label === "Device" ||
        (item.label === "Platform" && item.value === platformLabel(actor.platform)));
    const remaining = block.fields.filter((item) => !repeats(item));
    return remaining.length > 0 ? [{ ...block, fields: remaining }] : [];
  });
}

function describeData(event: AuditEvent): DetailBlock[] {
  switch (event.kind) {
    case "deployment.created":
      return [
        fields(null, [
          field("Deployment", event.data.deployment, true),
          field("Note", or(event.data.message)),
        ]),
      ];
    case "deployment.committed":
      return [fields(null, [field("Deployment", event.data.deployment, true)])];
    case "deployment.approved":
      return [
        fields(null, [
          field("Deployment", event.data.deployment, true),
          field("Replaced", or(event.data.previous, "Nothing")),
          field("Warnings acknowledged with force", event.data.forced ? "Yes" : "No"),
        ]),
        list("Warnings approved", "No warnings", issueItems(event.data.warnings)),
      ];
    case "deployment.approval_rejected":
      return [
        fields(null, [field("Deployment", event.data.deployment, true)]),
        list("Warnings that blocked the approval", "No warnings", issueItems(event.data.warnings)),
      ];
    case "deployment.config_read":
      return [fields(null, [field("Deployment", event.data.deployment, true)])];
    case "secret.version_created":
      return [
        fields(null, [
          field("Secret", event.data.name, true),
          field("Version", String(event.data.version)),
        ]),
      ];
    case "secret.deleted":
      return [fields(null, [field("Secret", event.data.name, true)])];
    case "secret.read":
      return [
        fields(null, [
          field("Secret", event.data.name, true),
          field("Version", event.data.version === null ? "Latest" : String(event.data.version)),
        ]),
      ];
    case "tenant.created":
      return [fields(null, [field("Name", event.data.name)])];
    case "tenant.deleted":
      return [note("The tenant was deleted. It can be restored until its retention ends.")];
    case "tenant.restored":
      return [note("The tenant was restored.")];
    case "tenant.allowance_changed":
      return [
        fields(null, [
          field("Before", or(event.data.before)),
          field("After", or(event.data.after)),
        ]),
      ];
    case "device.enrolled":
      return [
        fields(null, [
          field("Device", event.data.device, true),
          field("Platform", platformLabel(event.data.platform)),
          field("User", or(event.data.user, "Shared device")),
        ]),
      ];
    case "device.unenrolled":
      return [
        fields(null, [
          field("Device", event.data.device, true),
          field("Platform", platformLabel(event.data.platform)),
          field("Reason", or(event.data.reason, "Not given")),
        ]),
      ];
    case "device.deleted":
      return [fields(null, [field("Device", event.data.device, true)])];
    case "device.checkin":
      return [
        fields(null, [
          field("Device", event.data.device, true),
          field("Platform", platformLabel(event.data.platform)),
          field("Check-in", checkinLabel(event.data.message)),
        ]),
      ];
    case "device.command_delivered":
      return [
        fields(null, [
          field("Device", event.data.device, true),
          field("Command", event.data.command, true),
          field("Request", event.data.request_type),
        ]),
      ];
    case "device.command_result":
      return [
        fields(null, [
          field("Device", event.data.device, true),
          field("Command", event.data.command, true),
          field("Request", or(event.data.request_type, "Not named")),
          field("Status", event.data.status),
        ]),
        list("Errors", "No errors", errorItems(event.data.errors)),
      ];
    case "device.declaration_status":
      return [
        fields(null, [field("Device", event.data.device, true)]),
        list("Declarations", "No changes", declarationItems(event.data.changes)),
      ];
    case "device.sync":
      return [
        fields(null, [
          field("Device", event.data.device, true),
          field("Platform", platformLabel(event.data.platform)),
          field("Settings applied", String(event.data.applied)),
        ]),
        list(
          "Settings that failed",
          "None failed",
          event.data.failures.map((failure) => ({
            primary: failure.setting,
            secondary: [failure.code ? `${failure.code}: ${failure.message}` : failure.message],
          })),
        ),
        list(
          "Facts that changed",
          "No facts changed",
          event.data.facts.map((fact) => ({
            primary: fact.name,
            secondary: [`${or(fact.before, "unset")} → ${or(fact.after, "unset")}`],
          })),
        ),
      ];
    case "device_action.created":
      return [
        fields(null, [
          field("Device", event.data.device, true),
          field("Action", actionLabel(event.data.action_type)),
          field("Command", event.data.action, true),
        ]),
      ];
    case "device_action.cancelled":
      return [
        fields(null, [
          field("Device", event.data.device, true),
          field("Command", event.data.action, true),
        ]),
      ];
    case "device_action.pin_read":
      return [
        fields(null, [
          field("Device", event.data.device, true),
          field("Command", event.data.action, true),
        ]),
      ];
    case "apns.request_started":
      return [note("A push certificate signing request was started with Mattrax Cloud Services.")];
    case "apns.certificate_imported":
      return [
        fields(null, [
          field("Topic", or(event.data.topic, "Unknown"), true),
          field("Expires", or(event.data.expires_at, "Unknown")),
        ]),
      ];
    case "domain.verified":
      return [fields(null, [field("Domain", event.data.domain, true)])];
    case "domain.changed":
      return [
        fields(null, [
          field("Before", or(event.data.before)),
          field("After", or(event.data.after)),
        ]),
      ];
    case "file.downloaded":
      return [
        fields(null, [
          field("File", or(event.data.name, "Unnamed")),
          field("SHA-256", event.data.sha256, true),
        ]),
      ];
    case "auth.signed_in":
      return [fields(null, [field("Provider", event.data.provider, true)])];
    case "auth.sign_in_failed":
      return [
        fields(null, [
          field("Provider", event.data.provider, true),
          field("Reason", event.data.reason),
        ]),
      ];
    case "auth.session_used":
      return [note("The session was used for a request.")];
    case "auth.session_revoked":
      return [note("The session was signed out or revoked.")];
    case "auth.access_denied":
      return [
        fields(null, [
          field("Path", event.data.path, true),
          field("Permission", or(event.data.permission, "None needed")),
        ]),
      ];
    case "handoff.confirmed":
      return [
        fields(null, [
          field("Handoff", event.data.handoff === "cli" ? "Terminal" : "Android device"),
        ]),
      ];
    case "handoff.denied":
      return [
        fields(null, [
          field("Handoff", event.data.handoff === "cli" ? "Terminal" : "Android device"),
        ]),
      ];
    default:
      return assertNever(event);
  }
}
