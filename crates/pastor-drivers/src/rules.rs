use serde::{Deserialize, Serialize};

use crate::job::{DriverAction, DriverJob};
use crate::probe::{RawDevice, probe_pci_devices, probe_usb_devices};
use crate::system::SystemSnapshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Category {
    Gpu,
    Network,
    Audio,
    Bluetooth,
}

impl Category {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Gpu => "Graphics (GPU)",
            Self::Network => "Network",
            Self::Audio => "Audio",
            Self::Bluetooth => "Bluetooth",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NvidiaGeneration {
    TuringOrNewer,
    PascalOrMaxwell,
    KeplerOrLegacy,
    Unknown,
}

impl NvidiaGeneration {
    pub fn from_pci_device_id(device_id: &str) -> Self {
        let clean = device_id.trim().trim_start_matches("0x");
        let Ok(id) = u16::from_str_radix(clean, 16) else {
            return Self::Unknown;
        };
        if id >= 0x1e00 {
            Self::TuringOrNewer
        } else if (0x1380..0x1e00).contains(&id) {
            Self::PascalOrMaxwell
        } else if id > 0 {
            Self::KeplerOrLegacy
        } else {
            Self::Unknown
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::TuringOrNewer => "Turing / Ampere / Ada / Blackwell (Open Modules Supported)",
            Self::PascalOrMaxwell => "Pascal / Maxwell (Proprietary Driver Required)",
            Self::KeplerOrLegacy => "Kepler or Older (Legacy AUR Driver Required)",
            Self::Unknown => "Unknown Generation",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareDevice {
    pub bus: String,
    pub id: String,
    pub class_id: String,
    pub vendor_id: String,
    pub device_id: String,
    pub name: String,
    pub category: Category,
    pub driver_in_use: Option<String>,
    pub extra_status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriverProfile {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: Category,
    pub packages: Vec<String>,
    pub kernel_module: Option<String>,
    pub installed: bool,
    pub module_disabled: bool,
    pub recommended: bool,
    pub warnings: Vec<String>,
    pub post_install_notes: Vec<String>,
    pub install_actions: Vec<DriverAction>,
    pub remove_actions: Vec<DriverAction>,
}

impl DriverProfile {
    pub fn build_install_job(&self) -> DriverJob {
        DriverJob {
            description: format!("Install driver profile: {}", self.name),
            actions: self.install_actions.clone(),
        }
    }

    pub fn build_remove_job(&self) -> DriverJob {
        DriverJob {
            description: format!("Remove driver profile: {}", self.name),
            actions: self.remove_actions.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProbeReport {
    pub system: SystemSnapshot,
    pub devices: Vec<HardwareDevice>,
    pub profiles: Vec<DriverProfile>,
    pub hybrid_gpu: bool,
}

impl ProbeReport {
    pub fn pending_recommended_count(&self) -> usize {
        self.profiles
            .iter()
            .filter(|p| p.recommended && !p.installed)
            .count()
    }
}

fn classify_device(raw: &RawDevice) -> Option<Category> {
    let cid = raw.class_id.as_str();
    if raw.driver_in_use.as_deref() == Some("btusb")
        || cid == "e001"
        || cid == "0d11"
        || (raw.vendor_id == "0bda" && raw.device_id == "4853")
    {
        return Some(Category::Bluetooth);
    }
    if raw.bus == "pci" && cid.starts_with("03") {
        return Some(Category::Gpu);
    }
    if cid.starts_with("02") {
        return Some(Category::Network);
    }
    if raw.bus == "pci" && (cid == "0403" || cid == "0401") {
        return Some(Category::Audio);
    }
    None
}

fn vendor_label(vendor_id: &str) -> &'static str {
    match vendor_id {
        "10de" => "NVIDIA",
        "1002" | "1022" => "AMD",
        "8086" => "Intel",
        "14e4" => "Broadcom",
        "10ec" | "0bda" => "Realtek",
        "168c" | "17cb" => "Qualcomm / Atheros",
        "14c3" => "MediaTek",
        _ => "Hardware",
    }
}

fn class_label(cat: Category, class_id: &str) -> &'static str {
    match (cat, class_id) {
        (Category::Gpu, "0300") => "Display Controller",
        (Category::Gpu, "0302") => "3D Controller",
        (Category::Network, "0200") => "Ethernet Controller",
        (Category::Network, "0280") => "Wireless Controller",
        (Category::Audio, "0403") => "HD Audio Controller",
        (Category::Bluetooth, _) => "Bluetooth Adapter",
        (Category::Gpu, _) => "GPU",
        (Category::Network, _) => "Network Adapter",
        (Category::Audio, _) => "Audio Device",
    }
}

pub fn build_probe_report() -> ProbeReport {
    let system = SystemSnapshot::gather();
    let mut raw_all = probe_pci_devices();
    raw_all.extend(probe_usb_devices());

    let mut devices = Vec::new();
    for raw in raw_all {
        let Some(category) = classify_device(&raw) else {
            continue;
        };
        let v_label = vendor_label(&raw.vendor_id);
        let c_label = class_label(category, &raw.class_id);
        let driver_in_use = raw.driver_in_use.or_else(|| {
            if raw.bus == "usb" {
                system.usb_drivers.get(&raw.id).cloned()
            } else {
                system.pci_drivers.get(&raw.id).cloned()
            }
        });
        let extra_status = if category == Category::Bluetooth {
            system.bluetooth_rfkill.clone()
        } else {
            None
        };

        devices.push(HardwareDevice {
            bus: raw.bus,
            id: raw.id,
            class_id: raw.class_id,
            vendor_id: raw.vendor_id.clone(),
            device_id: raw.device_id.clone(),
            name: format!("{v_label} {c_label} [{}:{}]", raw.vendor_id, raw.device_id),
            category,
            driver_in_use,
            extra_status,
        });
    }

    let gpu_vendors: std::collections::HashSet<&str> = devices
        .iter()
        .filter(|d| d.category == Category::Gpu)
        .map(|d| d.vendor_id.as_str())
        .collect();
    let hybrid_gpu = gpu_vendors.len() > 1;

    let profiles = build_profiles(&devices, &system, hybrid_gpu);

    ProbeReport {
        system,
        devices,
        profiles,
        hybrid_gpu,
    }
}

fn build_profiles(
    devices: &[HardwareDevice],
    system: &SystemSnapshot,
    hybrid_gpu: bool,
) -> Vec<DriverProfile> {
    let mut profiles = Vec::new();

    // GPU profiles
    for dev in devices.iter().filter(|d| d.category == Category::Gpu) {
        match dev.vendor_id.as_str() {
            "10de" => {
                let nv_gen = NvidiaGeneration::from_pci_device_id(&dev.device_id);
                let mut warnings = Vec::new();
                if system.secure_boot {
                    warnings.push("Secure Boot is enabled; DKMS modules require signing.".into());
                }
                if hybrid_gpu {
                    warnings.push("Hybrid GPU detected; consider nvidia-prime for offload.".into());
                }

                let mut pkgs = match nv_gen {
                    NvidiaGeneration::TuringOrNewer => {
                        vec!["nvidia-open-dkms".into(), "nvidia-utils".into()]
                    }
                    _ => vec!["nvidia-dkms".into(), "nvidia-utils".into()],
                };
                if !system.kernel_headers_installed {
                    pkgs.push(system.kernel_flavor.headers_package().into());
                }
                if system.multilib_enabled {
                    pkgs.push("lib32-nvidia-utils".into());
                }
                let installed = system.are_all_packages_installed(&pkgs);
                let mut install_actions = vec![
                    DriverAction::InstallPackages {
                        packages: pkgs.clone(),
                    },
                    DriverAction::EnsureMkinitcpioModules {
                        modules: vec![
                            "nvidia".into(),
                            "nvidia_modeset".into(),
                            "nvidia_uvm".into(),
                            "nvidia_drm".into(),
                        ],
                    },
                    DriverAction::WriteModprobeConf {
                        path: "/etc/modprobe.d/nvidia-drm.conf".into(),
                        content: "options nvidia_drm modeset=1 fbdev=1\n".into(),
                    },
                    DriverAction::MkinitcpioAll,
                ];
                if nv_gen == NvidiaGeneration::KeplerOrLegacy {
                    warnings.push(
                        "Legacy Kepler or older GPU detected; AUR legacy driver may be required."
                            .into(),
                    );
                    install_actions.clear();
                }

                profiles.push(DriverProfile {
                    id: format!("gpu-nvidia-{}", dev.id),
                    name: if nv_gen == NvidiaGeneration::TuringOrNewer {
                        "NVIDIA Open Kernel Modules".into()
                    } else {
                        "NVIDIA Proprietary Driver".into()
                    },
                    description: nv_gen.label().into(),
                    category: Category::Gpu,
                    packages: pkgs.clone(),
                    kernel_module: Some("nvidia".into()),
                    installed,
                    module_disabled: system.blacklisted_modules.contains("nvidia"),
                    recommended: nv_gen != NvidiaGeneration::KeplerOrLegacy,
                    warnings,
                    post_install_notes: vec!["Reboot after installation to load the driver.".into()],
                    install_actions,
                    remove_actions: vec![
                        DriverAction::RemovePackages { packages: pkgs },
                        DriverAction::RemoveModprobeConf {
                            path: "/etc/modprobe.d/nvidia-drm.conf".into(),
                        },
                        DriverAction::MkinitcpioAll,
                    ],
                });
            }
            "1002" => {
                let mut pkgs = vec!["mesa".into(), "vulkan-radeon".into()];
                if system.multilib_enabled {
                    pkgs.push("lib32-mesa".into());
                    pkgs.push("lib32-vulkan-radeon".into());
                }
                profiles.push(DriverProfile {
                    id: format!("gpu-amd-{}", dev.id),
                    name: "AMD Mesa & Vulkan (RADV)".into(),
                    description: "Open-source graphics stack for AMD GPUs".into(),
                    category: Category::Gpu,
                    installed: system.are_all_packages_installed(&pkgs),
                    packages: pkgs.clone(),
                    kernel_module: Some("amdgpu".into()),
                    module_disabled: system.blacklisted_modules.contains("amdgpu"),
                    recommended: true,
                    warnings: vec![],
                    post_install_notes: vec![],
                    install_actions: vec![DriverAction::InstallPackages {
                        packages: pkgs.clone(),
                    }],
                    remove_actions: vec![],
                });
            }
            "8086" => {
                let mut pkgs = vec![
                    "mesa".into(),
                    "vulkan-intel".into(),
                    "intel-media-driver".into(),
                ];
                if system.multilib_enabled {
                    pkgs.push("lib32-mesa".into());
                    pkgs.push("lib32-vulkan-intel".into());
                }
                profiles.push(DriverProfile {
                    id: format!("gpu-intel-{}", dev.id),
                    name: "Intel Mesa & VA-API".into(),
                    description: "Open-source graphics and video acceleration for Intel GPUs".into(),
                    category: Category::Gpu,
                    installed: system.are_all_packages_installed(&pkgs),
                    packages: pkgs.clone(),
                    kernel_module: Some("i915".into()),
                    module_disabled: system.blacklisted_modules.contains("i915"),
                    recommended: true,
                    warnings: vec![],
                    post_install_notes: vec![],
                    install_actions: vec![DriverAction::InstallPackages { packages: pkgs }],
                    remove_actions: vec![],
                });
            }
            _ => {}
        }
    }

    // Audio (PipeWire)
    if devices.iter().any(|d| d.category == Category::Audio) {
        let pkgs: Vec<String> = vec![
            "pipewire".into(),
            "pipewire-pulse".into(),
            "wireplumber".into(),
            "sof-firmware".into(),
        ];
        profiles.push(DriverProfile {
            id: "audio-pipewire".into(),
            name: "PipeWire Audio Stack".into(),
            description: "Modern audio routing and Sound Open Firmware support".into(),
            category: Category::Audio,
            installed: system.are_all_packages_installed(&pkgs),
            packages: pkgs.clone(),
            kernel_module: Some("snd_hda_intel".into()),
            module_disabled: false,
            recommended: true,
            warnings: vec![],
            post_install_notes: vec![],
            install_actions: vec![DriverAction::InstallPackages { packages: pkgs }],
            remove_actions: vec![],
        });
    }

    // Bluetooth
    if devices.iter().any(|d| d.category == Category::Bluetooth) {
        let pkgs: Vec<String> = vec!["bluez".into(), "bluez-utils".into()];
        let mut warnings = Vec::new();
        if system.bluetooth_rfkill.as_deref() == Some("hard-blocked") {
            warnings.push("Bluetooth is hardware-blocked (rfkill).".into());
        } else if system.bluetooth_rfkill.as_deref() == Some("soft-blocked") {
            warnings.push("Bluetooth is software-blocked (rfkill).".into());
        }
        profiles.push(DriverProfile {
            id: "bluetooth-bluez".into(),
            name: "BlueZ Bluetooth Stack".into(),
            description: "System Bluetooth daemon and pairing utilities".into(),
            category: Category::Bluetooth,
            installed: system.are_all_packages_installed(&pkgs) && system.bluetooth_service_active,
            packages: pkgs.clone(),
            kernel_module: Some("btusb".into()),
            module_disabled: system.blacklisted_modules.contains("btusb"),
            recommended: true,
            warnings,
            post_install_notes: vec![],
            install_actions: vec![
                DriverAction::InstallPackages { packages: pkgs },
                DriverAction::SystemdEnableNow {
                    unit: "bluetooth.service".into(),
                },
            ],
            remove_actions: vec![DriverAction::SystemdDisableNow {
                unit: "bluetooth.service".into(),
            }],
        });
    }

    // NetworkManager
    if devices.iter().any(|d| d.category == Category::Network) {
        let pkgs: Vec<String> = vec!["networkmanager".into(), "linux-firmware".into()];
        profiles.push(DriverProfile {
            id: "network-nm".into(),
            name: "NetworkManager & Firmware".into(),
            description: "Core Wi-Fi, Ethernet, and kernel firmware support".into(),
            category: Category::Network,
            installed: system.are_all_packages_installed(&pkgs) && system.network_manager_active,
            packages: pkgs.clone(),
            kernel_module: None,
            module_disabled: false,
            recommended: true,
            warnings: vec![],
            post_install_notes: vec![],
            install_actions: vec![
                DriverAction::InstallPackages { packages: pkgs },
                DriverAction::SystemdEnableNow {
                    unit: "NetworkManager.service".into(),
                },
            ],
            remove_actions: vec![],
        });
    }

    profiles
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_nvidia_generation_detection() {
        assert_eq!(
            NvidiaGeneration::from_pci_device_id("2684"),
            NvidiaGeneration::TuringOrNewer
        );
        assert_eq!(
            NvidiaGeneration::from_pci_device_id("1c82"),
            NvidiaGeneration::PascalOrMaxwell
        );
        assert_eq!(
            NvidiaGeneration::from_pci_device_id("0fc6"),
            NvidiaGeneration::KeplerOrLegacy
        );
    }

    #[test]
    fn test_classify_devices() {
        let gpu = RawDevice {
            bus: "pci".into(),
            id: "0000:01:00.0".into(),
            class_id: "0300".into(),
            vendor_id: "10de".into(),
            device_id: "2684".into(),
            driver_in_use: None,
        };
        assert_eq!(classify_device(&gpu), Some(Category::Gpu));

        let wifi = RawDevice {
            bus: "pci".into(),
            id: "0000:03:00.0".into(),
            class_id: "0280".into(),
            vendor_id: "8086".into(),
            device_id: "2725".into(),
            driver_in_use: Some("iwlwifi".into()),
        };
        assert_eq!(classify_device(&wifi), Some(Category::Network));
    }
}
