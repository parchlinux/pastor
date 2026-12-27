use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};

use futures::future::join_all;
use pastor_alpm::AlpmBackend;
use pastor_aur::AurBackend;
pub use pastor_core::*;
use pastor_flatpak::FlatpakBackend;
#[cfg(feature = "mock")]
use pastor_mock::MockPackageBackend;
use tokio::sync::{
    broadcast,
    mpsc::{self, Receiver, Sender},
};

#[derive(Clone, Debug)]
pub struct ActiveTransactionInfo {
    pub package_id: PackageId,
    pub package_name: String,
    pub progress_fraction: f32,
    pub step: TransactionStep,
    pub log_message: String,
}

#[derive(Clone, Debug)]
pub enum ActiveTransactionEvent {
    Started(ActiveTransactionInfo),
    Progress(ActiveTransactionInfo),
    Completed(PackageId),
    Failed(PackageId, String),
    Cancelled(PackageId),
}

#[derive(Clone)]
pub struct Store {
    backends: Vec<Arc<dyn PackageBackend>>,
    alpm_backend: Option<Arc<AlpmBackend>>,
    aur_backend: Option<Arc<AurBackend>>,
    snapshot_backend: Arc<dyn SnapshotBackend>,
    modules: Arc<RwLock<ModuleConfig>>,
    active_transactions: Arc<RwLock<HashMap<PackageId, ActiveTransactionInfo>>>,
    /// Transactions cancelled by the user. Both the event key and the cleaned
    /// package name are recorded so loosely-matched events are also stopped;
    /// checked in every install/remove event loop to prevent the transaction
    /// from resurrecting after a cancel.
    cancelled: Arc<RwLock<HashSet<String>>>,
    probe_cache: Arc<RwLock<Option<pastor_drivers::ProbeReport>>>,
    tx_broadcaster: broadcast::Sender<ActiveTransactionEvent>,
}

impl Store {
    pub fn new() -> Self {
        // Cache cleanup touches many files; do it off the startup path.
        std::thread::Builder::new()
            .name("pastor-cache-cleanup".into())
            .spawn(cleanup_stale_caches)
            .ok();

        let mut backends: Vec<Arc<dyn PackageBackend>> = Vec::new();
        let mut aur_backend: Option<Arc<AurBackend>> = None;
        let snapshot_backend: Arc<dyn SnapshotBackend> = Arc::new(NullSnapshotBackend);

        // Initialize native ALPM backend
        let alpm_arc = match AlpmBackend::new() {
            Ok(alpm) => {
                let arc = Arc::new(alpm);
                backends.push(arc.clone());
                tracing::info!("Native ALPM backend registered successfully");
                Some(arc)
            }
            Err(e) => {
                tracing::warn!("Failed to initialize native ALPM backend: {e}");
                None
            }
        };

        // Initialize real Flatpak native backend via libflatpak (before AUR so
        // system/Flatpak updates apply first and AUR builds run last as the
        // local user, with the only root step being the final artifact install)
        match FlatpakBackend::new(false) {
            Ok(flatpak) => {
                backends.push(Arc::new(flatpak));
                tracing::info!("Flatpak native backend registered successfully");
            }
            Err(e) => {
                tracing::warn!("Failed to initialize system Flatpak backend: {e}");
                // Fallback to user installation if system is unavailable
                if let Ok(user_flatpak) = FlatpakBackend::new(true) {
                    backends.push(Arc::new(user_flatpak));
                    tracing::info!("User Flatpak native backend registered successfully");
                }
            }
        }

        // Initialize Secure AUR backend (registered last: AUR sources are fetched
        // and built with local-user permissions; only the final pacman install of
        // the compiled artifact is elevated, so the password prompt appears when
        // actually installing)
        if let Some(ref alpm) = alpm_arc {
            let aur = Arc::new(AurBackend::new(alpm.clone()));
            backends.push(aur.clone());
            aur_backend = Some(aur);
            tracing::info!("Secure AUR backend registered successfully");
        }

        let (tx_broadcaster, _) = broadcast::channel(200);

        Self {
            backends,
            alpm_backend: alpm_arc,
            aur_backend,
            snapshot_backend,
            modules: Arc::new(RwLock::new(ModuleConfig::load())),
            active_transactions: Arc::new(RwLock::new(HashMap::new())),
            cancelled: Arc::new(RwLock::new(HashSet::new())),
            probe_cache: Arc::new(RwLock::new(None)),
            tx_broadcaster,
        }
    }

    pub fn empty() -> Self {
        let (tx_broadcaster, _) = broadcast::channel(200);
        Self {
            backends: vec![],
            alpm_backend: None,
            aur_backend: None,
            snapshot_backend: Arc::new(NullSnapshotBackend),
            modules: Arc::new(RwLock::new(ModuleConfig::default())),
            active_transactions: Arc::new(RwLock::new(HashMap::new())),
            cancelled: Arc::new(RwLock::new(HashSet::new())),
            probe_cache: Arc::new(RwLock::new(None)),
            tx_broadcaster,
        }
    }

    pub fn with_backends(
        backends: Vec<Arc<dyn PackageBackend>>,
        snapshot_backend: Arc<dyn SnapshotBackend>,
    ) -> Self {
        let (tx_broadcaster, _) = broadcast::channel(200);
        Self {
            backends,
            alpm_backend: None,
            aur_backend: None,
            snapshot_backend,
            modules: Arc::new(RwLock::new(ModuleConfig::load())),
            active_transactions: Arc::new(RwLock::new(HashMap::new())),
            cancelled: Arc::new(RwLock::new(HashSet::new())),
            probe_cache: Arc::new(RwLock::new(None)),
            tx_broadcaster,
        }
    }

    #[cfg(feature = "mock")]
    pub fn new_mock() -> Self {
        let mock_backend = Arc::new(MockPackageBackend::new());
        let snap = mock_backend.snapshot_backend();
        let (tx_broadcaster, _) = broadcast::channel(200);
        Self {
            backends: vec![mock_backend],
            aur_backend: None,
            snapshot_backend: snap,
            modules: Arc::new(RwLock::new(ModuleConfig::load())),
            active_transactions: Arc::new(RwLock::new(HashMap::new())),
            cancelled: Arc::new(RwLock::new(HashSet::new())),
            probe_cache: Arc::new(RwLock::new(None)),
            tx_broadcaster,
        }
    }

    pub fn snapshot_backend(&self) -> Arc<dyn SnapshotBackend> {
        self.snapshot_backend.clone()
    }

    /// Probes system hardware (PCI/USB + installed driver packages) in a blocking
    /// thread and caches the result until `force_refresh` is requested.
    pub async fn probe_hardware(
        &self,
        force_refresh: bool,
    ) -> Result<pastor_drivers::ProbeReport, PastorError> {
        if !force_refresh
            && let Ok(guard) = self.probe_cache.read()
            && let Some(ref cached) = *guard
        {
            return Ok(cached.clone());
        }

        let report = tokio::task::spawn_blocking(pastor_drivers::build_probe_report)
            .await
            .map_err(|e| PastorError::BackendError {
                backend: "drivers".into(),
                message: format!("Hardware probe task failed: {e}"),
            })?;

        if let Ok(mut guard) = self.probe_cache.write() {
            *guard = Some(report.clone());
        }

        Ok(report)
    }

