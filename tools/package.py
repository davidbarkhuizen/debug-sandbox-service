#!/usr/bin/env python3
"""Builds the package of a release in target/package, with its checksum.

It holds all that an installation needs: the program, the units, the setup of the machine and the
documents. Also our licence, and those of every library in the program.
"""

import hashlib
import json
import os
import subprocess
import tarfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TARGET = "x86_64-unknown-linux-gnu"
PACKAGE = "debug-sandbox-service"
NAMES = ("licen", "copying", "notice", "unlicense")
# What is only for the tests is left out.
FILES = [
    "README.md",
    "LICENSE",
    "docs",
    "setup/setup.sh",
    "setup/check.sh",
    "systemd/debug-sandbox-service.service",
    "systemd/debug-sandbox-service.socket",
    "systemd/user",
]


def run(*command):
    return subprocess.run(command, cwd=ROOT, check=True, capture_output=True, text=True).stdout


def licences(data):
    """The licence files of the libraries that are part of the program."""
    packages = {p["id"]: p for p in data["packages"]}
    nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
    waiting = [data["resolve"]["root"]]
    used = set()
    while waiting:
        package = waiting.pop()
        if package in used:
            continue
        used.add(package)
        for dep in nodes[package]["deps"]:
            # Not those used only to build or test.
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                waiting.append(dep["pkg"])
    parts, missing = [], []
    for package in sorted((packages[p] for p in used), key=lambda p: (p["name"], p["version"])):
        if package["source"] is None:
            continue
        folder = os.path.dirname(package["manifest_path"])
        title = f"{package['name']} {package['version']} ({package['license']})"
        files = sorted(f for f in os.listdir(folder) if f.lower().startswith(NAMES))
        files = [os.path.join(folder, f) for f in files if os.path.isfile(os.path.join(folder, f))]
        if not files:
            missing.append(title)
        text = "\n\n".join(open(f, encoding="utf-8", errors="replace").read().strip() for f in files)
        source = package["repository"] or package["homepage"] or ""
        parts.append(f"{'=' * 78}\n{title}\n{source}\n{'=' * 78}\n\n{text or 'No licence file is included in this library.'}\n")
    return "\n".join(parts), missing


def build():
    """Builds the program, without the paths of this computer, and gives its path."""
    home = os.path.expanduser("~")
    # Not RUSTFLAGS, which a space in the path would break.
    env = dict(os.environ, CARGO_ENCODED_RUSTFLAGS=f"--remap-path-prefix={home}=/build")
    subprocess.run(["cargo", "build", "--release", "--locked", "--target-dir=target"], cwd=ROOT, env=env, check=True)
    program = os.path.join(ROOT, "target/release", PACKAGE)
    with open(program, "rb") as f:
        data = f.read()
    for path in (home, ROOT, os.environ.get("CARGO_HOME")):
        if path and os.fsencode(path) in data:
            raise SystemExit(f"package: the program holds the path {path}")
    return program


def owned_by_root(entry):
    entry.uid = entry.gid = 0
    entry.uname = entry.gname = "root"
    entry.mode = 0o755 if entry.isdir() or entry.mode & 0o100 else 0o644
    return entry


def main():
    data = json.loads(run("cargo", "metadata", "--locked", "--format-version=1", f"--filter-platform={TARGET}"))
    version = next(p["version"] for p in data["packages"] if p["id"] == data["resolve"]["root"])
    program = build()
    folder = os.path.join(ROOT, "target/package")
    os.makedirs(folder, exist_ok=True)
    text, missing = licences(data)
    third = os.path.join(folder, "THIRD-PARTY-LICENCES")
    with open(third, "w", encoding="utf-8") as f:
        f.write(text)
    # Rust's own library is in the program too, with others in it.
    rust = os.path.join(run("rustc", "--print=sysroot").strip(), "share/doc/rust/COPYRIGHT-library.html")
    name = f"{PACKAGE}-{version}-{TARGET.split('-')[0]}-linux"
    archive = os.path.join(folder, name + ".tar.gz")
    with tarfile.open(archive, "w:gz") as tar:
        tar.add(program, f"{name}/{PACKAGE}", filter=owned_by_root)
        tar.add(third, f"{name}/THIRD-PARTY-LICENCES", filter=owned_by_root)
        tar.add(rust, f"{name}/RUST-LIBRARY-LICENCES.html", filter=owned_by_root)
        for path in FILES:
            tar.add(os.path.join(ROOT, path), f"{name}/{path}", filter=owned_by_root)
    with open(archive, "rb") as f:
        checksum = hashlib.sha256(f.read()).hexdigest()
    with open(archive + ".sha256", "w", encoding="utf-8") as f:
        f.write(f"{checksum}  {name}.tar.gz\n")
    print(f"{archive}: {os.path.getsize(archive) / 1e6:.1f} MB")
    for title in missing:
        print(f"no licence file: {title}")


main()
