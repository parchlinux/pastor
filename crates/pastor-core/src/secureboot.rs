//! Model, defensive status parser, and argument validation for `parch-secureboot`.
//!
//! Keeps all parsing and safety checks outside GTK so they can be thoroughly
//! unit-tested and reused by both the privileged worker and the UI.

use std::path::Path;

use serde::{Deserialize, Serialize};

pub const PARCH_SECUREBOOT_BIN: &str = "/usr/bin/parch-secureboot";
pub const PARCH_SECUREBOOT_PACKAGE: &str = "parch-secureboot";
pub const MIN_MOK_PASSWORD_LEN: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FirmwareState {
    Enabled,
    Disabled,
    Unknown,
}

impl FirmwareState {
    pub fn as_display_str(self) -> &'static str {
        match self {
            Self::Enabled => "Enabled",
            Self::Disabled => "Disabled",
            Self::Unknown => "Unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Bootloader {
    Grub,
    Refind,
}

impl Bootloader {
    pub fn as_cli_arg(self) -> &'static str {
        match self {
            Self::Grub => "grub",
            Self::Refind => "refind",
        }
    }

    pub fn parse_cli_arg(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "grub" => Some(Self::Grub),
            "refind" => Some(Self::Refind),
            _ => None,
        }
    }

    pub fn as_display_str(self) -> &'static str {
        match self {
            Self::Grub => "GRUB",
            Self::Refind => "rEFInd",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SecureBootMode {
    Grub,
    Uki,
}

impl SecureBootMode {
    pub fn as_cli_arg(self) -> &'static str {
        match self {
            Self::Grub => "grub",
            Self::Uki => "uki",
        }
    }

    pub fn parse_cli_arg(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "grub" => Some(Self::Grub),
            "uki" => Some(Self::Uki),
            _ => None,
        }
    }

    pub fn as_display_str(self) -> &'static str {
        match self {
            Self::Grub => "Standard GRUB",
            Self::Uki => "UKI",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecureBootStatus {
    pub installed: bool,
    pub is_uefi: bool,
    pub is_x86_64: bool,
    pub firmware_state: FirmwareState,
    pub needs_root_for_config: bool,
    pub esp: Option<String>,
    pub bootloader: Option<Bootloader>,
    pub mode: Option<SecureBootMode>,
    pub mok_present: bool,
    pub mok_enrolled: Option<bool>,
    pub grub_gpg_key_present: bool,
    pub raw_output: String,
}

impl SecureBootStatus {
    pub fn is_supported_platform(&self) -> bool {
        self.is_uefi && self.is_x86_64
    }

    pub fn is_configured(&self) -> bool {
        self.esp.is_some() || self.bootloader.is_some() || self.mode.is_some()
    }

    pub fn can_disable(&self) -> bool {
        self.is_configured() && self.firmware_state != FirmwareState::Enabled
    }

    pub fn needs_mok_enrollment(&self) -> bool {
        self.mok_present && self.mok_enrolled != Some(true)
    }
}

/// Validates arguments before invoking `/usr/bin/parch-secureboot enable`.
pub fn validate_enable_args(
    bootloader_raw: &str,
    mode_raw: &str,
    esp_opt: Option<&str>,
) -> Result<(Bootloader, SecureBootMode, Option<String>), String> {
    let bootloader = Bootloader::parse_cli_arg(bootloader_raw)
        .ok_or_else(|| format!("Unsupported bootloader: {bootloader_raw}"))?;
    let mode = SecureBootMode::parse_cli_arg(mode_raw)
        .ok_or_else(|| format!("Unsupported Secure Boot mode: {mode_raw}"))?;

    if bootloader == Bootloader::Refind && mode != SecureBootMode::Uki {
        return Err("rEFInd requires UKI mode (--mode uki).".to_string());
    }

    let esp = match esp_opt {
        Some(raw) if !raw.trim().is_empty() => {
            let cleaned = raw.trim();
            validate_esp_path(cleaned)?;
            Some(cleaned.to_string())
        }
        _ => None,
    };

    Ok((bootloader, mode, esp))
}

/// Validates an optional ESP mount path override without touching the filesystem.
pub fn validate_esp_path(path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("ESP path cannot be empty.".to_string());
    }
    if !path.starts_with('/') {
        return Err("ESP path must be an absolute mount path (for example /efi or /boot/efi)."
            .to_string());
    }
    if path.contains('\0') || path.contains('\n') || path.contains('\r') {
        return Err("ESP path contains invalid control characters.".to_string());
    }
    if path.split('/').any(|seg| seg == "..") {
        return Err("ESP path must not contain parent directory traversal ('..').".to_string());
    }
    if path.len() > 256 {
        return Err("ESP path is too long.".to_string());
    }
    Ok(())
}