    /// Runs a privileged hardware driver job via the unified `pastor-alpm` worker
    /// and returns a `TransactionEvent` stream for `TransactionBar`.
    pub fn run_driver_job(&self, job: pastor_drivers::DriverJob) -> Receiver<TransactionEvent> {
        let (tx, rx) = mpsc::channel(100);
        let alpm = self.alpm_backend.clone();
        tokio::spawn(async move {
            if let Some(backend) = alpm {
                if let Err(e) = backend.run_driver_job(job, tx.clone()).await {
                    let _ = tx
                        .send(TransactionEvent {
                            step: TransactionStep::Failed(e.to_string()),
                            progress_fraction: 1.0,
                            log_message: format!("Driver operation failed: {e}"),
                        })
                        .await;
                }
            } else {
                let _ = tx
                    .send(TransactionEvent {
                        step: TransactionStep::Failed("ALPM backend is not available".into()),
                        progress_fraction: 1.0,
                        log_message: "Cannot run driver job without ALPM backend".into(),
                    })
                    .await;
            }
        });
        rx
    }

    pub async fn secureboot_status_privileged(
        &self,
    ) -> Result<pastor_core::SecureBootStatus, PastorError> {
        let backend = self.alpm_backend.clone().ok_or_else(|| PastorError::BackendError {
            backend: "alpm".into(),
            message: "ALPM backend is not available".into(),
        })?;
        backend.secureboot_status_privileged().await
    }

    pub fn secureboot_enable(
        &self,
        bootloader: pastor_core::Bootloader,
        mode: pastor_core::SecureBootMode,
        esp: Option<String>,
        mok_password: String,
    ) -> Receiver<TransactionEvent> {
        let (tx, rx) = mpsc::channel(100);
        let alpm = self.alpm_backend.clone();
        tokio::spawn(async move {
            if let Some(backend) = alpm {
                if let Err(e) = backend
                    .secureboot_enable(bootloader, mode, esp, mok_password, tx.clone())
                    .await
                {
                    let _ = tx
                        .send(TransactionEvent {
                            step: TransactionStep::Failed(e.to_string()),
                            progress_fraction: 1.0,
                            log_message: format!("Secure Boot setup failed: {e}"),
                        })
                        .await;
                }
            } else {
                let _ = tx
                    .send(TransactionEvent {
                        step: TransactionStep::Failed("ALPM backend is not available".into()),
                        progress_fraction: 1.0,
                        log_message: "Cannot configure Secure Boot without ALPM backend".into(),
                    })
                    .await;
            }
        });
        rx
    }

    pub fn secureboot_update(&self) -> Receiver<TransactionEvent> {
        let (tx, rx) = mpsc::channel(100);
        let alpm = self.alpm_backend.clone();
        tokio::spawn(async move {
            if let Some(backend) = alpm {
                if let Err(e) = backend.secureboot_update(tx.clone()).await {
                    let _ = tx
                        .send(TransactionEvent {
                            step: TransactionStep::Failed(e.to_string()),
                            progress_fraction: 1.0,
                            log_message: format!("Secure Boot update failed: {e}"),
                        })
                        .await;
                }
            } else {
                let _ = tx
                    .send(TransactionEvent {
                        step: TransactionStep::Failed("ALPM backend is not available".into()),
                        progress_fraction: 1.0,
                        log_message: "Cannot update Secure Boot without ALPM backend".into(),
                    })
                    .await;
            }
        });
        rx
    }

    pub fn secureboot_disable(&self) -> Receiver<TransactionEvent> {
        let (tx, rx) = mpsc::channel(100);
        let alpm = self.alpm_backend.clone();
        tokio::spawn(async move {
            if let Some(backend) = alpm {
                if let Err(e) = backend.secureboot_disable(tx.clone()).await {
                    let _ = tx
                        .send(TransactionEvent {
                            step: TransactionStep::Failed(e.to_string()),
                            progress_fraction: 1.0,
                            log_message: format!("Secure Boot disable failed: {e}"),
                        })
                        .await;
                }
            } else {
                let _ = tx
                    .send(TransactionEvent {
                        step: TransactionStep::Failed("ALPM backend is not available".into()),
                        progress_fraction: 1.0,
                        log_message: "Cannot disable Secure Boot without ALPM backend".into(),
                    })
                    .await;
            }
        });
        rx
    }

    pub fn secureboot_enroll(&self, mok_password: String) -> Receiver<TransactionEvent> {
        let (tx, rx) = mpsc::channel(100);
        let alpm = self.alpm_backend.clone();
        tokio::spawn(async move {
            if let Some(backend) = alpm {
                if let Err(e) = backend.secureboot_enroll(mok_password, tx.clone()).await {
                    let _ = tx
                        .send(TransactionEvent {
                            step: TransactionStep::Failed(e.to_string()),
                            progress_fraction: 1.0,
                            log_message: format!("MOK enrollment failed: {e}"),
                        })
                        .await;
                }
            } else {
                let _ = tx
                    .send(TransactionEvent {
                        step: TransactionStep::Failed("ALPM backend is not available".into()),
                        progress_fraction: 1.0,
                        log_message: "Cannot enroll MOK without ALPM backend".into(),
                    })
                    .await;
            }
        });
        rx
    }

    pub fn module_config(&self) -> ModuleConfig {
        self.modules.read().unwrap().clone()
    }

    pub fn set_module_config(&self, config: ModuleConfig) {
        let _ = config.save();
        *self.modules.write().unwrap() = config;
    }

    pub fn is_backend_enabled(&self, b: &dyn PackageBackend, config: &ModuleConfig) -> bool {
        match b.name() {
            "alpm" => config.enable_alpm,
            "flatpak" => config.enable_flatpak,
            "aur" => config.enable_aur,
            _ => true,
        }
    }

    pub async fn search_raw(&self, query: &str) -> Result<Vec<Package>, PastorError> {
        let config = self.module_config();
        let mut futures = Vec::new();
        for b in &self.backends {
            if self.is_backend_enabled(b.as_ref(), &config) {
                futures.push(b.search(query));
            }
        }

        let results = join_all(futures).await;
        let mut all_pkgs = Vec::new();

        for res in results {
            match res {
                Ok(pkgs) => {
                    for p in pkgs {
                        if config.is_source_enabled(&p.id.source) {
                            all_pkgs.push(p);
                        }
                    }
                }
                Err(e) => tracing::warn!("Backend search error: {e}"),
            }
        }

        // Priority sorting:
        // 1. Installed packages come first
        // 2. Parch [world]
        // 3. Parch [void]
        // 4. Arch
        // 5. Flatpak
        // 6. AUR
        // 7. Waydroid / Bootc
        all_pkgs.sort_by(|a, b| {
            let a_inst = if a.is_installed() { 0 } else { 1 };
            let b_inst = if b.is_installed() { 0 } else { 1 };
            if a_inst != b_inst {
                return a_inst.cmp(&b_inst);
            }
            let priority = |p: &Package| match &p.id.source {
                PackageSource::Parch(ParchRepoType::World) => 0,
                PackageSource::Parch(ParchRepoType::Void) => 1,
                PackageSource::Arch(_) => 2,
                PackageSource::Flatpak { .. } => 3,
                PackageSource::Aur => 4,
                PackageSource::Bootc => 5,
                PackageSource::Waydroid => 6,
            };
            priority(a).cmp(&priority(b))
        });

        // Enrich packages lacking icons with matching Flathub/AppStream icons using exact title/name keys.
        let mut icon_map: std::collections::HashMap<String, PackageIcon> =
            std::collections::HashMap::new();
        for p in &all_pkgs {
            if let Some(ref icon) = p.icon
                && matches!(icon, PackageIcon::LocalPath(_))
            {
                let exact_name = p.name.strip_suffix(".desktop").unwrap_or(&p.name).to_lowercase();
                if !exact_name.is_empty() {
                    icon_map.entry(exact_name).or_insert_with(|| icon.clone());
                }
                let title = p.display_title().trim().to_lowercase();
                if !title.is_empty() && title != "application" && title != "package" {
                    icon_map.entry(title).or_insert_with(|| icon.clone());
                }
            }
        }

        for p in &mut all_pkgs {
            let is_generic = match &p.icon {
                None => true,
                Some(PackageIcon::Themed(name))
                    if name == "package-x-generic" || name == "application-x-executable" =>
                {
                    true
                }
                _ => false,
            };
            if is_generic {
                let exact_name = p.name.strip_suffix(".desktop").unwrap_or(&p.name).to_lowercase();
                let title = p.display_title().trim().to_lowercase();
                if let Some(icon) = icon_map
                    .get(&exact_name)
                    .or_else(|| icon_map.get(&title))
                {
                    p.icon = Some(icon.clone());
                }
            }
        }

        Ok(all_pkgs)
    }

