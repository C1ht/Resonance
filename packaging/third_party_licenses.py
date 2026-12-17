#!/usr/bin/env python3
"""Writes THIRD_PARTY_LICENSES.md: every Rust crate linked into the Linux
binary, its license, and the license/notice files it ships with.
Run from the repository root after the crates are fetched (cargo fetch)."""
import json
import pathlib
import subprocess
import sys

meta = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", "x86_64-unknown-linux-gnu"]))
resolved = {n["id"] for n in meta["resolve"]["nodes"]}
pkgs = sorted((p for p in meta["packages"] if p["id"] in resolved and (p["source"] or "/vendor/" in p["manifest_path"])), key=lambda p: (p["name"], p["version"]))

out = ["# Third-party licenses", "",
       "Resonance is licensed under the Apache License 2.0. The release binaries also contain the",
       f"following {len(pkgs)} open-source Rust libraries, under their own licenses.", "",
       "| Crate | Version | License |", "|---|---|---|"]
for p in pkgs:
    lic = p.get("license") or "see below"
    out.append(f"| [{p['name']}](https://crates.io/crates/{p['name']}) | {p['version']} | {lic} |")
out += ["", "## License texts", ""]
seen = {}
for p in pkgs:
    root = pathlib.Path(p["manifest_path"]).parent
    files = sorted(f for f in root.iterdir() if f.is_file() and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT")))
    if p.get("license_file"):
        lf = root / p["license_file"]
        if lf.is_file() and lf not in files:
            files.append(lf)
    if not files:
        continue
    out.append(f"### {p['name']} {p['version']}")
    out.append("")
    for f in files:
        text = f.read_text(errors="replace").strip()
        key = hash(text)
        if key in seen:  # identical text already printed: point to it
            out.append(f"`{f.name}`: same text as {seen[key]}.")
            out.append("")
            continue
        seen[key] = f"{p['name']} {p['version']} ({f.name})"
        out += [f"`{f.name}`:", "", "```", text, "```", ""]
pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "THIRD_PARTY_LICENSES.md").write_text("\n".join(out) + "\n")
print(f"{len(pkgs)} crates listed")
