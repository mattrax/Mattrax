# mattrax

The `mattrax` command-line client for Mattrax Cloud and self-hosted deployments.

## Layout

| Path | Responsibility |
| --- | --- |
| `src/main.rs` | Process entry point: runs the CLI and turns the result into an `ExitCode`. |
| `src/cli.rs` | Root argument parsing and dispatch to a top-level command. |
| `src/error.rs` | The untyped `Error` alias, the `Usage` marker and the exit-code mapping. |
| `src/commands/mod.rs` | The command table, shared dispatch and help rendering. |
| `src/commands/<name>.rs` | One file per top-level command. |

Argument parsing uses [`lexopt`](https://docs.rs/lexopt): a zero-dependency,
non-macro parser. There is no derive, no builder and nothing to compile beyond
the crate itself (`cargo build` from clean takes about a second).

## Adding a command

1. Add `src/commands/<name>.rs` exporting a `Command` and its `Action`s.
2. Add the module and its `COMMAND` to `src/commands/mod.rs`.

Each action is a function `fn(&mut Parser, &Action) -> Result<(), Error>`; it
handles `--help` itself and matches the options it understands. Anything not
matched is reported as a usage error. Actions that are not built yet call
`stub`, which exits 1 with a clear message.

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Success. |
| `1` | Runtime failure (the command ran and failed). |
| `2` | Usage mistake (unknown command, bad flag, missing value). |

Errors are untyped (`Box<dyn Error + Send + Sync>`) rather than `anyhow`; the
only distinction that matters is whether the caller used the CLI incorrectly,
which the `Usage` marker records.

## Development

```bash
cargo run -p mattrax -- --help
cargo test -p mattrax
cargo clippy -p mattrax --all-targets
```