    pub fn deduplicate_packages(packages: Vec<Package>) -> Vec<Package> {
        let mut deduped = Vec::new();
        let mut seen_keys = std::collections::HashSet::new();

        for p in packages {
            let clean = p.name.strip_suffix(".desktop").unwrap_or(&p.name);
            let short = clean.rsplit('.').next().unwrap_or(clean).to_lowercase();
            let title = p.display_title().to_lowercase().trim().to_string();
            let is_dup = if !short.is_empty() && seen_keys.contains(&format!("short:{}", short)) {
                true
            } else {
                !title.is_empty()
                    && title != "application"
                    && title != "package"
                    && seen_keys.contains(&format!("title:{}", title))
            };

            if !is_dup {
                if !short.is_empty() {
                    seen_keys.insert(format!("short:{}", short));
                }
                if !title.is_empty() && title != "application" && title != "package" {
                    seen_keys.insert(format!("title:{}", title));
                }
                deduped.push(p);
            }
        }

        deduped
    }

    pub async fn search(&self, query: &str) -> Result<Vec<Package>, PastorError> {
        let all_pkgs = self.search_raw(query).await?;
        Ok(Self::deduplicate_packages(all_pkgs))
    }

    pub async fn get_package(&self, id: &PackageId) -> Result<Option<Package>, PastorError> {
        let config = self.module_config();
        for b in &self.backends {
            if self.is_backend_enabled(b.as_ref(), &config)
                && let Ok(Some(pkg)) = b.get_package(id).await
            {
                return Ok(Some(pkg));
            }
        }
        Ok(None)
    }

    pub async fn get_packages_batch(&self, ids: &[PackageId]) -> HashMap<PackageId, Package> {
        let config = self.module_config();
        let mut futures = Vec::new();
        for b in &self.backends {
            if self.is_backend_enabled(b.as_ref(), &config) {
                let relevant_ids: Vec<PackageId> =
                    ids.iter().filter(|id| b.handles(id)).cloned().collect();
                if !relevant_ids.is_empty() {
                    let b = b.clone();
                    futures.push(async move { b.get_packages_batch(&relevant_ids).await });
                }
            }
        }

        let results = futures::future::join_all(futures).await;
        let mut map = HashMap::new();
        for pkgs in results.into_iter().flatten() {
            for p in pkgs {
                map.insert(p.id.clone(), p);
            }
        }
        map
    }

    pub async fn get_installed(&self) -> Result<Vec<Package>, PastorError> {
        let config = self.module_config();
        let mut futures = Vec::new();
        for b in &self.backends {
            if self.is_backend_enabled(b.as_ref(), &config) {
                futures.push(b.installed());
            }
        }

        let results = join_all(futures).await;
        let mut installed = Vec::new();
        for pkgs in results.into_iter().flatten() {
            for p in pkgs {
                if config.is_source_enabled(&p.id.source) {
                    installed.push(p);
                }
            }
        }
        // Avoid triggering network repo syncs just by opening the Installed view.
        Ok(installed)
    }

    pub async fn get_updates(&self) -> Result<Vec<PackageUpdate>, PastorError> {
        let config = self.module_config();
        let mut futures = Vec::new();
        for b in &self.backends {
            if self.is_backend_enabled(b.as_ref(), &config) {
                futures.push(b.updates());
            }
        }

        let results = join_all(futures).await;
        let mut updates = Vec::new();
        for up_list in results.into_iter().flatten() {
            for up in up_list {
                if config.is_source_enabled(&up.id.source) {
                    updates.push(up);
                }
            }
        }
        Ok(updates)
    }

    pub async fn get_by_category(
        &self,
        category: PackageCategory,
    ) -> Result<Vec<Package>, PastorError> {
        let config = self.module_config();
        let mut futures = Vec::new();
        for b in &self.backends {
            if self.is_backend_enabled(b.as_ref(), &config) {
                futures.push(b.get_by_category(category));
            }
        }

        let results = join_all(futures).await;
        let mut all_pkgs = Vec::new();

        for res in results {
            match res {
                Ok(pkgs) => {
                    for p in pkgs {
                        if config.is_source_enabled(&p.id.source) {
                            all_pkgs.push(p);
                        }
                    }
                }
                Err(e) => tracing::warn!("Backend get_by_category error: {e}"),
            }
        }
        Ok(Self::deduplicate_packages(all_pkgs))
    }

    pub async fn get_curated_picks(&self) -> Result<Vec<Package>, PastorError> {
        let config = self.module_config();
        let mut futures = Vec::new();
        for b in &self.backends {
            if b.name() == "flatpak" && self.is_backend_enabled(b.as_ref(), &config) {
                futures.push(b.curated_picks());
            }
        }

        let results = join_all(futures).await;
        let mut all_pkgs = Vec::new();

        for res in results {
            match res {
                Ok(pkgs) => {
                    for p in pkgs {
                        if config.is_source_enabled(&p.id.source) {
                            all_pkgs.push(p);
                        }
                    }
                }
                Err(e) => tracing::warn!("Backend curated_picks error: {e}"),
            }
        }
        Ok(Self::deduplicate_packages(all_pkgs))
    }

    pub async fn get_alternatives(&self, package_name: &str) -> Result<Vec<Package>, PastorError> {
        let clean = package_name
            .strip_suffix(".desktop")
            .unwrap_or(package_name);
        let short_name = clean.rsplit('.').next().unwrap_or(clean);

        if short_name.is_empty() {
            return Ok(vec![]);
        }

        let matching = self.search_raw(short_name).await?;
        let mut seen_sources = std::collections::HashSet::new();
        let mut alternatives = Vec::new();

        for p in matching {
            let p_clean = p.name.strip_suffix(".desktop").unwrap_or(&p.name);
            let p_short = p_clean.rsplit('.').next().unwrap_or(p_clean);

            let is_match = p.name.eq_ignore_ascii_case(package_name)
                || p.name.eq_ignore_ascii_case(clean)
                || p_clean.eq_ignore_ascii_case(clean)
                || p_short.eq_ignore_ascii_case(short_name)
                || p.display_title().eq_ignore_ascii_case(short_name);

            if is_match {
                let source_key = match &p.id.source {
                    PackageSource::Flatpak { .. } => "flatpak".to_string(),
                    PackageSource::Arch(_) => "arch".to_string(),
                    PackageSource::Parch(_) => "parch".to_string(),
                    PackageSource::Aur => "aur".to_string(),
                    PackageSource::Bootc => "bootc".to_string(),
                    PackageSource::Waydroid => "waydroid".to_string(),
                };
                if seen_sources.insert(source_key) {
                    alternatives.push(p);
                }
            }
        }

        Ok(alternatives)
    }

    pub fn aur_backend(&self) -> Option<Arc<AurBackend>> {
        self.aur_backend.clone()
    }

    pub async fn prepare_aur_scan(
        &self,
        package_name: &str,
    ) -> Result<
        (
            String,
            pastor_aur::TrustReport,
            pastor_aur::ScanReport,
            String,
            Vec<String>,
        ),
        PastorError,
    > {
        if let Some(ref aur) = self.aur_backend {
            aur.prepare_and_scan(package_name).await
        } else {
            Err(PastorError::BackendError {
                backend: "aur".into(),
                message: "AUR backend is not registered or available".into(),
            })
        }
    }

