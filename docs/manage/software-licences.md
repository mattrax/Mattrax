# Application usage and software licences

The **Usage & licences** tab (`/t/:tenantId/applications/licences`) answers
three questions without exporting inventory to a spreadsheet:

- which applications are installed, and how many devices have each one;
- which applications were actually used in the last 30 and 90 days;
- whether the organisation owns enough seats for what is installed.

It does not buy, renew or unassign anything. It is telemetry and compliance.

## What is collected

| Data | Source | Notes |
| --- | --- | --- |
| Installed applications | MDM inventory (`device_application`) | Bundle id, ProductCode or package name, name, version and a per-device snapshot. Unchanged by this feature. |
| Foreground usage | Endpoint agent, one aggregate per application per device per UTC day | Active seconds only. No window titles, document names, URLs or per-session samples. |

Usage is reported by the endpoint agent, not the MDM channel. A report is at
most 500 applications and is validated to:

- a real UTC day within the last seven days (at most one day ahead);
- 0–86,400 active seconds per application, with duplicate ids summed and capped;
- a non-empty identifier of at most 255 characters.

A retry for the same day **replaces** that day's row instead of adding to it, so
a lost response cannot double-count usage.

```http
POST /api/v1/application-usage-agent/report
Authorization: Bearer <device token>

{ "day": "2026-12-01",
  "apps": [
    { "applicationId": "com.example.app", "name": "Example", "activeSeconds": 1800 }
  ] }
```

The bearer token is the signed agent token already used by the script channel,
so a device can only report for itself.

The endpoint accepts authenticated macOS devices only. The mattraxd agent
ships the sampler: it reads the frontmost application every 15 seconds, keeps
active seconds per bundle id per day in a private bounded state file, and
reports each completed UTC day. A report from Windows, Android or iOS/iPadOS is
rejected: storing one would turn "no telemetry" into a fabricated usage figure.

The sampler only reports bundle ids on its whitelist: the identifiers delivered
in an optional `com.mattrax.application-usage` profile, or the app bundles
installed in the standard application roots when that payload is absent. Helper
processes, background agents and `loginwindow` are therefore never reported.
Sampling pauses while the screen is asleep or the user is idle for five minutes,
and elapsed time comes from a monotonic clock with a per-sample cap, so a clock
change or a suspended machine cannot fabricate usage. A backwards clock at
midnight merges into the existing pending day instead of double-counting.

`mattraxd` is a launchd system daemon, which does not share the logged-in
user's WindowServer session. When its own frontmost-application lookup returns
nothing it asks a one-shot copy of itself for one sample through
`launchctl asuser <console-uid> ... agent usage-sample`, so a device with a
logged-in user still reports. A Mac with no console user samples nothing.

The agent reads its server URL and device token from the optional usage payload
or, when that is absent, from an installed script or restricted-software profile
for the same device. A tenant with no agent credentials reports nothing and the
page keeps saying usage is unknown rather than zero. Local tests and self-hosted
deployments can also set `MATTRAX_APPLICATION_USAGE=off` on the device.

## What each platform reports

| Platform | Usage | Why |
| --- | --- | --- |
| macOS | Yes, by `mattraxd` | The agent samples the frontmost application's bundle id and reports daily active seconds. An opted-out tenant or a device without agent credentials sees usage as unknown, not zero. |
| Windows | No | Inventory reports installed applications, not foreground time, and no Windows usage sampler ships yet. The report shows usage as unavailable, not zero. |
| Android | No | The Android Management API reports install and state information, not foreground usage. Mattrax does not request usage access. |
| iOS/iPadOS | No | No endpoint agent runs on those platforms. |

This table is repeated on the page. A title on an unsupported platform is
**unknown**, never **unused**, because the absence of telemetry is not evidence
of absence of use.

## Licence records

A licence record contains a title, optional vendor, platform, an optional
identifier (bundle id, MSI ProductCode or Android package), a licence metric
(per device, per user or per seat), seats owned, an optional renewal date,
annual cost and notes.

An identifier is matched case-insensitively against the installed application.
A record without an identifier is matched by display name, which is less exact
and is labelled as such in the page.

Status:

- **over-allocated** — devices with the title installed exceed seats owned;
- **unused** — the title is installed on a platform whose agent reports
  usage, the tenant has at least one reporting device, and no device used the
  title in the last 90 days. A title with no installed device, or one whose
  platform has no sampler, stays **unknown** rather than being called unused;
- **unknown** — no seats, or the platform does not report usage;
- **compliant** — installed devices fit the seats and the title was used (or the
  platform cannot report usage but the seats fit).

Per-user and per-seat titles are compared with **installed devices**, because
Mattrax has no entitled-user link. The page and the CSV label the count basis as
`device` rather than implying a named-user count.

Renewals are flagged when the renewal date is within 30 days (or already past).
The CSV export contains the licence rows and the same derived columns. The
dashboard generates it from the report in the browser; `GET
/api/v1/tenants/:tenantId/software-compliance/export` exposes the same CSV for API
clients only.

## Alerts

The daily maintenance run compares the report with the tenant's licences and
records a system audit event for each new issue:

- `software_licence.over_allocated` when installed devices exceed seats;
- `software_licence.unused` when a title with seats is installed on a
  usage-reporting platform and has had no reported use for the configured
  window (90 days by default). A never-installed entitlement stays unknown.

Each new event also dispatches the matching webhook
(`software.licence_over_allocated` or `software.licence_unused`) with the
licence id, seats, installed devices and last-used day. A title that is both
over-allocated and unused produces one over-allocation alert rather than two.

The audit log is the dedupe store: the same licence and kind is not repeated
inside a seven-day cooldown. A licence on a platform with no usage sampler, or
in a tenant where usage is disabled, is never called unused. The licences page
shows the same totals in a banner so an administrator who opens the page sees
the issue without waiting for a webhook.

## Permissions and retention

- Reading the report requires `applications.read`.
- Creating, editing or deleting a licence record requires `applications.write`.
- Every licence change is audited as `licensed_software.created`,
  `licensed_software.updated` or `licensed_software.deleted`.
- Usage retention is a tenant setting, 30–730 days, default 365. The daily
  maintenance sweep deletes rows older than the tenant's window.
- A tenant can opt out of usage collection. New reports are accepted and
  discarded, and the page says usage is disabled. The agent reads the
  `disabled` response, drops any queued days and pauses sampling for 24 hours
  before probing again, so an opted-out device stops sending telemetry without
  needing a restart. Installed inventory and licence comparisons keep working
  because they are MDM data, not agent telemetry.

Application content is never collected. The raw points are per-app seconds; the
report contains only aggregates.
