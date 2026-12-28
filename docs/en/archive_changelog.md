# Changelog archive

*[Wersja polska →](../pl/archive_changelog.md) · [Current version →](CHANGELOG.md)*

Earlier versions, newest first. With each release the previous version moves here from the [changelog](CHANGELOG.md).

## 0.4.2 — 2026-12-10

### Fixed

- Small fix for a bug that made the tutorial and the update question appear at the same time. Now the update question comes before the tutorial, so everything the tutorial needs is installed first.

### Changed

- The changelog, the security policy, the contributing guide and the licence explanation cluttered the main folder of the repository. They now sit in `docs/` with the rest of the documentation and are part of the documentation site.

## 0.4.1 — 2026-12-08

0.4.0 was not released: everything below comes in 0.4.1.

### Added

- **Updates inside the app.** Settings → Updates: check at every start, only remind (as before) or never; POSMA asks once which. "Check now" works in every mode. One window lists what is newer: POSMA itself for everyone, a module only if you have it installed. Each item shows how important the update is (Comfort, Performance, Important, Critical) and the notes of every version you do not have yet. "Update now" updates the modules first and then POSMA, which restarts. A version can be skipped until a newer one comes out, except a critical one, which comes back at every start.
- **Modules are downloaded.** The installer holds only the core, the system profile and the broker. Turning a module on downloads its newest version that runs on your POSMA; turning it off deletes it from the disk. The password manager, the disk map and the boot editor first ask whether their data and settings go too.
- **Modules have versions of their own.** A module can get a fix without a new version of the app. A module that needs a newer POSMA says so and installs after the app update.
- **A package for Arch and its family** (CachyOS, Manjaro, EndeavourOS): `Posma-Linux-<version>.pkg.tar.zst`, installed and updated through pacman.
- **Everything downloaded is checked.** POSMA reads a list of versions signed with the POSMA key and keeps a file only if its size and SHA-256 match that list. Files come from posma.pro, or from GitHub when posma.pro does not answer. On Windows and macOS the new app is also checked by its signature; on Linux it is installed by your package manager (apt, dnf, zypper or pacman) after one password prompt.

### Changed

- **POSMA connects to the internet only to check for updates, if you let it, and to download what you turn on.** The request fetches two static files and says nothing about you or your system.
- **The first start after updating from 0.3** downloads the modules you had turned on, in one go.

### Fixed

- **The broker installs only POSMA.** Updating on Linux installs a package only if the broker itself finds it in the signed list of versions, at a version not older than its own. Before, the broker trusted a checksum handed to it, so any package named posma could have been installed as root.
- **Copying as administrator cannot be redirected.** Installing a desktop or boot theme refuses a folder swapped for a link mid-copy, skips links, and never copies setuid bits. Cleaning a folder refuses paths ending in `..`, which could have emptied the whole folder.
- **Removing a module deletes only that module.** Its name is checked against the fixed list; a name such as `../..` could have deleted the data folder or the home folder.
- **The login history stays.** Cleaning system logs on Linux no longer deletes `wtmp`, `btmp`, `lastlog` or `faillog`, the trail of who logged in and who failed to.
- **The app window has a content security policy** and loads nothing from outside the app.
- **Restore points on Windows.** Windows makes at most one a day. A second change that day now says so and asks before going ahead on the earlier point.
- **Shredder and OneDrive.** The shredder says when chosen files are in OneDrive: it overwrites the copy on this computer, not the one in the cloud or its versions.
- **Temporary files.** Categories are named in the chosen language. On Windows the Recycle Bin and more app caches can be cleaned (module 0.1.1).
- **Opera** is found by browser hygiene (module 0.1.1); **winget** reads its list in languages whose column headers take two words (module 0.1.1).
- **Smaller windows.** The smallest window is 1280 × 720 (was 1600 × 900). Without a temperature sensor the home screens of Gęsto, Kaseta and Książeczka hide the temperature instead of showing a dash.

### Known issues

- On Linux without apt, dnf, zypper or pacman (Void, Gentoo, NixOS and others), POSMA opens the releases page instead of updating itself.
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
