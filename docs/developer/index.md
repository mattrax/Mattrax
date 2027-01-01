---
title: "Developing Mattrax"
titleSuffix: "Mattrax Docs"
description: "How the Mattrax codebase is laid out, how to run the server, web UI, CLI and docs locally, and what to check before you contribute a change."
---

# Developer

This section is for people working on Mattrax itself. It covers how the repository is laid out, how to run each part locally and what to check before sending a change.

The [project guide](/developer/guide) explains the goals and concepts behind Mattrax. Read it before making larger changes.

## Codebase

Mattrax is one repository with a Rust workspace (`Cargo.toml`) and a pnpm workspace (`pnpm-workspace.yaml`) side by side. Rust covers the server, the CLI and the device protocols. TypeScript covers the web UIs, the landing site and the docs.

```
apps/        Programs that ship: server, CLI, Android app, landing site
crates/      Rust libraries shared by the apps
packages/    TypeScript packages shared by the web apps
docs/        This documentation site
```

### Apps

| Path | What it is |
| --- | --- |
| [`apps/mattrax`](https://github.com/mattrax/Mattrax/tree/main/apps/mattrax) | The Mattrax server (`mattrax serve`). It hosts the API, OAuth, the device management protocols and the web UI. Configuration options are in its README. |
| [`apps/mattrax/web`](https://github.com/mattrax/Mattrax/tree/main/apps/mattrax/web) | The server's web UI (SolidJS and Tailwind). Debug builds of the server serve it from `dist/` on disk. Release builds embed it. |
| [`apps/mttx`](https://github.com/mattrax/Mattrax/tree/main/apps/mttx) | The `mttx` CLI that people and agents use to sign in, validate configuration and create deployments. |
| [`apps/mattraxd`](https://github.com/mattrax/Mattrax/tree/main/apps/mattraxd) | The daemon that will run on managed devices. It is in an early stage. |
| [`apps/android`](https://github.com/mattrax/Mattrax/tree/main/apps/android) | The Android device management app. It is a Kotlin shell around the Rust engine in `crates/protocols/android-dm-engine`. |
| [`apps/landing`](https://github.com/mattrax/Mattrax/tree/main/apps/landing) | The mattrax.app Cloudflare Worker. It serves the marketing site, these docs under `/docs/` and Mattrax Cloud Services under `/services/`. |

### Crates

The crates fall into a few groups. Crates prefixed `mttx-` are shared by the server and clients.

**API and clients**

| Crate | What it is |
| --- | --- |
| [`crates/api/api`](https://github.com/mattrax/Mattrax/tree/main/crates/api/api) | Definitions for the Mattrax OpenAPI. |
| [`crates/server/api-backend`](https://github.com/mattrax/Mattrax/tree/main/crates/server/api-backend) | Server implementations of the API. Most server behaviour lives here. |
| [`crates/api/client`](https://github.com/mattrax/Mattrax/tree/main/crates/api/client) | Client library and shared operations used by `mttx`. |
| [`crates/server/services-sdk`](https://github.com/mattrax/Mattrax/tree/main/crates/server/services-sdk) | Generated client for Mattrax Cloud Services, with request signing. |

**Configuration and domain**

| Crate | What it is |
| --- | --- |
| [`crates/configuration/config`](https://github.com/mattrax/Mattrax/tree/main/crates/configuration/config) | Parsing and resolution of a tenant's configuration files. |
| [`crates/configuration/config-schema`](https://github.com/mattrax/Mattrax/tree/main/crates/configuration/config-schema) | Schema for resolved configuration, shared by the server and clients. |
| [`crates/core/domain`](https://github.com/mattrax/Mattrax/tree/main/crates/core/domain) | Shared identifiers, records and values. |
| [`crates/core/version`](https://github.com/mattrax/Mattrax/tree/main/crates/core/version) | Compile-time version resolution for the binaries. |

**Storage**

| Crate | What it is |
| --- | --- |
| [`crates/server/depot`](https://github.com/mattrax/Mattrax/tree/main/crates/server/depot) | The metadata store: one SQL engine over SQLite (default) and MySQL. |
| [`crates/ports/storage`](https://github.com/mattrax/Mattrax/tree/main/crates/ports/storage) | The file storage contract. |
| [`crates/ports/storage-fs`](https://github.com/mattrax/Mattrax/tree/main/crates/ports/storage-fs), [`crates/ports/storage-s3`](https://github.com/mattrax/Mattrax/tree/main/crates/ports/storage-s3) | Filesystem (default) and S3 implementations of file storage. |

**Apple**

| Crate | What it is |
| --- | --- |
| [`crates/protocols/apple-dm-protocol`](https://github.com/mattrax/Mattrax/tree/main/crates/protocols/apple-dm-protocol) | Wire protocol types for Apple MDM. |
| [`crates/protocols/apple-dm-policy`](https://github.com/mattrax/Mattrax/tree/main/crates/protocols/apple-dm-policy) | Profile validation, conditions and declaration compilation. |
| [`crates/protocols/apple-certs`](https://github.com/mattrax/Mattrax/tree/main/crates/protocols/apple-certs) | Certificate, CSR, APNs and CMS helpers. |
| [`crates/protocols/scep`](https://github.com/mattrax/Mattrax/tree/main/crates/protocols/scep) | SCEP server used to issue device identity certificates. |

**Android**

| Crate | What it is |
| --- | --- |
| [`crates/protocols/android-dm-protocol`](https://github.com/mattrax/Mattrax/tree/main/crates/protocols/android-dm-protocol) | Wire protocol between the server and the Android app. |
| [`crates/protocols/android-dm-policy`](https://github.com/mattrax/Mattrax/tree/main/crates/protocols/android-dm-policy) | Policy types, validation and the setting registry. |
| [`crates/protocols/android-dm-declarations`](https://github.com/mattrax/Mattrax/tree/main/crates/protocols/android-dm-declarations) | Declarations, manifests, status and compilation. |
| [`crates/protocols/android-dm-engine`](https://github.com/mattrax/Mattrax/tree/main/crates/protocols/android-dm-engine) | The on-device runtime: enrollment, sync and policy evaluation. |
| [`crates/protocols/android-dm-jni`](https://github.com/mattrax/Mattrax/tree/main/crates/protocols/android-dm-jni) | JNI bridge that loads the engine into the Android app. |

**Testing**

| Crate | What it is |
| --- | --- |
| [`crates/testing/testkit`](https://github.com/mattrax/Mattrax/tree/main/crates/testing/testkit) | Shared fixtures for integration tests. |

### Packages

| Package | What it is |
| --- | --- |
| [`packages/ui`](https://github.com/mattrax/Mattrax/tree/main/packages/ui) | Shared SolidJS component library. `INDEX.md` lists every component. |
| [`packages/api`](https://github.com/mattrax/Mattrax/tree/main/packages/api) | TypeScript client for the Mattrax API, generated from the server's OpenAPI document. Run `pnpm api:generate` after changing the API. |
| [`packages/tools`](https://github.com/mattrax/Mattrax/tree/main/packages/tools) | Repository tooling and custom Oxlint rules. |

## Getting started

You need:

- Rust nightly, pinned in `rust-toolchain.toml`. `rustup` installs and selects it automatically; nightly enables the parallel compiler frontend and trims metadata from build artifacts by default.
- Node.js 22.12 or newer.
- pnpm, at the version in `package.json`'s `packageManager` field.

Install the JavaScript dependencies once from the repository root:

```sh
pnpm install
```

### Server and web UI

Run the server and the web UI's dev server in two terminals:

```sh
cargo run -p mattrax -- serve   # server on http://localhost:9005
pnpm dev                        # web UI on http://localhost:9050
```

Open <http://localhost:9050>. The Vite dev server hot-reloads changes under `apps/mattrax/web/src` and `packages/ui/src`, and proxies API and protocol routes to the server.

By default the server keeps its data in `apps/mattrax/data`: a SQLite database, file storage and a development secret key. Delete that directory to start from a clean state. To use MySQL or S3 instead, see the configuration table in [`apps/mattrax/README.md`](https://github.com/mattrax/Mattrax/tree/main/apps/mattrax). The server loads a `.env` file from the working directory or a parent.

### CLI

```sh
cargo run -p mttx -- --help
```

Point it at your local server to try the full flow against your own tenant.

### Android app

The Android app needs a JDK, the Android SDK and NDK, and `cargo-ndk`. See [`apps/android/README.md`](https://github.com/mattrax/Mattrax/tree/main/apps/android) for the exact versions and build commands.

## Testing

See [Testing](./testing.md) for the test layers, how to add a property to `crates/testing/sim`, and how to replay a failure or record a choice trace.

## Landing site and docs

`apps/landing` is mattrax.app. These docs are an [Rspress](https://rspress.rs) site built from the repository-root `docs/` directory and served under `/docs/`.

Run both with one command:

```sh
pnpm landing:dev   # http://localhost:9060
```

The landing page is at <http://localhost:9060> and the docs are at <http://localhost:9060/docs/>. The landing dev server starts the Rspress dev server and proxies `/docs` to it, so both reload on change.

### Building

```sh
pnpm landing:build
```

This builds the docs, prerenders the landing page, copies the docs into the Worker's assets and generates Open Graph images. CI runs the same build on every pull request. Deploys are covered in the landing README.
