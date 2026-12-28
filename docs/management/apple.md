---
title: "Manage Apple devices"
titleSuffix: "Mattrax Docs"
description: "Manage iPhone, iPad and Mac with Mattrax: the APNs certificate, enrollment, supervision, configuration profiles, declarations and device actions."
---

# Apple

Mattrax manages iPhone, iPad and Mac using Apple's built-in MDM protocol, including Declarative Device Management (DDM). Devices don't need an app. They enroll by installing a profile, and from then on Apple's push service tells them when to check in.

## Before you start

You need:

- **An Apple push (APNs) certificate.** Apple only delivers management notifications to servers that hold one. Mattrax won't enroll Apple devices or deploy Apple policies without it. See [Push certificate](#push-certificate).
- **A public HTTPS address for your server.** On Mattrax Cloud this is already set up. When self-hosting, devices must reach `MATTRAX_PUBLIC_URL` from wherever they are. See [Network requirements](#network-requirements).
- **An Apple Account for your organisation.** You sign in with it to create and renew the push certificate. Use one owned by the organisation, such as `apple-mdm@acme.example`, rather than a person's own account.

## Push certificate

The push certificate lets your server send notifications to your devices through Apple. It lasts one year. It's stored on the server rather than in your configuration, so creating or renewing it takes effect straight away without a deployment.

### Create the certificate

On Mattrax Cloud, or a self-hosted server with [Mattrax Cloud Services](../self-hosting.md#set-up-with-mattrax-cloud-services) on, run:

```bash
mttx apple apns setup --apple-id apple-mdm@acme.example
```

1. The server creates a private key and a certificate request. The key never leaves your server.
2. Mattrax Cloud Services signs the request as your MDM vendor, which Apple requires, over the server's connection to it. The CLI saves the signed request as `apple-apns-csr.plist`. If the server isn't connected to Cloud Services at that moment, the command fails with `services-unavailable`; try again.
3. Go to the [Apple Push Certificates Portal](https://identity.apple.com/pushcert), sign in with the Apple Account you gave, choose **Create a Certificate** and upload the file.
4. Download the certificate Apple gives you and import it:

   ```bash
   mttx apple apns import MDM_Certificate.pem
   ```

Mattrax checks that the certificate matches the pending request, records the Apple Account and makes the certificate active.

Without Mattrax Cloud Services (`MATTRAX_SERVICES=off`), you sign the request with your own MDM vendor certificate and import it with `mttx apple apns import`. See [Self-hosting without Mattrax Cloud Services](../self-hosting.md#apple-push-certificate).

### Check the certificate

```bash
mttx apple apns status
```

This shows the active certificate's topic, expiry date and the Apple Account it belongs to, plus who imported it and when. Mattrax warns you 30 days before it expires in `mttx apple apns status`, `mttx validate` and `mttx deployment create`.

### Renew the certificate

Renew every year, before the expiry date:

```bash
mttx apple apns setup
```

Mattrax reuses the Apple Account recorded with the current certificate. In the Apple portal, find the existing certificate and choose **Renew**, then import the new certificate as before.

:::danger Renew, don't replace
Always renew with the **same Apple Account**, using **Renew** on the existing certificate. A new certificate, or one from a different Apple Account, has a different topic. Every enrolled Apple device would stop receiving notifications and would have to be enrolled again by hand.

Mattrax refuses to import a certificate with a different topic unless you confirm it.
:::

If the certificate expires, devices stay enrolled but stop checking in when asked. Renew it with the same Apple Account and they resume.

## Enrollment

### Turn on enrollment

Add `tenant.apple.enrollment` to your configuration and deploy it. The block turns on Apple enrollment:

```yaml
tenant:
  max_devices: 200              # optional, across Apple and Android
  apple:
    enrollment: {}
```

| Setting | What it does |
| --- | --- |
| `tenant.max_devices` | The most devices the tenant can enroll, across Apple and Android. Leave it out for no limit. Mattrax checks it when a device asks for the enrollment profile and again when the device first checks in, so devices that download profiles at the same time can't go over it. Devices that are already enrolled can always enroll again. |

### Enrollment URL

Each tenant has one enrollment URL, `https://mdm.example.com/enroll/<tenant ID>`. Get it with:

```bash
mttx tenant show
```

Anyone with `devices:manage` can also see it in the dashboard. Share it with the person setting up the device. Anyone with the URL can start an enrollment, but the profile is only issued after someone signed in with permission to enroll.

### Enroll an iPhone or iPad

1. Open the enrollment URL in **Safari** on the device. Other browsers can't install profiles.
2. Choose Apple, then sign in with your organisation's account when asked. The device is recorded as yours. Someone with `devices:manage` can choose **Shared device** instead.
3. Tap **Download enrollment profile** and allow the download.
4. Open **Settings**. Tap **Profile Downloaded** near the top, or go to **General** > **VPN & Device Management**.
5. Tap the Mattrax profile, then **Install**. The device sends Mattrax its UDID and serial number, signed by Apple, and receives the enrollment profile.
6. Tap **Install** again and enter the device passcode.

### Enroll a Mac

1. Open the enrollment URL in any browser, sign in and download the profile.
2. Open **System Settings** > **General** > **Device Management** (on older macOS, **Privacy & Security** > **Profiles**).
3. Double-click the downloaded profile and choose **Install**. The Mac sends Mattrax its UDID and serial number, signed by Apple, and receives the enrollment profile.
4. Choose **Install** again and enter an administrator password.

After install, the device gets an identity certificate from your tenant for its UDID and serial number, and checks in. Mattrax only accepts check-ins for a device from the certificate issued to it, so one device can't act as another. It shows up in `mttx devices list` and applies the active policies.
### Remove a device

`mttx devices unenroll <device>` removes the Mattrax profile, which also removes every policy Mattrax installed. People can also remove the profile themselves in Settings, because devices enrolled through the enrollment URL aren't supervised.

Once a device is no longer managed, `mttx devices remove <device>` deletes its record.

## Supervision

A supervised device gives your organisation more control. Apple only allows some actions and restrictions on supervised iPhones and iPads. Macs don't need supervision for the actions Mattrax offers.

Enrolling through the enrollment URL doesn't supervise a device. An iPhone or iPad is only supervised if it was set up that way, usually with Apple Configurator or Automated Device Enrollment. Mattrax asks each device whether it's supervised and only offers the actions it supports.

## Device actions

Run these with `mttx devices <action> <device>...`. Each command shows what it will do and asks you to confirm. Destructive actions, such as `wipe`, ask you to type the device names.

| Action | iPhone and iPad | Mac | What it does |
| --- | --- | --- | --- |
| `sync` | Yes | Yes | Asks the device to check in now. |
| `lock` | Yes | Yes | Locks the screen. `--message` and `--phone` show contact details on iPhone and iPad. A Mac gets a 6-digit PIN that unlocks it. |
| `wipe` | Yes | Yes | Erases the device. A Mac gets a 6-digit PIN. |
| `unenroll` | Yes | Yes | Removes Mattrax management. |
| `restart` | Supervised | Yes | Restarts the device. |
| `shutdown` | Supervised | Yes | Turns the device off. |
| `clear-passcode` | If available | If available | Removes the passcode. Only offered if the device has shared an unlock token with Mattrax. |
| `lost-mode enable` | Supervised | No | Locks the device and shows a message, phone number and footnote. |
| `lost-mode disable` | Supervised | No | Turns lost mode off. |
| `lost-mode sound` | Supervised | No | Plays a sound on a device in lost mode. |

Mattrax prints a Mac's PIN when you lock or wipe it. If you lose it, `mttx devices action <device> <action-id>` shows it again. Write it down; the Mac can't be used without it.

A queued action that hasn't reached the device yet can be cancelled with `mttx devices cancel-action <device> <action-id>`.

## Policies

Apple devices take four kinds of policy. List them in `mattrax.yaml` like any other [policy](../policies/index.md):

```yaml
policies:
  - policies/apple/restrictions.apple.yaml
  - policies/apple/wifi.mobileconfig
  - path: policies/apple/wifi-ios.mobileconfig
    conditions:
      os: ios
      os_version: ">= 17"
  - path: policies/apple/passcode.yaml
    kind: declaration
  - path: policies/apple/acme-root.pem
    kind: certificate
```

### Apple YAML profiles

An Apple YAML profile (`.apple.yaml`) is a configuration profile written as YAML. Mattrax compiles it into the standard XML profile when you deploy, so you write only the settings and Mattrax adds the rest, such as identifiers and UUIDs. Use it when you'd rather not edit property lists by hand:

```yaml
# policies/apple/restrictions.apple.yaml
name: Restrictions
organization: Acme Inc.
scope: device
payloads:
  - type: com.apple.applicationaccess
    name: Camera
    settings:
      allowCamera: false
```

| Field | What it does |
| --- | --- |
| `name` | The profile's display name. Defaults to the file's path. |
| `description`, `organization` | Shown to the person looking at the profile on the device. |
| `scope` | `device` or `user`. Leave out for the default. |
| `payloads` | One or more payloads. Each has a `type`, an optional `name` and `settings`. |

Each payload's `type` is an Apple payload type, such as `com.apple.wifi.managed`, and its `settings` use the keys Apple documents for that type. Mattrax converts each value to the type Apple expects when the value fits it, and otherwise keeps the value as written. Each payload gets its own identifier and UUID, derived from the file's path, so renaming the file gives the profile a new identity.

YAML profiles can't use `raw: true`, because the file isn't a profile until Mattrax compiles it. A YAML profile is signed with your tenant's certificate authority, so devices show it as unverified. See [Signing](#signing).

### Configuration profiles

A configuration profile (`.mobileconfig`) is the standard Apple format for device settings. You can create one with [iMazing Profile Editor](https://imazing.com/profile-editor), Apple Configurator or by hand, or export one from your current MDM. One profile can hold many settings.

Mattrax delivers each profile to the device and removes it when you take it out of your configuration.

### Declarations

A declaration is a setting in Apple's newer Declarative Device Management format. Write it as JSON or YAML with a `Type` and a `Payload`, and add `kind: declaration` to the policy entry:

```yaml
# policies/apple/passcode.yaml
Type: com.apple.configuration.passcode.settings
Payload:
  MinimumLength: 8
  RequireAlphanumericPasscode: true
```

Apple's [device-management repository](https://github.com/apple/device-management/tree/release/declarative/declarations/configurations) lists every declaration type and its settings.

### Certificates

To install a certificate, such as your organisation's root CA, save it as a PEM file containing one certificate and add `kind: certificate`. Certificates with private keys, and `.p12` or DER files, aren't supported yet.

### Signing

Devices only trust a profile from an MDM if it's signed. Mattrax signs unsigned profiles with your tenant's own certificate authority. Devices accept these profiles but show them as **Unverified**, and `mttx validate` warns you about it. This applies to [YAML profiles](#apple-yaml-profiles) too.

To show a profile as verified, sign it yourself with a certificate devices already trust, then add `raw: true` so Mattrax sends it exactly as it is:

```yaml
- path: policies/apple/restrictions.mobileconfig
  raw: true
```

With `raw: true`, Mattrax checks the signature and reports a `lint-signature` lint when it's invalid, expired, or doesn't chain to a trusted root. Without `raw`, only an invalid or expired signature is reported. Mattrax doesn't sign a profile with `validate: false` either.

### What Mattrax checks

`mttx validate` checks every policy in your configuration, and `mttx policies validate <file>` checks one file. Add `--kind declaration` or `--kind certificate` for files whose extension doesn't say what they are.

Each configuration profile must:

- be a valid property list, signed or unsigned;
- be smaller than 1 MiB; and
- not contain an MDM payload (`com.apple.mdm`), because Mattrax manages that itself.

Each YAML profile must compile, and each declaration must have a `Type` and a `Payload`. See [Validity](../policies/index.md#validity).

When definitions are available, Mattrax also lints the settings in each profile, YAML profile and declaration against the definitions for its payload or declaration type. A misspelled key, such as `allowCamra`, is a `lint-unknown-key` lint with a suggested rename. Lints appear as warnings and don't stop a deployment, but approving it needs `--force`. See [Lints](../policies/index.md#lints). Settings that the definitions don't cover aren't checked, so still test new profiles on a device before rolling them out widely, and use [conditions](../policies/index.md#conditions) to limit a profile to the OS versions that support it.

Set `validate: false` on a policy to skip these checks and lints for that one file. See [Skipping validation](../policies/index.md#skipping-validation).

### Secrets in profiles

Profiles are sent exactly as stored in your repository, so `!Secret` can't be used inside them yet. If a profile needs a password, such as a Wi-Fi network, that password is stored in your repository with the profile.

## Network requirements

Devices need to reach:

- your Mattrax server's public URL on port 443; and
- Apple's push and activation services. Apple lists the hosts and ports, including TCP 5223 for push notifications, in [Use Apple products on enterprise networks](https://support.apple.com/en-us/101555).

A self-hosted server needs to reach `api.push.apple.com` on port 443 to send push notifications.

## Not yet supported

- **Automated Device Enrollment** (Apple Business Manager or Apple School Manager). Devices can't yet enroll themselves during setup or be supervised over the air.
- **Apps and Books** (volume purchasing). Mattrax can't install App Store apps yet.
- **User Enrollment** for personal devices.
