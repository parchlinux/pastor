# Changelog

All notable changes to Pastor (Parch Store) are documented in this file.

## [0.6.0] - 2026-12-27

### Added
- **Opt-in UEFI Secure Boot Manager (`parch-secureboot`)**:
  - Added `pastor_core::secureboot` with typed status models, defensive `parch-secureboot status` parsing, argument validation (`rEFInd` requires `UKI`, ESP path checks, MOK password validation), and unit tests.
  - Extended the unified `pastor-alpm` privileged worker with allow-listed `secureboot-status`, `secureboot-enable`, `secureboot-update`, `secureboot-disable`, and `secureboot-enroll` actions using direct `Command` execution (no shell interpolation) and non-interactive stdin password piping for `mokutil --import` without logging secrets.
  - Added modular Secure Boot views (`crates/pastor-ui/src/views/secureboot/{mod.rs,sections.rs,dialogs.rs}`) covering non-UEFI/non-`x86_64`, not-installed (with one-click install), setup, active configuration, disable safety gating, and post-reboot MOK enrollment instructions.
  - Added Secure Boot navigation from both **Hardware & Drivers** and **System Tools** (`Maintenance & Recovery`), plus `pastor://secureboot` and `pastor://secure-boot` URI routes.
  - Added `parch-secureboot` as an optional dependency in `PKGBUILD` (`optdepends`).

### Changed
- **Search UX**:
  - Increased sidebar search debounce from 250ms to 650ms so search waits until you finish typing, and skipped automatic queries for single-character inputs (Enter still searches immediately).
  - Added an explicit error status page when a search request fails instead of leaving the loading spinner visible.

### Fixed
- **Lower Memory Usage**:
  - Added a centralized, size-bounded local icon decoder and texture cache (`create_pkg_icon` in `icons.rs`) decoding local images at most at 2x requested pixel size (capped at 256px) instead of full resolution across rows, Explore banners, and package details.
  - Released row/card child widgets immediately in `SignalListItemFactory::connect_unbind` for both list and grid views.
  - Dropped heavy transient `details` and `search` views from `content_stack` when navigating back to a top-level section.
  - Fixed `cleanup_stale_caches_in` to keep `alpm_catalog_v6.bin` and remove obsolete `alpm_catalog_v5.bin` files.
- **Startup & About Dialog**:
  - Moved Flatpak AppStream catalog loading/rebuilding off the main thread so stale caches never block cold start.
  - Replaced unsupported `<b>` tags in `AdwAboutDialog` release notes with valid AppStream markup.

---

## [0.5.1] - 2026-12-21

### Fixed
- **Rootless ALPM Update Detection**:
  - Automatically remove stale private `db.lck` and aborted `*.part` files inside `~/.cache/pastor/syncdb/`.
  - Seed/refresh the user `syncdb` from `/var/lib/pacman/sync/*.db` whenever the system database is newer.
  - Fall back to the system pacman database if the rootless `user_alpm` check returns empty.

---

## [0.5.0] - 2026-12-21

### Added
- **Native Hardware & Driver Manager (`pastor-drivers`)**:
  - Added an internal pure-Rust `pastor-drivers` crate with native `sysfs` PCI/USB hardware probing (no external `parchprobe` or `parch-dm-helper` binary required).
  - Detects GPU (NVIDIA generation + AMD/Intel), Network, Audio, and Bluetooth hardware, hybrid GPU setups, Secure Boot, kernel headers, and multilib status.
  - Integrated privileged `driver-job` actions directly into the unified `pastor-alpm` worker (single polkit policy) with live `TransactionBar` progress.
  - Added a modular `Hardware & Drivers` view (`crates/pastor-ui/src/views/drivers/`) with `ProbeReport` caching, Pango-safe labels, and theme-aware icon fallbacks.
- **System Tools Hub**:
  - Added `System Tools` view grouping Parch Doctor, Snapshots, Downgrade Tool, Deb Installer, AppImages, and Bulk Install to declutter the sidebar.
