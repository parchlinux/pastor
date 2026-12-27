use alpm::TransFlag;
use alpm_utils::DbListExt;
use pastor_core::{
    error::PastorError,
    transaction::{TransactionEvent, TransactionStep},
};
use tokio::sync::mpsc::Sender;

pub fn get_user_syncdb_path(
    pacman: &pacmanconf::Config,
) -> Result<std::path::PathBuf, PastorError> {
    let cache_dir = pastor_core::pastor_cache_dir().join("syncdb");
    let sync_dir = cache_dir.join("sync");
    std::fs::create_dir_all(&sync_dir).map_err(|e| PastorError::BackendError {
        backend: "alpm".into(),
        message: format!("Failed to create user syncdb directory {}: {e}", sync_dir.display()),
    })?;

    // Clean stale private lock file and aborted 0-byte .part downloads left in our user cache.
    let user_lock = cache_dir.join("db.lck");
    if user_lock.exists() {
        let _ = std::fs::remove_file(&user_lock);
    }
    if let Ok(entries) = std::fs::read_dir(&sync_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("part") {
                let _ = std::fs::remove_file(&p);
            }
        }
    }

    // Seed/refresh user syncdb from the system syncdb whenever the system copy is newer.
    let system_sync = std::path::Path::new(&pacman.db_path).join("sync");
    if let Ok(entries) = std::fs::read_dir(&system_sync) {
        for entry in entries.flatten() {
            let src = entry.path();
            if src.extension().and_then(|e| e.to_str()) != Some("db") {
                continue;
            }
            let dst = sync_dir.join(entry.file_name());
            let should_copy = match (src.metadata().and_then(|m| m.modified()), dst.metadata().and_then(|m| m.modified())) {
                (Ok(src_t), Ok(dst_t)) => src_t > dst_t,
                (Ok(_), Err(_)) => true,
                _ => false,
            };
            if should_copy {
                let _ = std::fs::copy(&src, &dst);
            }
        }
    }

    let local_symlink = cache_dir.join("local");
    if !local_symlink.exists() {
        let system_local = std::path::Path::new(&pacman.db_path).join("local");
        if system_local.exists() {
            #[cfg(unix)]
            if let Err(e) = std::os::unix::fs::symlink(&system_local, &local_symlink) {
                tracing::warn!(
                    "Failed to symlink local pacman db {} -> {}: {e}",
                    system_local.display(),
                    local_symlink.display()
                );
            }
        }
    }
    Ok(cache_dir)
}

pub fn create_user_alpm(pacman: &pacmanconf::Config) -> Result<alpm::Alpm, PastorError> {
    let user_db = get_user_syncdb_path(pacman)?;
    let mut handle = alpm::Alpm::new(
        pacman.root_dir.as_str(),
        user_db.to_str().unwrap_or(pacman.db_path.as_str()),
    )
    .map_err(|e| PastorError::BackendError {
        backend: "alpm".into(),
        message: format!("Failed to create user ALPM handle: {e}"),
    })?;

    alpm_utils::configure_alpm(&mut handle, pacman).map_err(|e| PastorError::BackendError {
        backend: "alpm".into(),
        message: format!("Failed to configure user ALPM from pacman.conf: {e}"),
    })?;

    for pkg in &pacman.ignore_pkg {
        let _ = handle.add_ignorepkg(pkg.as_str());
    }
    for group in &pacman.ignore_group {
        let _ = handle.add_ignoregroup(group.as_str());
    }

    Ok(handle)
}

