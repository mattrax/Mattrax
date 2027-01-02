import pathlib
import sys
import tomllib


def load_packages(root):
    members = tomllib.loads((root / "Cargo.toml").read_text())["workspace"]["members"]
    packages = {}
    for member in members:
        manifest_path = root / member / "Cargo.toml"
        data = tomllib.loads(manifest_path.read_text())
        name = data["package"]["name"]
        has_lib = "lib" in data or (root / member / "src" / "lib.rs").is_file()
        packages[name] = (pathlib.PurePosixPath(member), has_lib)
    return packages


def reverse_dependencies(root):
    lock = tomllib.loads((root / "Cargo.lock").read_text())
    dependents = {}
    for package in lock["package"]:
        for dependency in package.get("dependencies", []):
            dependents.setdefault(dependency.split()[0], set()).add(package["name"])
    return dependents


GLOBAL_PATHS = {
    "Cargo.toml",
    "Cargo.lock",
    "clippy.toml",
    "rust-toolchain.toml",
}

IGNORED_PREFIXES = (
    "apps/mattrax/web/",
    "apps/landing/",
    "apps/editor/",
    "docs/",
    "packages/",
    "tests/",
    ".zed/",
    ".github/",
)

IGNORED_PATHS = {
    "README.md",
    "AGENTS.md",
    "LICENSE",
    ".env.example",
    "package.json",
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
    "vite.config.ts",
}


def is_ignored(path):
    if path in IGNORED_PATHS:
        return True
    return path.startswith(IGNORED_PREFIXES)


def main():
    root = pathlib.Path(".")
    packages = load_packages(root)
    library = "--libs" in sys.argv
    all_packages = {
        name for name, (_, has_lib) in packages.items()
        if name != "mattrax-editor" and (not library or has_lib)
    }

    if "--all" in sys.argv:
        print(" ".join(sorted(all_packages)))
        return

    changed = [line.strip() for line in sys.stdin if line.strip()]

    start = set()
    global_change = False
    for path in changed:
        if path.startswith((".github/workflows/", ".github/scripts/", ".cargo/")):
            global_change = True
            continue
        if path in GLOBAL_PATHS or path.startswith("rust-toolchain"):
            global_change = True
            continue
        if is_ignored(path):
            continue
        matched = None
        for name, (directory, _) in packages.items():
            prefix = directory.as_posix() + "/"
            if path.startswith(prefix) and (matched is None or len(prefix) > matched[1]):
                matched = (name, len(prefix))
        if matched is None:
            global_change = True
            continue
        if matched[0] != "mattrax-editor":
            start.add(matched[0])

    if global_change:
        selected = all_packages
    else:
        dependents = reverse_dependencies(root)
        local = set(packages)
        selected = set(start)
        stack = list(start)
        while stack:
            package = stack.pop()
            for dependent in dependents.get(package, ()):
                if dependent in local and dependent != "mattrax-editor" and dependent not in selected:
                    selected.add(dependent)
                    stack.append(dependent)
        selected = {
            name for name in selected
            if name in packages and (not library or packages[name][1])
        }
        if not selected:
            selected = all_packages

    print(" ".join(sorted(selected)))


if __name__ == "__main__":
    main()
