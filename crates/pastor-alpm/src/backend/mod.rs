pub mod builder;
pub mod privileged;
pub mod search;

use std::{
    collections::HashMap,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

use alpm_utils::DbListExt;
use async_trait::async_trait;
use pastor_core::{
    backend::PackageBackend,
    error::PastorError,
    package::{Package, PackageCategory, PackageId, PackageSource, PackageUpdate},
    transaction::{TransactionEvent, TransactionStep},
};
use tokio::sync::mpsc::Sender;

use crate::appstream::AlpmCatalog;

type AlpmJob = Box<dyn FnOnce() + Send + 'static>;

#[derive(Clone)]
pub struct AlpmBackend {
    name: &'static str,
    pacman_config: pacmanconf::Config,
    catalog: Arc<RwLock<AlpmCatalog>>,
    catalog_ready: Arc<tokio::sync::Notify>,
    catalog_loaded: Arc<AtomicBool>,
    active_cancellations: Arc<RwLock<HashMap<PackageId, Arc<AtomicBool>>>>,
    /// Single dedicated worker thread for all libalpm database reads so
    /// glibc keeps at most one arena for parsed syncdb allocations instead
    /// of duplicating ~48 MB per spawn_blocking thread.
    alpm_tx: Arc<std::sync::Mutex<std::sync::mpsc::Sender<AlpmJob>>>,
}

impl AlpmBackend {
    pub fn new() -> Result<Self, PastorError> {
        let pacman_config = pacmanconf::Config::new().map_err(|e| PastorError::BackendError {
            backend: "alpm".into(),
            message: format!("Failed to load pacman.conf: {e}"),
        })?;

        // Verify that ALPM can be initialized
        let _test_alpm = privileged::create_alpm(&pacman_config)?;

        let (catalog, needs_bg_load) = if let Some(cached) = AlpmCatalog::load_from_cache() {
            (Arc::new(RwLock::new(cached)), false)
        } else {
            (Arc::new(RwLock::new(AlpmCatalog::default())), true)
        };

        let catalog_ready = Arc::new(tokio::sync::Notify::new());
        let catalog_loaded = Arc::new(AtomicBool::new(!needs_bg_load));

        let (alpm_tx, alpm_rx) = std::sync::mpsc::channel::<AlpmJob>();
        std::thread::Builder::new()
            .name("pastor-alpm-db".into())
            .spawn(move || {
                while let Ok(job) = alpm_rx.recv() {
                    job();
                }
            })
            .map_err(|e| PastorError::BackendError {
                backend: "alpm".into(),
                message: format!("Failed to spawn ALPM db worker thread: {e}"),
            })?;

        let backend = Self {
            name: "alpm",
            pacman_config,
            catalog: catalog.clone(),
            catalog_ready: catalog_ready.clone(),
            catalog_loaded: catalog_loaded.clone(),
            active_cancellations: Arc::new(RwLock::new(HashMap::new())),
            alpm_tx: Arc::new(std::sync::Mutex::new(alpm_tx)),
        };

        if needs_bg_load {
            let cat_clone = catalog;
            let ready_clone = catalog_ready;
            let loaded_clone = catalog_loaded;
            tokio::task::spawn_blocking(move || {
                tracing::info!("Cold start: parsing ALPM AppStream catalog in background...");
                let cat = AlpmCatalog::load_system();
                if let Ok(mut guard) = cat_clone.write() {
                    *guard = cat;
                }
                loaded_clone.store(true, Ordering::SeqCst);
                ready_clone.notify_waiters();
                tracing::info!("Background ALPM AppStream catalog parsing complete");
            });
        }

        tracing::info!("AlpmBackend initialized successfully with native libalpm");

        Ok(backend)
    }

    pub async fn wait_catalog_ready(&self) {
        if !self.catalog_loaded.load(Ordering::SeqCst) {
            self.catalog_ready.notified().await;
        }
    }

    async fn run_db<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, PastorError> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let sent = self
            .alpm_tx
            .lock()
            .map_err(|_| PastorError::BackendError {
                backend: "alpm".into(),
                message: "ALPM db worker lock poisoned".into(),
            })?
            .send(Box::new(move || {
                let _ = tx.send(f());
            }));
        if sent.is_err() {
            return Err(PastorError::BackendError {
                backend: "alpm".into(),
                message: "ALPM db worker thread exited".into(),
            });
        }
        rx.await.map_err(|e| PastorError::BackendError {
            backend: "alpm".into(),
            message: format!("ALPM db worker task failed: {e}"),
        })
    }

    pub fn get_installed_pkg_version(&self, name: &str) -> Option<String> {
        search::get_installed_pkg_version(&self.pacman_config, name)
    }

    pub fn get_installed_pkg_versions_batch(
        &self,
        names: &[String],
    ) -> std::collections::HashMap<String, String> {
        search::get_installed_pkg_versions_batch(&self.pacman_config, names)
    }

    pub fn get_foreign_packages(&self) -> Vec<(String, String)> {
        search::get_foreign_packages(&self.pacman_config)
    }

    pub fn is_package_installed(&self, name: &str) -> bool {
        self.get_installed_pkg_version(name).is_some()
    }

    pub fn get_orphans(&self) -> Vec<pastor_core::doctor::OrphanPackage> {
        let handle = match privileged::create_alpm(&self.pacman_config) {
            Ok(h) => h,
            Err(_) => return Vec::new(),
        };
        let localdb = handle.localdb();
        let mut orphans = Vec::new();

        for pkg in localdb.pkgs() {
            if pkg.reason() == alpm::PackageReason::Depend && pkg.required_by().is_empty() {
                orphans.push(pastor_core::doctor::OrphanPackage {
                    name: pkg.name().to_string(),
                    version: pkg.version().to_string(),
                    size_bytes: pkg.isize().max(0) as u64,
                    description: pkg.desc().unwrap_or("").to_string(),
                });
            }
        }

        orphans.sort_by(|a, b| a.name.cmp(&b.name));
        orphans
    }

    pub fn find_missing_sync_dependencies(&self, deps: &[String]) -> (Vec<String>, Vec<String>) {
        let handle = match privileged::create_alpm(&self.pacman_config) {
            Ok(h) => h,
            // Failure to open the ALPM handle must NOT report every dependency as
            // missing: that would trigger a blind root install of the whole list.
            // Treat them as unsatisfied non-sync deps instead; makepkg will then
            // fail with a clear error if they truly are required.
            Err(_) => return (vec![], deps.to_vec()),
        };
        let localdb = handle.localdb();
        let syncdbs = handle.syncdbs();

        let mut missing_sync = Vec::new();
        let mut missing_other = Vec::new();

        for dep in deps {
            let dep_str = dep.trim();
            if dep_str.is_empty() {
                continue;
            }

            // 1. Is it already satisfied locally?
            if localdb.pkgs().find_satisfier(dep_str).is_some() {
                continue;
            }
            let base_name = dep_str
                .split(['>', '<', '=', ':'])
                .next()
                .unwrap_or(dep_str)
                .trim();
            if localdb.pkgs().find_satisfier(base_name).is_some() || localdb.pkg(base_name).is_ok()
            {
                continue;
            }

            // 2. Is it available in official / active sync databases?
            if let Some(pkg) = syncdbs.find_satisfier(dep_str) {
                missing_sync.push(pkg.name().to_string());
            } else if let Ok(pkg) = syncdbs.pkg(dep_str) {
                missing_sync.push(pkg.name().to_string());
            } else if let Some(pkg) = syncdbs.find_satisfier(base_name) {
                missing_sync.push(pkg.name().to_string());
            } else if let Ok(pkg) = syncdbs.pkg(base_name) {
                missing_sync.push(pkg.name().to_string());
            } else {
                missing_other.push(dep.clone());
            }
        }

        missing_sync.sort();
        missing_sync.dedup();
        (missing_sync, missing_other)
    }

    pub async fn install_sync_packages(
        &self,
        package_names: &[String],
        progress_tx: Sender<TransactionEvent>,
    ) -> Result<(), PastorError> {
        if package_names.is_empty() {
            return Ok(());
        }
        let args: Vec<String> = package_names.to_vec();
        tokio::task::spawn_blocking(move || {
            let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            // install-deps marks targets with a dependency reason so build deps
            // don't pollute the explicit package list (pacman -Qe).
            privileged::run_privileged("install-deps", &arg_refs, progress_tx)
        })
        .await
        .map_err(|e| PastorError::BackendError {
            backend: "alpm".into(),
            message: format!("Install sync packages task error: {e}"),
        })?
    }

    pub async fn install_local_package(
        &self,
        pkg_path: &std::path::Path,
        progress_tx: Sender<TransactionEvent>,
    ) -> Result<(), PastorError> {
        let path_str = pkg_path.to_string_lossy().to_string();
        tokio::task::spawn_blocking(move || {
            privileged::run_privileged("install-file", &[&path_str], progress_tx)
        })
        .await
        .map_err(|e| PastorError::BackendError {
            backend: "alpm".into(),
            message: format!("Install local package task error: {e}"),
        })?
    }

    pub async fn remove_package_by_name(
        &self,
        pkg_name: &str,
        progress_tx: Sender<TransactionEvent>,
    ) -> Result<(), PastorError> {
        let name_str = pkg_name.to_string();
        tokio::task::spawn_blocking(move || {
            privileged::run_privileged("remove", &[&name_str], progress_tx)
        })
        .await
        .map_err(|e| PastorError::BackendError {
            backend: "alpm".into(),
            message: format!("Remove package task error: {e}"),
        })?
    }

    pub async fn run_driver_job(
        &self,
        job: pastor_drivers::DriverJob,
        progress_tx: Sender<TransactionEvent>,
    ) -> Result<(), PastorError> {
        let payload = serde_json::to_string(&job).map_err(|e| PastorError::BackendError {
            backend: "alpm".into(),
            message: format!("Failed to serialize driver job: {e}"),
        })?;
        tokio::task::spawn_blocking(move || {
            privileged::run_privileged("driver-job", &[&payload], progress_tx)
        })
        .await
        .map_err(|e| PastorError::BackendError {
            backend: "alpm".into(),
            message: format!("Driver job task error: {e}"),
        })?
    }

    pub async fn secureboot_status_privileged(
        &self,
    ) -> Result<pastor_core::SecureBootStatus, PastorError> {
        let output =
            tokio::task::spawn_blocking(|| privileged::run_privileged_capture("secureboot-status", &[]))
                .await
                .map_err(|e| PastorError::BackendError {
                    backend: "alpm".into(),
                    message: format!("Secure Boot status task error: {e}"),
                })??;
        let installed = pastor_core::is_parch_secureboot_installed();
        let is_uefi = std::path::Path::new("/sys/firmware/efi").is_dir();
        let is_x86_64 = cfg!(target_arch = "x86_64");
        Ok(pastor_core::parse_secureboot_status(
            &output, installed, is_uefi, is_x86_64,
        ))
    }

    pub async fn secureboot_enable(
        &self,
        bootloader: pastor_core::Bootloader,
        mode: pastor_core::SecureBootMode,
        esp: Option<String>,
        mok_password: String,
        progress_tx: Sender<TransactionEvent>,
    ) -> Result<(), PastorError> {
        pastor_core::validate_enable_args(
            bootloader.as_cli_arg(),
            mode.as_cli_arg(),
            esp.as_deref(),
        )
        .map_err(PastorError::TransactionFailed)?;
        pastor_core::validate_mok_password(&mok_password, &mok_password)
            .map_err(PastorError::TransactionFailed)?;
        let bl = bootloader.as_cli_arg().to_string();
        let md = mode.as_cli_arg().to_string();
        tokio::task::spawn_blocking(move || {
            let mut args: Vec<&str> = vec![bl.as_str(), md.as_str()];
            if let Some(ref e) = esp {
                args.push(e.as_str());
            }
            let stdin_payload = format!("{mok_password}\n");
            privileged::run_privileged_with_stdin(
                "secureboot-enable",
                &args,
                Some(stdin_payload.as_bytes()),
                progress_tx,
            )
        })
        .await
        .map_err(|e| PastorError::BackendError {
            backend: "alpm".into(),
            message: format!("Secure Boot enable task error: {e}"),
        })?
    }

    pub async fn secureboot_update(
        &self,
        progress_tx: Sender<TransactionEvent>,
    ) -> Result<(), PastorError> {
        tokio::task::spawn_blocking(move || {
            privileged::run_privileged("secureboot-update", &[], progress_tx)
        })
        .await
        .map_err(|e| PastorError::BackendError {
            backend: "alpm".into(),
            message: format!("Secure Boot update task error: {e}"),
        })?
    }

    pub async fn secureboot_disable(
        &self,
        progress_tx: Sender<TransactionEvent>,
    ) -> Result<(), PastorError> {
        tokio::task::spawn_blocking(move || {
            privileged::run_privileged("secureboot-disable", &[], progress_tx)
        })
        .await
        .map_err(|e| PastorError::BackendError {
            backend: "alpm".into(),
            message: format!("Secure Boot disable task error: {e}"),
        })?
    }

    pub async fn secureboot_enroll(
        &self,
        mok_password: String,
        progress_tx: Sender<TransactionEvent>,
    ) -> Result<(), PastorError> {
        pastor_core::validate_mok_password(&mok_password, &mok_password)
            .map_err(PastorError::TransactionFailed)?;
        tokio::task::spawn_blocking(move || {
            let stdin_payload = format!("{mok_password}\n");
            privileged::run_privileged_with_stdin(
                "secureboot-enroll",
                &[],
                Some(stdin_payload.as_bytes()),
                progress_tx,
            )
        })
        .await
        .map_err(|e| PastorError::BackendError {
            backend: "alpm".into(),
            message: format!("Secure Boot enroll task error: {e}"),
        })?
    }

    /// Resolves Debian `Depends` specifications into valid Arch Linux package names
    /// verified against the live local and sync ALPM databases.
    pub async fn resolve_deb_dependencies(
        &self,
        deb_depends: &[String],
    ) -> (Vec<String>, Vec<String>) {
        let pacman = self.pacman_config.clone();
        let deps = deb_depends.to_vec();

        self.run_db(move || {
            let Ok(alpm) = crate::backend::privileged::create_alpm(&pacman) else {
                return (pastor_core::map_debian_depends_offline(&deps), Vec::new());
            };
            let localdb = alpm.localdb();
            let syncdbs = alpm.syncdbs();

            let mut resolved = std::collections::BTreeSet::new();
            let mut unresolved = Vec::new();

            for spec in &deps {
                let mut matched = false;
                'alts: for alt in spec.split('|') {
                    for candidate in pastor_core::map_debian_dep_candidates(alt) {
                        let exists_local = localdb.pkg(candidate.as_str()).is_ok();
                        let exists_sync = syncdbs.pkg(candidate.as_str()).is_ok()
                            || syncdbs.find_satisfier(candidate.as_str()).is_some();
                        if exists_local || exists_sync {
                            resolved.insert(candidate);
                            matched = true;
                            break 'alts;
                        }
                    }
                }
                if !matched {
                    unresolved.push(spec.clone());
                }
            }

            (resolved.into_iter().collect(), unresolved)
        })
        .await
        .unwrap_or_else(|_| {
            (
                pastor_core::map_debian_depends_offline(deb_depends),
                Vec::new(),
            )
        })
    }
}

