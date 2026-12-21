use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// Native Rust hardware descriptor discovered directly from Linux sysfs
/// (replaces the external `parchprobe` binary with zero runtime dependencies).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawDevice {
    pub bus: String,
    pub id: String,
    pub class_id: String,
    pub vendor_id: String,
    pub device_id: String,
    pub driver_in_use: Option<String>,
}

fn read_hex_attr(path: &Path, attr: &str) -> Option<String> {
    let raw = fs::read_to_string(path.join(attr)).ok()?;
    let trimmed = raw.trim().trim_start_matches("0x").trim_start_matches("0X");
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_lowercase())
    }
}

fn read_driver_name(path: &Path) -> Option<String> {
    let link = fs::read_link(path.join("driver")).ok()?;
    link.file_name().map(|n| n.to_string_lossy().to_string())
}

pub fn probe_pci_devices() -> Vec<RawDevice> {
    let mut devices = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/bus/pci/devices") else {
        return devices;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let slot = entry.file_name().to_string_lossy().to_string();
        let Some(vendor_id) = read_hex_attr(&path, "vendor") else {
            continue;
        };
        let Some(device_id) = read_hex_attr(&path, "device") else {
            continue;
        };
        let full_class = read_hex_attr(&path, "class").unwrap_or_default();
        // sysfs PCI class is 6 hex digits (CCSSPP); keep CCSS (base class + subclass).
        let class_id = if full_class.len() >= 4 {
            full_class[..4].to_string()
        } else {
            full_class
        };
        let driver_in_use = read_driver_name(&path);

        devices.push(RawDevice {
            bus: "pci".to_string(),
            id: slot,
            class_id,
            vendor_id,
            device_id,
            driver_in_use,
        });
    }

    devices.sort_by(|a, b| a.id.cmp(&b.id));
    devices
}

pub fn probe_usb_devices() -> Vec<RawDevice> {
    let mut devices = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/bus/usb/devices") else {
        return devices;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let id = entry.file_name().to_string_lossy().to_string();
        // Skip USB interface entries like `1-4:1.0` at top level; inspect them for class/driver.
        if id.contains(':') {
            continue;
        }
        let Some(vendor_id) = read_hex_attr(&path, "idVendor") else {
            continue;
        };
        let Some(device_id) = read_hex_attr(&path, "idProduct") else {
            continue;
        };
        let mut class_id = read_hex_attr(&path, "bDeviceClass").unwrap_or_default();
        let mut driver_in_use = read_driver_name(&path).filter(|d| d != "usb");

        if let Ok(sub_entries) = fs::read_dir(&path) {
            for sub in sub_entries.flatten() {
                let sub_name = sub.file_name().to_string_lossy().to_string();
                if !sub_name.starts_with(&format!("{id}:")) {
                    continue;
                }
                let sub_path = sub.path();
                let if_class = read_hex_attr(&sub_path, "bInterfaceClass").unwrap_or_default();
                let if_sub = read_hex_attr(&sub_path, "bInterfaceSubClass").unwrap_or_default();
                if driver_in_use.is_none() {
                    driver_in_use = read_driver_name(&sub_path);
                }
                if (if_class == "e0" && if_sub == "01") || driver_in_use.as_deref() == Some("btusb")
                {
                    class_id = "e001".to_string();
                    break;
                }
                if class_id == "00" && !if_class.is_empty() {
                    class_id = format!("{if_class}{if_sub}");
                }
            }
        }

        // Only surface USB devices relevant to drivers (bluetooth / wireless / network).
        let is_relevant = driver_in_use.as_deref() == Some("btusb")
            || class_id == "e001"
            || class_id.starts_with("02")
            || (vendor_id == "0bda" && device_id == "4853");
        if !is_relevant {
            continue;
        }

        devices.push(RawDevice {
            bus: "usb".to_string(),
            id,
            class_id,
            vendor_id,
            device_id,
            driver_in_use,
        });
    }

    devices.sort_by(|a, b| a.id.cmp(&b.id));
    devices
}
