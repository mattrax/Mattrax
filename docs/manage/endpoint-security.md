# Endpoint security

Mattrax can answer "is this Mac protected, and has anything been detected?" without
replacing the endpoint-protection product. It connects to Jamf Protect, Microsoft Defender,
SentinelOne or a generic webhook, accepts the signed `mattraxd` agent report, and folds the
result into device health and the audit trail.

Nothing here installs a security product. Deploy the vendor's agent through the normal
[application catalogue](/manage/applications); its assignment, install state, inventory and
audit remain the same. Mattrax ingests the agent state and detections the product already
knows about.

## What each platform can prove

| Platform | Evidence                                                                                                                                                                                                            |
| -------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| macOS    | `mattraxd` scans for the catalogue's products, reports each product's version, executable, running state and code-signing team id, and turns the result into posture and health. Providers can also post detections to the tenant webhook. |
| Windows  | Defender state is shown only when a signed agent or provider report supplies it. This build's OMA-DM inventory does not expose Defender health, so a device without a report is "not reporting", never "protected". |
| Android  | The Android Management API does not expose Play Protect state to Mattrax, so the device is shown as not reporting.                                                                                                  |

A missing report is not evidence of malware and it is not evidence of protection. The
device page shows the platform's capability next to the state.

## Requirements and health

Open **Endpoint security** in the tenant sidebar. Turn on **Require endpoint protection**
to make missing or stopped agents a compliance warning. With the policy on, device health
gains:

- **No endpoint protection** — the tenant requires it but the device has no fresh report
  or reports no agent installed.
- **Endpoint protection stopped** — the last report says the product is installed but not
  running.
- **Endpoint protection unverified** — a product is running but its code signature is not
  verified against the vendor's expected team id, the catalogue has no team id for that
  vendor, or the process is not in Mattrax's catalogue. Only "verified" counts as
  protection; an unknown product is never counted.
- **Malware detected** — a critical detection was reported in the last seven days. This is
  a critical health reason.

A report becomes stale after seven days (`SECURITY_LIMITS.agentStaleAfterDays`). Detections
are retained for the tenant's **Retention (days)** setting (7–365, default 90).

## What the macOS collector detects

The collector in `apps/mattraxd` scans:

- `/Applications` (including nested application folders);
- `/Library/Application Support` for vendor bundles and system extensions;
- running processes, by executable base name and bundle path;
- launchd jobs from `launchctl list`, so a system extension with no bundle in the scanned
  directories still counts as running.

The product list is one catalogue shared by the agent and the server
(`packages/enterprise-domain/src/endpointCatalogue.json`). It currently covers Microsoft
Defender, CrowdStrike Falcon, SentinelOne, Jamf Protect, Sophos, ESET, Trend Micro and Palo
Alto Cortex XDR. Each entry records the display name, vendor, bundle ids, executables,
launchd labels and expected signing team ids. Adding a product is a data change; the
agent embeds the same JSON at compile time, so the two cannot drift.

Classification is deliberately simple:

| Evidence                        | State                    |
| ------------------------------- | ------------------------ |
| A catalogue bundle is running   | Healthy                  |
| A catalogue bundle is installed, no process or launchd job | Stopped |
| No catalogue product is present | Missing                  |
| A security-looking process that is not in the catalogue | Unverified, reported by name only |

Unknown products are reported generically: Mattrax does not guess a vendor and never
claims the device is protected. Only a catalogue match whose code signature verifies
against the expected vendor team id is "Protected". A known product whose vendor team id
is not catalogued stays "Unverified", even though the product itself is recognised.

The collector reads the team id with `codesign -dv --verbose=4` on the bundle and sends
it with the product. The server compares it with the catalogue:

- **Verified** — the team id matches an expected vendor identity.
- **Mismatch** — a different team id, or no team id at all for a product whose vendor
  identity is known. The product is still reported, but it does not count as protection.
- **Unknown** — the catalogue has no expected team ids yet for that vendor, so Mattrax
  cannot prove the signature either way.

### Cadence

The collector runs inside the existing daemon tick; it does not add a busy loop. The tick
checks the schedule before doing any work, then scans on a short-lived worker (bounded
`ps`, `launchctl` and `codesign` calls with timeouts, and a one-hour signature cache).
It scans once every 15 minutes plus up to two minutes of per-device jitter (derived from
the device token, so a fleet does not report in lockstep) and posts when the scan differs
from the last report. A state change is therefore picked up on the next scan, not instantly.
A failed post backs off exponentially from 30 seconds to one hour, and the tick loop never
waits for a scan or a post.

The report is signed by the device token, the same credential the script channel uses.
While **Require endpoint protection** is on, Mattrax installs a
`com.mattrax.endpoint-protection` profile with `ServerURL`, `DeviceToken` and
`IntervalSeconds` at Mac check-in; turning the requirement off removes the profile, which
is the server-side collection gate. Only that dedicated payload authorises collection: the
agent no longer reuses script or restricted-software credentials, so removing the profile
stops reporting even while other Mattrax payloads remain installed.

The collector config and the catalogue are versioned separately from the server:
`mattraxd` embeds the catalogue at build time, so adding a product server-side does not
update already-deployed agents. Ship a new agent build for catalogue changes. Catalogue
edits are part of the agent workflow's path filter; the general CI workflow has no Rust
job, so `release-agent.yml` is the job that builds and tests the embedded copy.