/// Validates the one-time MOK enrollment password collected from the user.
pub fn validate_mok_password(password: &str, confirm: &str) -> Result<(), String> {
    if password.contains('\n') || password.contains('\r') || password.contains('\0') {
        return Err("Enrollment password cannot contain line breaks or null bytes.".to_string());
    }
    if password.chars().count() < MIN_MOK_PASSWORD_LEN {
        return Err(format!(
            "Enrollment password must be at least {MIN_MOK_PASSWORD_LEN} characters long."
        ));
    }
    if password != confirm {
        return Err("Enrollment passwords do not match.".to_string());
    }
    Ok(())
}

/// Defensively parses stdout/stderr from `parch-secureboot status`.
pub fn parse_secureboot_status(
    output: &str,
    installed: bool,
    is_uefi: bool,
    is_x86_64: bool,
) -> SecureBootStatus {
    let mut status = SecureBootStatus {
        installed,
        is_uefi,
        is_x86_64,
        firmware_state: FirmwareState::Unknown,
        needs_root_for_config: false,
        esp: None,
        bootloader: None,
        mode: None,
        mok_present: false,
        mok_enrolled: None,
        grub_gpg_key_present: false,
        raw_output: output.trim().to_string(),
    };

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();

        if lower.contains("is not readable") && lower.contains("sudo") {
            status.needs_root_for_config = true;
            continue;
        }

        if let Some(val) = line.strip_prefix("Secure Boot firmware state:") {
            let v = val.trim().to_ascii_lowercase();
            if v.contains("enabled") {
                status.firmware_state = FirmwareState::Enabled;
            } else if v.contains("disabled") {
                status.firmware_state = FirmwareState::Disabled;
            } else {
                status.firmware_state = FirmwareState::Unknown;
            }
            continue;
        }

        if let Some(val) = line.strip_prefix("Parch Secure Boot ESP:") {
            let v = val.trim();
            if !v.is_empty() && !v.eq_ignore_ascii_case("not configured") {
                status.esp = Some(v.to_string());
            }
            continue;
        }

        if let Some(val) = line.strip_prefix("Parch Secure Boot bootloader:") {
            let v = val.trim();
            if !v.eq_ignore_ascii_case("not configured") {
                status.bootloader = Bootloader::parse_cli_arg(v);
            }
            continue;
        }

        if let Some(val) = line.strip_prefix("Parch Secure Boot mode:") {
            let v = val.trim();
            if !v.eq_ignore_ascii_case("not configured") {
                status.mode = SecureBootMode::parse_cli_arg(v);
            }
            continue;
        }

        if let Some(val) = line.strip_prefix("Parch MOK files:") {
            let v = val.trim().to_ascii_lowercase();
            status.mok_present = v.starts_with("present");
            continue;
        }

        if let Some(val) = line.strip_prefix("Parch MOK enrollment:") {
            let v = val.trim().to_ascii_lowercase();
            if v == "enrolled" || (v.contains("enrolled") && !v.contains("not")) {
                status.mok_enrolled = Some(true);
            } else if v.contains("not detected") || v.contains("not enrolled") {
                status.mok_enrolled = Some(false);
            }
            continue;
        }

        if let Some(val) = line.strip_prefix("GRUB file-signing key:") {
            let v = val.trim().to_ascii_lowercase();
            status.grub_gpg_key_present = v.starts_with("present");
        }
    }

    status
}

