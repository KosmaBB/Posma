# Changelog

*[Wersja polska →](CHANGELOG.pl.md)*

## 0.4.0 — not released yet

### Added

- **Updates inside the app.** Settings → Updates: check at every start, only remind (as before) or never; POSMA asks once which. "Check now" works in every mode. One window lists what is newer: POSMA itself for everyone, a module only if you have it installed. Each item shows how important the update is (Comfort, Performance, Important, Critical) and the notes of every version you do not have yet. "Update now" updates the modules first and then POSMA, which restarts. A version can be skipped until a newer one comes out, except a critical one, which comes back at every start.
- **Modules are downloaded.** The installer holds only the core, the system profile and the broker. Turning a module on downloads its newest version that runs on your POSMA; turning it off deletes it from the disk. The password manager, the disk map and the boot editor first ask whether their data and settings go too.
- **Modules have versions of their own.** A module can get a fix without a new version of the app. A module that needs a newer POSMA says so and installs after the app update.
- **Everything downloaded is checked.** POSMA reads a list of versions signed with the POSMA key and keeps a file only if its size and SHA-256 match that list. Files come from posma.pro, or from GitHub when posma.pro does not answer. On Windows and macOS the new app is also checked by its signature; on Linux it is installed by your package manager (apt, dnf or zypper) after one password prompt.

### Changed

- **POSMA connects to the internet only to check for updates, if you let it, and to download what you turn on.** The request fetches two static files and says nothing about you or your system.
- **The first start after updating from 0.3** downloads the modules you had turned on, in one go.

### Known issues

- On Linux without apt, dnf or zypper (Arch and its family), POSMA opens the releases page instead of updating itself.
- The installers are not signed, so Windows SmartScreen and macOS Gatekeeper warn before the first start.
- Windows features, and updating on Windows and macOS, have not yet run on real hardware.

## 0.3.1 — 2026-11-29

### Added

- **Update reminder.** POSMA still never connects to the internet. Every 30 days (every 7 with frequent reminders) it reminds you to check for a new version, and the button opens the releases page in your browser. Settings show the installed version with the same button.
- **First start.** The language comes first, on a screen of its own, then the look and the world. Choosing modules has quick sets: all, one per folder, and the ones that free up space.
- **WinSxS.** The component store as a chart: its actual size, how much can be reclaimed, reclaimable packages, whether a cleanup is recommended and when the last one ran. After a cleanup the store is checked again and the freed space is shown. DISM's own report is one click away.
- **winget.** Apps update one at a time. A status bar shows which app is updating and how far the run is, and each app leaves the list as soon as it is updated.
- **Uninstalling on Windows.** Programs come from the same list Windows Settings shows and are removed through winget: programs installed for everyone with administrator rights, programs installed for your account without them. Leftovers are looked for in AppData, only in folders named exactly after the program.
- **Resetting the vault.** "Reset vault" deletes the vault and its key so you can set up a new one, also from the unlock screen when the PIN is forgotten.
- **Temporary files.** Select in bulk: everything, safe categories only, nothing, or one whole group. When the selection includes categories that are skipped by default, the confirmation names them.
- **Duplicates.** In every group keep the newest copy, the oldest one or the one with the shortest path; for versions, keep the newest or the oldest. Include all groups or none at once. Each copy shows its modification date.

### Known issues

- The installers are not signed, so Windows SmartScreen and macOS Gatekeeper warn before the first start.
- The new Windows features have not yet run on real Windows hardware.

## 0.3.0 — 2026-11-26

First test release: installers for Windows, macOS and Linux (.deb, .rpm).
