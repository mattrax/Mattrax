---
title: "Developer"
titleSuffix: "Developer Docs"
description: "How the Mattrax codebase is laid out, how to run it locally and how to contribute changes."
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
| [`apps/android`](https://github.com/mattrax/Mattrax/tree/main/apps/android) | The Android device management app. It is a Kotlin shell around the Rust engine in `crates/android-dm-engine`. |
| [`apps/landing`](https://github.com/mattrax/Mattrax/tree/main/apps/landing) | The mattrax.app Cloudflare Worker. It serves the marketing site, these docs under `/docs/` and Mattrax Services under `/services/`. |

### Crates

The crates fall into a few groups. Crates prefixed `mttx-` are shared by the server and clients.

**API and clients**

| Crate | What it is |
| --- | --- |
| [`crates/api`](https://github.com/mattrax/Mattrax/tree/main/crates/api) | Definitions for the Mattrax OpenAPI. |
| [`crates/api-backend`](https://github.com/mattrax/Mattrax/tree/main/crates/api-backend) | Server implementations of the API. Most server behaviour lives here. |
| [`crates/client`](https://github.com/mattrax/Mattrax/tree/main/crates/client) | Client library and shared operations used by `mttx`. |
| [`crates/services-sdk`](https://github.com/mattrax/Mattrax/tree/main/crates/services-sdk) | Generated client for Mattrax Services, with request signing. |

**Configuration and domain**

| Crate | What it is |
| --- | --- |
| [`crates/config`](https://github.com/mattrax/Mattrax/tree/main/crates/config) | Parsing and resolution of a tenant's configuration files. |
| [`crates/config-schema`](https://github.com/mattrax/Mattrax/tree/main/crates/config-schema) | Schema for resolved configuration, shared by the server and clients. |
| [`crates/domain`](https://github.com/mattrax/Mattrax/tree/main/crates/domain) | Shared identifiers, records and values. |
| [`crates/version`](https://github.com/mattrax/Mattrax/tree/main/crates/version) | Compile-time version resolution for the binaries. |

**Storage**

| Crate | What it is |
| --- | --- |
| [`crates/depot`](https://github.com/mattrax/Mattrax/tree/main/crates/depot) | The metadata store contract. |
| [`crates/depot-sqlite`](https://github.com/mattrax/Mattrax/tree/main/crates/depot-sqlite), [`crates/depot-mysql`](https://github.com/mattrax/Mattrax/tree/main/crates/depot-mysql) | SQLite (default) and MySQL implementations of the depot. |
| [`crates/storage`](https://github.com/mattrax/Mattrax/tree/main/crates/storage) | The file storage contract. |
| [`crates/storage-fs`](https://github.com/mattrax/Mattrax/tree/main/crates/storage-fs), [`crates/storage-s3`](https://github.com/mattrax/Mattrax/tree/main/crates/storage-s3) | Filesystem (default) and S3 implementations of file storage. |

**Apple**

| Crate | What it is |
| --- | --- |
| [`crates/apple-dm-protocol`](https://github.com/mattrax/Mattrax/tree/main/crates/apple-dm-protocol) | Wire protocol types for Apple MDM. |
| [`crates/apple-dm-policy`](https://github.com/mattrax/Mattrax/tree/main/crates/apple-dm-policy) | Profile validation, conditions and declaration compilation. |
| [`crates/apple-certs`](https://github.com/mattrax/Mattrax/tree/main/crates/apple-certs) | Certificate, CSR, APNs and CMS helpers. |
| [`crates/scep`](https://github.com/mattrax/Mattrax/tree/main/crates/scep) | SCEP server used to issue device identity certificates. |

**Android**

| Crate | What it is |
| --- | --- |
| [`crates/android-dm-protocol`](https://github.com/mattrax/Mattrax/tree/main/crates/android-dm-protocol) | Wire protocol between the server and the Android app. |
| [`crates/android-dm-policy`](https://github.com/mattrax/Mattrax/tree/main/crates/android-dm-policy) | Policy types, validation and the setting registry. |
| [`crates/android-dm-declarations`](https://github.com/mattrax/Mattrax/tree/main/crates/android-dm-declarations) | Declarations, manifests, status and compilation. |
| [`crates/android-dm-engine`](https://github.com/mattrax/Mattrax/tree/main/crates/android-dm-engine) | The on-device runtime: enrollment, sync and policy evaluation. |
| [`crates/android-dm-jni`](https://github.com/mattrax/Mattrax/tree/main/crates/android-dm-jni) | JNI bridge that loads the engine into the Android app. |

**Testing**

| Crate | What it is |
| --- | --- |
| [`crates/testkit`](https://github.com/mattrax/Mattrax/tree/main/crates/testkit) | Shared fixtures for integration tests. |

### Packages

| Package | What it is |
| --- | --- |
| [`packages/ui`](https://github.com/mattrax/Mattrax/tree/main/packages/ui) | Shared SolidJS component library. `INDEX.md` lists every component. |
| [`packages/tools`](https://github.com/mattrax/Mattrax/tree/main/packages/tools) | Repository tooling and custom Oxlint rules. |

## Getting started

You need:

- A recent stable Rust toolchain. CI pins the version in `.github/workflows/ci.yaml`.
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

## Landing site and docs

`apps/landing` is mattrax.app. These docs are an [Rspress](https://rspress.rs) site built from the repository-root `docs/` directory and served under `/docs/`.

Run both with one command:

```sh
pnpm landing:dev   # http://localhost:9060
```

The landing page is at <http://localhost:9060> and the docs are at <http://localhost:9060/docs/>. The landing dev server starts the Rspress dev server and proxies `/docs` to it, so both reload on change.

### Editing the docs

- Pages are Markdown files in `docs/`. The file path becomes the URL: `docs/self-hosting.md` is `/docs/self-hosting` and `docs/policies/index.md` is `/docs/policies/`.
- Every page starts with frontmatter. `title` and `description` are used for search results and link previews, so write them for someone searching. The `#` heading is what readers see on the page.
- New pages do not appear in the sidebar automatically. Add them to `themeConfig.sidebar` in `docs/.config/rspress.config.ts`.
- Code blocks are highlighted with Shiki. Only the languages listed under `markdown.shiki.langs` in the config work, and an unlisted language fails the build. Add the language there if you need a new one.
- Link to other pages with absolute paths without the `/docs` prefix, such as `/self-hosting`. Rspress adds the prefix.
- The [project guide](/developer/guide) is the repository-root `AGENTS.md`, published by a plugin in the config. Edit `AGENTS.md` directly.
- Theme overrides are in `docs/.config/theme` and global styles are in `docs/.config/global.css`.

### Editing the landing page

The landing page is a Solid Start app that is prerendered to static HTML at build time.

- Routes are in `apps/landing/src/routes` and components are in `apps/landing/src/components`.
- Static assets such as the logo, icons and Open Graph image are in `apps/landing/public`.
- `apps/landing/src/services` is Mattrax Services, the API that self-hosted servers call. It runs in the same Worker, is never prerendered and has its own tests. See [`apps/landing/README.md`](https://github.com/mattrax/Mattrax/tree/main/apps/landing) before changing it.

### Building

```sh
pnpm landing:build
```

This builds the docs, prerenders the landing page, copies the docs into the Worker's assets and generates Open Graph images. CI runs the same build on every pull request. Deploys are covered in the landing README.

## Before you send a change

CI runs these checks. Run the ones that cover what you changed:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked
cargo test --workspace --locked

pnpm lint
pnpm typecheck
pnpm --filter @mattrax/landing test
```

`pnpm typecheck` and the landing tests need the Worker's binding types, which are generated and not committed. Create them once with:

```sh
pnpm --filter @mattrax/landing exec cf workers types
```

The MySQL depot tests are skipped unless `MATTRAX_TEST_MYSQL_URL` points at a MySQL database.

A few conventions:

- Update existing docs in the same change when behaviour changes.
- Ask before adding new top-level docs pages or concepts. Concepts are listed in the [project guide](/developer/guide).
- Prefer fixing a problem where it starts over working around it, and keep code comments rare.
- Write tests that check Mattrax's behaviour, not tests that restate the code or test a library.