pub fn create_alpm(pacman: &pacmanconf::Config) -> Result<alpm::Alpm, PastorError> {
    let mut handle =
        alpm::Alpm::new(pacman.root_dir.as_str(), pacman.db_path.as_str()).map_err(|e| {
            PastorError::BackendError {
                backend: "alpm".into(),
                message: format!("Failed to create ALPM handle: {e}"),
            }
        })?;

    alpm_utils::configure_alpm(&mut handle, pacman).map_err(|e| PastorError::BackendError {
        backend: "alpm".into(),
        message: format!("Failed to configure ALPM from pacman.conf: {e}"),
    })?;

    for pkg in &pacman.ignore_pkg {
        let _ = handle.add_ignorepkg(pkg.as_str());
    }
    for group in &pacman.ignore_group {
        let _ = handle.add_ignoregroup(group.as_str());
    }

    // On clean installations of Parch before pacman -Syy has run, system sync databases
    // are empty. Fall back to user-syncdb if it contains populated databases.
    let system_empty =
        handle.syncdbs().is_empty() || handle.syncdbs().iter().all(|db| db.pkgs().is_empty());
    if system_empty && let Ok(user_handle) = create_user_alpm(pacman) {
        let user_has_pkgs = !user_handle.syncdbs().is_empty()
            && user_handle.syncdbs().iter().any(|db| !db.pkgs().is_empty());
        if user_has_pkgs {
            return Ok(user_handle);
        }
    }

    Ok(handle)
}

pub fn detect_dependencies_internal(
    pacman: &pacmanconf::Config,
    targets: &[&str],
) -> Result<Vec<String>, PastorError> {
    let mut alpm = create_alpm(pacman)?;
    alpm.trans_init(TransFlag::NO_LOCK).map_err(|e| {
        PastorError::TransactionFailed(format!("Failed to initialize dependency resolution: {e}"))
    })?;

    let run_res: Result<Vec<String>, String> = (|| {
        for &t in targets {
            let pkg = if let Some((repo, name)) = t.split_once('/') {
                let mut found = None;
                for db in alpm.syncdbs() {
                    if db.name() == repo
                        && let Ok(p) = db.pkg(name)
                    {
                        found = Some(p);
                        break;
                    }
                }
                found.ok_or_else(|| format!("Package '{t}' not found in repo '{repo}'"))?
            } else {
                alpm.syncdbs().pkg(t).map_err(|e| e.to_string())?
            };
            alpm.trans_add_pkg(pkg).map_err(|e| e.to_string())?;
        }

        alpm.trans_prepare().map_err(|e| e.to_string())?;

        let mut deps = Vec::new();
        for p in alpm.trans_add() {
            let is_target = targets.iter().any(|&t| {
                let t_name = t.split_once('/').map(|(_, n)| n).unwrap_or(t);
                t_name == p.name()
            });
            if !is_target {
                deps.push(format!("{}-{}", p.name(), p.version()));
            }
        }
        Ok(deps)
    })();

    let _ = alpm.trans_release();
    run_res
        .map_err(|e| PastorError::TransactionFailed(format!("Dependency resolution failed: {e}")))
}

pub fn run_privileged(
    action: &str,
    extra_args: &[&str],
    progress_tx: Sender<TransactionEvent>,
) -> Result<(), PastorError> {
    run_privileged_with_stdin(action, extra_args, None, progress_tx)
}

