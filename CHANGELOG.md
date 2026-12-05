# Changelog

*[Wersja polska →](CHANGELOG.pl.md)*

## 0.4.0 — 2026-12-05

### Added

- **Modules are downloaded.** The installer now holds only the core, the system profile and the broker. Turning a module on in the module manager downloads it; turning it off deletes it from the disk. The password manager, the disk map and the boot editor first ask whether their data and settings go too. A module chosen at first start downloads the first time it is opened.
- **Every downloaded module is checked.** Files come from posma.pro, or from this release on GitHub when posma.pro does not answer. The app keeps a file only if its SHA-256 matches the one compiled into this version, so a damaged or altered file never runs.

### Changed

- **POSMA connects to the internet only to download a module** you turned on or opened. It sends nothing about you or your system; the update reminder still only opens the releases page in your browser.
- **After an app update, modules download again** the first time each is opened, because a module has to match the version of the app.

### Known issues

- Opening a module for the first time needs an internet connection.
- The installers are not signed, so Windows SmartScreen and macOS Gatekeeper warn before the first start.
- Windows features have not yet run on real Windows hardware.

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
