#!/usr/bin/env python3
import argparse
import json
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PROGRAMS = (
    (ROOT / "Cargo.toml", "aarch64-apple-darwin", ("--features", "remote")),
    (ROOT / "remote/client/Cargo.toml", "wasm32-unknown-unknown", ()),
)
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
LEGAL = re.compile(r"licen[cs]e|copying|copyright|notice|authors", re.IGNORECASE)
CODE = {".rs", ".c", ".h", ".py"}
UNUSED = {"tests", "examples", "benches"}
SAMPLES = {"MIT": "MIT.txt", "Apache-2.0": "Apache-2.0.txt"}
RULE = "=" * 78


def output(*command):
    return subprocess.check_output(command, cwd=ROOT, text=True)


def libraries():
    found = {}
    for manifest, target, features in PROGRAMS:
        common = ("--locked", "--manifest-path", str(manifest), *features)
        listed = output("cargo", "tree", *common, "--target", target, "--edges", "normal", "--prefix", "none",
                        "--format", "{p}")
        names = {tuple(line.split()[:2]) for line in listed.splitlines() if line}
        known = json.loads(output("cargo", "metadata", *common, "--filter-platform", target, "--format-version=1"))
        packages = {(package["name"], "v" + package["version"]): package for package in known["packages"]}
        for name in names:
            package = packages[name]
            if package["source"] == REGISTRY:
                found[name] = package
            elif package["source"] or package["license"] != "GPL-3.0-or-later":
                raise RuntimeError(f"No place to get the source of {' '.join(name)}")
    return [found[name] for name in sorted(found)]


def legal_files(package):
    folder = Path(package["manifest_path"]).parent
    for path in sorted(folder.rglob("*")):
        place = path.relative_to(folder)
        if (LEGAL.search(path.name) and path.suffix not in CODE and path.is_file()
                and not UNUSED.intersection(place.parts)):
            yield place, path.read_text(encoding="utf-8", errors="replace")


def sample(package):
    choices = re.split(r"\s+OR\s+|\s*/\s*", package["license"] or "")
    name = next((name for name in SAMPLES if name in choices), None)
    if not name:
        raise RuntimeError(f"{package['name']} holds no licence file, and {package['license']} has no standard text here")
    folder = Path(output("rustc", "--print", "sysroot").strip()) / "share/doc/rust/licenses"
    return (folder / SAMPLES[name]).read_text(encoding="utf-8")


def notices():
    numbers, texts, entries = {}, [], []

    def number(text):
        key = " ".join(text.split())
        if key not in numbers:
            texts.append(text.strip("\n"))
            numbers[key] = len(texts)
        return numbers[key]

    for package in libraries():
        files = [f"{place}: text {number(text)}" for place, text in legal_files(package)]
        if not files:
            files = [f"no licence file, standard text {number(sample(package))}"]
        lines = [f"{package['name']} {package['version']}", f"  Licence: {package['license']}"]
        if package["authors"]:
            lines.append(f"  Authors: {', '.join(package['authors'])}")
        lines.append(f"  Source: https://crates.io/crates/{package['name']}/{package['version']}")
        entries.append("\n".join(lines + [f"  {line}" for line in files]))
    yield "Rust libraries in FastKraken"
    yield (f"FastKraken and the page it shows in a web browser use these {len(entries)} libraries. Each entry\n"
           "names the licence, the place of the source, and the texts that came with the library.\n"
           "The texts follow the list. Those of Rust's standard library are in\n"
           "rust-library-notices.html beside this file.")
    yield from entries
    for place, text in enumerate(texts, start=1):
        yield f"{RULE}\nText {place}\n{RULE}\n\n{text}"


if __name__ == "__main__":
    argparse.ArgumentParser(description="Print the notices of all Rust libraries in the app and its browser page.").parse_args()
    print("\n\n".join(notices()))
