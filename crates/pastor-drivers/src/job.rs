use serde::{Deserialize, Serialize};

/// Privileged hardware/driver operation executed by the unified `pastor-alpm` worker.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DriverAction {
    InstallPackages { packages: Vec<String> },
    RemovePackages { packages: Vec<String> },
    EnsureMkinitcpioModules { modules: Vec<String> },
    MkinitcpioAll,
    WriteModprobeConf { path: String, content: String },
    RemoveModprobeConf { path: String },
    BlacklistModule { module: String },
    UnblacklistModule { module: String },
    SystemdEnableNow { unit: String },
    SystemdDisableNow { unit: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriverJob {
    pub description: String,
    pub actions: Vec<DriverAction>,
}

pub fn is_valid_module_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn is_allowed_modprobe_path(path: &str) -> bool {
    path.starts_with("/etc/modprobe.d/") && path.ends_with(".conf") && !path.contains("..")
}

/// Inserts missing kernel module names into the `MODULES=(...)` line of `/etc/mkinitcpio.conf`.
pub fn insert_mkinitcpio_modules(existing: &str, modules: &[String]) -> String {
    let mut found_line = false;
    let mut out_lines = Vec::new();

    for line in existing.lines() {
        let trimmed = line.trim_start();
        if !found_line && trimmed.starts_with("MODULES=(") && trimmed.contains(')') {
            found_line = true;
            if let (Some(open), Some(close)) = (line.find('('), line.rfind(')')) {
                let prefix = &line[..=open];
                let inner = &line[open + 1..close];
                let suffix = &line[close..];
                let mut current: Vec<String> =
                    inner.split_whitespace().map(|s| s.to_string()).collect();
                for m in modules {
                    if !current.iter().any(|c| c == m) {
                        current.push(m.clone());
                    }
                }
                out_lines.push(format!("{prefix}{}{suffix}", current.join(" ")));
                continue;
            }
        }
        out_lines.push(line.to_string());
    }

    if !found_line {
        out_lines.push(format!("MODULES=({})", modules.join(" ")));
    }

    out_lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_insert_mkinitcpio_modules() {
        let conf = "MODULES=(btrfs)\nHOOKS=(base udev)\n";
        let updated = insert_mkinitcpio_modules(
            conf,
            &["nvidia".into(), "nvidia_modeset".into(), "btrfs".into()],
        );
        assert!(updated.contains("MODULES=(btrfs nvidia nvidia_modeset)"));
    }

    #[test]
    fn test_valid_module_and_modprobe_path() {
        assert!(is_valid_module_name("nvidia_modeset"));
        assert!(is_valid_module_name("snd-hda-intel"));
        assert!(!is_valid_module_name("foo;rm -rf /"));
        assert!(is_allowed_modprobe_path("/etc/modprobe.d/nvidia.conf"));
        assert!(!is_allowed_modprobe_path("/etc/modprobe.d/../passwd.conf"));
        assert!(!is_allowed_modprobe_path("/etc/shadow"));
    }
}
