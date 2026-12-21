use alpm::{
    AnyDownloadEvent, AnyEvent, AnyQuestion, DownloadEvent, DownloadResult, LogLevel, Progress,
    TransFlag,
};
use alpm_utils::DbListExt;
use pastor_core::{TransactionEvent, TransactionStep};
use serde::{Deserialize, Serialize};
use std::io::Write;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerEvent {
    pub step: String,
    pub progress_fraction: f32,
    pub log_message: String,
}

impl WorkerEvent {
    pub fn emit(&self) {
        if let Ok(json) = serde_json::to_string(self) {
            let mut stdout = std::io::stdout();
            let _ = writeln!(stdout, "{}", json);
            let _ = stdout.flush();
        }
    }

    pub fn to_transaction_event(&self) -> TransactionEvent {
        let step = match self.step.as_str() {
            "SyncingDatabase" => TransactionStep::SyncingDatabase,
            "CheckingDependencies" => TransactionStep::CheckingDependencies,
            "Completed" => TransactionStep::Completed,
            "Cancelled" => TransactionStep::Cancelled,
            "Downloading" => TransactionStep::Downloading {
                current_bytes: 0,
                total_bytes: 0,
                speed_bps: 0,
            },
            _ => TransactionStep::ApplyingChanges {
                package: self.log_message.clone(),
                index: 1,
                total: 1,
            },
        };
        TransactionEvent {
            step,
            progress_fraction: self.progress_fraction,
            log_message: self.log_message.clone(),
        }
    }
}

fn create_alpm() -> Result<alpm::Alpm, Box<dyn std::error::Error>> {
    let pacman = pacmanconf::Config::new()?;
    let mut handle = alpm_utils::alpm_with_conf(&pacman)?;
    for pkg in &pacman.ignore_pkg {
        let _ = handle.add_ignorepkg(pkg.as_str());
    }
    for group in &pacman.ignore_group {
        let _ = handle.add_ignoregroup(group.as_str());
    }

    // The pacmanconf crate only knows the /etc/pacman.d/hooks default; real
    // pacman also ALWAYS scans the system hook directory. Without it, libalpm
    // runs transactions with no file-triggered hooks at all, so hooks like
    // update-desktop-database / update-mime-database never fire and in-app
    // self-updates leave stale MIME caches (breaking xdg-open pastor:// links).
    const SYSTEM_HOOK_DIR: &str = "/usr/share/libalpm/hooks";
    if !handle
        .hookdirs()
        .iter()
        .any(|d| d.trim_end_matches('/') == SYSTEM_HOOK_DIR)
    {
        handle.add_hookdir(SYSTEM_HOOK_DIR)?;
    }

    let parallel = pastor_core::package::ModuleConfig::load().parallel_downloads;
    if parallel > 0 {
        handle.set_parallel_downloads(parallel);
    }

    Ok(handle)
}

fn format_prepare_error(err: alpm::PrepareError) -> String {
    let base = err.error().to_string();
    let mut lines = vec![format!("Transaction prepare failed: {base}")];
    match err.data() {
        Some(alpm::PrepareData::UnsatisfiedDeps(deps)) => {
            for d in deps {
                let causing = d.causing_pkg().unwrap_or("unknown");
                lines.push(format!(
                    "• '{}' requires '{}' (blocked by '{}')",
                    d.target(),
                    d.depend(),
                    causing
                ));
            }
            lines.push(
                "Hint: wait for repository rebuilds, refresh mirrors, or temporarily hold the conflicting package in /etc/pacman.conf (IgnorePkg)."
                    .to_string(),
            );
        }
        Some(alpm::PrepareData::ConflictingDeps(conflicts)) => {
            for c in conflicts {
                lines.push(format!(
                    "• Conflict between '{}' and '{}' (reason: {})",
                    c.package1().name(),
                    c.package2().name(),
                    c.reason()
                ));
            }
            lines.push(
                "Hint: review conflicting packages before removing or replacing one of them."
                    .to_string(),
            );
        }
        Some(alpm::PrepareData::PkgInvalidArch(pkgs)) => {
            for p in pkgs {
                lines.push(format!("• Invalid architecture for package '{}'", p.name()));
            }
        }
        None => {}
    }
    lines.join("\n")
}

fn prepare_tx(alpm: &mut alpm::Alpm) -> Result<(), String> {
    alpm.trans_prepare().map_err(format_prepare_error)
}

