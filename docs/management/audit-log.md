---
title: "Audit log"
titleSuffix: "Mattrax Docs"
description: "The Mattrax audit log: every change, administrator action, sign-in, sensitive read and device check-in in a tenant, with who did it and from where. How to query it, read it from the API and mttx, follow it live, and how long it's kept."
---

# Audit log

Each tenant has an audit log. It records every change, administrator action, sign-in, sensitive read and device check-in, with who did it, where the request came from and how it ended. Read it through the API or with `mttx audit`.

Events are written in the same transaction as the change they describe. If an event can't be written, the change doesn't happen.

## What is recorded

Each event has a kind: a dotted name such as `deployment.approved`. The table lists every kind and when it's recorded.

| Family | Kind | Recorded when |
| --- | --- | --- |
| Deployments | `deployment.created` | A deployment is created from a configuration. |
| | `deployment.committed` | Its configuration and files are stored, and it waits for approval. |
| | `deployment.approved` | It's approved and becomes active. Names the deployment it replaced, whether `--force` was used and any warnings acknowledged. A rollback is an approval too. |
| | `deployment.approval_rejected` | An approval is refused because the deployment has warnings and wasn't forced. |
| | `deployment.config_read` | Its configuration is read. Sensitive read. |
| Secrets | `secret.version_created` | A new version is stored. |
| | `secret.deleted` | A secret is deleted. |
| | `secret.read` | A secret's value is read. Sensitive read. |
| Tenant | `tenant.created` | A tenant is created. |
| | `tenant.deleted`, `tenant.restored` | A tenant is deleted or restored. |
| | `tenant.allowance_changed` | The device allowance changes, such as when Cloud Services answers. |
| Devices | `device.enrolled`, `device.unenrolled`, `device.deleted` | A device enrolls, unenrolls or is deleted. |
| | `device.checkin` | A device makes any request to the device protocol. Names the message, such as `apple_idle` or `android_sync`. Every request is recorded, including ones that change nothing. |
| | `device.command_delivered` | A command is sent to a device. |
| | `device.command_result` | A device reports the result of a command, with its status and any error. |
| | `device.declaration_status` | An Apple device reports changes to its declarations. |
| | `device.sync` | A device syncs its settings. Records how many applied, which failed and which facts changed. |
| Device actions | `device_action.created`, `device_action.cancelled` | An action such as lock, restart or wipe is requested or cancelled. |
| | `device_action.pin_read` | A lock PIN is read because the response revealed it. Sensitive read. |
| APNs and domains | `apns.request_started`, `apns.certificate_imported` | An APNs signing request starts, or a push certificate is imported. |
| | `domain.verified`, `domain.changed` | The tenant's domain is verified or changed. |
| Files | `file.downloaded` | A stored file is downloaded. Sensitive read. |
| Sign-in and access | `auth.signed_in`, `auth.sign_in_failed` | A sign-in through a provider succeeds or fails. |
| | `auth.session_used` | A session is used in this tenant for the first time. Recorded once per session per tenant. |
| | `auth.session_revoked` | A session is revoked. |
| | `auth.access_denied` | A signed-in caller is refused access. Names the permission the request needed. |
| Handoffs | `handoff.confirmed`, `handoff.denied` | A sign-in handoff from `mttx` or an Android device is confirmed or denied in the browser. |

### Sensitive reads

Reads of secrets, deployment configuration, stored files and lock PINs are recorded, because they expose sensitive material. Each one is written before the response is sent. If the event can't be written, the read fails.

### What isn't recorded

- **Other reads.** Listing or getting devices, deployments and policies isn't recorded. Neither are reads of the audit log itself.
- **Changes that change nothing.** A request that doesn't touch any data records no event. Device check-ins are the exception: every device request is recorded.
- **Anonymous requests.** A request with no sign-in can't be attributed, so it isn't recorded. Failed sign-ins are recorded as `auth.sign_in_failed`, and a refused signed-in caller as `auth.access_denied`.
- **Requests for no tenant.** An event that belongs to no tenant is traced by the server but isn't stored in any tenant's log.

## Event shape

Every event has the same fields. The `kind` and `data` fields depend on the kind:

