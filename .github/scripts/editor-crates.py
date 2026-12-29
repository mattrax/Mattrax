import pathlib
import sys
import tomllib


def local_crate_dirs(root):
    lock = tomllib.loads((root / "apps/editor/Cargo.lock").read_text())
    used = {package["name"] for package in lock["package"] if "source" not in package}
    dirs = []
    for manifest in sorted(root.glob("crates/*/*/Cargo.toml")):
        name = tomllib.loads(manifest.read_text()).get("package", {}).get("name")
        if name in used:
            dirs.append(manifest.parent.relative_to(root).as_posix())
    return dirs


if __name__ == "__main__":
    print("\n".join(local_crate_dirs(pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "."))))