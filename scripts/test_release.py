"""Tests for release.py: python3 scripts/test_release.py

The index built here is scripts/fixtures/index.json, which the app's own
tests read too (core/src-tauri/src/index.rs), so the two cannot drift apart.
"""

import json
import sys
import tomllib
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import release  # noqa: E402

FIXTURE = Path(__file__).parent / "fixtures" / "index.json"


def published(tag, *assets):
    names = [*assets, *[f"{a}.sig" for a in assets if a.endswith((".exe", ".tar.gz"))], "SHA256SUMS"]
    return {
        "tag_name": tag,
        "published_at": "2026-12-20T12:00:00Z",
        "assets": [{"name": n, "size": 100 + i, "browser_download_url": f"https://example/{tag}/{n}"} for i, n in enumerate(names)],
    }


RELEASES = [
    published("v0.5.0", "Posma-Linux-0.5.0.deb", "Posma-Linux-0.5.0.rpm", "Posma-Windows-0.5.0.exe",
              "Posma-macOS-0.5.0.dmg", "Posma-macOS-0.5.0.app.tar.gz"),
    published("v0.6.0", "Posma-Linux-0.6.0.deb", "Posma-Windows-0.6.0.exe"),
    published("vault-v0.2.0", "posma-vault-x86_64-unknown-linux-gnu", "posma-vault-x86_64-pc-windows-msvc.exe"),
    published("v0.3.1", "Posma-Linux-0.3.1.deb"),
]
NOTES = {
    "v0.5.0": 'importance = "important"\n[notes]\npl = "Aktualizacje."\nen = "Updates."\n[min_modules]\nvault = "0.2.0"\n',
    "v0.6.0": 'importance = "beta"\n[notes]\npl = "Próba."\nen = "Trial."\n',
    "vault-v0.2.0": 'importance = "critical"\nmin_core = "0.5.0"\n[notes]\npl = "Zapis."\nen = "Saving."\n'
    '[reason]\npl = "Hasła."\nen = "Passwords."\n',
}


def sums(r):
    return "".join(f"{i:064x}  {a['name']}\n" for i, a in enumerate(r["assets"]) if not a["name"].endswith((".sig", "SUMS")))


def build():
    notes = lambda tag: tomllib.loads(NOTES[tag]) if tag in NOTES else None
    data, newest = release.build_index(RELEASES, notes, sums)
    return {k: v for k, v in data.items() if k != "generated"}, newest


class Release(unittest.TestCase):
    def test_the_index_matches_the_fixture_the_app_reads(self):
        data, _ = build()
        self.assertEqual(data, {k: v for k, v in json.loads(FIXTURE.read_text()).items() if k != "generated"})

    def test_a_release_without_notes_is_left_out_and_a_beta_never_reaches_the_updater(self):
        data, newest = build()
        self.assertEqual([v["version"] for v in data["core"]["versions"]], ["0.6.0", "0.5.0"])
        self.assertEqual(newest["tag_name"], "v0.5.0")

    def test_the_updater_gets_the_signed_installers_of_windows_and_macos(self):
        _, newest = build()
        signatures = {"Posma-Windows-0.5.0.exe": "w", "Posma-macOS-0.5.0.app.tar.gz": "m"}
        platforms = release.updater(newest, signatures, "https://posma.pro/modules/core/0.5.0")["platforms"]
        self.assertEqual(sorted(platforms), ["darwin-aarch64", "darwin-x86_64", "windows-x86_64"])
        self.assertEqual(platforms["windows-x86_64"], {"signature": "w", "url": "https://posma.pro/modules/core/0.5.0/Posma-Windows-0.5.0.exe"})

    def test_notes_are_checked(self):
        critical = tomllib.loads('importance = "critical"\n[notes]\npl = "a"\nen = "b"\n')
        self.assertTrue(release.validate_notes(critical, "vault"))
        self.assertTrue(release.validate_notes(tomllib.loads(NOTES["vault-v0.2.0"]), "core"))
        self.assertFalse(release.validate_notes(tomllib.loads(NOTES["vault-v0.2.0"]), "vault"))

    def test_tags(self):
        self.assertEqual(release.parse_tag("v0.4.0"), ("core", "0.4.0"))
        self.assertEqual(release.parse_tag("big-files-v0.1.0"), ("big-files", "0.1.0"))
        with self.assertRaises(SystemExit):
            release.parse_tag("v0.4")


if __name__ == "__main__":
    unittest.main()