pub fn run_privileged_with_stdin(
    action: &str,
    extra_args: &[&str],
    stdin_data: Option<&[u8]>,
    progress_tx: Sender<TransactionEvent>,
) -> Result<(), PastorError> {
    unsafe extern "C" {
        fn geteuid() -> u32;
    }

    let current_exe = std::env::current_exe().map_err(|e| PastorError::BackendError {
        backend: "alpm".into(),
        message: format!("Could not get current executable path: {e}"),
    })?;

    let is_root = unsafe { geteuid() == 0 };
    if !is_root {
        // pkexec will execute the binary as root. Refuse-to-warn when running
        // from a user-writable path (dev builds): root must never execute a
        // binary the user could have replaced between checks.
        if let Ok(exe) = std::fs::canonicalize(&current_exe) {
            let path_str = exe.to_string_lossy();
            if path_str.starts_with("/home/")
                || path_str.starts_with("/tmp/")
                || path_str.contains("/target/")
            {
                tracing::warn!(
                    "Running privileged worker from user-writable path ({path_str}); \
                     production installs must live under /usr/bin"
                );
            }
        }
    }
    let mut cmd = if is_root {
        let mut c = std::process::Command::new(&current_exe);
        c.arg("--alpm-worker");
        c.arg(action);
        for a in extra_args {
            c.arg(a);
        }
        c
    } else {
        let mut c = std::process::Command::new("pkexec");
        c.arg(&current_exe);
        c.arg("--alpm-worker");
        c.arg(action);
        for a in extra_args {
            c.arg(a);
        }
        c
    };

    if stdin_data.is_some() {
        cmd.stdin(std::process::Stdio::piped());
    }
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| PastorError::BackendError {
        backend: "alpm".into(),
        message: format!("Failed to start privileged worker: {e}"),
    })?;

    if let Some(bytes) = stdin_data
        && let Some(mut stdin) = child.stdin.take()
    {
        use std::io::Write;
        let _ = stdin.write_all(bytes);
        let _ = stdin.flush();
        drop(stdin);
    }

    if let Some(stdout) = child.stdout.take() {
        let reader = std::io::BufReader::new(stdout);
        use std::io::BufRead;

        let throttle_window = std::time::Duration::from_millis(125);
        let mut last_forward = std::time::Instant::now()
            .checked_sub(throttle_window)
            .unwrap_or_else(std::time::Instant::now);

        for line in reader.lines().map_while(Result::ok) {
            if let Ok(worker_evt) = serde_json::from_str::<crate::worker::WorkerEvent>(&line) {
                let evt = worker_evt.to_transaction_event();
                if matches!(
                    evt.step,
                    TransactionStep::Downloading { .. } | TransactionStep::ApplyingChanges { .. }
                ) {
                    let now = std::time::Instant::now();
                    if now.duration_since(last_forward) < throttle_window {
                        continue;
                    }
                    last_forward = now;
                }
                let _ = progress_tx.blocking_send(evt);
            }
        }
    }

    let status = child.wait().map_err(|e| PastorError::BackendError {
        backend: "alpm".into(),
        message: format!("Failed to wait for privileged worker: {e}"),
    })?;

    if !status.success() {
        let mut err_msg = String::new();
        if let Some(mut stderr) = child.stderr.take() {
            use std::io::Read;
            let _ = stderr.read_to_string(&mut err_msg);
        }
        if err_msg.trim().is_empty() {
            err_msg = format!("Worker failed with exit code: {:?}", status.code());
        }
        return Err(PastorError::TransactionFailed(err_msg.trim().to_string()));
    }

    Ok(())
}

/// Runs an allow-listed privileged worker action and returns its stdout.
pub fn run_privileged_capture(action: &str, extra_args: &[&str]) -> Result<String, PastorError> {
    unsafe extern "C" {
        fn geteuid() -> u32;
    }

    let current_exe = std::env::current_exe().map_err(|e| PastorError::BackendError {
        backend: "alpm".into(),
        message: format!("Could not get current executable path: {e}"),
    })?;

    let is_root = unsafe { geteuid() == 0 };
    let mut cmd = if is_root {
        let mut c = std::process::Command::new(&current_exe);
        c.arg("--alpm-worker");
        c.arg(action);
        for a in extra_args {
            c.arg(a);
        }
        c
    } else {
        let mut c = std::process::Command::new("pkexec");
        c.arg(&current_exe);
        c.arg("--alpm-worker");
        c.arg(action);
        for a in extra_args {
            c.arg(a);
        }
        c
    };

    let output = cmd.output().map_err(|e| PastorError::BackendError {
        backend: "alpm".into(),
        message: format!("Failed to run privileged worker: {e}"),
    })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let msg = if stderr.is_empty() {
            format!("Worker failed with exit code: {:?}", output.status.code())
        } else {
            stderr
        };
        return Err(PastorError::TransactionFailed(msg));
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