fn setup_callbacks(alpm: &mut alpm::Alpm) {
    use std::time::{Duration, Instant};

    alpm.set_log_cb((), |level: LogLevel, msg: &str, _| {
        let trimmed = msg.trim();
        if trimmed.is_empty() {
            return;
        }
        if matches!(level, LogLevel::WARNING | LogLevel::ERROR)
            || trimmed.contains("is newer than")
            || trimmed.contains("ignoring package upgrade")
            || trimmed.contains("breaks dependency")
        {
            WorkerEvent {
                step: "ApplyingChanges".to_string(),
                progress_fraction: 0.05,
                log_message: trimmed.to_string(),
            }
            .emit();
        } else {
            tracing::debug!("alpm: {}", trimmed);
        }
    });

    alpm.set_dl_cb(
        Instant::now(),
        |filename: &str, event: AnyDownloadEvent, last_time: &mut Instant| match event.event() {
            DownloadEvent::Init(_) => {
                WorkerEvent {
                    step: "Downloading".to_string(),
                    progress_fraction: 0.1,
                    log_message: format!("Downloading {}...", filename),
                }
                .emit();
            }
            DownloadEvent::Progress(p) => {
                let now = Instant::now();
                if now.duration_since(*last_time) < Duration::from_millis(150) {
                    return;
                }
                *last_time = now;

                let frac = (p.downloaded as f32 / p.total.max(1) as f32).min(0.99);
                WorkerEvent {
                    step: "Downloading".to_string(),
                    progress_fraction: frac,
                    log_message: format!(
                        "Downloading {}: {} / {}",
                        filename,
                        pastor_core::format_size(p.downloaded as u64),
                        pastor_core::format_size(p.total as u64)
                    ),
                }
                .emit();
            }
            DownloadEvent::Completed(c) if c.result == DownloadResult::Success => {
                WorkerEvent {
                    step: "Downloading".to_string(),
                    progress_fraction: 1.0,
                    log_message: format!("Downloaded {}", filename),
                }
                .emit();
            }
            _ => {}
        },
    );

    alpm.set_progress_cb(
        Instant::now(),
        |prog: Progress,
         pkgname: &str,
         percent: i32,
         howmany: usize,
         current: usize,
         last_time: &mut Instant| {
            let now = Instant::now();
            if percent < 100 && now.duration_since(*last_time) < Duration::from_millis(100) {
                return;
            }
            *last_time = now;

            let frac = (percent as f32 / 100.0).min(0.99);
            let step_name = match prog {
                Progress::AddStart | Progress::UpgradeStart => "Installing",
                Progress::DowngradeStart => "Downgrading",
                Progress::ReinstallStart => "Reinstalling",
                Progress::RemoveStart => "Removing",
                Progress::ConflictsStart => "Checking conflicts",
                Progress::DiskspaceStart => "Checking disk space",
                Progress::IntegrityStart => "Checking integrity",
                Progress::LoadStart => "Loading packages",
                Progress::KeyringStart => "Checking keyring",
            };
            WorkerEvent {
                step: "ApplyingChanges".to_string(),
                progress_fraction: frac,
                log_message: format!(
                    "{}: {} ({}%, {}/{})",
                    step_name, pkgname, percent, current, howmany
                ),
            }
            .emit();
        },
    );

    alpm.set_event_cb((), |_event: AnyEvent, _| {});

    alpm.set_question_cb((), |question: AnyQuestion, _| match question.question() {
        alpm::Question::SelectProvider(mut q) => {
            q.set_index(0);
        }
        alpm::Question::InstallIgnorepkg(mut q) => {
            q.set_install(true);
        }
        alpm::Question::Replace(q) => {
            q.set_replace(true);
        }
        alpm::Question::Conflict(mut q) => {
            q.set_remove(true);
        }
        alpm::Question::RemovePkgs(mut q) => {
            q.set_skip(false);
        }
        _ => {}
    });
}

