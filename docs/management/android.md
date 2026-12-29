---
title: "Manage Android devices"
titleSuffix: "Mattrax Docs"
description: "Manage Android devices with Mattrax: the Mattrax app, device owner and work profile modes, enrollment, policy settings, device actions and migration."
---

# Android

Mattrax manages Android devices through the Mattrax app. The app uses Android's built-in device management features, so it can enforce passcode rules, restrict features, configure Wi-Fi and wipe the device. It doesn't need Google Play Services, a Google account or any Google service to manage a device.

## How it works

Android lets one app on a device act as its management app. Android calls this the device policy controller. On a Mattrax device that app is the Mattrax app, and it does the work:

- **It keeps a local copy of your policies.** The app downloads the policies for its deployment, decides which ones apply to the device and applies them. If the device goes offline, it keeps enforcing the last policies it received and re-applies them after a restart.
- **It checks in with your server.** It keeps a connection open so the server can wake it when something changes, such as a new deployment or a device action. It also checks in on a schedule, every hour by default.
- **It reports back.** After each sync it tells the server which settings it applied and which it couldn't, with the reason.

Everything travels over normal HTTPS to the same address and port as the rest of your Mattrax server. Each request is also encrypted and signed with a key stored in the device's secure hardware, where the device supports it.

Because nothing depends on Google, Android management works with a self-hosted server on a network that can't reach the internet. Devices only need to reach your Mattrax server.

## Management modes

Android offers two ways to manage a device. You choose one for the tenant in configuration.

| | Fully managed (`device_owner`) | Work profile (`work_profile`) |
| --- | --- | --- |
| Best for | Devices your organisation owns | Personal devices used for work |
| What Mattrax controls | The whole device | A separate work profile, kept apart from personal apps and data |
| Needs a factory reset | Yes | No |
| Restart, Wi-Fi and Bluetooth restrictions, kiosk, OS updates | Yes | No |
| Wipe | Erases the whole device | Removes the work profile only |

### When is a factory reset needed?

Android only lets an app become the device owner while the device is being set up for the first time. This stops an app on a phone that's already in use from taking control of it. To make an existing device fully managed, you must factory reset it and set it up again, with the Mattrax app made the device owner during setup.

A work profile can be added to a device that's already in use, without a reset.

### Getting the Mattrax app into its role

The Mattrax app enrolls a device that's already in the right role, but it can't give itself that role. Android requires the role to be granted during setup, or when the person adds a work profile:

- **Fully managed:** Android grants the role from the setup wizard, usually by scanning a QR code on the welcome screen. Mattrax doesn't generate this QR code yet.
- **Work profile:** Android grants the role when the app asks to create a work profile and the person agrees. The Mattrax app doesn't start this yet.

Until these arrive, you can test fully managed mode on a freshly reset device that has no accounts added. Install the app and run:

```bash
adb shell dpm set-device-owner app.mattrax.android/.MdmDeviceAdminReceiver
```

:::warning
This command is for testing only. It needs USB debugging turned on and doesn't scale to a fleet.
:::

## Supported versions

Mattrax supports Android 11 and newer, on phones and tablets. Some settings need a newer version. The device reports a setting it can't apply as unsupported, and keeps applying everything else.