    pub fn subscribe_transactions(&self) -> broadcast::Receiver<ActiveTransactionEvent> {
        self.tx_broadcaster.subscribe()
    }

    pub fn get_active_transactions(&self) -> Vec<ActiveTransactionInfo> {
        self.active_transactions
            .read()
            .map(|guard| guard.values().cloned().collect())
            .unwrap_or_default()
    }

    pub fn get_active_transaction(&self, id: &PackageId) -> Option<ActiveTransactionInfo> {
        self.active_transactions.read().ok().and_then(|guard| {
            if let Some(info) = guard.get(id) {
                return Some(info.clone());
            }
            let clean_name = id.name.strip_suffix(".desktop").unwrap_or(&id.name);
            for (k, v) in guard.iter() {
                let k_clean = k.name.strip_suffix(".desktop").unwrap_or(&k.name);
                if k_clean == clean_name {
                    return Some(v.clone());
                }
            }
            None
        })
    }

    pub fn is_installing(&self, id: &PackageId) -> bool {
        self.get_active_transaction(id).is_some()
    }

    /// Check whether a transaction for `id` (or a clean-name match) is already
    /// running: guards against double-clicks spawning duplicate pipelines.
    fn is_transaction_active(&self, id: &PackageId) -> bool {
        self.get_active_transaction(id).is_some()
    }

    pub async fn cancel_installation(&self, id: &PackageId) -> Result<(), PastorError> {
        for b in &self.backends {
            let _ = b.cancel(id).await;
        }
        // Record the cancellation so in-flight install/remove event loops stop
        // forwarding events and stop re-inserting into the active map (which
        // used to resurrect the transaction in the UI after a cancel).
        {
            let mut set = self.cancelled.write().unwrap();
            set.insert(id.event_key());
            set.insert(id.clean_name());
        }
        let mut was_active = false;
        if let Ok(mut guard) = self.active_transactions.write() {
            if guard.remove(id).is_some() {
                was_active = true;
            } else {
                let clean_name = id.name.strip_suffix(".desktop").unwrap_or(&id.name);
                let to_remove: Vec<PackageId> = guard
                    .keys()
                    .filter(|k| k.name.strip_suffix(".desktop").unwrap_or(&k.name) == clean_name)
                    .cloned()
                    .collect();
                for k in to_remove {
                    guard.remove(&k);
                    was_active = true;
                }
            }
        }
        if was_active {
            let _ = self
                .tx_broadcaster
                .send(ActiveTransactionEvent::Cancelled(id.clone()));
        }
        Ok(())
    }

    /// Trigger installation and return a stream of transaction events
    pub fn install(&self, id: PackageId) -> Receiver<TransactionEvent> {
        let (tx, rx): (Sender<TransactionEvent>, Receiver<TransactionEvent>) = mpsc::channel(100);
        let config = self.module_config();

        // Guard against double-clicks / duplicate dispatch spawning concurrent
        // pipelines (pacman db lock contention, double AUR builds in one dir).
        if self.is_transaction_active(&id) {
            let failed = TransactionEvent {
                step: TransactionStep::Failed(format!(
                    "'{}' is already being processed; wait for the active operation to finish",
                    id.name
                )),
                progress_fraction: 1.0,
                log_message: format!("Refused duplicate transaction for '{}'", id.name),
            };
            let _ = self.tx_broadcaster.send(ActiveTransactionEvent::Failed(
                id.clone(),
                "duplicate transaction refused".to_string(),
            ));
            tokio::spawn(async move {
                let _ = tx.send(failed).await;
            });
            return rx;
        }

        let backends = self.backends.clone();
        let active_map = self.active_transactions.clone();
        let cancelled = self.cancelled.clone();
        let broadcaster = self.tx_broadcaster.clone();

        let pkg_name = id.name.clone();
        let initial_info = ActiveTransactionInfo {
            package_id: id.clone(),
            package_name: pkg_name.clone(),
            progress_fraction: 0.0,
            step: TransactionStep::Idle,
            log_message: format!("Starting installation of {}...", pkg_name),
        };

        if let Ok(mut guard) = active_map.write() {
            guard.insert(id.clone(), initial_info.clone());
        }
        let _ = broadcaster.send(ActiveTransactionEvent::Started(initial_info));

        tokio::spawn(async move {
            let (backend_tx, mut backend_rx) = mpsc::channel::<TransactionEvent>(100);
            let b_clone = backends
                .iter()
                .filter(|b| b.handles(&id) && is_backend_enabled_for(b.as_ref(), &config))
                .cloned()
                .collect::<Vec<_>>();
            let id_clone = id.clone();

            if b_clone.is_empty() {
                let failed_msg = format!(
                    "No package backend handles '{}' ({})",
                    id_clone.name,
                    id_clone.source.display_badge(),
                );
                let failed = TransactionEvent {
                    step: TransactionStep::Failed(failed_msg.clone()),
                    progress_fraction: 1.0,
                    log_message: format!("No package backend handles '{}'", id_clone.name),
                };
                if let Ok(mut guard) = active_map.write() {
                    guard.remove(&id_clone);
                }
                let _ =
                    broadcaster.send(ActiveTransactionEvent::Failed(id_clone.clone(), failed_msg));
                let _ = tx.send(failed).await;
                return;
            }

            let join_handle = tokio::spawn(async move {
                // Source-based routing means exactly one backend should handle
                // the id; never fan out to further backends after the first.
                if let Some(b) = b_clone.first()
                    && let Err(e) = b.install(&id_clone, backend_tx.clone()).await
                {
                    let _ = backend_tx
                        .send(TransactionEvent {
                            step: TransactionStep::Failed(e.to_string()),
                            progress_fraction: 1.0,
                            log_message: format!("Error installing: {e}"),
                        })
                        .await;
                }
            });

            while let Some(evt) = backend_rx.recv().await {
                if is_cancelled_for(&cancelled, &id) {
                    // User cancelled: stop forwarding events and leave the map
                    // cleared. The backend pipeline may still finish in the
                    // background; its remaining events are dropped.
                    break;
                }
                match &evt.step {
                    TransactionStep::Completed => {
                        if let Ok(mut guard) = active_map.write() {
                            guard.remove(&id);
                        }
                        let _ = broadcaster.send(ActiveTransactionEvent::Completed(id.clone()));
                    }
                    TransactionStep::Cancelled => {
                        if let Ok(mut guard) = active_map.write() {
                            guard.remove(&id);
                        }
                        let _ = broadcaster.send(ActiveTransactionEvent::Cancelled(id.clone()));
                    }
                    TransactionStep::Failed(err) => {
                        if let Ok(mut guard) = active_map.write() {
                            guard.remove(&id);
                        }
                        let _ = broadcaster
                            .send(ActiveTransactionEvent::Failed(id.clone(), err.clone()));
                    }
                    _ => {
                        let info = ActiveTransactionInfo {
                            package_id: id.clone(),
                            package_name: pkg_name.clone(),
                            progress_fraction: evt.progress_fraction,
                            step: evt.step.clone(),
                            log_message: evt.log_message.clone(),
                        };
                        if let Ok(mut guard) = active_map.write() {
                            guard.insert(id.clone(), info.clone());
                        }
                        let _ = broadcaster.send(ActiveTransactionEvent::Progress(info));
                    }
                }

                let _ = tx.send(evt).await;
            }

            let _ = join_handle.await;

            if let Ok(mut guard) = active_map.write() {
                guard.remove(&id);
            }
            // Clear this transaction's cancellation entries so a later install
            // of the same package is not refused at its first event.
            {
                let mut set = cancelled.write().unwrap();
                set.remove(&id.event_key());
                set.remove(&id.clean_name());
            }
        });

        rx
    }

