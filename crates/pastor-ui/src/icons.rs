use gtk4::IconTheme;
use gtk4::gdk::Display;
use pastor_core::PackageCategory;

/// Standardized icon scale across all views (VIS-001)
#[allow(dead_code)]
pub const ICON_SIZE_SM: i32 = 32;
pub const ICON_SIZE_MD: i32 = 48;
#[allow(dead_code)]
pub const ICON_SIZE_LG: i32 = 80;
pub const ICON_SIZE_XL: i32 = 96;

/// Resolve an icon name from a prioritized list of candidates that exists in the current theme.
pub fn resolve_icon(candidates: &[&str]) -> String {
    if let Some(display) = Display::default() {
        let theme = IconTheme::for_display(&display);
        for candidate in candidates {
            if theme.has_icon(candidate) {
                return (*candidate).to_string();
            }
        }
    }
    candidates
        .last()
        .copied()
        .unwrap_or("package-x-generic")
        .to_string()
}

/// Resolve a package themed icon, falling back to a clean executable icon if missing or if package-x-generic
pub fn resolve_package_theme_icon(name: &str) -> String {
    if name.is_empty() || name == "package-x-generic" {
        return "application-x-executable".to_string();
    }
    if let Some(display) = Display::default() {
        let theme = IconTheme::for_display(&display);
        if theme.has_icon(name) {
            return name.to_string();
        }
    }
    "application-x-executable".to_string()
}

pub fn update_icon() -> String {
    resolve_icon(&[
        "system-software-update-symbolic",
        "software-update-available-symbolic",
        "system-software-update",
        "view-refresh-symbolic",
    ])
}

pub fn explore_icon() -> String {
    resolve_icon(&[
        "starred-symbolic",
        "star-new-symbolic",
        "emblem-favorite-symbolic",
        "emblem-favorite",
    ])
}

pub fn installed_icon() -> String {
    resolve_icon(&[
        "system-software-install-symbolic",
        "package-x-generic-symbolic",
        "software-installed-symbolic",
        "checkbox-checked-symbolic",
        "emblem-ok-symbolic",
        "package-x-generic",
    ])
}

#[allow(dead_code)]
pub fn immutable_icon() -> String {
    resolve_icon(&[
        "computer-symbolic",
        "computer",
        "drive-harddisk-system-symbolic",
    ])
}

#[allow(dead_code)]
pub fn settings_icon() -> String {
    resolve_icon(&[
        "preferences-system-symbolic",
        "preferences-system",
        "emblem-system-symbolic",
    ])
}

#[allow(dead_code)]
pub fn snapshots_icon() -> String {
    resolve_icon(&[
        "document-open-recent-symbolic",
        "view-restore-symbolic",
        "drive-harddisk-system-symbolic",
        "system-reboot-symbolic",
        "camera-photo-symbolic",
    ])
}

pub fn deb_icon() -> String {
    resolve_icon(&[
        "application-x-addon-symbolic",
        "package-x-generic-symbolic",
        "system-software-install-symbolic",
        "package-x-generic",
    ])
}

pub fn appimage_icon() -> String {
    resolve_icon(&[
        "application-x-executable-symbolic",
        "application-x-addon-symbolic",
        "package-x-generic-symbolic",
        "application-x-executable",
    ])
}

pub fn bulk_icon() -> String {
    resolve_icon(&[
        "view-list-bullet-symbolic",
        "system-software-install-symbolic",
        "package-x-generic-symbolic",
    ])
}

#[allow(dead_code)]
pub fn downgrade_icon() -> String {
    resolve_icon(&["edit-undo-symbolic", "edit-undo"])
}

#[allow(dead_code)]
pub fn repos_icon() -> String {
    resolve_icon(&["network-server-symbolic", "network-server"])
}

#[allow(dead_code)]
pub fn about_icon() -> String {
    resolve_icon(&["help-about-symbolic", "help-about"])
}

#[allow(dead_code)]
pub fn search_icon() -> String {
    resolve_icon(&["system-search-symbolic", "edit-find-symbolic"])
}

pub fn category_icon(cat: PackageCategory) -> String {
    match cat {
        PackageCategory::Featured => resolve_icon(&[
            "emblem-favorite-symbolic",
            "starred-symbolic",
            "emblem-favorite",
        ]),
        PackageCategory::ParchPicks => resolve_icon(&["starred-symbolic", "star-new-symbolic"]),
        PackageCategory::Development => resolve_icon(&[
            "applications-engineering-symbolic",
            "applications-development-symbolic",
            "utilities-terminal-symbolic",
            "applications-development",
        ]),
        PackageCategory::Games => {
            resolve_icon(&["applications-games-symbolic", "applications-games"])
        }
        PackageCategory::Graphics => {
            resolve_icon(&["applications-graphics-symbolic", "applications-graphics"])
        }
        PackageCategory::Internet => resolve_icon(&[
            "web-browser-symbolic",
            "applications-internet-symbolic",
            "network-wired-symbolic",
            "applications-internet",
        ]),
        PackageCategory::Multimedia => resolve_icon(&[
            "applications-multimedia-symbolic",
            "applications-multimedia",
        ]),
        PackageCategory::Office => resolve_icon(&[
            "x-office-document-symbolic",
            "applications-office-symbolic",
            "applications-office",
        ]),
        PackageCategory::System => {
            resolve_icon(&["applications-system-symbolic", "applications-system"])
        }
        PackageCategory::Android => {
            resolve_icon(&["phone-symbolic", "smartphone-symbolic", "phone"])
        }
        PackageCategory::Utilities => {
            resolve_icon(&["applications-utilities-symbolic", "applications-utilities"])
        }
    }
}

pub fn doctor_icon() -> String {
    resolve_icon(&[
        "health-symbolic",
        "preferences-system-symbolic",
        "system-run-symbolic",
        "tools-check-symbolic",
    ])
}

pub fn snapshot_icon() -> String {
    resolve_icon(&[
        "camera-photo-symbolic",
        "document-save-symbolic",
        "system-file-manager-symbolic",
    ])
}

pub fn sidebar_toggle_icon() -> String {
    resolve_icon(&[
        "sidebar-show-symbolic",
        "view-left-pane-symbolic",
        "view-sidebar-symbolic",
        "dock-left-symbolic",
    ])
}
