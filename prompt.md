# Task: Integrate `parch-secureboot` into Pastor (Parch Store)

Add first-class, opt-in Secure Boot management to **Pastor (Parch Store)** by integrating the **`parch-secureboot`** CLI tool (located at `/usr/bin/parch-secureboot`, pacman package `parch-secureboot`).

Follow Pastor's existing architecture and UI patterns (specifically the `System Tools` hub, `pastor-alpm` privileged worker via `pkexec`, Libadwaita HIG styling, and i18n via `pastor_core::tr`).

---

## 1. Background: `parch-secureboot` Interface & Facts

`parch-secureboot` is a Bash CLI tool packaged as `parch-secureboot` (`x86_64` only, GPL-3.0-only) that configures shim-based Secure Boot for Parch Linux.

### Dependencies (from `PKGBUILD`)
- Required: `bash`, `coreutils`, `efibootmgr`, `findutils`, `gawk`, `gnupg`, `grep`, `mokutil`, `openssl`, `sbsigntools`, `sed`, `shim-signed-bin`, `systemd-ukify`, `util-linux`
- Optional backends:
  - `grub` (for `--bootloader grub`, modes `grub` or `uki`)
  - `refind` (for `--bootloader refind`, requires `--mode uki`)
- Alpm hook installed by the package: `/usr/share/libalpm/hooks/zzzz99-parch-secureboot.hook` (automatically runs `/usr/bin/parch-secureboot update --quiet` on kernel/bootloader/microcode/shim/ukify upgrades).

### CLI Subcommands
```text
parch-secureboot enable [--bootloader grub|refind] [--mode grub|uki] [ESP]
parch-secureboot update [--quiet]
parch-secureboot disable
parch-secureboot status
parch-secureboot enroll
```

### Important Behavior & Gotchas
1. **Interactive `mokutil --import` prompt:**
   - Both `parch-secureboot enable` (via `queue_enrollment`) and `parch-secureboot enroll` invoke `mokutil --import "$cert_der"`, which prompts twice for a one-time MOK enrollment password on stdin/TTY.
   - Because Pastor runs privileged operations through a non-interactive `pkexec` worker (`pastor --alpm-worker`), **you must handle this properly**:
     - Do **not** hang waiting for TTY input.
     - Collect a one-time enrollment password (with confirmation + minimum length check) inside a GTK/Libadwaita dialog (e.g. `AdwPasswordEntryRow`), pass it securely via stdin/pipe (or ask `parch-secureboot` to add a non-interactive `--password-stdin` / `--hash-file` flag) — **never** pass the password on the command line or write it to logs.
     - If modifying `parch-secureboot` is out of scope, document the exact UX fallback (e.g. running enrollment via `mokutil --import` using the same password input piped safely or a dedicated terminal/helper step).
2. **State & config paths:**
   - Config dir: `/etc/parch-secureboot` (legacy fallback: `/etc/parch-grub/secureboot`)
   - Files: `esp`, `mode`, `bootloader`, `mok.key`, `mok.crt`, `mok.der`, `grub-signing.fingerprint`, `gnupg/`
   - Boot staging (GRUB mode): `/boot/parch-grub-secureboot`
   - ESP directory: `<ESP>/EFI/ParchSecureBoot/{shimx64.efi,mmx64.efi,Parch-MOK.der,grubx64.efi}`
   - Firmware boot entry label: `Parch Linux Secure Boot`
3. **Platform & safety constraints enforced by `parch-secureboot`:**
   - Requires a booted UEFI system (`/sys/firmware/efi`).
   - Currently `x86_64` only (`uname -m == x86_64`).
   - `parch-secureboot status` can be run unprivileged to read firmware state (`mokutil --sb-state`), though `/etc/parch-secureboot` may not be readable without root (it prints: `Configuration directory /etc/parch-secureboot is not readable; re-run with sudo.`).
   - `refind` **requires** `--mode uki`.
   - `disable` **refuses** to run while firmware Secure Boot is still enabled (`SecureBoot enabled`).
   - `enable` automatically detects a mounted FAT ESP at `/efi`, `/boot/efi`, or `/boot` if `[ESP]` is omitted.
   - `enable` keeps existing firmware entries ahead of the Parch entry in `BootOrder` (safe opt-in).
   - `disable` removes EFI files and the firmware boot entry, while keeping signing keys in `/etc/parch-secureboot`.