/// Checks whether `/usr/bin/parch-secureboot` exists and is executable.
pub fn is_parch_secureboot_installed() -> bool {
    let p = Path::new(PARCH_SECUREBOOT_BIN);
    if !p.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata()
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Detects Secure Boot state locally without requiring root privileges.
pub fn detect_local_secureboot_status() -> SecureBootStatus {
    let is_uefi = Path::new("/sys/firmware/efi").is_dir();
    let is_x86_64 = cfg!(target_arch = "x86_64");
    let installed = is_parch_secureboot_installed();

    if !is_uefi || !is_x86_64 || !installed {
        // Still try mokutil --sb-state best-effort if booted UEFI and mokutil exists.
        let firmware_state = if is_uefi {
            probe_mokutil_sb_state()
        } else {
            FirmwareState::Unknown
        };
        return SecureBootStatus {
            installed,
            is_uefi,
            is_x86_64,
            firmware_state,
            needs_root_for_config: false,
            esp: None,
            bootloader: None,
            mode: None,
            mok_present: false,
            mok_enrolled: None,
            grub_gpg_key_present: false,
            raw_output: String::new(),
        };
    }

    let output = std::process::Command::new(PARCH_SECUREBOOT_BIN)
        .arg("status")
        .output();

    match output {
        Ok(out) => {
            let mut combined = String::from_utf8_lossy(&out.stdout).into_owned();
            let stderr = String::from_utf8_lossy(&out.stderr);
            if !stderr.trim().is_empty() {
                if !combined.is_empty() && !combined.ends_with('\n') {
                    combined.push('\n');
                }
                combined.push_str(&stderr);
            }
            parse_secureboot_status(&combined, installed, is_uefi, is_x86_64)
        }
        Err(e) => SecureBootStatus {
            installed,
            is_uefi,
            is_x86_64,
            firmware_state: probe_mokutil_sb_state(),
            needs_root_for_config: false,
            esp: None,
            bootloader: None,
            mode: None,
            mok_present: false,
            mok_enrolled: None,
            grub_gpg_key_present: false,
            raw_output: format!("Failed to run {PARCH_SECUREBOOT_BIN} status: {e}"),
        },
    }
}

fn probe_mokutil_sb_state() -> FirmwareState {
    let Ok(out) = std::process::Command::new("mokutil")
        .arg("--sb-state")
        .output()
    else {
        return FirmwareState::Unknown;
    };
    let text = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
    if text.contains("secureboot enabled") {
        FirmwareState::Enabled
    } else if text.contains("secureboot disabled") {
        FirmwareState::Disabled
    } else {
        FirmwareState::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_unconfigured_disabled() {
        let out = "\
Secure Boot firmware state: SecureBoot disabled
Parch Secure Boot ESP: not configured
Parch Secure Boot bootloader: not configured
Parch Secure Boot mode: not configured
Parch MOK files: not created
Parch MOK enrollment: not detected
";
        let st = parse_secureboot_status(out, true, true, true);
        assert_eq!(st.firmware_state, FirmwareState::Disabled);
        assert!(!st.is_configured());
        assert!(!st.needs_root_for_config);
        assert_eq!(st.esp, None);
        assert_eq!(st.bootloader, None);
        assert_eq!(st.mode, None);
        assert!(!st.mok_present);
        assert_eq!(st.mok_enrolled, Some(false));
        assert!(!st.grub_gpg_key_present);
        assert!(!st.can_disable());
        assert!(!st.needs_mok_enrollment());
    }

    #[test]
    fn parse_root_required_message() {
        let out = "\
Secure Boot firmware state: SecureBoot disabled
Configuration directory /etc/parch-secureboot is not readable; re-run with sudo.
";
        let st = parse_secureboot_status(out, true, true, true);
        assert_eq!(st.firmware_state, FirmwareState::Disabled);
        assert!(st.needs_root_for_config);
        assert!(!st.is_configured());
    }

    #[test]
    fn parse_grub_standard_mode_not_enrolled() {
        let out = "\
Secure Boot firmware state: SecureBoot disabled
Parch Secure Boot ESP: /boot/efi
Parch Secure Boot bootloader: grub
Parch Secure Boot mode: grub
Parch MOK files: present in /etc/parch-secureboot
Parch MOK enrollment: not detected
GRUB file-signing key: present in /etc/parch-secureboot/gnupg
";
        let st = parse_secureboot_status(out, true, true, true);
        assert!(st.is_configured());
        assert_eq!(st.firmware_state, FirmwareState::Disabled);
        assert_eq!(st.esp.as_deref(), Some("/boot/efi"));
        assert_eq!(st.bootloader, Some(Bootloader::Grub));
        assert_eq!(st.mode, Some(SecureBootMode::Grub));
        assert!(st.mok_present);
        assert_eq!(st.mok_enrolled, Some(false));
        assert!(st.grub_gpg_key_present);
        assert!(st.can_disable());
        assert!(st.needs_mok_enrollment());
    }

    #[test]
    fn parse_grub_uki_enabled_and_enrolled() {
        let out = "\
Secure Boot firmware state: SecureBoot enabled
Parch Secure Boot ESP: /efi
Parch Secure Boot bootloader: grub
Parch Secure Boot mode: uki
Parch MOK files: present in /etc/parch-secureboot
Parch MOK enrollment: enrolled
";
        let st = parse_secureboot_status(out, true, true, true);
        assert!(st.is_configured());
        assert_eq!(st.firmware_state, FirmwareState::Enabled);
        assert_eq!(st.esp.as_deref(), Some("/efi"));
        assert_eq!(st.bootloader, Some(Bootloader::Grub));
        assert_eq!(st.mode, Some(SecureBootMode::Uki));
        assert!(st.mok_present);
        assert_eq!(st.mok_enrolled, Some(true));
        assert!(!st.can_disable());
        assert!(!st.needs_mok_enrollment());
    }

    #[test]
    fn parse_refind_uki_enrolled() {
        let out = "\
Secure Boot firmware state: SecureBoot enabled
Parch Secure Boot ESP: /boot
Parch Secure Boot bootloader: refind
Parch Secure Boot mode: uki
Parch MOK files: present in /etc/parch-secureboot
Parch MOK enrollment: enrolled
";
        let st = parse_secureboot_status(out, true, true, true);
        assert_eq!(st.bootloader, Some(Bootloader::Refind));
        assert_eq!(st.mode, Some(SecureBootMode::Uki));
        assert_eq!(st.esp.as_deref(), Some("/boot"));
        assert_eq!(st.mok_enrolled, Some(true));
    }

    #[test]
    fn validate_enable_args_rules() {
        assert_eq!(
            validate_enable_args("grub", "grub", None).unwrap(),
            (Bootloader::Grub, SecureBootMode::Grub, None)
        );
        assert_eq!(
            validate_enable_args("grub", "uki", Some("/efi")).unwrap(),
            (Bootloader::Grub, SecureBootMode::Uki, Some("/efi".into()))
        );
        assert_eq!(
            validate_enable_args("refind", "uki", Some("/boot/efi")).unwrap(),
            (
                Bootloader::Refind,
                SecureBootMode::Uki,
                Some("/boot/efi".into())
            )
        );
        assert!(validate_enable_args("refind", "grub", None).is_err());
        assert!(validate_enable_args("systemd-boot", "uki", None).is_err());
        assert!(validate_enable_args("grub", "legacy", None).is_err());
        assert!(validate_enable_args("grub", "grub", Some("relative/path")).is_err());
        assert!(validate_enable_args("grub", "grub", Some("/boot/../etc")).is_err());
        assert!(validate_enable_args("grub", "grub", Some("/boot\nrm")).is_err());
        assert_eq!(
            validate_enable_args("grub", "grub", Some("   ")).unwrap(),
            (Bootloader::Grub, SecureBootMode::Grub, None)
        );
    }

    #[test]
    fn validate_mok_password_rules() {
        assert!(validate_mok_password("1234567", "1234567").is_err());
        assert!(validate_mok_password("12345678", "87654321").is_err());
        assert!(validate_mok_password("pass\nword", "pass\nword").is_err());
        assert!(validate_mok_password("correct-horse", "correct-horse").is_ok());
    }
}