- **Desktop Integration & Packaging**:
  - Added `pastor://uninstall/<pkg>`, `pastor://remove/<pkg>`, `pastor://hardware`, and `pastor://drivers` URI routes plus a `Hardware & Drivers` desktop action.
  - Added `pastor.install` pacman hook script wired into `PKGBUILD` for desktop/MIME/icon cache updates and upgrade notices.

### Changed
- **Unified Libadwaita UI**:
  - Standardized `adw::Clamp(960)` across Explore, Updates, Package List, Parch Doctor, and Hardware views.
  - Removed the duplicate in-view `SearchEntry` inside `PackageListView` so only the single global sidebar search remains.
  - Cleaned up `styles.rs` (neutral source labels with subtle tints only for AUR and Updates, flat hero surface card, calmer row buttons).
  - Simplified `Parch Doctor` with a unified health summary row and removed the duplicate in-body title and banner.
  - Staggered `Explore` category loading using `glib::timeout_future`.
  - Removed the non-functional AUR sandbox toggle from the UI and backend API.
  - Changed the default automatic update check interval to every 3 days (configurable in Settings).
- **Translations**:
  - Added Persian (`fa`) and Arabic (`ar`) translations for the new Hardware, System Tools, Parch Doctor, and update interval strings.

### Fixed
- **Search Memory & Performance**:
  - Capped AUR search results (50) and switched to batched installed-version lookup using a single `alpm` handle.
  - Scored lightweight candidates before constructing `Package` structs and truncating to 100 in both ALPM and Flatpak backends.
  - Eliminated duplicate full `AlpmAppMetadata` copies in `AlpmCatalog` (`by_id` now maps aliases to canonical keys, cache bumped to `v6`).
  - Added real background search cancellation (`AbortHandle`), switched default search to deduplicated `store.search`, avoided redundant cloning in `PackageListView::apply()`, and attached the selection model only to the active view (`list` or `grid`).
- **ALPM, Flatpak, AUR & Update Checker**:
  - Stopped `get_installed()` from triggering network repo syncs.
  - Created the missing `sync/` directory in user-writable `syncdb` for rootless ALPM update checks and logged errors instead of ignoring them.
  - Used `alpm::vercmp` instead of string inequality for `UpdateAvailable` detection.
  - Fixed potential re-entrant `RwLock` deadlock in `FlatpakBackend::build_package`.
  - Cached Flathub `curated_picks()` for 6 hours with a proxy-aware `ureq::Agent`.
  - Added proxy support and a 10 MiB limit to screenshot downloads.
  - Moved blocking `git` and `makepkg --printsrcinfo` calls in `pastor-aur` onto `spawn_blocking`.
  - Handled broadcast `Lagged`/`Closed` in `update_checker.rs` to prevent busy loops.
  - Disabled the misleading `Remove All Orphans` button in `Parch Doctor` (previously called `refresh_databases()`).
  - Fixed `icon_map` key collisions in `pastor-store`.
  - Fixed Pango markup escaping for `&` in Hardware titles and missing Bluetooth icon fallback.
  - Added AMD vendor ID `1022` recognition in `pastor-drivers`.
- **AppImage Detection & Uninstall**:
  - Tightened AppImage detection so non-AppImage tools inside `~/Applications` (such as Android Studio) are not misclassified.
  - Cleaned up all orphaned/secondary `.desktop` files pointing to the removed AppImage binary or install directory.

---

## [0.4.1] - 2026-12-08

### Added
- **Bulk Install & TuxMate Integration**:
  - Added `Bulk Install` view with multi-package resolution across Official Repositories, Flatpak, and AUR, `Store::install_batch` for single-transaction repo installs, `pastor://bulk-install` URI routing, and TuxMate JSON preset import.
- **Live Search in Installed Software**:
  - Added a real-time filter bar in `Installed Software` to quickly find and uninstall installed packages.

### Fixed
- **Packaging**:
  - Disabled `makepkg` LTO (`options=('!lto')`) in `PKGBUILD` to prevent `ring` C object linker errors on Arch Linux.