## Agent report contract

`mattraxd` authenticates with the signed device token already used by the script channel
and posts to:

```
POST /api/v1/security-agent/report
Authorization: Bearer <device token>
Content-Type: application/json
```

```json
{
  "product": "Jamf Protect",
  "version": "2.1.0",
  "installed": true,
  "running": true,
  "signature": "verified",
  "checkedInAt": "2026-12-01T12:00:00.000Z",
  "products": [
    {
      "id": "jamf-protect",
      "name": "Jamf Protect",
      "bundleId": "com.jamf.protect",
      "executable": "JamfProtect",
      "version": "2.1.0",
      "installed": true,
      "running": true,
      "teamId": "483DWKW443"
    }
  ],
  "events": [
    {
      "externalId": "det-123",
      "threatName": "OSX.Evil",
      "path": "/Applications/Evil.app",
      "action": "quarantined",
      "severity": "critical",
      "occurredAt": "2026-12-01T11:59:00.000Z",
      "product": "Jamf Protect",
      "productVersion": "2.1.0",
      "detail": "Blocked by on-access scanning"
    }
  ]
}
```

A report carries at most 20 products and 100 events. Stored detections are capped per
device (`SECURITY_LIMITS.maxEventsPerDevice`) at write time, in addition to the tenant
retention sweep. `product`, `installed` and
`running` stay the platform-agnostic summary every reporter sends; `products` is the
per-product inventory. The server takes product names and vendors from the catalogue, not
from the payload, so a compromised agent cannot label an arbitrary process as a known
product. `threatName` is required; `severity` is one of
`critical`, `high`, `medium`, `low`, `info` or `unknown`; `action` is `blocked`,
`quarantined`, `remediated`, `allowed`, `detected` or `unknown`. A report claiming
`running: true` with `installed: false` is rejected. The response reports accepted,
duplicate and rejected counts.

An event with an `externalId` is deduped on provider, device and external id; without one,
the fingerprint covers the provider, device, timestamp, action, severity, threat and path.
The same vendor id on two devices is two detections, so each affected device alerts.
Re-sending the same event increments its occurrence count instead of appending another row.

A critical detection stays on the device rollup for the full seven-day window even when a
later benign detection arrives.

## Provider webhooks

Connect a provider on the fleet page. Mattrax returns an ingest token **once**; only its
suffix is stored. Send that value as a bearer token:

```
POST /api/v1/security-webhook/report
Authorization: Bearer secwh_...
Content-Type: application/json
```

The body is the agent shape above plus a device identifier. Use `deviceId` when the
provider knows Mattrax's id; `serial` is accepted as a fallback inside the same tenant.
At least one is required. The agent state is optional: without it, detections are still
recorded against the existing agent row and the collector's signature/known evidence is
left untouched — a detection-only webhook never invents or clears agent state. A provider
token can only ever resolve a device in its own tenant.

A provider summary without a product inventory cannot claim protection: without a
catalogue-matched product with a verified signature the device stays "Unverified".

The **Polling URL** field accepts an HTTPS JSON endpoint as a fallback. It is stored, but
vendor-specific polling adapters are not shipped in this build; until one is supplied, use
the webhook. Do not put an API token in the URL: use the credential field.

## Alerts and audit

A new detection emits `security.threat_detected`; an agent that becomes unhealthy emits
`security.agent_unhealthy` once per episode. The episode guard clears only when the agent
returns to **Protected**, so threat, unverified and stopped states do not re-alert every
sweep. Alerts are suppressed entirely while the tenant does not require endpoint
protection. Both are signed webhooks. Adding alert
recipients also queues an email through the outbox, with the same retry and dedupe rules as
other transactional mail.

Reading endpoint security (`security.read`) is granted to administrators and auditors,
not to plain members; detections name products, signatures and device activity. Connecting
or removing a provider and changing policy, retention or recipients write a tenant audit
entry (`security.provider_connected`, `security.provider_updated`,
`security.provider_disconnected`, `security.settings_updated`) and require step-up
confirmation.

## Limitations

- Vendor API polling is still a follow-up: the `pollUrl` field is stored but no
  vendor-specific polling adapter consumes it yet. Credentials are sealed but not
  validated against the vendor until an adapter uses them.
- A process is only counted as a catalogued product when its executable path is inside the
  vendor bundle or a catalogue install root. A file merely named like a vendor agent in
  `/tmp` does not make a stopped product look running.
- `mattraxd` must be installed and able to report. A Mac without the agent shows as not
  reporting, even when another EDR is present. The collector detects other products but
  cannot prove their state without a report.
- Windows and Android collectors are a follow-up. The report shape is platform-agnostic,
  but only macOS is scanned in this build.
- Detection payloads are bounded and stored as evidence; Mattrax is not a full telemetry
  or investigation console and does not collect process trees, memory or file contents.
- Android Play Protect, and Defender state from OMA-DM, are not claimed by this build.
- The catalogue's signing team ids are curated from public vendor identities. Vendors with
  no catalogued team id report "signature unknown" rather than a false mismatch.
