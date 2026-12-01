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

The endpoint accepts authenticated macOS devices only. This build ships no
sampler, so an operator must provide one before usage appears. A report from
Windows, Android or iOS/iPadOS is rejected: storing one would turn "no
telemetry" into a fabricated usage figure.

## What each platform reports

| Platform | Usage | Why |
| --- | --- | --- |
| macOS | Ingestion ready; no sampler ships | The server contract accepts a frontmost-application aggregate, but this build does not include a macOS sampler. A tenant with no reporting device sees usage as unknown, not zero. |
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
- **unused** — the platform reports usage for this tenant (at least one device
  has reported), and no device used the title in the
  last 90 days;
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

## Permissions and retention

- Reading the report requires `applications.read`.
- Creating, editing or deleting a licence record requires `applications.write`.
- Every licence change is audited as `licensed_software.created`,
  `licensed_software.updated` or `licensed_software.deleted`.
- Usage retention is a tenant setting, 30–730 days, default 365. The daily
  maintenance sweep deletes rows older than the tenant's window.
- A tenant can opt out of usage collection. New reports are accepted and
  discarded, and the page says usage is disabled. Installed inventory and
  licence comparisons keep working because they are MDM data, not agent
  telemetry.

Application content is never collected. The raw points are per-app seconds; the
report contains only aggregates.
