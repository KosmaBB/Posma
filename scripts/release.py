#!/usr/bin/env python3
"""Release steps for CI (.github/workflows/release.yml). Standard library only:
tomllib reads the same release-notes/<tag>.toml the Discord bot reads.

  release.py check <tag>      the tag matches the versions in the repo and has
                              valid notes; prints kind=, id=, version=, matrix=
                              lines for $GITHUB_OUTPUT
  release.py notes <tag>      the GitHub release body, from the notes file
  release.py index <dir>      index.json from every published release, and
                              updater.json for the Tauri updater: <dir>/ for
                              posma.pro, <dir>/github/ for the `index` branch

Tags: vX.Y.Z releases the installers, <id>-vX.Y.Z one module.
"""

import datetime
import json
import os
import re
import subprocess
import sys
import tomllib
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REPO = os.environ.get("GITHUB_REPOSITORY", "KosmaBB/Posma")
# Module releases have their own repository, so POSMA's Releases page lists only the app.
MODULES_REPO = "KosmaBB/posma-modules"
POSMA = "https://posma.pro/modules"
GITHUB = f"https://github.com/{REPO}/releases/download"
VERSION = r"(\d+)\.(\d+)\.(\d+)"
# beta: announced on Discord, never offered by the app (index.rs Importance::Unknown).
IMPORTANCE = ("comfort", "performance", "important", "critical", "beta")
LINUX, WINDOWS = "x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"
MACOS = ("x86_64-apple-darwin", "aarch64-apple-darwin")
RUNNERS = {
    "linux": [("ubuntu-22.04", LINUX)],
    "windows": [("windows-latest", WINDOWS)],
    "macos": [("macos-15", t) for t in MACOS],
}
# Which targets an installer serves; the .dmg and the updater's .app.tar.gz are universal.
INSTALLERS = {".deb": [LINUX], ".rpm": [LINUX], ".exe": [WINDOWS], ".dmg": list(MACOS), ".app.tar.gz": list(MACOS)}
# The Tauri updater's names for the systems it updates (Linux updates through the broker).
UPDATER = {".exe": ["windows-x86_64"], ".app.tar.gz": ["darwin-x86_64", "darwin-aarch64"]}


def fail(message):
    sys.exit(f"release.py: {message}")


def parse_tag(tag):
    """("core", version) or (module id, version); anything else is no release tag."""
    if m := re.fullmatch(rf"v({VERSION})", tag):
        return "core", m[1]
    if m := re.fullmatch(rf"([a-z0-9-]+)-v({VERSION})", tag):
        return m[1], m[2]
    fail(f"{tag} is neither vX.Y.Z nor <id>-vX.Y.Z")


def key(version):
    return tuple(int(n) for n in version.split("."))


def validate_notes(notes, product):
    """The notes' problems, empty when the index and the bot can use them."""
    problems = []
    if notes.get("importance") not in IMPORTANCE:
        problems.append(f"importance must be one of {', '.join(IMPORTANCE)}")
    for field in ("notes",) + (("reason",) if notes.get("importance") == "critical" else ()):
        text = notes.get(field)
        if not isinstance(text, dict) or not all(isinstance(text.get(l), str) and text[l].strip() for l in ("pl", "en")):
            problems.append(f"[{field}] needs pl and en")
    if product == "core" and "min_core" in notes:
        problems.append("min_core is for modules; the core has [min_modules]")
    if product != "core" and "min_modules" in notes:
        problems.append("[min_modules] is for the core; a module has min_core")
    for min_version in [notes.get("min_core")] + list(notes.get("min_modules", {}).values()):
        if min_version is not None and not re.fullmatch(VERSION, str(min_version)):
            problems.append(f"{min_version} is not X.Y.Z")
    return problems


def read_notes(tag, text=None):
    if text is None:
        path = ROOT / "release-notes" / f"{tag}.toml"
        if not path.is_file():
            fail(f"release-notes/{tag}.toml is missing")
        text = path.read_text(encoding="utf-8")
    return tomllib.loads(text)


def check(tag):
    product, version = parse_tag(tag)
    if problems := validate_notes(read_notes(tag), product):
        fail(f"release-notes/{tag}.toml: " + "; ".join(problems))
    if product == "core":
        conf = json.loads((ROOT / "core/src-tauri/tauri.conf.json").read_text())
        found = {
            "core/package.json": json.loads((ROOT / "core/package.json").read_text())["version"],
            "core/src-tauri/Cargo.toml": tomllib.loads((ROOT / "core/src-tauri/Cargo.toml").read_text())["package"]["version"],
            "core/src-tauri/tauri.conf.json": conf["version"],
        }
        if not conf.get("plugins", {}).get("updater", {}).get("pubkey"):
            fail("tauri.conf.json has no plugins.updater.pubkey: an installer without it can never update")
        matrix = []
    else:
        folder = ROOT / "modules" / product
        if product == "system-info" or product.endswith("-broker") or not (folder / "module.json").is_file():
            fail(f"{product} is not a module with releases of its own")
        manifest = json.loads((folder / "module.json").read_text())
        found = {
            f"modules/{product}/Cargo.toml": tomllib.loads((folder / "Cargo.toml").read_text())["package"]["version"],
            f"modules/{product}/module.json": manifest["version"],
        }
        matrix = [{"os": runner, "target": t} for p in manifest["platforms"] for runner, t in RUNNERS[p]]
    for file, found_version in found.items():
        if found_version != version:
            fail(f"{tag} but {file} says {found_version}")
    print(f"kind={'core' if product == 'core' else 'module'}")
    print(f"id={product}")
    print(f"version={version}")
    print(f"matrix={json.dumps({'include': matrix})}")