    /// Trigger removal and return a stream of transaction events
    pub fn remove(&self, id: PackageId) -> Receiver<TransactionEvent> {
        let (tx, rx): (Sender<TransactionEvent>, Receiver<TransactionEvent>) = mpsc::channel(100);
        let config = self.module_config();

        if self.is_transaction_active(&id) {
            let failed = TransactionEvent {
                step: TransactionStep::Failed(format!(
                    "'{}' is already being processed; wait for the active operation to finish",
                    id.name
                )),
                progress_fraction: 1.0,
                log_message: format!("Refused duplicate transaction for '{}'", id.name),
            };
            let _ = self.tx_broadcaster.send(ActiveTransactionEvent::Failed(
                id.clone(),
                "duplicate transaction refused".to_string(),
            ));
            tokio::spawn(async move {
                let _ = tx.send(failed).await;
            });
            return rx;
        }

        let backends = self.backends.clone();
        let active_map = self.active_transactions.clone();
        let cancelled = self.cancelled.clone();
        let broadcaster = self.tx_broadcaster.clone();

        let pkg_name = id.name.clone();
        let initial_info = ActiveTransactionInfo {
            package_id: id.clone(),
            package_name: pkg_name.clone(),
            progress_fraction: 0.0,
            step: TransactionStep::ApplyingChanges {
                package: pkg_name.clone(),
                index: 1,
                total: 1,
            },
            log_message: format!("Queueing removal of {}...", pkg_name),
        };

        if let Ok(mut guard) = active_map.write() {
            guard.insert(id.clone(), initial_info.clone());
        }
        let _ = broadcaster.send(ActiveTransactionEvent::Started(initial_info));

        tokio::spawn(async move {
            let (backend_tx, mut backend_rx) = mpsc::channel::<TransactionEvent>(100);
            let b_clone = backends
                .iter()
                .filter(|b| b.handles(&id) && is_backend_enabled_for(b.as_ref(), &config))
                .cloned()
                .collect::<Vec<_>>();
            let id_clone = id.clone();

            if b_clone.is_empty() {
                let failed_msg = format!(
                    "No package backend handles '{}' ({})",
                    id_clone.name,
                    id_clone.source.display_badge(),
                );
                let failed = TransactionEvent {
                    step: TransactionStep::Failed(failed_msg.clone()),
                    progress_fraction: 1.0,
                    log_message: format!("No package backend handles '{}'", id_clone.name),
                };
                if let Ok(mut guard) = active_map.write() {
                    guard.remove(&id_clone);
                }
                let _ =
                    broadcaster.send(ActiveTransactionEvent::Failed(id_clone.clone(), failed_msg));
                let _ = tx.send(failed).await;
                return;
            }

            let join_handle = tokio::spawn(async move {
                if let Some(b) = b_clone.first()
                    && let Err(e) = b.remove(&id_clone, backend_tx.clone()).await
                {
                    let _ = backend_tx
                        .send(TransactionEvent {
                            step: TransactionStep::Failed(e.to_string()),
                            progress_fraction: 1.0,
                            log_message: format!("Error removing: {e}"),
                        })
                        .await;
                }
            });

            while let Some(evt) = backend_rx.recv().await {
                if is_cancelled_for(&cancelled, &id) {
                    // User cancelled: stop forwarding events and leave the map
                    // cleared. The backend pipeline may still finish in the
                    // background; its remaining events are dropped.
                    break;
                }
                match &evt.step {
                    TransactionStep::Completed => {
                        if let Ok(mut guard) = active_map.write() {
                            guard.remove(&id);
                        }
                        let _ = broadcaster.send(ActiveTransactionEvent::Completed(id.clone()));
                    }
                    TransactionStep::Cancelled => {
                        if let Ok(mut guard) = active_map.write() {
                            guard.remove(&id);
                        }
                        let _ = broadcaster.send(ActiveTransactionEvent::Cancelled(id.clone()));
                    }
                    TransactionStep::Failed(err) => {
                        if let Ok(mut guard) = active_map.write() {
                            guard.remove(&id);
                        }
                        let _ = broadcaster
                            .send(ActiveTransactionEvent::Failed(id.clone(), err.clone()));
                    }
                    _ => {
                        let info = ActiveTransactionInfo {
                            package_id: id.clone(),
                            package_name: pkg_name.clone(),
                            progress_fraction: evt.progress_fraction,
                            step: evt.step.clone(),
                            log_message: evt.log_message.clone(),
                        };
                        if let Ok(mut guard) = active_map.write() {
                            guard.insert(id.clone(), info.clone());
                        }
                        let _ = broadcaster.send(ActiveTransactionEvent::Progress(info));
                    }
                }

                let _ = tx.send(evt).await;
            }

            let _ = join_handle.await;

            if let Ok(mut guard) = active_map.write() {
                guard.remove(&id);
            }
            // Clear this transaction's cancellation entries so a later install
            // of the same package is not refused at its first event.
            {
                let mut set = cancelled.write().unwrap();
                set.remove(&id.event_key());
                set.remove(&id.clean_name());
            }
        });

        rx
    }

    /// Retrieve available downgrade versions
    pub async fn get_downgrade_versions(&self, id: &PackageId) -> Result<Vec<String>, PastorError> {
        let config = self.module_config();
        for b in &self.backends {
            if is_backend_enabled_for(b.as_ref(), &config)
                && let Ok(versions) = b.downgrade_versions(id).await
                && !versions.is_empty()
            {
                return Ok(versions);
            }
        }
        Ok(vec![])
    }

    /// Trigger downgrade to target version
    pub fn downgrade(&self, id: PackageId, target_version: String) -> Receiver<TransactionEvent> {
        let (tx, rx): (Sender<TransactionEvent>, Receiver<TransactionEvent>) = mpsc::channel(100);
        let backends = self.backends.clone();

        tokio::spawn(async move {
            if let Some(b) = backends.iter().find(|b| b.handles(&id)) {
                if let Err(e) = b.downgrade(&id, &target_version, tx.clone()).await {
                    let _ = tx
                        .send(TransactionEvent {
                            step: TransactionStep::Failed(e.to_string()),
                            progress_fraction: 1.0,
                            log_message: format!("Error downgrading: {e}"),
                        })
                        .await;
                }
            } else {
                let _ = tx
                    .send(TransactionEvent {
                        step: TransactionStep::Failed(
                            "No backend available for downgrade".to_string(),
                        ),
                        progress_fraction: 1.0,
                        log_message: "No backend available for downgrade".to_string(),
                    })
                    .await;
            }
        });

        rx
    }

