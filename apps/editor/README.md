# Mattrax Policy Editor

A native desktop editor for Mattrax policies, built on the same policy, definition and config crates as `mttx`.

## Run

From the repository root:

```sh
cargo run -p mattrax-editor                                   # empty editor; File menu opens or creates policies
cargo run -p mattrax-editor -- apps/editor/fixtures/restrictions.apple.yaml
cargo run -p mattrax-editor -- apps/editor/fixtures/folder    # a folder with mattrax.yaml
```

Checks: `cargo clippy -p mattrax-editor --all-targets -- -D warnings` from the repository root.

## What it does

- **Two modes.** Open a single policy (Apple YAML, Apple profile or declaration, Windows, Android), or open a folder with `mattrax.yaml`, which lists the policies and definitions to use.
- **Form and source.** The form shows each setting with its type, default and constraints; `mattrax.yaml` gets a form from its configuration schema. The source view edits the file text directly. Both stay in sync. Edits keep the file's comments and layout.
- **Library.** The sidebar lists the definitions the open document can use, with search, grouped by platform. Each row shows the title and its target. Picking one adds its payload or setting.
- **Problems.** Validity errors and lints, with line and column. In a folder, every policy `mattrax.yaml` lists is checked against its entry's target, and each row names its file; clicking a row in another file opens it. Lints that have a fix show a Fix button.
- **Target.** The picker sets the devices a policy is linted for. In a folder it starts from the file's entry in `mattrax.yaml`, and changes apply to the open file only.
- **Signed Apple profiles.** The padlock in the toolbar shows the signature details. Saving an edited signed profile removes its signature.
- **Definitions.** Loaded in the background from `mattrax/configurations@1.0.0-beta.1` in standalone mode, or from the `definitions` in `mattrax.yaml`, using the same cache as `mttx` (`~/.cache/mattrax/definitions`).

## Headless checks

The app supports Rune's agent tooling in debug builds:

```sh
./target/debug/mattrax-editor apps/editor/fixtures/restrictions.apple.yaml --snap out.png --size 1280x820 --settle
./target/debug/mattrax-editor apps/editor/fixtures/restrictions.apple.yaml --tree tree.json --settle
```

## Fixtures

- `fixtures/restrictions.apple.yaml`: an Apple YAML profile with a misspelled key that produces a lint.
- `fixtures/device-lock.windows.yaml`: a Windows CSP policy.
- `fixtures/folder/`: a `mattrax.yaml` folder with both policies.
