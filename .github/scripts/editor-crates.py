import pathlib
import sys
import tomllib


def local_crate_dirs(root):
    lock = tomllib.loads((root / "Cargo.lock").read_text())
    packages = {}
    for package in lock["package"]:
        packages.setdefault(package["name"], []).append(package)

    local = {}
    manifests = sorted(root.glob("crates/*/*/Cargo.toml"))
    for manifest in manifests:
        name = tomllib.loads(manifest.read_text()).get("package", {}).get("name")
        if name:
            local[name] = manifest.parent.relative_to(root).as_posix()

    seen = {"mattrax-editor"}
    queue = ["mattrax-editor"]
    while queue:
        name = queue.pop()
        for package in packages.get(name, []):
            for dependency in package.get("dependencies", []):
                dependency = dependency.split()[0]
                if dependency not in seen:
                    seen.add(dependency)
                    queue.append(dependency)

    return [path for name, path in sorted(local.items()) if name in seen]


if __name__ == "__main__":
    print("\n".join(local_crate_dirs(pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "."))))