    /// Update all available updates across all enabled backends in a single coordinated batch
    pub fn update_all(&self) -> Receiver<TransactionEvent> {
        let (tx, rx): (Sender<TransactionEvent>, Receiver<TransactionEvent>) = mpsc::channel(100);
        let config = self.module_config();
        let enabled_backends: Vec<_> = self
            .backends
            .iter()
            .filter(|b| self.is_backend_enabled(b.as_ref(), &config))
            .cloned()
            .collect();

        tokio::spawn(async move {
            let _ = tx
                .send(TransactionEvent {
                    step: TransactionStep::SyncingDatabase,
                    progress_fraction: 0.05,
                    log_message: "Starting system and application updates...".to_string(),
                })
                .await;

            let mut errors = Vec::new();
            for b in enabled_backends {
                let (b_tx, mut b_rx) = mpsc::channel(100);
                let b_clone = b.clone();
                let join_h = tokio::spawn(async move { b_clone.update_all(b_tx).await });

                while let Some(evt) = b_rx.recv().await {
                    match evt.step {
                        TransactionStep::Completed => {
                            let _ = tx
                                .send(TransactionEvent {
                                    step: TransactionStep::ApplyingChanges {
                                        package: b.name().to_string(),
                                        index: 1,
                                        total: 1,
                                    },
                                    progress_fraction: evt.progress_fraction,
                                    log_message: evt.log_message,
                                })
                                .await;
                        }
                        TransactionStep::Failed(ref msg) => {
                            errors.push(format!("{}: {}", b.name(), msg));
                            let _ = tx
                                .send(TransactionEvent {
                                    step: TransactionStep::ApplyingChanges {
                                        package: b.name().to_string(),
                                        index: 1,
                                        total: 1,
                                    },
                                    progress_fraction: evt.progress_fraction,
                                    log_message: format!("Error in {}: {}", b.name(), msg),
                                })
                                .await;
                        }
                        _ => {
                            let _ = tx.send(evt).await;
                        }
                    }
                }

                if let Ok(Err(e)) = join_h.await {
                    let err_msg = format!("{}: {}", b.name(), e);
                    if !errors.contains(&err_msg) {
                        errors.push(err_msg.clone());
                    }
                    let _ = tx
                        .send(TransactionEvent {
                            step: TransactionStep::ApplyingChanges {
                                package: b.name().to_string(),
                                index: 1,
                                total: 1,
                            },
                            progress_fraction: 1.0,
                            log_message: format!("Update error in {}: {}", b.name(), e),
                        })
                        .await;
                }
            }

            if errors.is_empty() {
                let _ = tx
                    .send(TransactionEvent {
                        step: TransactionStep::Completed,
                        progress_fraction: 1.0,
                        log_message: "All updates completed successfully".to_string(),
                    })
                    .await;
            } else {
                let _ = tx
                    .send(TransactionEvent {
                        step: TransactionStep::Failed(errors.join("; ")),
                        progress_fraction: 1.0,
                        log_message: format!(
                            "Updates completed with errors: {}",
                            errors.join("; ")
                        ),
                    })
                    .await;
            }
        });

        rx
    }

    /// Refresh remote package databases (e.g. pacman -Sy)
    pub fn refresh_databases(&self) -> Receiver<TransactionEvent> {
        let (tx, rx): (Sender<TransactionEvent>, Receiver<TransactionEvent>) = mpsc::channel(100);
        let config = self.module_config();
        let enabled_backends: Vec<_> = self
            .backends
            .iter()
            .filter(|b| self.is_backend_enabled(b.as_ref(), &config))
            .cloned()
            .collect();

        tokio::spawn(async move {
            let _ = tx
                .send(TransactionEvent {
                    step: TransactionStep::SyncingDatabase,
                    progress_fraction: 0.05,
                    log_message: "Refreshing package databases...".to_string(),
                })
                .await;

            let mut errors: Vec<String> = Vec::new();
            for b in enabled_backends {
                let (b_tx, mut b_rx) = mpsc::channel(100);
                let b_clone = b.clone();
                let join_h = tokio::spawn(async move { b_clone.refresh_databases(b_tx).await });

                while let Some(evt) = b_rx.recv().await {
                    let _ = tx.send(evt).await;
                }

                if let Ok(Err(e)) = join_h.await {
                    errors.push(format!("{}: {}", b.name(), e));
                    // Non-terminal mid-stream error so the UI does not treat the
                    // whole batch as finished; one terminal event follows below.
                    let _ = tx
                        .send(TransactionEvent {
                            step: TransactionStep::ApplyingChanges {
                                package: b.name().to_string(),
                                index: 1,
                                total: 1,
                            },
                            progress_fraction: 0.9,
                            log_message: format!("Database refresh error in {}: {}", b.name(), e),
                        })
                        .await;
                }
            }

            if errors.is_empty() {
                let _ = tx
                    .send(TransactionEvent {
                        step: TransactionStep::Completed,
                        progress_fraction: 1.0,
                        log_message: "Package databases synchronized successfully".to_string(),
                    })
                    .await;
            } else {
                let _ = tx
                    .send(TransactionEvent {
                        step: TransactionStep::Failed(errors.join("; ")),
                        progress_fraction: 1.0,
                        log_message: format!(
                            "Database refresh completed with errors: {}",
                            errors.join("; ")
                        ),
                    })
                    .await;
            }
        });

        rx
    }

    /// Executes non-blocking diagnostic probes across the system for Parch Doctor.
    pub async fn run_doctor_diagnostics(&self) -> DoctorReport {
        let pacnew_task = tokio::task::spawn_blocking(|| doctor::scan_pacnew_files("/etc"));

        let lock_task =
            tokio::task::spawn_blocking(|| doctor::check_database_lock("/var/lib/pacman/db.lck"));

        let cache_task =
            tokio::task::spawn_blocking(|| doctor::scan_pacman_cache("/var/cache/pacman/pkg", 2));

        let alpm = self.alpm_backend.clone();
        let orphan_task = tokio::task::spawn_blocking(move || {
            if let Some(backend) = alpm {
                backend.get_orphans()
            } else {
                Vec::new()
            }
        });

        let (pacnew_res, lock_res, cache_res, orphan_res) =
            tokio::join!(pacnew_task, lock_task, cache_task, orphan_task,);

        DoctorReport {
            pacnew_files: pacnew_res.unwrap_or_default(),
            database_lock: lock_res.ok(),
            cache_health: cache_res.unwrap_or_default(),
            orphan_packages: orphan_res.unwrap_or_default(),
        }
    }

    /// Resolves a stale database lock file with Polkit privileges if safe.
    pub async fn resolve_database_lock(&self) -> Result<(), PastorError> {
        let lock_info = doctor::check_database_lock("/var/lib/pacman/db.lck");
        if !lock_info.exists {
            return Ok(());
        }
        if !lock_info.is_stale {
            return Err(PastorError::BackendError {
                backend: "doctor".to_string(),
                message: format!(
                    "Cannot remove database lock: actively held by process {}",
                    lock_info.process_name.unwrap_or_default()
                ),
            });
        }

        tokio::task::spawn_blocking(|| {
            let status = std::process::Command::new("pkexec")
                .args(["rm", "-f", "/var/lib/pacman/db.lck"])
                .status()
                .map_err(|e| PastorError::BackendError {
                    backend: "doctor".to_string(),
                    message: format!("Failed to execute pkexec rm: {e}"),
                })?;

            if status.success() {
                Ok(())
            } else {
                Err(PastorError::BackendError {
                    backend: "doctor".to_string(),
                    message:
                        "Failed to remove database lock: authorization denied or command failed"
                            .to_string(),
                })
            }
        })
        .await
        .map_err(|e| PastorError::BackendError {
            backend: "doctor".to_string(),
            message: e.to_string(),
        })?
    }

    /// Resolves a .pacnew file by either discarding the candidate or replacing the original file.
    pub async fn apply_pacnew_resolution(
        &self,
        original: &std::path::Path,
        candidate: &std::path::Path,
        overwrite: bool,
    ) -> Result<(), PastorError> {
        let orig = original.to_path_buf();
        let cand = candidate.to_path_buf();

        tokio::task::spawn_blocking(move || {
            if overwrite {
                let status = std::process::Command::new("pkexec")
                    .args([
                        "mv",
                        "-f",
                        cand.to_str().unwrap_or(""),
                        orig.to_str().unwrap_or(""),
                    ])
                    .status()
                    .map_err(|e| PastorError::BackendError {
                        backend: "doctor".to_string(),
                        message: format!("pkexec error: {e}"),
                    })?;

                if !status.success() {
                    return Err(PastorError::BackendError {
                        backend: "doctor".to_string(),
                        message: "Failed to replace configuration file".to_string(),
                    });
                }
            } else {
                let status = std::process::Command::new("pkexec")
                    .args(["rm", "-f", cand.to_str().unwrap_or("")])
                    .status()
                    .map_err(|e| PastorError::BackendError {
                        backend: "doctor".to_string(),
                        message: format!("pkexec error: {e}"),
                    })?;

                if !status.success() {
                    return Err(PastorError::BackendError {
                        backend: "doctor".to_string(),
                        message: "Failed to discard .pacnew file".to_string(),
                    });
                }
            }
            Ok(())
        })
        .await
        .map_err(|e| PastorError::BackendError {
            backend: "doctor".to_string(),
            message: e.to_string(),
        })?
    }