fn find_sync_pkg<'a>(alpm: &'a alpm::Alpm, target: &str) -> Result<&'a alpm::Package, String> {
    if let Some((repo, name)) = target.split_once('/') {
        for db in alpm.syncdbs() {
            if db.name() == repo
                && let Ok(pkg) = db.pkg(name)
            {
                return Ok(pkg);
            }
        }
    }
    if let Ok(pkg) = alpm.syncdbs().pkg(target) {
        return Ok(pkg);
    }
    if let Some(pkg) = alpm.syncdbs().find_satisfier(target) {
        return Ok(pkg);
    }
    let base_name = target
        .split(['>', '<', '=', ':'])
        .next()
        .unwrap_or(target)
        .trim();
    if let Ok(pkg) = alpm.syncdbs().pkg(base_name) {
        return Ok(pkg);
    }
    if let Some(pkg) = alpm.syncdbs().find_satisfier(base_name) {
        return Ok(pkg);
    }
    Err(format!("Package '{target}' not found in sync databases"))
}

fn ensure_syncdbs(alpm: &mut alpm::Alpm) -> Result<(), Box<dyn std::error::Error>> {
    let empty = alpm.syncdbs().is_empty() || alpm.syncdbs().iter().all(|db| db.pkgs().is_empty());
    if empty {
        WorkerEvent {
            step: "SyncingDatabase".to_string(),
            progress_fraction: 0.1,
            log_message: "Initializing package databases (force refresh -Syy)...".to_string(),
        }
        .emit();

        alpm.syncdbs_mut().update(true)?;

        WorkerEvent {
            step: "SyncingDatabase".to_string(),
            progress_fraction: 1.0,
            log_message: "Package databases successfully synchronized".to_string(),
        }
        .emit();
    }
    Ok(())
}

