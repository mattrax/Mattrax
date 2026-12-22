<p align="center">
  <img src="apps/mattrax/web/public/assets/brand/logo-rounded.png" alt="Mattrax" width="120" height="120" />
</p>

<h1 align="center">Mattrax</h1>

<p align="center">
  <strong>MDM without surprises.</strong>
</p>

<p align="center">
  <a href="https://mattrax.app"><strong>Website</strong></a> &bull;
  <a href="https://mattrax.app/docs/">Docs</a> &bull;
  <a href="https://discord.gg/WPBHmDSfAn">Discord</a>
</p>

---

Mattrax is open-source device management for Windows, macOS, iOS, iPadOS and
Android. You can see what a change will do before it goes out, see which devices
have it, and undo it in one step. Settings live in Git, so every change is
reviewed first.

<p align="center">
  <img src="apps/landing/public/og/home.png" alt="A reviewed policy change rolling out to 133 of 240 devices, with one-step undo" />
</p>

## Features

- **Configuration as code.** Policies, software and groups live in Git and are reviewed like any other change.
- **Catch mistakes before they ship.** Every change is checked for errors and risky settings, then approved before it reaches a device.
- **Undo in one step.** Watch a change reach your devices, and roll back to an earlier deployment if something goes wrong.
- **Clear device state.** See what each device should have, what it has and why the two differ.
- **Remote actions.** Lock, restart or wipe a device, and know it worked.
- **Agent-first.** Agents and people use the same `mttx` CLI, and a person still approves every change.
- **Cloud or self-hosted.** Use Mattrax Cloud, or run the same open-source server from a single container. See [Self-hosting](https://mattrax.app/docs/self-hosting).

Find out more at [mattrax.app](https://mattrax.app).

## Codebase

| Path                           | What it is                                      |
| ------------------------------ | ----------------------------------------------- |
| [`apps/mattrax`](apps/mattrax) | The server: API, dashboard and device protocols |
| [`apps/mttx`](apps/mttx)       | The `mttx` CLI                                  |
| [`apps/android`](apps/android) | Android device management app                   |
| [`apps/landing`](apps/landing) | mattrax.app and the docs site                   |
| [`crates`](crates)             | Shared Rust libraries                           |
| [`docs`](docs)                 | Documentation                                   |

## Contributing

You need a recent stable Rust toolchain, Node.js 22.12+ and pnpm.

```sh
pnpm install
cargo run -p mattrax -- serve   # server on http://localhost:9005
pnpm dev                        # dashboard on http://localhost:9050
cargo run -p mttx -- --help     # CLI
```