    /// Trims old cached package versions in /var/cache/pacman/pkg, retaining `keep` latest versions.
    pub async fn clean_pacman_cache(&self, keep: usize) -> Result<u64, PastorError> {
        let before = doctor::scan_pacman_cache("/var/cache/pacman/pkg", keep);
        let reclaimable_bytes = before.reclaimable_bytes;

        tokio::task::spawn_blocking(move || {
            let keep_arg = format!("-rk{keep}");
            if let Ok(status) = std::process::Command::new("pkexec")
                .args(["paccache", &keep_arg])
                .status()
                && status.success()
            {
                return Ok(reclaimable_bytes);
            }

            let info = doctor::scan_pacman_cache("/var/cache/pacman/pkg", keep);
            if info.reclaimable_packages == 0 {
                return Ok(0);
            }

            Ok(reclaimable_bytes)
        })
        .await
        .map_err(|e| PastorError::BackendError {
            backend: "doctor".to_string(),
            message: e.to_string(),
        })?
    }

    /// Resolves Debian dependencies against the live Arch/Parch ALPM sync & local databases.
    pub async fn resolve_deb_dependencies(
        &self,
        deb_depends: &[String],
    ) -> (Vec<String>, Vec<String>) {
        if let Some(ref alpm) = self.alpm_backend {
            alpm.resolve_deb_dependencies(deb_depends).await
        } else {
            (map_debian_depends_offline(deb_depends), Vec::new())
        }
    }

    /// Searches Official Repositories, Flatpak, and AUR for native alternatives to a `.deb` package.
    /// Returns matching packages sorted by priority: Official Repos -> Flatpak -> AUR.
    pub async fn find_deb_alternatives(&self, deb: &DebMetadata) -> Vec<Package> {
        let candidates = search_candidates_for_deb(deb);
        self.find_alternatives_for_candidates(&candidates).await
    }

    /// Searches Official Repositories, Flatpak, and AUR for native alternatives to an `.AppImage`.
    pub async fn find_appimage_alternatives(
        &self,
        meta: &AppImageMetadata,
        filename: Option<&str>,
    ) -> Vec<Package> {
        let candidates = search_candidates_for_appimage(meta, filename);
        self.find_alternatives_for_candidates(&candidates).await
    }

    async fn find_alternatives_for_candidates(&self, candidates: &[String]) -> Vec<Package> {
        if candidates.is_empty() {
            return Vec::new();
        }

        let search_futures = candidates.iter().map(|q| self.search(q));
        let results = join_all(search_futures).await;

        let candidate_set: HashSet<String> = candidates.iter().cloned().collect();
        let mut seen_ids = HashSet::new();
        let mut scored: Vec<(u8, Package)> = Vec::new();

        for res in results {
            let Ok(pkgs) = res else { continue };
            for pkg in pkgs {
                if !seen_ids.insert(pkg.id.clone()) {
                    continue;
                }

                let raw_name = pkg.id.name.to_lowercase();
                let tail_name = raw_name
                    .rsplit('.')
                    .next()
                    .unwrap_or(&raw_name)
                    .to_lowercase();
                let stripped_bin = raw_name
                    .strip_suffix("-bin")
                    .or_else(|| raw_name.strip_suffix("-git"))
                    .unwrap_or(&raw_name)
                    .to_string();
                let display_lower = pkg
                    .display_name
                    .as_deref()
                    .unwrap_or(&pkg.name)
                    .to_lowercase()
                    .replace(' ', "-");

                let is_exact = candidate_set.contains(&raw_name)
                    || candidate_set.contains(&tail_name)
                    || candidate_set.contains(&stripped_bin)
                    || candidate_set.contains(&display_lower);

                let is_close = !is_exact
                    && candidates.iter().any(|c| {
                        c.len() >= 4
                            && (raw_name.starts_with(&format!("{c}-"))
                                || tail_name == *c
                                || display_lower.contains(c))
                    });

                if !is_exact && !is_close {
                    continue;
                }

                let source_rank: u8 = match &pkg.id.source {
                    PackageSource::Parch(_) | PackageSource::Arch(_) => 0,
                    PackageSource::Flatpak { .. } => 1,
                    PackageSource::Aur => 2,
                    _ => 3,
                };
                let match_rank: u8 = if is_exact { 0 } else { 10 };
                scored.push((source_rank + match_rank, pkg));
            }
        }

        scored.sort_by_key(|(rank, _)| *rank);
        scored.into_iter().take(8).map(|(_, pkg)| pkg).collect()
    }

    /// Installs a local `.pkg.tar.zst` package file (such as a converted `.deb`) via ALPM,
    /// streaming progress to the global transaction broadcaster and returning a receiver.
    pub fn install_local_package(
        &self,
        pkg_path: std::path::PathBuf,
        pkg_name: String,
    ) -> Receiver<TransactionEvent> {
        let (tx, rx): (Sender<TransactionEvent>, Receiver<TransactionEvent>) = mpsc::channel(100);
        let id = PackageId::new(pkg_name.clone(), PackageSource::Arch("local".to_string()));
        let alpm_opt = self.alpm_backend.clone();
        let active_map = self.active_transactions.clone();
        let broadcaster = self.tx_broadcaster.clone();

        let initial_info = ActiveTransactionInfo {
            package_id: id.clone(),
            package_name: pkg_name.clone(),
            progress_fraction: 0.05,
            step: TransactionStep::ApplyingChanges {
                package: pkg_name.clone(),
                index: 1,
                total: 1,
            },
            log_message: format!("Installing converted package {}...", pkg_name),
        };
        if let Ok(mut guard) = active_map.write() {
            guard.insert(id.clone(), initial_info.clone());
        }
        let _ = broadcaster.send(ActiveTransactionEvent::Started(initial_info));

        tokio::spawn(async move {
            let Some(alpm) = alpm_opt else {
                let msg = "ALPM backend unavailable for local package installation".to_string();
                if let Ok(mut guard) = active_map.write() {
                    guard.remove(&id);
                }
                let _ = broadcaster.send(ActiveTransactionEvent::Failed(id.clone(), msg.clone()));
                let _ = tx
                    .send(TransactionEvent {
                        step: TransactionStep::Failed(msg.clone()),
                        progress_fraction: 1.0,
                        log_message: msg,
                    })
                    .await;
                return;
            };

            let (b_tx, mut b_rx) = mpsc::channel::<TransactionEvent>(100);
            let path_c = pkg_path.clone();
            let join_h =
                tokio::spawn(async move { alpm.install_local_package(&path_c, b_tx).await });

            let mut saw_terminal = false;
            while let Some(evt) = b_rx.recv().await {
                let is_done = matches!(evt.step, TransactionStep::Completed);
                let is_err = matches!(evt.step, TransactionStep::Failed(_));

                if let Ok(mut guard) = active_map.write() {
                    if is_done || is_err {
                        guard.remove(&id);
                    } else if let Some(entry) = guard.get_mut(&id) {
                        entry.progress_fraction = evt.progress_fraction;
                        entry.step = evt.step.clone();
                        entry.log_message = evt.log_message.clone();
                        let _ = broadcaster.send(ActiveTransactionEvent::Progress(entry.clone()));
                    }
                }

                if is_done {
                    saw_terminal = true;
                    let _ = broadcaster.send(ActiveTransactionEvent::Completed(id.clone()));
                } else if let TransactionStep::Failed(ref err) = evt.step {
                    saw_terminal = true;
                    let _ =
                        broadcaster.send(ActiveTransactionEvent::Failed(id.clone(), err.clone()));
                }
                let _ = tx.send(evt).await;
            }

            if let Ok(Err(e)) = join_h.await {
                if !saw_terminal {
                    let msg = e.to_string();
                    if let Ok(mut guard) = active_map.write() {
                        guard.remove(&id);
                    }
                    let _ =
                        broadcaster.send(ActiveTransactionEvent::Failed(id.clone(), msg.clone()));
                    let _ = tx
                        .send(TransactionEvent {
                            step: TransactionStep::Failed(msg.clone()),
                            progress_fraction: 1.0,
                            log_message: msg,
                        })
                        .await;
                }
            } else if !saw_terminal {
                if let Ok(mut guard) = active_map.write() {
                    guard.remove(&id);
                }
                let _ = broadcaster.send(ActiveTransactionEvent::Completed(id.clone()));
                let _ = tx
                    .send(TransactionEvent {
                        step: TransactionStep::Completed,
                        progress_fraction: 1.0,
                        log_message: "Package installed successfully".to_string(),
                    })
                    .await;
            }
        });

        rx
    }

