# mattraxd

`mattraxd` is the Mattrax on-device daemon, written in Rust. It is what actually
runs a script on a device. MDM alone cannot execute arbitrary code: Apple has no
command that runs a shell script, Windows MDM has no arbitrary-script CSP
(Microsoft's own answer is the Intune Management Extension) and the Android
Management API has no script command. `mattraxd` closes that gap for Apple and
Windows and posts one signed result per run back to Mattrax.

A script body is either a shell script or TypeScript. TypeScript is compiled and
validated on the server when the script is saved; the device receives JavaScript
and runs it in an embedded engine. Both languages share delivery, triggers,
timeouts, redaction, output caps and the result contract.

The Swift implementation this replaces lived in `macos/Sources/main.swift` until
1.0. The Rust crate is now the only implementation; `scripts/build-macos.sh`
builds it and packages the same payload layout.

On macOS the same daemon also samples application usage: it reads the frontmost
application, accumulates active seconds per bundle id per UTC day and reports
the completed day to `POST /api/v1/application-usage-agent/report`. That is the
data behind the dashboard's usage and licence compliance report; it is not
collected on any other platform.

## How delivery works

1. An operator creates a script and assigns it to devices or groups.
2. On each Apple check-in, the server installs one `.mobileconfig` per assigned
   script with a `com.mattrax.script` payload. Reinstalling the profile replaces
   the previous copy; removing the assignment removes the profile.
3. The payload carries the script body, shell, run-as, timeout, environment
   (and the names to redact), its trigger and a device bearer token.
4. `mattraxd` evaluates triggers (`install`, `login`, `logout`,
   `network-change`, `interval`, `cron`, `manual`) and runs the body.
5. It posts the exit code, capped and redacted stdout/stderr and duration to
   `POST /api/v1/script-agent/results` with
   `Authorization: Bearer <DeviceToken>`. The token is an HMAC over the device
   id, so it cannot be reused for another device and rotates with `AUTH_SECRET`.
6. A manual run installs the same profile with a new `RunID`. `mattraxd` runs it
   exactly once and remembers the id in `/var/lib/mattrax/mattraxd-state.json`.

### Trigger payload names

The server has shipped two vocabularies for the trigger field. Both are
accepted and behave identically:

| Logical trigger    | Profile `Type` values                    |
| ------------------ | ---------------------------------------- |
| `install`          | `install`                                |
| `startup`          | `startup`                                |
| `login` / `logout` | `login` / `logout`                       |
| `network-change`   | `network-change`, `networkstatechange`   |
| `interval`         | `interval`, `timer` with `TimerInterval` |
| `cron`             | `cron`, `timer` with `CronExpression`    |
| `manual`           | `manual`                                 |

The raw profile value is still part of the script digest, so upgrading from the
Swift agent does not re-fire an install trigger. Environment entries are hashed
in sorted order (the Swift agent hashed dictionary order), so a profile whose
environment was previously delivered in a different order can fire `install`
once after the upgrade; profiles without environment entries are unaffected.

Windows uses the same result contract through
`GET /api/v1/script-agent/scripts` (assigned scripts plus a pending `runId`).
The release workflow builds and packages a Windows executable, but Windows
script delivery is not implemented in this rewrite (there is no profile store
and no provisioning path for the device token yet). A Windows device runs no
scripts until that source lands; the binary is published so signing, packaging
and the updater are exercised on that platform.

### Windows Win32 applications

Windows MDM has no CSP that executes an installer, so a Win32 application is
delivered to the agent instead. The server queues a `WindowsWin32Install` or
`WindowsWin32Uninstall` command row; the agent polls
`GET /api/v1/windows-agent/apps` and posts one result per command to
`POST /api/v1/windows-agent/apps/results`. Both calls use the same HMAC device
bearer token as the script and activation channels.

The command carries the application identity, an HTTPS package URL, its
SHA-256, the file name, the install/uninstall command line, accepted success
and reboot exit codes, detection rules and a timeout. The agent:

1. rejects a per-user context (SYSTEM only) and anything that is not HTTPS;
2. streams the package with `curl.exe` into a per-app temp directory;
3. hashes the file and refuses to execute it when the digest does not match;
   the download is capped at 8 GiB and the package lives under
   `%ProgramData%\Mattrax\win32\<nonce>`. The parent levels and the run
   directory are reset to a SYSTEM-only DACL, a reparse point is refused, and a
   pre-existing run directory is never reused;
4. runs the command with `cmd.exe /D /S /C` and a verbatim (raw) command
   line in that directory, as SYSTEM, under the timeout, capturing bounded
   stdout/stderr while reading and killing the whole process tree at the
   deadline;
5. classifies the exit code (`0` success, `3010` success + reboot, `1618`
   retry later, anything else a failure);
6. evaluates the file/registry/MSI detection rules and reports the version,
   reboot flag and per-rule diagnostics. Paths expand environment variables,
   file versions use `FileVersion` then `ProductVersion`, and registry lookups
   try the 64-bit view before the 32-bit view. A rule that cannot be evaluated
   is `unsupported`, never "absent";
7. removes the temp directory.

Before running an install the detection rules are evaluated, so the command is
idempotent and a check-in does not reinstall an app that is already present.
The agent's `MATTRAX_*` environment is removed from the installer process. A
`3010` (or configured reboot code) before detection can observe the change is
reported as `pending-reboot`; the server records an accepted success with
`rebootRequired` and provenance, so the installer is not redelivered every retry
window. A later inventory reconciles the version.
`.intunewin` archives are not unpacked: the command must target a file the
agent can execute or an installer it can invoke.

The Windows build reads `MATTRAX_SERVER_URL` and `MATTRAX_DEVICE_TOKEN` from
the environment. Without both it stays idle; the release publishes the binary
but has no Windows installer that provisions them yet. `mattraxd agent win32`
reads one command JSON from stdin and prints the result JSON, which is useful
for exercising the runner without a server.

## Install

macOS package (signed and notarized when the release workflow had credentials):

```sh
sudo installer -pkg mattraxd-<version>.pkg -target /
```

The package installs:

- `/usr/local/libexec/mattraxd`
- `/Library/LaunchDaemons/com.mattrax.mattraxd.plist` (keeps the daemon running)
- `/var/lib/mattrax/mattraxd-state.json` (created on first run)
- `/var/log/mattraxd.log`

The postinstall script bootstraps the LaunchDaemon. The plist invokes the hidden
runtime command explicitly:

```xml
<array>
  <string>/usr/local/libexec/mattraxd</string>
  <string>agent</string>
  <string>run</string>
</array>
```

## Command surface

| Command                                                                    | Visibility     | Purpose                                                                                                                                                     |
| -------------------------------------------------------------------------- | -------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `mattraxd version`                                                         | public         | Print `mattraxd <version>`; the same string is embedded via `--version`.                                                                                    |
| `mattraxd update --channel stable\|latest [--check] [--restart] [--force]` | public         | Self-update from a signed release manifest.                                                                                                                 |
| `mattraxd agent run`                                                       | hidden         | The daemon loop (30 second ticks). The launchd invocation.                                                                                                  |
| `mattraxd agent once`                                                      | hidden         | Evaluate every script trigger once and exit.                                                                                                                |
| `mattraxd agent js`                                                        | hidden         | Run a compiled TypeScript body from stdin. The daemon re-executes itself for a `typescript` script so the normal timeout, output cap and run-as path apply. |
| `mattraxd agent win32`                                                     | hidden         | Run one Win32 application command JSON from stdin and print the result JSON.                                                                                |
| `mattraxd run`, `mattraxd once`                                            | hidden         | 1.0 compatibility aliases. A device updated in place keeps its old plist until the next pkg install, so these must keep working.                            |
| `mattraxd` (no command)                                                    | hidden default | Same as `agent run`, kept so an old plist or operator habit keeps working.                                                                                  |

`update` is public because it is a supported, idempotent operator action, not a
debug hook; the top level stays free for the admin commands planned for enrolled
devices. Runtime commands are hidden under `agent` because they are not an
operator interface: the daemon must only be started by launchd.

Debug a device in the foreground:

```sh
sudo /usr/local/libexec/mattraxd agent once
sudo /usr/local/libexec/mattraxd version
sudo /usr/local/libexec/mattraxd agent run   # foreground daemon
```

Exit codes:

- `0` success, including `--check` and an already up-to-date agent;
- `1` an update failed (manifest, signature, checksum, download, replace, restart);
- `64` invalid command line (the Swift agent's usage exit code).

## Update

```sh
# Is there a newer stable build?
sudo mattraxd update --channel stable --check

# Install it and restart the daemon
sudo mattraxd update --channel stable --restart

# Follow the newest build, including prereleases and nightly
sudo mattraxd update --channel latest --restart
```

Channels:

- **stable** follows the newest non-prerelease `mattraxd-v*` tag.
- **latest** follows the newest published build, including prereleases and the
  nightly schedule. Switching from `latest` to `stable` can therefore be a
  downgrade and is refused without `--force`.

`--force` also allows a downgrade. A same-version manifest is a no-op.

The agent fetches `stable.json` or `latest.json` from the rolling
`agent-channels` GitHub release:

```text
https://github.com/mattrax/Mattrax/releases/download/agent-channels/stable.json
https://github.com/mattrax/Mattrax/releases/download/agent-channels/latest.json
```

`nightly.json` is an informational pointer to the current nightly release
(`{"channel":"nightly","version":…,"release":…,"manifest":"latest.json"}`).
Agents do not read it; installers and dashboards can.

Self-hosted mirrors can override the base URL with `MATTRAX_UPDATE_BASE_URL` or
`--manifest-url <url>`. Both require HTTPS; `MATTRAX_UPDATE_ALLOW_INSECURE=1`
allows plain HTTP for local testing only.

### Manifest format

```json
{
  "schema": 1,
  "channel": "stable",
  "version": "1.1.0",
  "releasedAt": "2026-11-20T00:00:00Z",
  "signature": "base64 ed25519 signature",
  "artifacts": {
    "macos-aarch64": {
      "url": "https://github.com/mattrax/Mattrax/releases/download/mattraxd-v1.1.0/mattraxd-1.1.0-macos-universal",
      "sha256": "64 lowercase hex characters",
      "size": 1234567
    },
    "macos-x86_64": {
      "url": "https://…/mattraxd-1.1.0-macos-universal",
      "sha256": "…",
      "size": 1234567
    },
    "windows-x86_64": {
      "url": "https://…/mattraxd-1.1.0-windows-x86_64.exe",
      "sha256": "…",
      "size": 1234567
    }
  }
}
```

The signed payload is the compact JSON serialisation of the same object **without**
`signature`, with the field order above and `artifacts` sorted by platform.
Whitespace and formatting of the published file do not matter because the agent
rebuilds those exact bytes from the parsed manifest.

### Verification (fail closed)

Before the installed binary is touched, `update` checks, in order:

1. the manifest is HTTPS, has schema `1`, a semver `version`, a matching
   `channel` and a non-empty artifact set;
2. every artifact URL is HTTPS and every SHA-256 is 64 hex characters;
3. the Ed25519 signature over the canonical payload. Every deployed build is
   compiled with `MATTRAXD_UPDATE_PUBLIC_KEY` and refuses to update at all
   without a valid signature (or with no configured key). Only a local
   development build started with `MATTRAX_UPDATE_ALLOW_UNSIGNED=1` may fall
   back to checksums; releases never publish an unsigned manifest.
4. the remote version is not older than the running version (unless `--force`);
5. the downloaded bytes match the manifest's SHA-256;
6. the binary is flushed and renamed over the target atomically (on Windows the
   old binary is kept as a rollback until the rename succeeds);
7. `--restart` runs `launchctl kickstart -k system/com.mattrax.mattraxd`.

Any failure aborts and leaves the installed binary unchanged. The manifest
tooling is `mattraxd-manifest` in this crate; it is never installed.

### Update signing keys

The update signing key is Ed25519, stored as 64 hex characters (32-byte seed):

```sh
# Generate once, store as MATTRAXD_UPDATE_SIGNING_KEY
openssl rand -hex 32

# Derive the public key compiled into release binaries
MATTRAXD_UPDATE_SIGNING_KEY=<seed> cargo run --bin mattraxd-manifest -- public-key
```

The public key is a repository **variable** (`MATTRAXD_UPDATE_PUBLIC_KEY`);
it is not secret and must match the signing key. The publish job fails if they
disagree. Losing the seed means shipping agents that trust a new key: publish a
release signed with the new key and have operators reinstall, or keep the old
key trusted until the fleet is upgraded.

## Build

Rust 1.85 or newer:

```sh
cd apps/mattraxd
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
```

Package for macOS (unsigned unless credentials are set; see below):

```sh
apps/mattraxd/scripts/build-macos.sh
```

Universal package (both architectures, lipo'd before signing):

```sh
MATTRAX_MATTRAXD_TARGETS="aarch64-apple-darwin x86_64-apple-darwin" \
  apps/mattraxd/scripts/build-macos.sh
```

Artifacts: `apps/mattraxd/build/mattraxd-<version>.pkg` and the bare signed
`apps/mattraxd/build/mattraxd` used by the updater. `MATTRAX_MATTRAXD_VERSION`
overrides the embedded version (the release workflow passes a nightly version);
the pkg's CFBundleVersion is the numeric prefix.

## Signing and notarization

A Mac refuses to load an unsigned LaunchDaemon in a normal security posture, so
shipping requires:

| Step                                      | Credential                                                                                        |
| ----------------------------------------- | ------------------------------------------------------------------------------------------------- |
| Sign the binary with the hardened runtime | `DEVELOPER_ID_APPLICATION` + `DEVELOPER_ID_APPLICATION_P12` + `DEVELOPER_ID_APPLICATION_PASSWORD` |
| Sign the `.pkg`                           | `DEVELOPER_ID_INSTALLER` + `DEVELOPER_ID_INSTALLER_P12` + `DEVELOPER_ID_INSTALLER_PASSWORD`       |
| Notarize and staple                       | `NOTARY_PROFILE` + `NOTARY_APPLE_ID` + `NOTARY_TEAM_ID` + `NOTARY_PASSWORD`                       |
| Sign `mattraxd.exe` (Authenticode)        | `WINDOWS_CERTIFICATE` (base64 PFX) + `WINDOWS_CERTIFICATE_PASSWORD`                               |
| Sign the update manifest                  | `MATTRAXD_UPDATE_SIGNING_KEY` (+ variable `MATTRAXD_UPDATE_PUBLIC_KEY`)                           |

The `*_P12` values are base64-encoded PKCS#12 files; the identity values are the
full keychain identity strings, for example
`Developer ID Application: Acme (TEAMID)`. CI creates a temporary keychain,
imports both certificates, stores a notarytool profile under `NOTARY_PROFILE`
(default `mattrax-notary`) and submits the pkg with `--wait` before stapling.

Without these credentials the workflow still produces an unsigned package and
zip, and an unsigned update manifest (unless the publish key is present, in
which case the manifest is signed but the binaries are not). Gatekeeper blocks
an unsigned package on another Mac, so a production release needs all of them.

## Release pipeline

`.github/workflows/release-agent.yml` is separate from `ci.yml` and
`deploy.yml`. It runs:

- **pull requests** touching `apps/mattraxd/**` or the workflow: fmt, clippy,
  tests on Linux, macOS and Windows builds, unsigned artifacts. No secrets.
- **tag push** `mattraxd-v<version>`: the same builds, signed when the secrets
  exist, published to a GitHub release with `mattraxd-manifest.json`; a tag
  without a prerelease suffix also advances `stable.json` and `latest.json`.
- **nightly** (03:17 UTC): builds the next patch prerelease
  (`1.1.0` becomes `1.1.1-nightly.<date>`, so it sorts above the stable build),
  publishes the prerelease `nightly-<date>`, advances `latest.json` and
  `nightly.json`.
- **workflow_dispatch**: `channel=nightly` does a manual nightly publish;
  `channel=stable` only builds and tests, so a stable release always goes
  through a reviewed tag.

Every third-party action is pinned by commit SHA. The publish job only runs on
trusted events and has `contents: write`; every other job is read-only.

## Result contract

```json
{
  "runId": "run or execution id",
  "scriptId": "script id",
  "trigger": "manual",
  "exitCode": 0,
  "stdout": "…",
  "stderr": "",
  "durationMs": 42,
  "startedAt": "2026-11-16T12:00:00.000Z",
  "finishedAt": "2026-11-16T12:00:00.042Z",
  "detail": null,
  "timedOut": false
}
```

The server re-applies the 64 KiB per-stream cap, redacts environment values
marked secret, stores the result and writes one `script.run_completed` or
`script.run_failed` entry to the device timeline.

## Application usage

Usage is aggregate foreground time, not application content:

- every 15 seconds the daemon asks `NSWorkspace` for the frontmost
  application's bundle id and display name;
- active seconds accumulate per bundle id per UTC day in
  `/var/lib/mattrax/usage-state.json` (atomic private write, bounded to 500
  applications and seven pending days);
- each completed day is posted to `POST
  /api/v1/application-usage-agent/report` with the same signed device token as
  the script channel, and retried with exponential backoff;
- no window titles, document names, URLs or per-session samples are collected,
  stored or sent.

The sampler only reports bundle ids on its whitelist. When a
`com.mattrax.application-usage` profile is installed it supplies the tenant's
identifier list, the server URL, the device token and optional sampling
intervals. Without that payload the daemon reuses the credentials of an
installed `com.mattrax.script` or `com.mattrax.restricted-software` profile
and derives the whitelist from the app bundles installed under the standard
application roots.

Sampling pauses while the screen is asleep or the session has been idle for five
minutes. The tenant-level opt-out is enforced by the server: a disabled response
discards any queued days and pauses sampling for 24 hours, then the device
probes again so re-enabling collection needs no restart. The device also honours
`Enabled=false` in the usage payload and `MATTRAX_APPLICATION_USAGE=off` for
local testing.
Elapsed time comes from a monotonic clock and is capped per sample, so a clock
change or a suspended machine cannot fabricate usage. A backwards clock at
midnight merges into the pending day instead of double-counting.

The sampler is a small hand-written `NSWorkspace` binding (`objc_msgSend`
plus CoreGraphics for screen-sleep and idle detection) so the daemon adds no
new crate. A launchd system daemon does not share the logged-in user's
WindowServer session, so when the daemon's own lookup returns nothing it asks a
one-shot copy of itself for a sample through
`launchctl asuser <console-uid> ... agent usage-sample`. That helper re-checks
idle and screen state in the user's domain and prints one JSON object. Off
macOS it reports nothing and the daemon still builds and runs.
## Endpoint protection

The daemon also reports whether a Mac has a known endpoint-protection product
installed and running:

- the curated catalogue lives in
  `packages/enterprise-domain/src/endpointCatalogue.json` and is embedded with
  `include_str!`, so the agent and server match the same entries. The embedded
  copy is frozen at build time: a server-side catalogue change does not update
  deployed agents; ship a new agent build;
- `/Applications` and `/Library/Application Support` are scanned for
  `.app` bundles; bundle ids come from `Info.plist`, versions from
  `CFBundleShortVersionString` and running state from `ps`, bundle paths and
  `launchctl list`;
- each bundle's team id is read with `codesign -dv --verbose=4` (cached for an
  hour) and posted so the server can mark a signature verified, mismatched or
  unknown. A vendor with no catalogued team id is "unknown", never "verified";
- a process only counts as a catalogue product when its executable path is
  inside the vendor bundle or a catalogue install root; a matching basename in
  `/tmp` is not evidence that the product is running;
- a security-looking process that is not in the catalogue is reported by name
  only. It is shown as unverified, never as protected;
- only the dedicated `com.mattrax.endpoint-protection` profile authorises
  collection; script/restricted-software credentials are not a fallback, so
  removing the profile stops reporting;
- the tick checks the schedule before scanning; a scan runs every 15 minutes
  plus per-device jitter on a worker with bounded `ps`/`launchctl`/`codesign`
  calls, and posts to `/api/v1/security-agent/report` when the result differs
  from the last report. Failures back off exponentially and the tick loop never
  waits for a scan or post;
- the bearer token is written to a 0600 curl config file (`-q`, `--`) rather
  than passed in argv, where the process list would expose it. Non-HTTPS report
  URLs are refused.

The probe sits behind `EndpointProbe`. Classification, catalogue matching,
signature verdicts and scheduling are pure functions tested on every platform;
only `LiveProbe` is `#[cfg(target_os = "macos")]`. No process-enumeration
crate is used: `ps`, `launchctl` and `codesign` are invoked directly.

## TypeScript scripts

A `typescript` script is one file. The server parses it with the TypeScript
grammar, rejects syntax errors and unsupported constructs with a line/column
message, erases type-only syntax and stores the compiled JavaScript next to the
source. The source is what the operator edits; the compiled output is what the
profile or agent sync delivers. Server-side compilation is syntax validation and
type erasure, not a full type check; install `@mattrax/scripts` in a local
project and run `tsc` for editor and CI type checking.

The embedded runtime is Boa. The daemon runs it as a short-lived child process
(`mattraxd agent js`) rather than inside the daemon loop, so:

- the configured timeout sends SIGTERM and then SIGKILL to the runtime exactly
  as it does for a shell;
- a `user` script still goes through `launchctl asuser`, and a `root` script
  needs the daemon to be elevated;
- stdout/stderr are capped and redacted by the same result path;
- a runtime panic cannot take the supervisor down.

The host surface is deliberately small:

| Global                                                 | Behaviour                                                                                                      |
| ------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------- |
| `console.log/info/debug`                               | Append a line to stdout.                                                                                       |
| `console.warn/error`                                   | Append a line to stderr.                                                                                       |
| `mattrax.env`                                          | Read-only map of the script environment plus `MATTRAX_TRIGGER_TYPE`, `MATTRAX_SCRIPT_ID` and `MATTRAX_RUN_AS`. |
| `mattrax.scriptId`, `mattrax.trigger`, `mattrax.runAs` | Metadata about the run.                                                                                        |
| `mattrax.exit(code)`                                   | Finish with that exit code (masked to 8 bits, like an OS exit status).                                         |

There is no `fetch`, filesystem, process-spawning, timer or module API, and the
body cannot import modules. A script that throws exits 1 and the exception text
is written to stderr. Object arguments to `console` are encoded as JSON so
attribute collection can print `JSON.stringify(...)` or an object directly.

Output remains the contract: print one value per line (or a JSON object keyed by
attribute key) for device attributes. A TypeScript script cannot run a shell
command; use a shell script for that.

## State and privacy

- `/var/lib/mattrax/mattraxd-state.json` holds executed manual run ids, trigger
  timestamps, the last boot time, console user and a network fingerprint. It
  never stores script bodies or output; both live in the installed profile and
  the server. The JSON shape is identical to the Swift agent's.
- `/var/lib/mattrax/usage-state.json` holds per-bundle-id active seconds for the
  current UTC day and a bounded queue of completed days awaiting delivery. It
  never stores window titles, document names or per-session samples.
- `/var/log/mattraxd.log` records trigger decisions and exit codes, not
  stdout/stderr.
- A user-context script runs through `launchctl asuser <uid>` and is skipped when
  no console user is logged in (with a reason in the result).
- Captured output is capped at 64 KiB per stream. A timed-out script receives
  SIGTERM (as before) and, after a five second grace period, SIGKILL so a body
  that ignores SIGTERM cannot wedge the daemon. The TypeScript runtime is a
  child process, so the same deadline applies to a runaway program; the engine
  also has a loop-iteration limit as a fast backstop.