If you need an older version, [open an issue](https://github.com/mattrax/Mattrax/issues) with the devices you manage.

## Get the app

The Mattrax app is published with every release:

- on [Google Play](https://play.google.com/store/apps/details?id=app.mattrax.android); and
- as an APK on [GitHub Releases](https://github.com/mattrax/Mattrax/releases), named `mattrax-android-<version>.apk`, for devices without Google Play.

## Enrollment

### Turn on enrollment

Add `tenant.android.enrollment` to your configuration and deploy it:

```yaml
tenant:
  domain: acme.example          # needed for work email enrollment
  max_devices: 500              # optional, across Android and Apple
  android:
    enrollment:
      mode: device_owner        # or work_profile
```

| Setting | What it does |
| --- | --- |
| `mode` | `device_owner` for fully managed devices, or `work_profile`. Defaults to `device_owner`. |
| `tenant.domain` | Your email domain. Used for [work email enrollment](#enroll-with-a-work-email). |
| `tenant.max_devices` | The most devices the tenant can enroll, across Android and Apple. Leave it out for no limit. |

### Enrollment URL

Each tenant has one enrollment URL, `https://mdm.example.com/enroll/<tenant ID>`. Get it with:

```bash
mttx tenant show
```

Anyone with `devices:manage` can also see it in the dashboard. Share it with the person setting up the device, or put it in your provisioning tool's extras as `url`, with `key` (the server key pin) and `mode` optional. Anyone with the URL can start an enrollment, but nothing enrolls until someone signed in confirms it.

### Enroll a device

1. Open the enrollment URL on the device, or scan its QR code. Sign in with your work account, choose Android, and the page opens the Mattrax app.
2. The app shows a short code and an **Open in browser** button.
3. In the browser, sign in with your work account. The page shows the device's model and the organisation's name, and says what it is confirming.
4. Type the code shown on the device. If you're allowed to, choose **My device** or **Shared device (no user)**, then confirm.
5. The app returns and finishes enrolling. The person who confirmed is recorded as the device's user, unless the device is shared.

A device enrolls only once someone with permission confirms it. Someone with only `devices:self-enroll` can enroll their own device. Choosing **Shared device** needs `devices:manage`, and the person confirming makes that choice explicitly. Handoffs expire after 15 minutes. A wrong code cancels the handoff, so start again on the device.

### Enroll with a work email

People can enroll by typing their work email into the app. The app finds your server from the email domain, then goes through the same sign-in and confirmation as the enrollment URL.

To set this up:

1. Set `tenant.domain` to your email domain and approve the deployment. Approval checks the DNS record below before it takes effect, so only the tenant that proves it owns a domain can use it.
2. Create the DNS records. `mttx domains` prints them with your tenant ID and checks them:

   ```text
   androidenrollment.acme.example  CNAME  <your tenant's management host>
   _mattrax.acme.example           TXT    "mattrax-tenant=<tenant-id>"
   ```

3. Make sure your server has a TLS certificate from a public certificate authority. The app won't trust a private one for this step.

On the device, the person opens the Mattrax app, enters their work email, chooses **Company-owned device** or **Work profile**, checks that the organisation is right and signs in.

The email typed on the device only finds your organisation. The person who signs in and confirms the enrollment is recorded as the device's user, unless an administrator confirms it as a shared device.
## Policies

An Android policy is a YAML or JSON file:

```yaml
# policies/android/baseline.yaml
type: android
payload:
  encryptionPolicy: REQUIRED
  cameraDisabled: true
  passwords:
    minimumLength: 8
    quality: ALPHANUMERIC
```

| Field | What it is |
| --- | --- |
| `type` | Always `android`. |
| `id` | Optional. Keeps the policy's identity if you rename or move the file. |
| `conditions` | Optional. Which devices the policy applies to. See [Conditions](#conditions). |
| `payload` | The settings. Write a grouped setting such as `passwords.minimumLength` either nested, as above, or as one key: `passwords.minimumLength: 8`. |

### When policies overlap

A device often matches several policies. When two set the same setting, Mattrax combines them using the most restrictive value:

- An on/off restriction is on if any policy turns it on.
- A minimum, such as passcode length, uses the highest value.
- A timeout or attempt limit uses the lowest value.
- Block lists are combined, and allow lists keep only the entries every list shares.

Some settings can't be combined, such as two different always-on VPNs, or two allow lists with nothing in common. Mattrax refuses to create the deployment and shows which policies conflict. Policies whose conditions can never match the same device don't conflict.

### Conditions

Android conditions go inside the policy file. The device checks them itself, so a policy starts or stops applying as soon as the device changes, such as after an OS update, without waiting for the server.

```yaml
type: android
conditions:
  os_version: ">= 13"
  management_mode: device_owner
payload:
  tetheringDisabled: true
```

| Condition | Matches |
| --- | --- |
| `os_version` | The Android version, such as `">= 13"`, `"< 14"`, `"11-13"` or `">= 12, < 15"`. |
| `sdk_int` | The Android API level, with the same comparisons. |
| `management_mode` | `device_owner`, `work_profile`, or a list of both. |
| `capabilities` | Features the device must have: `play_services`, `play_store`, `strongbox` or `package_installer`. |

Every condition must match for the policy to apply.

### Settings

Some settings only work in one mode: **Fully managed** (`device_owner`) or **Work profile** (`work_profile`). The others work in both.

**Restrictions**

| Setting | Value | Mode | What it does |
| --- | --- | --- | --- |
| `cameraDisabled` | true/false | Both | Turns off the cameras. |
| `statusBarDisabled` | true/false | Fully managed | Hides the status bar. |
| `usbFileTransferDisabled` | true/false | Both | Blocks file transfer over USB. |
| `bluetoothDisabled` | true/false | Fully managed | Turns off Bluetooth. |
| `wifiDisabled` | true/false | Fully managed | Stops the user changing Wi-Fi settings. |
| `tetheringDisabled` | true/false | Fully managed | Blocks hotspot and tethering. |
| `workProfile.crossProfileDataSharingDisabled` | true/false | Fully managed | Blocks copying, sharing and contact lookups between the work and personal profiles. |

**Passcode and lock screen**

| Setting | Value | Mode | What it does |
| --- | --- | --- | --- |
| `passwords.minimumLength` | 4–64 | Both | Minimum passcode length. |
| `passwords.quality` | `SOMETHING`, `NUMERIC`, `ALPHABETIC`, `ALPHANUMERIC` or `COMPLEX` | Both | What the passcode must contain. |
| `passwords.expirationTimeout` | Seconds | Both | How long until the passcode must be changed. |
| `passwords.historyLength` | 0–100 | Both | How many previous passcodes can't be reused. |
| `passwords.maxFailedAttempts` | 1–100 | Both | Wrong passcode attempts before the device is wiped. |
| `biometrics.disabled` | true/false | Both | Turns off fingerprint and face unlock. |
| `keyguardDisabledFeatures` | List, such as `secure_camera`, `widgets`, `trust_agents`, `fingerprint`, `face` or `all` | Both | Lock screen features to turn off. |
| `workProfile.passwordQuality` | As `passwords.quality` | Work profile | What the work profile passcode must contain. |
| `workProfile.passwordExpirationTimeout` | Seconds | Work profile | How long until the work profile passcode must be changed. |
| `workProfile.maximumFailedPasswordsForWipe` | 1–100 | Work profile | Wrong attempts before the work profile is removed. |

:::warning
`passwords.maxFailedAttempts` **wipes** the device, or removes the work profile, once the limit is reached. It doesn't just lock it.
:::

**Encryption**

| Setting | Value | Mode | What it does |
| --- | --- | --- | --- |
| `encryptionPolicy` | `ENABLED` or `REQUIRED` | Both | Requires storage encryption. Once applied it isn't turned off again. |

**Apps**

| Setting | Value | Mode | What it does |
| --- | --- | --- | --- |
| `apps.unknownSourcesDisabled` | true/false | Both | Blocks installing apps from outside an app store. |
| `allowedApps` | List of package names | Both | Only these apps can run. Others are suspended. |
| `blockedApps` | List of package names | Both | Suspends these apps. |
| `appRestrictions` | Map of package name to settings | Both | Managed configuration for apps that support it. |
| `permissions.grant` | List of `package/permission`, such as `com.example.app/android.permission.CAMERA` | Both | Grants app permissions without asking. |
| `permissions.deny` | List of `package/permission` | Both | Denies app permissions. |
| `delegatedGrants` | List of `{package, scope}` | Fully managed | Lets another app perform some management tasks. |
| `kiosk.allowedPackages` | List of package names | Fully managed | Apps allowed in kiosk (lock task) mode. |
| `kiosk.lockTask` | true/false | Fully managed, Android 9+ | Opens the first app in `kiosk.allowedPackages` in kiosk mode, so the device can only use the allowed apps. Set `kiosk.allowedPackages` in the same policy. |

**Network**

| Setting | Value | Mode | What it does |
| --- | --- | --- | --- |
| `wifi.networks` | List of networks | Both | Adds Wi-Fi networks. See the example below. |
| `vpn.alwaysOn` | `{package, lockdown, allowed_packages}` | Fully managed | Keeps a VPN app always connected. With `lockdown: true`, apps can't use the network when the VPN is down. |
| `proxy.global` | `{host, port, exclusions}` or `{pac_url}` | Both | Sets an HTTP proxy. |
| `certificates.caCertificates` | List of PEM certificates | Both | Installs trusted CA certificates. |

```yaml
payload:
  wifi:
    networks:
      - ssid: Acme-Staff
        security: wpa2        # open, wpa2, wpa3 or transition (WPA2/WPA3)
        config:
          password: correct-horse-battery-staple
          hidden: false
```

:::info
Secrets can't be used inside policy files yet, so a Wi-Fi password in a policy is stored in your repository.
:::

**OS updates**

| Setting | Value | Mode | What it does |
| --- | --- | --- | --- |
| `updates.installWindow` | `{start: "02:00", end: "04:00"}` | Fully managed | The daily window when system updates install. |
| `updates.freezePeriods` | List of `{start: {month, day}, end: {month, day}}` | Fully managed | Dates when system updates are held back. |

**Mattrax app**

| Setting | Value | Mode | What it does |
| --- | --- | --- | --- |
| `management.userUnenrollDisabled` | true/false | Both | Hides **Unenroll** in the app, so only an administrator can unenroll the device. |
| `management.maximumSyncIntervalMinutes` | 15–10080 | Both | How often the app checks in on its own. Values under 15 minutes are rounded up to 15. |
| `management.requireStrongBox` | true/false | Both | Requires the device key to be stored in a dedicated security chip (StrongBox). |

## Device actions

Run these with `mttx devices <action> <device>...`. Each command shows what it will do and asks you to confirm.

| Action | Fully managed | Work profile | What it does |
| --- | --- | --- | --- |
| `sync` | Yes | Yes | Asks the device to check in now and re-apply every setting. |
| `lock` | Yes | Yes | Locks the screen. |
| `restart` | Yes | No | Restarts the device. |
| `wipe` | Yes | Yes | Fully managed: factory resets the device. Work profile: removes the work profile and everything in it. |
| `unenroll` | Yes | Yes | Removes Mattrax management and the settings it applied. |

A device that's offline gets the action the next time it connects. Cancel it before then with `mttx devices cancel-action <device> <action-id>`.

People can also unenroll from the Mattrax app, unless a policy sets `management.userUnenrollDisabled: true`.

## Migrating from another MDM

How you move a device depends on its mode:

- **Fully managed devices** must be factory reset, because only one app can be the device owner and Android only assigns it during setup. Plan the reset with the people using the devices.
- **Work profiles** can be moved without a reset. Remove the old work profile, or unenroll it from your old MDM, then enroll with Mattrax.

Your existing policies need converting to Mattrax's format. A coding agent can do most of this. Export your policies from your current MDM into the repository, then give the agent a prompt like this:

```text
Convert the Android policies exported from our old MDM in ./export into
Mattrax Android policies under ./policies/android, and list them in
mattrax.yaml.

Read AGENTS.md and https://mattrax.app/docs/management/android for the
Mattrax policy format and the list of supported settings. Group related
settings into a few policies, such as baseline, passcode and Wi-Fi.

For every setting in the export, either map it to a Mattrax setting or list
it in MIGRATION.md as unsupported, with the original value. Don't guess at
settings that aren't documented. Put Wi-Fi passwords and other credentials
in MIGRATION.md for me to review instead of committing them.

Run `mttx validate` until it passes. Don't create a deployment.
```

Review the converted policies and `MIGRATION.md` yourself before you deploy.

## Not yet supported

- **QR code setup.** Making a device fully managed from the setup wizard.
- **Work profile setup from the app.**
- **Zero-touch enrollment.** Having devices bought from a reseller enroll themselves when first turned on.
- **Managed Google Play.** Installing and updating apps from Google Play.
- **Installing apps.** Mattrax can configure, allow and block apps, but can't install them yet.
- **Play Integrity checks.** `management.playIntegrityEnabled` is accepted but has no effect yet. Follow [issue #1104](https://github.com/mattrax/Mattrax/issues/1104).