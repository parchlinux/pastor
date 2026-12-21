use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KernelFlavor {
    Default,
    Lts,
    Zen,
    Hardened,
    Custom,
}

impl KernelFlavor {
    pub fn from_release(rel: &str) -> Self {
        if rel.contains("-lts") {
            Self::Lts
        } else if rel.contains("-zen") {
            Self::Zen
        } else if rel.contains("-hardened") {
            Self::Hardened
        } else if rel.contains("-arch") || rel.contains("-parch") {
            Self::Default
        } else {
            Self::Custom
        }
    }

    pub fn headers_package(&self) -> &'static str {
        match self {
            Self::Default => "linux-headers",
            Self::Lts => "linux-lts-headers",
            Self::Zen => "linux-zen-headers",
            Self::Hardened => "linux-hardened-headers",
            Self::Custom => "linux-headers",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Default => "default (linux)",
            Self::Lts => "lts (linux-lts)",
            Self::Zen => "zen (linux-zen)",
            Self::Hardened => "hardened (linux-hardened)",
            Self::Custom => "custom",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemSnapshot {
    pub cpu: String,
    pub memory: String,
    pub os_name: String,
    pub hostname: String,
    pub kernel_version: String,
    pub kernel_flavor: KernelFlavor,
    pub kernel_headers_installed: bool,
    pub session_type: String,
    pub secure_boot: bool,
    pub multilib_enabled: bool,
    pub bluetooth_service_active: bool,
    pub bluetooth_rfkill: Option<String>,
    pub network_manager_active: bool,
    pub installed_packages: HashSet<String>,
    pub pci_drivers: HashMap<String, String>,
    pub usb_drivers: HashMap<String, String>,
    pub blacklisted_modules: HashSet<String>,
}

impl SystemSnapshot {
    pub fn gather() -> Self {
        let kernel_version = Self::read_kernel_version();
        let kernel_flavor = KernelFlavor::from_release(&kernel_version);
        let kernel_headers_installed =
            Path::new(&format!("/usr/lib/modules/{kernel_version}/build")).exists();

        Self {
            cpu: Self::read_cpu(),
            memory: Self::read_memory(),
            os_name: Self::read_os_name(),
            hostname: Self::read_hostname(),
            kernel_version,
            kernel_flavor,
            kernel_headers_installed,
            session_type: Self::read_session_type(),
            secure_boot: Self::read_secure_boot(),
            multilib_enabled: Self::read_multilib_enabled(),
            bluetooth_service_active: Self::is_systemd_active("bluetooth"),
            bluetooth_rfkill: Self::read_bt_rfkill(),
            network_manager_active: Self::is_systemd_active("NetworkManager"),
            installed_packages: Self::read_installed_packages(),
            pci_drivers: Self::read_pci_drivers(),
            usb_drivers: Self::read_usb_drivers(),
            blacklisted_modules: Self::read_blacklisted_modules(),
        }
    }

    fn read_cpu() -> String {
        if let Ok(content) = fs::read_to_string("/proc/cpuinfo") {
            for line in content.lines() {
                if let Some(rest) = line.strip_prefix("model name")
                    && let Some((_, val)) = rest.split_once(':')
                {
                    return val.trim().to_string();
                }
            }
        }
        "Unknown".to_string()
    }

    fn read_memory() -> String {
        if let Ok(content) = fs::read_to_string("/proc/meminfo") {
            for line in content.lines() {
                if let Some(rest) = line.strip_prefix("MemTotal:") {
                    let kb_str = rest.split_whitespace().next().unwrap_or("0");
                    if let Ok(kb) = kb_str.parse::<f64>() {
                        let gb = kb / 1024.0 / 1024.0;
                        return format!("{gb:.1} GB");
                    }
                }
            }
        }
        "Unknown".to_string()
    }

    fn read_os_name() -> String {
        if let Ok(content) = fs::read_to_string("/etc/os-release") {
            for line in content.lines() {
                if let Some(val) = line.strip_prefix("PRETTY_NAME=") {
                    return val.trim_matches('"').to_string();
                }
            }
        }
        "Parch GNU/Linux".to_string()
    }

    fn read_hostname() -> String {
        fs::read_to_string("/etc/hostname")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "localhost".to_string())
    }

    fn read_kernel_version() -> String {
        if let Ok(out) = Command::new("uname").arg("-r").output()
            && out.status.success()
        {
            return String::from_utf8_lossy(&out.stdout).trim().to_string();
        }
        "Unknown".to_string()
    }

    fn read_session_type() -> String {
        if let Ok(s) = std::env::var("XDG_SESSION_TYPE") {
            let lower = s.to_lowercase();
            if lower == "wayland" || lower == "x11" {
                return lower;
            }
        }
        if std::env::var("WAYLAND_DISPLAY").is_ok() {
            return "wayland".to_string();
        }
        if std::env::var("DISPLAY").is_ok() {
            return "x11".to_string();
        }
        "tty".to_string()
    }

    fn read_secure_boot() -> bool {
        let paths = [
            "/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c",
            "/sys/firmware/efi/vars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c/data",
        ];
        for path in paths {
            if let Ok(bytes) = fs::read(path) {
                if bytes.len() >= 5 {
                    return bytes[4] == 1;
                }
                if !bytes.is_empty() {
                    return bytes[0] == 1;
                }
            }
        }
        false
    }

    fn read_multilib_enabled() -> bool {
        fs::read_to_string("/etc/pacman.conf")
            .map(|content| content.lines().any(|l| l.trim() == "[multilib]"))
            .unwrap_or(false)
    }

    fn is_systemd_active(unit: &str) -> bool {
        Command::new("systemctl")
            .args(["is-active", "--quiet", unit])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    fn read_bt_rfkill() -> Option<String> {
        let out = Command::new("rfkill").arg("list").output().ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let mut in_bt = false;
        let mut soft = false;
        let mut hard = false;
        for line in text.lines() {
            let lower = line.to_lowercase();
            if lower.contains("bluetooth") && line.contains(':') {
                in_bt = true;
                continue;
            }
            if in_bt {
                let t = line.trim().to_lowercase();
                if t.starts_with("soft blocked:") {
                    soft = t.ends_with("yes");
                } else if t.starts_with("hard blocked:") {
                    hard = t.ends_with("yes");
                    in_bt = false;
                }
            }
        }
        if hard {
            Some("hard-blocked".to_string())
        } else if soft {
            Some("soft-blocked".to_string())
        } else {
            Some("unblocked".to_string())
        }
    }

    fn read_installed_packages() -> HashSet<String> {
        if let Ok(out) = Command::new("pacman").arg("-Qq").output()
            && out.status.success()
        {
            return String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect();
        }
        HashSet::new()
    }

    fn read_pci_drivers() -> HashMap<String, String> {
        let mut map = HashMap::new();
        let Ok(entries) = fs::read_dir("/sys/bus/pci/devices") else {
            return map;
        };
        for entry in entries.flatten() {
            let slot = entry.file_name().to_string_lossy().to_string();
            if let Ok(target) = fs::read_link(entry.path().join("driver"))
                && let Some(name) = target.file_name()
            {
                map.insert(slot, name.to_string_lossy().to_string());
            }
        }
        map
    }

    fn read_usb_drivers() -> HashMap<String, String> {
        let mut map = HashMap::new();
        let Ok(entries) = fs::read_dir("/sys/bus/usb/devices") else {
            return map;
        };
        for entry in entries.flatten() {
            let dev_name = entry.file_name().to_string_lossy().to_string();
            let path = entry.path();
            if let Ok(target) = fs::read_link(path.join("driver"))
                && let Some(drv) = target.file_name()
            {
                let drv_str = drv.to_string_lossy().to_string();
                if drv_str != "usb" {
                    map.insert(dev_name.clone(), drv_str);
                    continue;
                }
            }
            if let Ok(sub_entries) = fs::read_dir(&path) {
                for sub in sub_entries.flatten() {
                    let sub_name = sub.file_name().to_string_lossy().to_string();
                    if sub_name.starts_with(&format!("{dev_name}:"))
                        && let Ok(target) = fs::read_link(sub.path().join("driver"))
                        && let Some(drv) = target.file_name()
                    {
                        map.insert(dev_name.clone(), drv.to_string_lossy().to_string());
                        break;
                    }
                }
            }
        }
        map
    }

    fn read_blacklisted_modules() -> HashSet<String> {
        let mut set = HashSet::new();
        for path in [
            "/etc/modprobe.d/parch-dm-blacklist.conf",
            "/etc/modprobe.d/pastor-driver-blacklist.conf",
        ] {
            if let Ok(content) = fs::read_to_string(path) {
                for line in content.lines() {
                    if let Some(mod_name) = line.trim().strip_prefix("blacklist ") {
                        let clean = mod_name.trim();
                        if !clean.is_empty() {
                            set.insert(clean.to_string());
                        }
                    }
                }
            }
        }
        set
    }

    pub fn is_package_installed(&self, pkg: &str) -> bool {
        self.installed_packages.contains(pkg)
    }

    pub fn has_any_package(&self, pkgs: &[&str]) -> bool {
        pkgs.iter().any(|p| self.installed_packages.contains(*p))
    }

    pub fn are_all_packages_installed(&self, pkgs: &[String]) -> bool {
        !pkgs.is_empty() && pkgs.iter().all(|p| self.installed_packages.contains(p))
    }
}