pub fn run_worker(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    if args.is_empty() {
        return Err("No worker action specified".into());
    }

    let action = args[0].as_str();
    let mut alpm = create_alpm()?;
    setup_callbacks(&mut alpm);

    match action {
        "refresh" => {
            WorkerEvent {
                step: "SyncingDatabase".to_string(),
                progress_fraction: 0.1,
                log_message: "Synchronizing remote package databases (force refresh -Syy)..."
                    .to_string(),
            }
            .emit();

            alpm.syncdbs_mut().update(true)?;

            WorkerEvent {
                step: "Completed".to_string(),
                progress_fraction: 1.0,
                log_message: "Remote databases successfully updated".to_string(),
            }
            .emit();
        }
        "install" => {
            let targets = &args[1..];
            if targets.is_empty() {
                return Err("No package targets provided for installation".into());
            }

            ensure_syncdbs(&mut alpm)?;

            let has_missing = targets.iter().any(|t| find_sync_pkg(&alpm, t).is_err());
            if has_missing {
                WorkerEvent {
                    step: "SyncingDatabase".to_string(),
                    progress_fraction: 0.1,
                    log_message: "Target package(s) not found in local cache. Synchronizing remote databases...".to_string(),
                }
                .emit();
                let _ = alpm.syncdbs_mut().update(true);
            }

            WorkerEvent {
                step: "CheckingDependencies".to_string(),
                progress_fraction: 0.1,
                log_message: format!(
                    "Initializing native ALPM transaction for {} package(s)...",
                    targets.len()
                ),
            }
            .emit();

            alpm.trans_init(TransFlag::NONE)?;

            let run_res: Result<(), String> = (|| {
                for t in targets {
                    let pkg = find_sync_pkg(&alpm, t)?;
                    alpm.trans_add_pkg(pkg).map_err(|e| e.to_string())?;
                }

                prepare_tx(&mut alpm)?;
                alpm.trans_commit().map_err(|e| e.to_string())?;
                Ok(())
            })();

            let _ = alpm.trans_release();
            if let Err(e) = run_res {
                return Err(e.into());
            }

            WorkerEvent {
                step: "Completed".to_string(),
                progress_fraction: 1.0,
                log_message: format!("Successfully installed {} package(s)", targets.len()),
            }
            .emit();
        }
        "install-deps" => {
            // Same as "install" but marks every target with a dependency install
            // reason (ALPM_TRANS_FLAG_ALLDEPS) so AUR build dependencies stay
            // queryable via `pacman -Qdt` and are autoremovable.
            let targets = &args[1..];
            if targets.is_empty() {
                return Err("No package targets provided for dependency installation".into());
            }

            ensure_syncdbs(&mut alpm)?;

            let has_missing = targets.iter().any(|t| find_sync_pkg(&alpm, t).is_err());
            if has_missing {
                WorkerEvent {
                    step: "SyncingDatabase".to_string(),
                    progress_fraction: 0.1,
                    log_message: "Dependency package(s) not found in local cache. Synchronizing remote databases...".to_string(),
                }
                .emit();
                let _ = alpm.syncdbs_mut().update(true);
            }

            WorkerEvent {
                step: "CheckingDependencies".to_string(),
                progress_fraction: 0.1,
                log_message: format!(
                    "Installing {} dependency/dependencies with ALPM (as-deps)...",
                    targets.len()
                ),
            }
            .emit();

            alpm.trans_init(TransFlag::ALL_DEPS)?;

            let run_res: Result<(), String> = (|| {
                for t in targets {
                    let pkg = find_sync_pkg(&alpm, t)?;
                    alpm.trans_add_pkg(pkg).map_err(|e| e.to_string())?;
                }

                prepare_tx(&mut alpm)?;
                alpm.trans_commit().map_err(|e| e.to_string())?;
                Ok(())
            })();

            let _ = alpm.trans_release();
            if let Err(e) = run_res {
                return Err(e.into());
            }

            WorkerEvent {
                step: "Completed".to_string(),
                progress_fraction: 1.0,
                log_message: format!(
                    "Successfully installed {} dependency/dependencies",
                    targets.len()
                ),
            }
            .emit();
        }
        "upgrade" => {
            ensure_syncdbs(&mut alpm)?;

            WorkerEvent {
                step: "CheckingDependencies".to_string(),
                progress_fraction: 0.1,
                log_message: "Preparing native system upgrade transaction...".to_string(),
            }
            .emit();

            alpm.trans_init(TransFlag::NONE)?;

            let run_res: Result<(), String> = (|| {
                alpm.sync_sysupgrade(false).map_err(|e| e.to_string())?;
                if alpm.trans_add().is_empty() {
                    return Ok(());
                }
                prepare_tx(&mut alpm)?;
                alpm.trans_commit().map_err(|e| e.to_string())?;
                Ok(())
            })();

            let _ = alpm.trans_release();
            if let Err(e) = run_res {
                return Err(e.into());
            }

            WorkerEvent {
                step: "Completed".to_string(),
                progress_fraction: 1.0,
                log_message: "System upgrade successfully completed".to_string(),
            }
            .emit();
        }
        "remove" => {
            let targets = &args[1..];
            if targets.is_empty() {
                return Err("No package targets provided for removal".into());
            }

            WorkerEvent {
                step: "ApplyingChanges".to_string(),
                progress_fraction: 0.1,
                log_message: format!("Preparing removal for {} package(s)...", targets.len()),
            }
            .emit();

            alpm.trans_init(TransFlag::NONE)?;

            let run_res: Result<(), String> = (|| {
                for t in targets {
                    let pkg = alpm.localdb().pkg(t.as_str()).map_err(|e| e.to_string())?;
                    alpm.trans_remove_pkg(pkg).map_err(|e| e.to_string())?;
                }

                prepare_tx(&mut alpm)?;
                alpm.trans_commit().map_err(|e| e.to_string())?;
                Ok(())
            })();

            let _ = alpm.trans_release();
            if let Err(e) = run_res {
                return Err(e.into());
            }

            WorkerEvent {
                step: "Completed".to_string(),
                progress_fraction: 1.0,
                log_message: format!("Successfully removed {} package(s)", targets.len()),
            }
            .emit();
        }
        "install-file" | "downgrade" => {
            let targets = &args[1..];
            if targets.is_empty() {
                return Err("No package target file provided".into());
            }
            let pkg_path = &targets[0];
            let is_install = action == "install-file";
            let op_desc = if is_install {
                "Installing package"
            } else {
                "Preparing downgrade"
            };
            WorkerEvent {
                step: "ApplyingChanges".to_string(),
                progress_fraction: 0.1,
                log_message: format!("{} from {}...", op_desc, pkg_path),
            }
            .emit();

            alpm.trans_init(TransFlag::NONE)?;

            let run_res: Result<(), String> = (|| {
                let p = std::path::Path::new(pkg_path);
                if !p.is_file() {
                    return Err(format!(
                        "Package file does not exist or is not a regular file: {}",
                        pkg_path
                    ));
                }
                let path_bytes = pkg_path.as_bytes();
                // SEC-002 & AUR-FIX: Pass full = true so ALPM reads all filelists and install scripts;
                // use PACKAGE_OPTIONAL so packages with signatures are verified while locally built packages succeed.
                let loaded_pkg = alpm
                    .pkg_load(path_bytes, true, alpm::SigLevel::PACKAGE_OPTIONAL)
                    .map_err(|e| e.to_string())?;
                alpm.trans_add_pkg(loaded_pkg).map_err(|e| e.to_string())?;
                prepare_tx(&mut alpm)?;
                alpm.trans_commit().map_err(|e| e.to_string())?;
                Ok(())
            })();

            let _ = alpm.trans_release();
            if let Err(e) = run_res {
                return Err(e.into());
            }

            WorkerEvent {
                step: "Completed".to_string(),
                progress_fraction: 1.0,
                log_message: if is_install {
                    "Package successfully installed".to_string()
                } else {
                    "Downgrade successfully completed".to_string()
                },
            }
            .emit();
        }
        "driver-job" => {
            let Some(json_payload) = args.get(1) else {
                return Err("No driver job JSON payload provided".into());
            };
            let job: pastor_drivers::DriverJob = serde_json::from_str(json_payload)?;
            WorkerEvent {
                step: "ApplyingChanges".to_string(),
                progress_fraction: 0.05,
                log_message: format!("Starting: {}", job.description),
            }
            .emit();

            let total = job.actions.len().max(1);
            for (idx, act) in job.actions.into_iter().enumerate() {
                let frac = ((idx as f32) / (total as f32)).max(0.1).min(0.95);
                match act {
                    pastor_drivers::DriverAction::InstallPackages { packages } => {
                        if packages.is_empty() {
                            continue;
                        }
                        WorkerEvent {
                            step: "ApplyingChanges".to_string(),
                            progress_fraction: frac,
                            log_message: format!("Installing packages: {}", packages.join(", ")),
                        }
                        .emit();
                        alpm.trans_init(TransFlag::NONE)?;
                        let res: Result<(), String> = (|| {
                            for name in &packages {
                                let pkg = alpm.syncdbs().pkg(name.as_str()).map_err(|e| e.to_string())?;
                                alpm.trans_add_pkg(pkg).map_err(|e| e.to_string())?;
                            }
                            prepare_tx(&mut alpm)?;
                            alpm.trans_commit().map_err(|e| e.to_string())?;
                            Ok(())
                        })();
                        let _ = alpm.trans_release();
                        res?;
                    }
                    pastor_drivers::DriverAction::RemovePackages { packages } => {
                        if packages.is_empty() {
                            continue;
                        }
                        WorkerEvent {
                            step: "ApplyingChanges".to_string(),
                            progress_fraction: frac,
                            log_message: format!("Removing packages: {}", packages.join(", ")),
                        }
                        .emit();
                        alpm.trans_init(TransFlag::NONE)?;
                        let res: Result<(), String> = (|| {
                            for name in &packages {
                                if let Ok(pkg) = alpm.localdb().pkg(name.as_str()) {
                                    alpm.trans_remove_pkg(pkg).map_err(|e| e.to_string())?;
                                }
                            }
                            prepare_tx(&mut alpm)?;
                            alpm.trans_commit().map_err(|e| e.to_string())?;
                            Ok(())
                        })();
                        let _ = alpm.trans_release();
                        res?;
                    }
                    pastor_drivers::DriverAction::EnsureMkinitcpioModules { modules } => {
                        for m in &modules {
                            if !pastor_drivers::is_valid_module_name(m) {
                                return Err(format!("Invalid kernel module name: {m}").into());
                            }
                        }
                        let path = "/etc/mkinitcpio.conf";
                        let existing = std::fs::read_to_string(path).unwrap_or_default();
                        let updated = pastor_drivers::insert_mkinitcpio_modules(&existing, &modules);
                        if updated != existing {
                            std::fs::write(path, updated)?;
                            WorkerEvent {
                                step: "ApplyingChanges".to_string(),
                                progress_fraction: frac,
                                log_message: format!("Updated {path} MODULES with {}", modules.join(" ")),
                            }
                            .emit();
                        }
                    }
                    pastor_drivers::DriverAction::MkinitcpioAll => {
                        WorkerEvent {
                            step: "ApplyingChanges".to_string(),
                            progress_fraction: frac,
                            log_message: "Rebuilding initramfs (mkinitcpio -P)...".to_string(),
                        }
                        .emit();
                        let status = std::process::Command::new("mkinitcpio").arg("-P").status()?;
                        if !status.success() {
                            return Err("mkinitcpio -P failed".into());
                        }
                    }
                    pastor_drivers::DriverAction::WriteModprobeConf { path, content } => {
                        if !pastor_drivers::is_allowed_modprobe_path(&path) {
                            return Err(format!("Disallowed modprobe path: {path}").into());
                        }
                        if let Some(parent) = std::path::Path::new(&path).parent() {
                            std::fs::create_dir_all(parent)?;
                        }
                        std::fs::write(&path, content)?;
                        WorkerEvent {
                            step: "ApplyingChanges".to_string(),
                            progress_fraction: frac,
                            log_message: format!("Wrote {path}"),
                        }
                        .emit();
                    }
                    pastor_drivers::DriverAction::RemoveModprobeConf { path } => {
                        if !pastor_drivers::is_allowed_modprobe_path(&path) {
                            return Err(format!("Disallowed modprobe path: {path}").into());
                        }
                        if std::path::Path::new(&path).exists() {
                            std::fs::remove_file(&path)?;
                            WorkerEvent {
                                step: "ApplyingChanges".to_string(),
                                progress_fraction: frac,
                                log_message: format!("Removed {path}"),
                            }
                            .emit();
                        }
                    }
                    pastor_drivers::DriverAction::BlacklistModule { module } => {
                        if !pastor_drivers::is_valid_module_name(&module) {
                            return Err(format!("Invalid kernel module name: {module}").into());
                        }
                        let path = "/etc/modprobe.d/pastor-driver-blacklist.conf";
                        let existing = std::fs::read_to_string(path).unwrap_or_default();
                        let target = format!("blacklist {module}");
                        if !existing.lines().any(|l| l.trim() == target) {
                            let mut lines: Vec<&str> = existing.lines().collect();
                            lines.push(&target);
                            std::fs::write(path, lines.join("\n") + "\n")?;
                        }
                        let _ = std::process::Command::new("modprobe").args(["-r", &module]).status();
                    }
                    pastor_drivers::DriverAction::UnblacklistModule { module } => {
                        if !pastor_drivers::is_valid_module_name(&module) {
                            return Err(format!("Invalid kernel module name: {module}").into());
                        }
                        let path = "/etc/modprobe.d/pastor-driver-blacklist.conf";
                        if let Ok(existing) = std::fs::read_to_string(path) {
                            let target = format!("blacklist {module}");
                            let kept: Vec<&str> =
                                existing.lines().filter(|l| l.trim() != target).collect();
                            let new_content = if kept.is_empty() {
                                String::new()
                            } else {
                                kept.join("\n") + "\n"
                            };
                            std::fs::write(path, new_content)?;
                        }
                        let _ = std::process::Command::new("modprobe").arg(&module).status();
                    }
                    pastor_drivers::DriverAction::SystemdEnableNow { unit } => {
                        let _ = std::process::Command::new("systemctl")
                            .args(["enable", "--now", &unit])
                            .status();
                        WorkerEvent {
                            step: "ApplyingChanges".to_string(),
                            progress_fraction: frac,
                            log_message: format!("Enabled {unit}"),
                        }
                        .emit();
                    }
                    pastor_drivers::DriverAction::SystemdDisableNow { unit } => {
                        let _ = std::process::Command::new("systemctl")
                            .args(["disable", "--now", &unit])
                            .status();
                        WorkerEvent {
                            step: "ApplyingChanges".to_string(),
                            progress_fraction: frac,
                            log_message: format!("Disabled {unit}"),
                        }
                        .emit();
                    }
                }
            }

            WorkerEvent {
                step: "Completed".to_string(),
                progress_fraction: 1.0,
                log_message: "Driver operation completed successfully".to_string(),
            }
            .emit();
        }
        other => {
            return Err(format!("Unknown worker action: {other}").into());
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn system_hook_dir_is_configured() {
        let alpm = super::create_alpm().expect("worker alpm handle should initialize");
        let dirs: Vec<String> = alpm.hookdirs().iter().map(|d| d.to_string()).collect();
        let norm = |d: &String| d.trim_end_matches('/').to_string();
        assert!(
            dirs.iter().any(|d| norm(d) == "/usr/share/libalpm/hooks"),
            "system hook dir must be registered so alpm file-triggered hooks run; got {dirs:?}"
        );
        assert!(
            dirs.iter().any(|d| norm(d) == "/etc/pacman.d/hooks"),
            "pacman.d hooks dir must remain registered; got {dirs:?}"
        );
    }
}