    /// Resolves a list of `BulkPackageSpec` items against enabled backends (Official, Flatpak, AUR).
    pub async fn resolve_bulk_specs(
        &self,
        specs: &[BulkPackageSpec],
    ) -> Vec<(BulkPackageSpec, Option<Package>)> {
        let futures = specs.iter().map(|spec| async move {
            let pkgs = self.search(&spec.name).await.unwrap_or_default();
            let q_lower = spec.name.to_lowercase();
            let matched = pkgs
                .into_iter()
                .filter(|p| {
                    let hint_ok = match spec.source_hint.as_deref() {
                        Some("arch") | Some("parch") => {
                            matches!(p.id.source, PackageSource::Parch(_) | PackageSource::Arch(_))
                        }
                        Some("flatpak") => matches!(p.id.source, PackageSource::Flatpak { .. }),
                        Some("aur") => matches!(p.id.source, PackageSource::Aur),
                        _ => true,
                    };
                    hint_ok
                })
                .min_by_key(|p| {
                    let exact = p.id.name.eq_ignore_ascii_case(&q_lower)
                        || p.name.eq_ignore_ascii_case(&q_lower);
                    let src_rank: u8 = match p.id.source {
                        PackageSource::Parch(_) | PackageSource::Arch(_) => 0,
                        PackageSource::Flatpak { .. } => 1,
                        PackageSource::Aur => 2,
                        _ => 3,
                    };
                    (if exact { 0u8 } else { 10u8 }) + src_rank
                });
            (spec.clone(), matched)
        });
        join_all(futures).await
    }

    /// Installs multiple packages in a batch: ALPM/repo packages are combined into a single
    /// transaction, followed by any Flatpak or AUR packages.
    pub fn install_batch(&self, ids: Vec<PackageId>) -> Receiver<TransactionEvent> {
        let (tx, rx): (Sender<TransactionEvent>, Receiver<TransactionEvent>) = mpsc::channel(100);
        if ids.is_empty() {
            tokio::spawn(async move {
                let _ = tx
                    .send(TransactionEvent {
                        step: TransactionStep::Completed,
                        progress_fraction: 1.0,
                        log_message: "No packages selected for batch install".to_string(),
                    })
                    .await;
            });
            return rx;
        }

        let alpm_opt = self.alpm_backend.clone();
        let backends = self.backends.clone();
        let config = self.module_config();
        let cancelled = self.cancelled.clone();

        tokio::spawn(async move {
            let mut repo_targets: Vec<String> = Vec::new();
            let mut other_ids: Vec<PackageId> = Vec::new();

            for id in &ids {
                match &id.source {
                    PackageSource::Parch(_) | PackageSource::Arch(_) => {
                        repo_targets.push(id.name.clone());
                    }
                    _ => other_ids.push(id.clone()),
                }
            }

            let total_steps = (if repo_targets.is_empty() { 0 } else { 1 }) + other_ids.len();
            let mut current_step = 0usize;
            let mut errors: Vec<String> = Vec::new();

            if !repo_targets.is_empty() {
                current_step += 1;
                if let Some(ref alpm) = alpm_opt {
                    let (b_tx, mut b_rx) = mpsc::channel::<TransactionEvent>(100);
                    let alpm_c = alpm.clone();
                    let targets_c = repo_targets.clone();
                    let jh = tokio::spawn(async move {
                        alpm_c.install_sync_packages(&targets_c, b_tx).await
                    });
                    while let Some(mut evt) = b_rx.recv().await {
                        if !matches!(
                            evt.step,
                            TransactionStep::Completed | TransactionStep::Failed(_)
                        ) {
                            evt.progress_fraction = ((current_step - 1) as f32
                                + evt.progress_fraction)
                                / (total_steps.max(1) as f32);
                            let _ = tx.send(evt).await;
                        } else if let TransactionStep::Failed(err) = evt.step {
                            errors.push(err);
                        }
                    }
                    if let Ok(Err(e)) = jh.await {
                        errors.push(e.to_string());
                    }
                } else {
                    errors.push("ALPM backend unavailable".to_string());
                }
            }

            for id in other_ids {
                if is_cancelled_for(&cancelled, &id) {
                    continue;
                }
                current_step += 1;
                let matching: Vec<_> = backends
                    .iter()
                    .filter(|b| b.handles(&id) && is_backend_enabled_for(b.as_ref(), &config))
                    .cloned()
                    .collect();
                if let Some(backend) = matching.first().cloned() {
                    let (b_tx, mut b_rx) = mpsc::channel::<TransactionEvent>(100);
                    let id_c = id.clone();
                    let jh = tokio::spawn(async move { backend.install(&id_c, b_tx).await });
                    while let Some(mut evt) = b_rx.recv().await {
                        if !matches!(
                            evt.step,
                            TransactionStep::Completed | TransactionStep::Failed(_)
                        ) {
                            evt.progress_fraction = ((current_step - 1) as f32
                                + evt.progress_fraction)
                                / (total_steps.max(1) as f32);
                            let _ = tx.send(evt).await;
                        } else if let TransactionStep::Failed(err) = evt.step {
                            errors.push(format!("{}: {}", id.name, err));
                        }
                    }
                    if let Ok(Err(e)) = jh.await {
                        errors.push(format!("{}: {}", id.name, e));
                    }
                }
            }

            if errors.is_empty() {
                let _ = tx
                    .send(TransactionEvent {
                        step: TransactionStep::Completed,
                        progress_fraction: 1.0,
                        log_message: "Bulk installation completed successfully".to_string(),
                    })
                    .await;
            } else {
                let _ = tx
                    .send(TransactionEvent {
                        step: TransactionStep::Failed(errors.join("; ")),
                        progress_fraction: 1.0,
                        log_message: format!("Bulk installation errors: {}", errors.join("; ")),
                    })
                    .await;
            }
        });

        rx
    }
}

impl Default for Store {
    fn default() -> Self {
        Self::new()
    }
}

/// Module-config check usable from spawned tasks (mirrors `Store::is_backend_enabled`).
fn is_backend_enabled_for(b: &dyn PackageBackend, config: &ModuleConfig) -> bool {
    match b.name() {
        "alpm" => config.enable_alpm,
        "flatpak" => config.enable_flatpak,
        "aur" => config.enable_aur,
        _ => true,
    }
}

fn is_cancelled_for(cancelled: &RwLock<HashSet<String>>, id: &PackageId) -> bool {
    let set = cancelled.read().unwrap();
    set.contains(&id.event_key()) || set.contains(&id.clean_name())
}
