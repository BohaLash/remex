"""Prints the licenses of everything that is in the app, for `bundle.sh`
and `linux.sh`. They can name another target than that of Macs."""

import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MIT = (ROOT / "LICENSE").read_text().split("\n\n", 2)[2].strip()


def cargo(*args):
    return subprocess.run(["cargo", *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout


def text_of(folder):
    """The text of the MIT license as the authors have it, or without them."""
    files = sorted(p for p in folder.iterdir() if p.name.upper().startswith(("LICENSE", "COPYING")))
    files = [p for p in files if "MIT" in p.name.upper()] or [p for p in files if "Permission is hereby" in p.read_text()]
    return files[0].read_text().strip() if files else MIT


def main():
    target = sys.argv[1] if len(sys.argv) > 1 else "aarch64-apple-darwin"
    tree = cargo("tree", "-p", "remex", "-e", "normal,no-proc-macro", "--prefix", "none", "--target", target, "--format", "{p}")
    used = {tuple(line.split()[:2]) for line in tree.splitlines() if line}
    packages = json.loads(cargo("metadata", "--format-version", "1"))["packages"]
    texts = {}
    for p in packages:
        folder = Path(p["manifest_path"]).parent
        name = f"{p['name']} {p['version']}"
        if p["name"] == "lua-src":
            header = next(folder.glob("lua-5.4*/lua.h")).read_text()
            notice = header[header.rindex("/****") :].strip("/*\n ").replace("\n* ", "\n").replace("\n*", "\n")
            texts.setdefault(notice.strip(), []).append("Lua 5.4")
        elif p["source"] and (p["name"], "v" + p["version"]) in used:
            text = text_of(folder) if "MIT" in p["license"] else (folder / "LICENSE").read_text().strip()
            assert "MIT" in p["license"] or p["license"] == "Apache-2.0", f"{name} has the license {p['license']}"
            texts.setdefault(text, []).append(name)
    rust = "Copyright (c) The Rust Project Contributors\n\n" + MIT
    texts.setdefault(rust, []).append("The standard library of Rust")
    vendored = (ROOT / "packages/vendor/LICENSE").read_text().strip()
    print("Remex\n\n" + (ROOT / "LICENSE").read_text().strip())
    print("\n\nRemex contains the following, too.")
    texts[vendored] = ["Syntaxes from https://github.com/sublimehq/Packages"]
    for text, names in texts.items():
        print("\n" + "-" * 72 + "\n" + "\n".join(names) + "\n\n" + text)


main()