```json
{
  "id": "aud_01JXK3V8Q2Y6M0N4P7R9S1T5WZ",
  "tenant": "tnt_01JXK2A0B3C4D5E6F7G8H9J0KL",
  "at": "2026-12-28T10:14:03Z",
  "actor": {
    "type": "identity",
    "provider": "mattrax",
    "subject": "4f1c8a2e",
    "email": "alice@acme.example",
    "credential": "cookie",
    "session": "9f2c4a7b1e0d"
  },
  "origin": {
    "ip": "203.0.113.7",
    "user_agent": "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_5)",
    "location": { "country": "AU", "region": "NSW", "city": "Sydney" }
  },
  "outcome": { "type": "success" },
  "summary": "alice@acme.example approved deployment dpl_01JXK4W9X0Y1Z2A3B4C5D6E7F8 (forced)",
  "kind": "deployment.approved",
  "data": {
    "deployment": "dpl_01JXK4W9X0Y1Z2A3B4C5D6E7F8",
    "previous": "dpl_01JXK1Q2R3S4T5U6V7W8X9Y0Z1",
    "forced": true,
    "warnings": []
  }
}
```

| Field | What it holds |
| --- | --- |
| `id` | The event's ID, `aud_` followed by a ULID. |
| `tenant` | The tenant the event belongs to. |
| `at` | When the event happened. |
| `actor` | Who or what acted. See [Who acted](#who-acted). |
| `origin` | Where the request came from. Absent for background work. See [Where it came from](#where-it-came-from). |
| `outcome` | `success`, `failure` or `denied`. See [Outcomes](#outcomes). |
| `summary` | One line for people and `grep`, built from the other fields. |
| `kind`, `data` | What happened, and its details. |

## Who acted

The `actor` is one of three things.

- **Identity.** A person or CI run, signed in through a provider. Its fields are:
  - `provider`: the provider's identity, such as `mattrax` for Mattrax SSO or the ID of one of your tenant's providers.
  - `subject`: the provider's ID for the caller.
  - `email`: the verified email address, when the provider gave one.
  - `credential`: how the caller presented its credential. `cookie` is a browser session, `dpop` is a CLI sign-in, `bearer` is a token a CI run presents, and `mattrax_token` is a short-lived token from a Mattrax account.
  - `session`: the first 12 characters of the session's hash. It ties together every event of one sign-in, but it can't be used to sign in.
- **Device.** A managed device acting through the device protocol. Its fields are `device` (the device ID) and `platform`.
- **System.** Server background work. Its `task` is one of:
  - `purge`: deletes expired events and deleted tenants.
  - `sweep`: clears stale work, such as abandoned drafts.
  - `allowance_refresh`: refreshes the device allowance from Cloud Services.
  - `genesis`: creates the first deployment of a new tenant.
  - `approval`: activates an approved deployment.

## Where it came from

The `origin` records three things:

- **`ip`**: the client's address. Behind a proxy, this is the client, not the proxy.
- **`user_agent`**: the `User-Agent` header the client sent, up to 256 characters.
- **`location`**: the client's country, region and city, when a trusted proxy supplies them. Mattrax doesn't have its own location database.

Mattrax only believes forwarding headers from proxies you list in `MATTRAX_TRUSTED_PROXIES`:

- A request from any other address is taken as coming from that address. Its forwarding and location headers are ignored.
- A request from a trusted proxy is walked from the nearest hop outwards. `Forwarded` is read if present, otherwise `X-Forwarded-For`. The first address that isn't a trusted proxy is the client.
- Location is read only from a trusted proxy, using the headers in `MATTRAX_CLIENT_LOCATION_HEADERS`.

See [Client addresses behind a proxy](../self-hosting.md#client-addresses-behind-a-proxy) for how to set these for Cloudflare, CloudFront and nginx.

## Outcomes

Every event has an outcome:

- `success`: the action completed.
- `failure`: the action ran and failed. It has a `code`, such as `MDMErrorDomain 12021`, and a `message`.
- `denied`: the action was refused before it ran. It has the `reason`.

## Finding events

A query is a string of terms, such as:

```text
kind:device.* outcome:failure device:dev_01JXK5 after:-24h -kind:device.sync "lock"
```

- A space joins terms with AND.
- `OR` in capitals joins alternatives. AND binds tighter than OR, so `a b OR c` means `(a AND b) OR c`.
- A `-` before a term or group negates it. `-kind:device.sync` leaves out device syncs.
- Parentheses group terms: `kind:secret.* (actor:alice@acme.example OR actor:bob@acme.example)`.
- A bare word or a quoted phrase, such as `"(forced)"`, matches the summary, ignoring case.

Keys match typed fields. Text is compared ignoring ASCII case unless noted.

| Key | Matches | Example |
| --- | --- | --- |
| `kind:` | A kind's exact name, or a prefix ending in `*`. | `kind:deployment.approved`, `kind:device.*` |
| `outcome:` | `success`, `failure` or `denied`. | `outcome:failure` |
| `actor:` | The identity's email or subject, exactly. | `actor:alice@acme.example` |
| `actor.provider:` | The identity's provider, exactly. | `actor.provider:mattrax` |
| `actor.subject:` | The identity's subject, exactly. | `actor.subject:4f1c8a2e` |
| `actor.email:` | The identity's email. `*` matches any text. | `actor.email:*@contractor.example` |
| `actor.kind:` | `identity`, `device` or `system`. | `actor.kind:system` |
| `credential:` | `cookie`, `dpop`, `bearer` or `mattrax_token`. | `credential:bearer` |
| `device:` | The device the event is about, or the device that acted. | `device:dev_01JXK5` |
| `platform:` | `apple` or `android`, for the device the event is about or that acted. | `platform:apple` |
| `deployment:` | The deployment the event is about. | `deployment:dpl_01JXK4` |
| `command:` | The device command or action, `cmd_` followed by a ULID. | `command:cmd_01JXK6` |
| `secret:` | The secret's name. | `secret:db-password` |
| `ip:` | The client's address, or every address in a CIDR range. | `ip:198.51.100.0/24` |
| `country:` | The client's country code. | `country:AU` |
| `after:` | At or after a time. | `after:-24h`, `after:2026-12-01T00:00:00Z` |
| `before:` | At or before a time. | `before:-1h` |

Times are RFC 3339, or relative to when the query runs: `-30s`, `-15m`, `-24h` or `-7d`. A query can be up to 2048 bytes and have up to 64 terms. A query that doesn't parse returns an error with the position of the problem. An unknown key or kind includes the closest valid spelling.

### Examples for security review

| Question | Query |
| --- | --- |
| Who was refused access in the last day? | `kind:auth.access_denied after:-24h` |
| Which sign-ins failed this week? | `kind:auth.sign_in_failed after:-7d` |
| Which secrets were read this month? | `kind:secret.read after:-30d` |
| Which secrets did a CI run read? | `kind:secret.read credential:bearer` |
| Every activation, rollbacks included | `kind:deployment.approved` |
| Activations that skipped warnings | `kind:deployment.approved "(forced)"` |
| What one person did this week | `actor:alice@acme.example after:-7d` |
| What a contractor did, leaving out device check-ins | `actor.email:*@contractor.example after:-30d -kind:device.*` |
| Everything from one network | `ip:198.51.100.0/24 after:-24h` |

### Examples for debugging device state

Agents and people use the same queries to check why a device is in a state.

| Question | Query |
| --- | --- |
| Why didn't this device get the policy? | `device:dev_01JXK5 kind:device.* outcome:failure after:-24h` |
| What did this device sync, and what failed? | `device:dev_01JXK5 kind:device.sync` |
| Every check-in from this device today | `device:dev_01JXK5 kind:device.checkin after:-1d` |
| Which Apple commands failed in the last day? | `kind:device.command_result outcome:failure platform:apple after:-1d` |
| Follow one command from delivery to result | `command:cmd_01JXK6` |
| Which device actions were requested recently? | `kind:device_action.created after:-1d` |

## Reading the log

Each command and endpoint needs `audit:read` in the tenant. Reading the log isn't recorded.

### mttx

```bash
mttx audit list -q 'kind:auth.access_denied after:-24h'
mttx audit get aud_01JXK3V8Q2Y6M0N4P7R9S1T5WZ --json
mttx audit tail -q 'device:dev_01JXK5 kind:device.*' --json | jq -c .
```

| Command | Does |
| --- | --- |
| `mttx audit list [-q <query>] [--limit <n>] [--all] [--json]` | Lists events, newest first, one page by default. `--all` reads every page. `--limit` is 1 to 500, default 100. The default output is a table. `--json` prints one event per line (NDJSON). |
| `mttx audit get <id> [--json]` | Shows one event. `--json` prints it as one pretty-printed JSON object. |
| `mttx audit tail [-q <query>] [--json]` | Follows new events as they're committed, until you press Ctrl-C. `--json` prints one event per line, for agents and CI. |

Without `--all`, `list` prints a hint on stderr when more pages exist, so stdout stays clean for scripts.

`mttx audit tail` reconnects after a dropped connection, with backoff, and resumes after the last event it printed. It doesn't replay events from before it started.

A query the server can't parse is shown with a caret under the position where parsing stopped, and a suggestion when one is close.

Exit codes:

- `0`: success, or `tail` stopped with Ctrl-C.
- `1`: a failure, such as an invalid query or a `tail` the server ended because the session was revoked. The problem's code and detail are printed.
- `2`: a usage error, such as an unknown flag.

### API

The API is under `/api/v1/tenants/{tenant}/audit`. Use a token from a token provider your tenant trusts as the bearer token. It's the same token CI passes to `mttx` as `MTTX_OIDC_TOKEN`.

List a page of events:

```bash
curl -sS -G "https://mdm.example.com/api/v1/tenants/$TENANT/audit" \
  --data-urlencode "q=kind:deployment.approved" \
  --data-urlencode "limit=50" \
  -H "Authorization: Bearer $TOKEN"
```

Pass the returned `next_cursor` as `cursor` to read the next page. Pages are newest first.

Get one event:

```bash
curl -sS "https://mdm.example.com/api/v1/tenants/$TENANT/audit/$EVENT" \
  -H "Authorization: Bearer $TOKEN"
```

Follow new events as a server-sent event stream:

```bash
curl -sSN -G "https://mdm.example.com/api/v1/tenants/$TENANT/audit/stream" \
  --data-urlencode "q=kind:auth.*" \
  -H "Authorization: Bearer $TOKEN"
```

To resume after a dropped connection, send `Last-Event-ID` with the ID of the last event you received:

```bash
curl -sSN -G "https://mdm.example.com/api/v1/tenants/$TENANT/audit/stream" \
  --data-urlencode "q=kind:auth.*" \
  -H "Authorization: Bearer $TOKEN" \
  -H "Last-Event-ID: aud_01JXK3V8Q2Y6M0N4P7R9S1T5WZ"
```

### Live stream guarantees and limits

- **Every matching event committed while the stream is open is sent.** The server checks the log about once a second, and each check re-reads the previous 10 seconds, so an event that commits a little late still arrives.
- **No event is sent twice on one connection.** Deduplication is per connection. Streams share no state, so each connection polls on its own, and this works across any number of server replicas.
- **Events are delivered near real time, not instantly.** Expect up to about a second of delay.
- **An invalid query is refused before the stream starts.** The server returns `400`.
- **The stream ends when the caller loses access.** Each poll checks the tenant's current access rules, so a deployment that removes the caller's `audit:read` ends the stream with `403`. Signing out ends a session's stream, and a stream opened with a token ends with `401 token-expired` when the token expires.
- **Bursts don't stall the stream.** Each poll reads up to about 4,000 events, and continues straight away when more are waiting.
- **An event that commits more than 10 seconds after a later event can be missed.** The overlap window covers ordinary commit delays.
- **A new stream starts from now.** Resuming with `Last-Event-ID` picks up after the event you last received. To read older events, use the list endpoint.

## Retention

Events are kept for the tenant's retention, set in `mattrax.yaml`:

```yaml
tenant:
  audit:
    retention: 365d
```

The default is `90d`. A retention is whole days, from `1d` to `3650d`, and `mttx validate` reports a value outside that range. The retention is applied when a deployment that sets it is approved. The `purge` system task then deletes events older than the retention. When a deleted tenant is purged, its events are deleted with it.

## Permission

Reading the audit log needs `audit:read`. The `administrator` role has it. To give it to someone else, add it to a custom role:

```yaml
tenant:
  roles:
    auditor: [audit:read]
```

## Guarantees

- **Changes and events commit together.** Each change is recorded in the same transaction as the change itself. If the transaction fails, both are rolled back.
- **Failing closed.** An action fails if its event can't be written. A device check-in or sensitive read isn't answered until its event is written.
- **Append only.** Events are never edited. The only removal is the retention purge, and the purge of a deleted tenant.
- **Scoped to one tenant.** Every query and stream is limited to the tenant in its path, and an event never appears in another tenant's log.