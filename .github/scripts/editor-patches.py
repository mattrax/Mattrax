import pathlib
import sys
import tomllib


def patches(manifest):
    return tomllib.loads(manifest.read_text()).get("patch", {}).get("crates-io", {})


def drift(root):
    root_patches = patches(root / "Cargo.toml")
    editor_patches = patches(root / "apps/editor/Cargo.toml")
    lock = tomllib.loads((root / "apps/editor/Cargo.lock").read_text())
    used = {package["name"] for package in lock["package"]}
    problems = []
    for name, spec in sorted(root_patches.items()):
        if name not in used:
            continue
        if name not in editor_patches:
            problems.append(f"{name}: patched in Cargo.toml as {spec} but not in apps/editor/Cargo.toml")
        elif editor_patches[name] != spec:
            problems.append(f"{name}: Cargo.toml has {spec}, apps/editor/Cargo.toml has {editor_patches[name]}")
    return problems


if __name__ == "__main__":
    found = drift(pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "."))
    for problem in found:
        print(problem, file=sys.stderr)
    if found:
        print("Copy the root [patch.crates-io] entry into apps/editor/Cargo.toml and run cargo update there.", file=sys.stderr)
        sys.exit(1)