---

## [0.4.0] - 2026-11-19

### Added
- **Parch Doctor Health Suite**:
  - Pacman database lock detector with running process diagnostics and safe unlock action.
  - Pacnew configuration file scanner with colorful side-by-side and mobile-friendly diff viewer highlighting additions and deletions.
  - Pacman package cache manager calculating disk reclamation and cleaning obsolete cached archives.
- **Smart Debian (`.deb`) Package Installer & Converter**:
  - Native Rust `.deb` to Arch `.pkg.tar.zst` converter with merged-`/usr` path normalization, `.PKGINFO`/`.MTREE` generation, and live ALPM dependency mapping.
  - Smart alternative discovery that automatically checks Official Repositories, Flatpak, and AUR before converting and recommends native/community packages when available.
  - File manager integration (`application/vnd.debian.binary-package`, `application/x-deb`), CLI file opening (`pastor app.deb`), and "Save as .pkg.tar.zst" export.
- **AppImage Manager & Desktop Integration**:
  - Inspect Type 1 (ISO) and Type 2 (SquashFS/DwarFS) `.AppImage` packages safely, extract `.desktop` metadata and icons, and check Official Repositories, Flatpak, and AUR for native alternatives.
  - Manage installed AppImages in `~/Applications` and `~/.local/share/applications` (including AppImages installed by `AppManager`): launch, update/replace, and uninstall.
  - Registered Parch Store as the default handler for `.deb` and `.AppImage` files.
- **Arabic Language Support**:
  - Full Arabic (`ar`) localization covering all 389 application strings.
  - Automatic right-to-left (RTL) layout mirroring and font handling for Arabic locales.
- **Complete Persian Translations**:
  - Updated Persian (`fa`) translations covering all Parch Doctor diagnostics, diff viewer, Snapper snapshots, and preferences.
- **Embedded Translation Fallback**:
  - Hardened runtime catalog resolution with built-in embedded gettext fallback preventing older system `.mo` files from overriding new feature translations.
- **Package List / Grid View Switcher**:
  - Toggle button in catalog headers allowing users to switch between card grid and compact list views.
- **Rich About Dialog**:
  - Upgraded Libadwaita About dialog with integrated release notes, credits, and direct links to Parch Apps Web, Wiki, Forum, and GitHub.
- **Architecture & CI/CD Support**:
  - Added `aarch64` architecture to `PKGBUILD`.
  - Added GitHub Actions release workflow building automated release tarballs for `x86_64` and `aarch64`.

### Fixed
- **Desktop Application Launcher**:
  - Fixed application launching failure where `gtk-launch` failed on applications with mismatched package names by discovering desktop file IDs.
- **Mobile Responsiveness & Layout Warnings**:
  - Eliminated `AdwOverlaySplitView exceeds AdwApplicationWindow width` layout warnings when resized below 407px.
  - Resolved `gtk-interface-color-scheme` deprecation warnings on modern GTK/Adwaita stacks.
  - Ensured consistent row spacing and card sizing across compact mobile and wide desktop viewports.
- **ALPM Backend Hardening**:
  - Improved error recovery when repository databases or lock files are in an unexpected state.

---

## [0.3.2] - 2026-11-18

### Added
- Link sharing popover with direct web URLs (`apps.parchlinux.com`), Flathub, AUR, and AppStream links.
- Embedded Persian gettext translation catalog fallback.

### Fixed
- Cache cleanup routine removing old and corrupt package caches.
- AppStream descriptions filtered to respect preferred user locales.

---

## [0.3.1] - 2026-11-10

### Added
- Dynamic translation compilation in `PKGBUILD` based on `po/LINGUAS`.
- RTL layout direction support for right-to-left languages.

---

## [0.3.0] - 2026-11-05

### Added
- Native ALPM dependency resolution for AUR builds.
- Transaction queuing for pacman and flatpak operations.
- Keyboard shortcuts cheat sheet dialog (`Ctrl+?`).