def notes_body(tag):
    notes = read_notes(tag)
    labels = {"pl": ("Udogodnienia", "Wydajność", "Ważna", "Krytyczna", "Beta", "Powód"),
              "en": ("Comfort", "Performance", "Important", "Critical", "Beta", "Reason")}
    parts = []
    for lang, words in labels.items():
        text = f"**{words[IMPORTANCE.index(notes['importance'])]}** · {notes['notes'][lang]}"
        if reason := notes.get("reason", {}).get(lang):
            text += f"\n\n**{words[-1]}:** {reason}"
        parts.append(text)
    return "\n\n---\n\n".join(parts) + "\n"


def targets(product, name):
    """The targets a release file serves: an installer by its extension, a module by its name."""
    if product == "core":
        return next((t for ext, t in INSTALLERS.items() if name.endswith(ext)), [])
    m = re.fullmatch(rf"posma-{re.escape(product)}-(.+?)(\.exe)?", name)
    return [m[1]] if m else []


def entry(release, notes, sums):
    """One version of the index, from a published release, its notes and its SHA256SUMS."""
    product, version = parse_tag(release["tag_name"])
    sizes = {a["name"]: a["size"] for a in release["assets"]}
    files = {}
    for line in sums.splitlines():
        sha, name = line.split(maxsplit=1)
        name = name.lstrip("*")
        for target in targets(product, name):
            files.setdefault(target, []).append({"name": name, "sha256": sha, "size": sizes[name]})
    out = {
        "version": version,
        "date": release["published_at"],
        "importance": notes["importance"],
        "notes": notes["notes"],
        "files": files,
    }
    for field in ("reason", "min_core", "min_modules"):
        if field in notes:
            out[field] = notes[field]
    return product, out


def updater(release, signatures, base):
    """The Tauri updater's latest.json for this core release, its files under `base`."""
    _, version = parse_tag(release["tag_name"])
    platforms = {}
    for name, signature in signatures.items():
        for ext, systems in UPDATER.items():
            if name.endswith(ext):
                platforms.update({system: {"signature": signature, "url": f"{base}/{name}"} for system in systems})
    return {"version": version, "pub_date": release["published_at"], "platforms": platforms}


def get(url):
    request = urllib.request.Request(url, headers={"User-Agent": "posma-release"})
    if url.startswith("https://api.github.com/") and (token := os.environ.get("GH_TOKEN")):
        request.add_header("Authorization", f"Bearer {token}")
    with urllib.request.urlopen(request, timeout=60) as response:
        return response.read()


def asset(release, name):
    url = next((a["browser_download_url"] for a in release["assets"] if a["name"] == name), None)
    return get(url).decode() if url else None


def published_releases():
    releases = []
    for repo in (REPO, MODULES_REPO):
        page = 1
        while batch := json.loads(get(f"https://api.github.com/repos/{repo}/releases?per_page=100&page={page}")):
            releases += [r for r in batch if not r["draft"]]
            page += 1
    return releases


def tag_notes(tag):
    """The notes as committed with the tag; None for a release from before the notes files."""
    shown = subprocess.run(["git", "show", f"{tag}:release-notes/{tag}.toml"], cwd=ROOT, capture_output=True, text=True)
    return read_notes(tag, shown.stdout) if shown.returncode == 0 else None


def build_index(releases, notes_of, sums_of):
    """index.json's content, and the newest non-beta core release for the updater."""
    core, modules, newest = [], {}, None
    for release in releases:
        tag = release["tag_name"]
        notes, sums = notes_of(tag), sums_of(release)
        if notes is None or sums is None or validate_notes(notes, parse_tag(tag)[0]):
            print(f"skipping {tag}: no valid release-notes/{tag}.toml or no SHA256SUMS", file=sys.stderr)
            continue
        product, version = entry(release, notes, sums)
        if product != "core":
            modules.setdefault(product, []).append(version)
            continue
        core.append(version)
        if notes["importance"] != "beta" and (newest is None or key(version["version"]) > key(parse_tag(newest["tag_name"])[1])):
            newest = release
    newest_first = lambda versions: sorted(versions, key=lambda v: key(v["version"]), reverse=True)
    data = {
        "schema": 1,
        "generated": datetime.datetime.now(datetime.UTC).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
        "core": {"versions": newest_first(core)},
        "modules": {m: {"versions": newest_first(v)} for m, v in sorted(modules.items())},
    }
    return data, newest


def index(out):
    out = Path(out)
    (out / "github").mkdir(parents=True, exist_ok=True)
    data, newest = build_index(published_releases(), tag_notes, lambda r: asset(r, "SHA256SUMS"))
    (out / "index.json").write_text(json.dumps(data, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")
    if newest:
        version = parse_tag(newest["tag_name"])[1]
        signatures = {a["name"].removesuffix(".sig"): asset(newest, a["name"]) for a in newest["assets"] if a["name"].endswith(".sig")}
        for folder, base in ((out, f"{POSMA}/core/{version}"), (out / "github", f"{GITHUB}/{newest['tag_name']}")):
            (folder / "updater.json").write_text(json.dumps(updater(newest, signatures, base), indent=1) + "\n")
    print(f"index: {len(data['core']['versions'])} core versions, {len(data['modules'])} modules", file=sys.stderr)


if __name__ == "__main__":
    match sys.argv[1:]:
        case ["check", tag]:
            check(tag)
        case ["notes", tag]:
            sys.stdout.write(notes_body(tag))
        case ["index", out]:
            index(out)
        case _:
            fail(__doc__)