#[async_trait]
impl PackageBackend for AlpmBackend {
    fn name(&self) -> &'static str {
        self.name
    }

    fn handles(&self, id: &PackageId) -> bool {
        matches!(id.source, PackageSource::Parch(_) | PackageSource::Arch(_))
    }

    async fn search(&self, query: &str) -> Result<Vec<Package>, PastorError> {
        let pacman = self.pacman_config.clone();
        let catalog_arc = self.catalog.clone();
        let q = query.to_string();

        self.run_db(move || {
            let catalog = catalog_arc.read().unwrap();
            search::search(&pacman, &catalog, &q)
        })
        .await?
    }

    async fn get_by_category(
        &self,
        category: PackageCategory,
    ) -> Result<Vec<Package>, PastorError> {
        let pacman = self.pacman_config.clone();
        let catalog_arc = self.catalog.clone();

        self.run_db(move || {
            let catalog = catalog_arc.read().unwrap();
            search::get_by_category(&pacman, &catalog, category)
        })
        .await?
    }

    async fn curated_picks(&self) -> Result<Vec<Package>, PastorError> {
        Ok(vec![])
    }

    async fn get_package(&self, id: &PackageId) -> Result<Option<Package>, PastorError> {
        if !self.handles(id) {
            return Ok(None);
        }

        let name = id.name.clone();
        let pacman = self.pacman_config.clone();
        let catalog_arc = self.catalog.clone();

        self.run_db(move || {
            let catalog = catalog_arc.read().unwrap();
            search::get_package(&pacman, &catalog, &name)
        })
        .await?
    }

    async fn get_packages_batch(&self, ids: &[PackageId]) -> Result<Vec<Package>, PastorError> {
        let names: Vec<String> = ids
            .iter()
            .filter(|id| self.handles(id))
            .map(|id| id.name.clone())
            .collect();

        if names.is_empty() {
            return Ok(vec![]);
        }

        let pacman = self.pacman_config.clone();
        let catalog_arc = self.catalog.clone();

        self.run_db(move || {
            let catalog = catalog_arc.read().unwrap();
            search::get_packages_batch(&pacman, &catalog, &names)
        })
        .await?
    }

    async fn installed(&self) -> Result<Vec<Package>, PastorError> {
        let pacman = self.pacman_config.clone();
        let catalog_arc = self.catalog.clone();

        self.run_db(move || {
            let catalog = catalog_arc.read().unwrap();
            search::installed(&pacman, &catalog)
        })
        .await?
    }

    async fn updates(&self) -> Result<Vec<PackageUpdate>, PastorError> {
        let pacman = self.pacman_config.clone();

        self.run_db(move || search::updates(&pacman)).await?
    }

    async fn install(
        &self,
        id: &PackageId,
        progress_tx: Sender<TransactionEvent>,
    ) -> Result<(), PastorError> {
        let target_name = id.name.clone();
        let pacman = self.pacman_config.clone();

        let deps = match tokio::task::spawn_blocking({
            let pacman = pacman.clone();
            let target_name = target_name.clone();
            move || privileged::detect_dependencies_internal(&pacman, &[&target_name])
        })
        .await
        {
            Ok(Ok(deps)) => deps,
            Ok(Err(e)) => {
                tracing::warn!(
                    "Pre-flight dependency detection warning ({e}); continuing to privileged worker"
                );
                vec![]
            }
            Err(e) => {
                tracing::warn!(
                    "Pre-flight dependency task join error ({e}); continuing to privileged worker"
                );
                vec![]
            }
        };

        if !deps.is_empty() {
            let _ = progress_tx
                .send(TransactionEvent {
                    step: TransactionStep::CheckingDependencies,
                    progress_fraction: 0.1,
                    log_message: format!("Required dependencies: {}", deps.join(", ")),
                })
                .await;
        }

        let tx_clone = progress_tx.clone();
        tokio::task::spawn_blocking(move || {
            privileged::run_privileged("install", &[&target_name], tx_clone)
        })
        .await
        .map_err(|e| PastorError::BackendError {
            backend: "alpm".into(),
            message: format!("Install worker join error: {e}"),
        })?
    }

    async fn remove(
        &self,
        id: &PackageId,
        progress_tx: Sender<TransactionEvent>,
    ) -> Result<(), PastorError> {
        let target_name = id.name.clone();
        let tx_clone = progress_tx.clone();
        tokio::task::spawn_blocking(move || {
            privileged::run_privileged("remove", &[&target_name], tx_clone)
        })
        .await
        .map_err(|e| PastorError::BackendError {
            backend: "alpm".into(),
            message: format!("Remove worker join error: {e}"),
        })?
    }

    async fn update_all(&self, progress_tx: Sender<TransactionEvent>) -> Result<(), PastorError> {
        tokio::task::spawn_blocking(move || privileged::run_privileged("upgrade", &[], progress_tx))
            .await
            .map_err(|e| PastorError::BackendError {
                backend: "alpm".into(),
                message: format!("Upgrade worker join error: {e}"),
            })?
    }

    async fn refresh_databases(
        &self,
        progress_tx: Sender<TransactionEvent>,
    ) -> Result<(), PastorError> {
        tokio::task::spawn_blocking(move || privileged::run_privileged("refresh", &[], progress_tx))
            .await
            .map_err(|e| PastorError::BackendError {
                backend: "alpm".into(),
                message: format!("Refresh databases worker join error: {e}"),
            })?
    }

    async fn downgrade_versions(&self, id: &PackageId) -> Result<Vec<String>, PastorError> {
        let pkg_name = id.name.clone();
        let cache_dir = builder::get_cache_dir(&self.pacman_config);

        tokio::task::spawn_blocking(move || {
            let mut versions = Vec::new();
            if !cache_dir.is_dir() {
                return Ok(versions);
            }

            let Ok(entries) = std::fs::read_dir(&cache_dir) else {
                return Ok(versions);
            };

            for entry in entries.flatten() {
                let file_name = entry.file_name().to_string_lossy().to_string();
                if let Some(rest) = file_name.strip_prefix(&format!("{}-", pkg_name))
                    && let Some(idx) = rest.rfind(".pkg.tar.")
                {
                    let ver_arch = &rest[..idx];
                    if let Some((ver, _arch)) = ver_arch.rsplit_once('-')
                        && !versions.contains(&ver.to_string())
                    {
                        versions.push(ver.to_string());
                    }
                }
            }

            versions.sort_by(|a, b| {
                let va = alpm::Version::new(a.as_str());
                let vb = alpm::Version::new(b.as_str());
                vb.cmp(&va)
            });

            Ok(versions)
        })
        .await
        .map_err(|e| PastorError::BackendError {
            backend: "alpm".into(),
            message: format!("downgrade_versions task failed: {e}"),
        })?
    }

    async fn downgrade(
        &self,
        id: &PackageId,
        target_version: &str,
        progress_tx: Sender<TransactionEvent>,
    ) -> Result<(), PastorError> {
        let pkg_name = id.name.clone();
        let target_ver = target_version.to_string();
        let cache_dir = builder::get_cache_dir(&self.pacman_config);

        let pkg_path = tokio::task::spawn_blocking(move || {
            let mut found_path = None;
            if cache_dir.is_dir()
                && let Ok(entries) = std::fs::read_dir(&cache_dir)
            {
                for entry in entries.flatten() {
                    let fname = entry.file_name().to_string_lossy().to_string();
                    let prefix = format!("{}-{}-", pkg_name, target_ver);
                    if fname.starts_with(&prefix) && fname.contains(".pkg.tar.") {
                        found_path = Some(entry.path());
                        break;
                    }
                }
            }

            found_path.ok_or_else(|| {
                PastorError::TransactionFailed(format!(
                    "Cached package file for {} version {} not found in {}",
                    pkg_name,
                    target_ver,
                    cache_dir.display()
                ))
            })
        })
        .await
        .map_err(|e| PastorError::BackendError {
            backend: "alpm".into(),
            message: format!("Downgrade search join error: {e}"),
        })??;

        let path_str = pkg_path.to_string_lossy().to_string();
        tokio::task::spawn_blocking(move || {
            privileged::run_privileged("downgrade", &[&path_str], progress_tx)
        })
        .await
        .map_err(|e| PastorError::BackendError {
            backend: "alpm".into(),
            message: format!("Downgrade task error: {e}"),
        })?
    }

    async fn cancel(&self, id: &PackageId) -> Result<(), PastorError> {
        if let Ok(map) = self.active_cancellations.read()
            && let Some(flag) = map.get(id)
        {
            flag.store(true, Ordering::Relaxed);
        }
        Ok(())
    }
}
