pub mod appimage;
pub mod backend;
pub mod bulk;
pub mod cache;
pub mod deb;
pub mod doctor;
pub mod error;
pub mod locale;
pub mod package;
pub mod secureboot;
pub mod snapshot;
pub mod transaction;

pub use appimage::{
    AppImageMetadata, AppImageOwner, AppImageType, InstalledAppImage, inspect_appimage,
    install_appimage, launch_appimage, list_installed_appimages, search_candidates_for_appimage,
    uninstall_appimage, update_appimage,
};

pub use backend::PackageBackend;
pub use bulk::{parse_bulk_query, parse_tuxmate_json, BulkPackageSpec};
pub use cache::{cleanup_stale_caches, pastor_cache_dir, read_cache_file, write_cache_file};
pub use deb::{
    DebMetadata, convert_deb_to_pkg, host_arch, inspect_deb, map_debian_arch,
    map_debian_dep_candidates, map_debian_depends_offline, sanitize_arch_pkgname,
    sanitize_arch_pkgver, search_candidates_for_deb,
};
pub use doctor::{
    CacheHealthInfo, DatabaseLockInfo, DoctorReport, OrphanPackage, PacnewFile, PacnewKind,
    check_database_lock, generate_diff, parse_pacman_pkg_filename, scan_pacman_cache,
    scan_pacnew_files,
};
pub use error::PastorError;
pub use locale::{
    LocaleMatcher, LocalizedDescription, LocalizedField, PoCatalog, active_language, clean_locale,
    is_persian, is_rtl, is_rtl_language, persian_po_catalog, set_language, set_persian_mode, tr,
    tr_static,
};
pub use package::{
    ModuleConfig, Package, PackageCategory, PackageIcon, PackageId, PackageSource, PackageState,
    PackageUpdate, ParchRepoType, format_size,
};
pub use secureboot::{
    Bootloader, FirmwareState, MIN_MOK_PASSWORD_LEN, PARCH_SECUREBOOT_BIN,
    PARCH_SECUREBOOT_PACKAGE, SecureBootMode, SecureBootStatus, detect_local_secureboot_status,
    is_parch_secureboot_installed, parse_secureboot_status, validate_enable_args,
    validate_esp_path, validate_mok_password,
};
pub use snapshot::{NullSnapshotBackend, SnapshotBackend, SnapshotInfo};
pub use transaction::{TransactionEvent, TransactionStep, TxEventReceiver};
