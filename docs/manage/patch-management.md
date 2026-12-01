---
title: Patch management
description: Require a minimum third-party app version, see which devices are behind and queue updates through the catalogue.
---

# Patch management

Patch management keeps a third-party application at the version you choose. It does not
host or sign vendor packages: a patch policy is a rule over an existing
[application catalogue](./applications.md) entry, and its compliance comes from the
installed-application inventory those devices already report.

## What a patch policy contains

| Field           | Meaning                                                                                               |
| --------------- | ----------------------------------------------------------------------------------------------------- |
| Application     | The catalogue app to patch. Its platform and installers are reused.                                   |
| Target version  | The version the fleet should run. Leave empty to follow the newest catalogue installer.               |
| Minimum version | Devices below this are an explicit policy breach, even before the target.                             |
| Allow downgrade | Install the target over a newer reported build. Off by default.                                       |
| Patch unknown   | Treat a device that reports no version as needing the update.                                         |
| Action          | `notify` records a notification, `defer` waits for the deferral window, `enforce` queues immediately. |
| Delivery        | `automatic` acts from the policy; `self-service` leaves the update for the device user.               |
| Deferral        | Days a device may wait before an update is queued.                                                    |
| Deadline        | Days from a queue request until the update is considered overdue.                                     |
| Retry limit     | Retries after a failed or non-converging attempt.                                                     |
| Priority        | Higher wins when two policies target the same application.                                            |
| Assignments     | Device and group includes/excludes, with the same include/exclude precedence as policies.             |

## Compliance

The device list is resolved from the policy's assignments, then each device's latest
`device_application` row for the app's bundle identifier, MSI ProductCode or Android
package is compared with the policy:

| State                | Meaning                                                                  |
| -------------------- | ------------------------------------------------------------------------ |
| **Up to date**       | The reported version satisfies the target and minimum.                   |
| **Update available** | The app is installed below the target, or the vendor update flag is set. |
| **Below minimum**    | The reported version is below the policy's minimum.                      |
| **Unknown**          | The device has reported inventory but no usable version.                 |
| **Not installed**    | The device reported inventory and the app is not in it.                  |

The policy header counts devices in each state and the percentage that are current. A
target the catalogue cannot reach is shown as a warning, and **Queue updates** refuses
to claim an update no installer can deliver.

## Queueing an update

**Queue updates** records one update row per device and policy. A queued, notified or
deferred row is never duplicated by a second request. When the plan says `queued`, the
request is handed to the normal application install path, so:

- the best installer for the device's platform, OS version and capabilities is selected;
- command de-duplication and the existing delivery budget still apply;
- install provenance is recorded for a later uninstall;
- Android recompiles the device's Managed Google Play policy instead of sending a
  command.

A device becomes **up to date** when its next inventory reports a compliant version;
the queue status alone is not proof that the update landed.

## Platform capability

| Platform             | Inventory                                                                                                            | Update delivery                                                                                        |
| -------------------- | -------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------ |
| macOS / iOS / iPadOS | Apple reports installed versions.                                                                                    | Catalogue install/update commands. An uploaded package or manifest must still be signed and reachable. |
| Windows              | Win32 inventory reports versions. `hasUpdateAvailable` is always false because OMA-DM has no vendor update metadata. | MSI only. A non-MSI installer is detected and shown as non-compliant without a false update promise.   |
| Android              | `applicationReports` reports versions.                                                                               | Managed Google Play policy recompiles on the next device sync; there is no per-app install command.    |

## API

All endpoints require the `applications.read` or `applications.write` permission.
Creating, editing, deleting or queueing also requires a recent step-up.

```http
GET    /api/v1/tenants/:tenantId/patch-policies
POST   /api/v1/tenants/:tenantId/patch-policies
GET    /api/v1/tenants/:tenantId/patch-policies/:id
PATCH  /api/v1/tenants/:tenantId/patch-policies/:id
DELETE /api/v1/tenants/:tenantId/patch-policies/:id
POST   /api/v1/tenants/:tenantId/patch-policies/:id/queue
GET    /api/v1/tenants/:tenantId/devices/:id/patch-status
```

`POST .../queue` accepts `{ "deviceIds": ["…"], "dryRun": true }` to preview a plan
without writing update rows or sending commands. Queue, edit and delete actions are
recorded as `patch_policy.*` audit entries.

## Dashboard and dynamic groups

The dashboard and scheduled reports expose a **Patch compliance** dataset. It reports
patch states (up to date, update available, below minimum, unknown, not installed) as pie
buckets, and table rows for the most-outdated titles with their target version and device
count. The dataset is gated by applications.read, so a dashboards-only role sees an empty
patch widget instead of title/version data.

Dynamic groups can use the **Patch state** criterion with an application id or bundle id:
is behind on, is up to date on, has an update for, is below the minimum for, has an
unknown version of, or does not have. The criterion is evaluated by the shared patch read
model, so it agrees with the patch page and dashboard, and a device with unloaded patch
state never matches a positive condition. The group preview shows the same resolver result
before saving.

## Current limits

- **Vendor version feeds are out of scope.** Mattrax does not poll Homebrew, winget,
  Managed Google Play or vendor release pages. The target comes from the policy or the
  newest catalogue installer, and an operator updates the catalogue for a new release.
  Issue #561 keeps hosting/signing and a curated, auto-updating installer catalogue as a
  separate product decision (see #431).
- The Windows path cannot patch non-MSI applications, and Android updates wait for the
  device's next policy sync.