4. **`status` output format (parse defensively):**
   ```text
   Secure Boot firmware state: SecureBoot disabled|enabled
   Parch Secure Boot ESP: <path|not configured>
   Parch Secure Boot bootloader: <grub|refind|not configured>
   Parch Secure Boot mode: <grub|uki|not configured>
   Parch MOK files: present in /etc/parch-secureboot|not created
   Parch MOK enrollment: enrolled|not detected
   GRUB file-signing key: present in /etc/parch-secureboot/gnupg
   ```

---

## 2. Where to Integrate in Pastor

Follow Pastor's existing workspace structure:

1. **Navigation & Entry Point**
   - Add a **Secure Boot** row under the `Maintenance & Recovery` group in `crates/pastor-ui/src/views/system_tools_view.rs` (alongside `Parch Doctor`, `Snapshots`, and `Downgrade Tool`).
   - Wire navigation in `crates/pastor-ui/src/window/mod.rs` and add an icon helper in `crates/pastor-ui/src/icons.rs` (e.g. `security-high-symbolic` / `security-medium-symbolic` / `security-low-symbolic` with safe fallbacks).
   - Optionally add a URI route `pastor://secureboot` in `crates/pastor-ui/src/uri_handler.rs` (matching `pastor://hardware`).

2. **Core Model / Backend Layer**
   - Create a small status/action model (either in `crates/pastor-core/src/secureboot.rs` or a focused module in `pastor-ui` if keeping core minimal — prefer `pastor-core` if you want unit-testable parsing without GTK).
   - Parse `parch-secureboot status` output into a typed struct:
     - `installed: bool` (`/usr/bin/parch-secureboot` exists and is executable)
     - `is_uefi: bool` (`/sys/firmware/efi` exists)
     - `is_x86_64: bool`
     - `firmware_state: FirmwareState` (`Enabled`, `Disabled`, `Unknown`)
     - `needs_root_for_config: bool`
     - `esp: Option<String>`
     - `bootloader: Option<Bootloader>` (`Grub`, `Refind`)
     - `mode: Option<SecureBootMode>` (`Grub`, `Uki`)
     - `mok_present: bool`
     - `mok_enrolled: Option<bool>`
     - `grub_gpg_key_present: bool`
   - Never crash or block startup if `parch-secureboot` is not installed; detect it lazily when opening the Secure Boot view.

3. **Privileged Worker Integration (`pastor-alpm`)**
   - Extend the existing unified `--alpm-worker` in `crates/pastor-alpm/src/worker.rs` (or a sibling handler invoked via `run_privileged` in `crates/pastor-alpm/src/backend/privileged.rs`) with explicit, allow-listed actions rather than arbitrary shell strings:
     - `secureboot-status` (runs `/usr/bin/parch-secureboot status` as root so `/etc/parch-secureboot` is readable, emits JSON/text result)
     - `secureboot-enable` (validates `bootloader` in `["grub", "refind"]`, `mode` in `["grub", "uki"]`, enforces `refind => uki`, optional validated ESP mount path)
     - `secureboot-update` (runs `/usr/bin/parch-secureboot update`)
     - `secureboot-disable` (runs `/usr/bin/parch-secureboot disable`)
     - `secureboot-enroll` (queues MOK enrollment safely without TTY hang)
   - Stream stdout/stderr progress lines back as `WorkerEvent`s so Pastor's existing `TransactionBar` / progress log displays live feedback.
   - Validate all arguments strictly before spawning `/usr/bin/parch-secureboot` (no shell interpolation, use `std::process::Command::new("/usr/bin/parch-secureboot").arg(...)`).
   - Remember: when Pastor runs transactions, `parch-secureboot`'s own alpm hook (`/usr/share/libalpm/hooks/zzzz99-parch-secureboot.hook`) will run automatically because `worker.rs` adds `/usr/share/libalpm/hooks` to `libalpm`.

4. **UI View (`crates/pastor-ui/src/views/secureboot_view.rs`)**
   Build a clean Libadwaita page (`adw::Clamp` + `adw::PreferencesGroup`s) covering all states:
   - **Not UEFI / non-`x86_64`:** Show an `adw::StatusPage` explaining that Secure Boot setup requires a booted `x86_64` UEFI system.
   - **`parch-secureboot` not installed:** Show an `adw::StatusPage` with an **Install `parch-secureboot`** button that installs the package using Pastor's existing `Store::install` flow (and refreshes the view once completed).
   - **Ready / Not Configured:**
     - Status banner showing firmware Secure Boot state (`Enabled` / `Disabled`).
     - Bootloader selector (`GRUB` / `rEFInd`).
     - Mode selector (`Standard GRUB` / `UKI`). Automatically force and lock `UKI` when `rEFInd` is selected, with a clear subtitle explaining why.
     - Optional ESP mount path override (auto-detected by default: `/efi`, `/boot/efi`, or `/boot`).
     - Clear warning/checklist before enabling (explaining that the user must enroll the MOK at next reboot via `Parch Linux Secure Boot` in the firmware one-time boot menu before turning on Secure Boot in BIOS/UEFI).
     - **Enable Secure Boot** button (styled as `suggested-action`).
   - **Configured / Active:**
     - Status rows: Firmware state, Bootloader, Mode, ESP, MOK file status, MOK enrollment status.
     - Actions:
       - **Enroll MOK** (shown when MOK is present but not enrolled).
       - **Rebuild & Re-sign Boot Files** (`update`).
       - **Disable Secure Boot** (`destructive-action`, with confirmation dialog). Disabled or showing an explanatory banner if firmware Secure Boot is currently `enabled` (user must disable it in firmware first).
       - **Refresh Status** button (unprivileged check first, with a button to inspect full root status if `/etc/parch-secureboot` is unreadable).
   - **Post-Enable / Post-Enroll Instructions:**
     - Show clear step-by-step reboot instructions:
       1. Reboot and open the firmware one-time boot menu.
       2. Select **"Parch Linux Secure Boot"**.
       3. Confirm the MOK enrollment in MokManager using the one-time password.
       4. Enable Secure Boot in firmware settings and boot that entry again.

5. **Internationalization & Error Handling**
   - Wrap all user-facing strings with `pastor_core::tr(...)` and ensure markup-escaped titles/descriptions where Pango markup is accepted (avoid raw unescaped `&` in GTK markup).
   - Surface exact stderr error messages from `parch-secureboot` inside an `adw::AlertDialog` or inline error banner (e.g., ESP too small, missing `refind`/`ukify`, Secure Boot still enabled on disable).

---

## 3. Non-Goals / Constraints
- Do **not** auto-enable Secure Boot or change firmware `BootOrder`.
- Do **not** delete `/etc/parch-secureboot` signing keys automatically on disable.
- Do **not** run `parch-secureboot` through `bash -c` or any shell string concatenation.
- Do **not** hard-depend on `parch-secureboot` in Pastor's `PKGBUILD` (`depends`); treat it as an optional feature / `optdepends` entry.
- Do **not** leak the MOK enrollment password in CLI args, environment logs, or `tracing` output.

---

## 4. Verification / Acceptance Criteria
- [ ] Unit tests for parsing all `parch-secureboot status` output variants (unconfigured, root-required, GRUB+grub, GRUB+uki, rEFInd+uki, MOK enrolled vs not detected, firmware enabled vs disabled).
- [ ] Unit tests for argument validation (rejecting `refind` + `grub`, unknown bootloaders/modes, invalid ESP paths).
- [ ] UI cleanly handles missing `parch-secureboot`, non-UEFI systems, and `Disable` blocked when firmware Secure Boot is enabled.
- [ ] No TTY hang during `enable` or `enroll` (`mokutil --import` password prompt handled cleanly).
- [ ] `cargo test --workspace -- --test-threads=1` and `cargo build --release -p pastor-ui` pass without new warnings.
