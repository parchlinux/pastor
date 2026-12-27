//! URI Scheme Router for Pastor (`pastor://` and `appstream://`)
//!
//! Handles untrusted URI input safely by treating all routes as navigation requests,
//! never executing arbitrary commands or skipping confirmation dialogs.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PastorRoute {
    /// Open package details and review screen for installation
    Install(String),
    /// Open package details screen so the user can review and confirm removal
    Uninstall(String),
    /// Open package details screen
    Details(String),
    /// Search for packages matching query
    Search(String),
    /// Navigate to Updates view
    Updates,
    /// Navigate to Installed software view
    Installed,
    /// Navigate to Explore store view
    Explore,
    /// Navigate to Hardware & Drivers view
    Hardware,
    /// Navigate to Secure Boot management view
    SecureBoot,
    /// Navigate to Settings and repository configuration
    Settings,
    /// Navigate to Btrfs Snapshots view
    Snapshots,
    /// Navigate to Downgrade tool
    Downgrade,
    /// Open Bulk Install review screen with pre-populated package specs
    BulkInstall {
        packages: Vec<String>,
        source_hint: Option<String>,
    },
}

/// Parses a URI into a validated `PastorRoute`.
///
/// Returns `None` if the URI is not recognized or contains invalid/dangerous characters.
pub fn parse_uri(raw_uri: &str) -> Option<PastorRoute> {
    let trimmed = raw_uri.trim();
    if trimmed.is_empty() {
        return None;
    }

    // AppStream scheme handling: appstream://<component-id> or appstream:<component-id>
    if let Some(target) = trimmed
        .strip_prefix("appstream://")
        .or_else(|| trimmed.strip_prefix("appstream:"))
    {
        let clean = clean_package_name(target);
        if is_valid_identifier(&clean) {
            return Some(PastorRoute::Details(clean));
        }
        return None;
    }

    // apps.parchlinux.com web link handling:
    // https://apps.parchlinux.com/app/<pkg>
    // https://apps.parchlinux.com/install/<pkg>
    // https://apps.parchlinux.com/?app=<pkg>
    // https://apps.parchlinux.com/?search=<query>
    // (Also accepts http://, bare apps.parchlinux.com, or www.apps.parchlinux.com)
    if let Some(rest) = strip_apps_web_prefix(trimmed) {
        return parse_apps_web_uri(rest);
    }

    // Pastor scheme handling: pastor://<action>/<arg> or pastor:<action>/<arg>
    let body = trimmed
        .strip_prefix("pastor://")
        .or_else(|| trimmed.strip_prefix("pastor:"))?;

    let (path_part, query_part) = match body.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (body, None),
    };

    let path_segments: Vec<&str> = path_part
        .split('/')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();

    let action = path_segments.first().copied().unwrap_or("");

    match action {
        "install" => {
            let target = path_segments.get(1).copied().unwrap_or("");
            let decoded = url_decode(target);
            let clean = clean_package_name(&decoded);
            if is_valid_identifier(&clean) {
                Some(PastorRoute::Install(clean))
            } else {
                None
            }
        }
        "uninstall" | "remove" => {
            let target = path_segments.get(1).copied().unwrap_or("");
            let decoded = url_decode(target);
            let clean = clean_package_name(&decoded);
            if is_valid_identifier(&clean) {
                Some(PastorRoute::Uninstall(clean))
            } else {
                None
            }
        }
        "details" | "show" => {
            let target = path_segments.get(1).copied().unwrap_or("");
            let decoded = url_decode(target);
            let clean = clean_package_name(&decoded);
            if is_valid_identifier(&clean) {
                Some(PastorRoute::Details(clean))
            } else {
                None
            }
        }
        "search" => {
            let query = if let Some(q_param) = query_part.and_then(extract_search_param) {
                url_decode(&q_param)
            } else if let Some(path_q) = path_segments.get(1) {
                url_decode(path_q)
            } else {
                String::new()
            };
            let sanitized = sanitize_query(&query);
            if sanitized.is_empty() {
                Some(PastorRoute::Explore)
            } else {
                Some(PastorRoute::Search(sanitized))
            }
        }
        "updates" => Some(PastorRoute::Updates),
        "installed" => Some(PastorRoute::Installed),
        "explore" => Some(PastorRoute::Explore),
        "hardware" | "drivers" => Some(PastorRoute::Hardware),
        "secureboot" | "secure-boot" => Some(PastorRoute::SecureBoot),
        "settings" => Some(PastorRoute::Settings),
        "snapshots" => Some(PastorRoute::Snapshots),
        "downgrade" => Some(PastorRoute::Downgrade),
        "bulk-install" | "bulk" => {
            let pkgs_raw = query_part
                .and_then(|q| extract_named_param(q, "pkgs"))
                .or_else(|| path_segments.get(1).map(|s| s.to_string()))
                .unwrap_or_default();
            let decoded = url_decode(&pkgs_raw);
            let packages: Vec<String> = decoded
                .split(',')
                .map(|s| clean_package_name(s.trim()))
                .filter(|s| is_valid_identifier(s))
                .take(200)
                .collect();
            let source_hint = query_part
                .and_then(|q| extract_named_param(q, "source"))
                .map(|s| url_decode(&s).trim().to_lowercase())
                .filter(|s| matches!(s.as_str(), "arch" | "parch" | "flatpak" | "aur"));
            Some(PastorRoute::BulkInstall {
                packages,
                source_hint,
            })
        }
        _ => None,
    }
}

fn strip_apps_web_prefix(uri: &str) -> Option<&str> {
    let lower = uri.to_ascii_lowercase();
    let prefix = if lower.starts_with("https://apps.parchlinux.com") {
        "https://apps.parchlinux.com"
    } else if lower.starts_with("http://apps.parchlinux.com") {
        "http://apps.parchlinux.com"
    } else if lower.starts_with("https://www.apps.parchlinux.com") {
        "https://www.apps.parchlinux.com"
    } else if lower.starts_with("http://www.apps.parchlinux.com") {
        "http://www.apps.parchlinux.com"
    } else if lower.starts_with("apps.parchlinux.com") {
        "apps.parchlinux.com"
    } else {
        return None;
    };

    Some(&uri[prefix.len()..])
}

fn parse_apps_web_uri(rest: &str) -> Option<PastorRoute> {
    let (path_part, query_part) = match rest.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (rest, None),
    };

    // 1. Check query parameters first (?app=..., ?install=..., ?pkg=..., ?search=..., ?q=...)
    if let Some(query_str) = query_part {
        for pair in query_str.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                let k_lower = k.to_ascii_lowercase();
                if k_lower == "install" {
                    let decoded = url_decode(v);
                    let clean = clean_package_name(&decoded);
                    if is_valid_identifier(&clean) {
                        return Some(PastorRoute::Install(clean));
                    }
                } else if k_lower == "app"
                    || k_lower == "pkg"
                    || k_lower == "details"
                    || k_lower == "id"
                {
                    let decoded = url_decode(v);
                    let clean = clean_package_name(&decoded);
                    if is_valid_identifier(&clean) {
                        return Some(PastorRoute::Details(clean));
                    }
                } else if k_lower == "search" || k_lower == "q" || k_lower == "query" {
                    let decoded = url_decode(v);
                    let sanitized = sanitize_query(&decoded);
                    if sanitized.is_empty() {
                        return Some(PastorRoute::Explore);
                    } else {
                        return Some(PastorRoute::Search(sanitized));
                    }
                }
            }
        }
    }

    // 2. Check path segments: /app/<pkg>, /install/<pkg>, /search/<query>, /details/<pkg>
    let path_segments: Vec<&str> = path_part
        .split('/')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();

    if path_segments.is_empty() {
        return Some(PastorRoute::Explore);
    }

    let first = path_segments[0].to_ascii_lowercase();
    match first.as_str() {
        "app" | "details" | "pkg" | "show" => {
            let target = path_segments.get(1).copied().unwrap_or("");
            let decoded = url_decode(target);
            let clean = clean_package_name(&decoded);
            if is_valid_identifier(&clean) {
                Some(PastorRoute::Details(clean))
            } else {
                None
            }
        }
        "install" => {
            let target = path_segments.get(1).copied().unwrap_or("");
            let decoded = url_decode(target);
            let clean = clean_package_name(&decoded);
            if is_valid_identifier(&clean) {
                Some(PastorRoute::Install(clean))
            } else {
                None
            }
        }
        "uninstall" | "remove" => {
            let target = path_segments.get(1).copied().unwrap_or("");
            let decoded = url_decode(target);
            let clean = clean_package_name(&decoded);
            if is_valid_identifier(&clean) {
                Some(PastorRoute::Uninstall(clean))
            } else {
                None
            }
        }
        "search" => {
            let query = if let Some(q_param) = query_part.and_then(extract_search_param) {
                url_decode(&q_param)
            } else if let Some(path_q) = path_segments.get(1) {
                url_decode(path_q)
            } else {
                String::new()
            };
            let sanitized = sanitize_query(&query);
            if sanitized.is_empty() {
                Some(PastorRoute::Explore)
            } else {
                Some(PastorRoute::Search(sanitized))
            }
        }
        "updates" => Some(PastorRoute::Updates),
        "installed" => Some(PastorRoute::Installed),
        "explore" => Some(PastorRoute::Explore),
        "hardware" | "drivers" => Some(PastorRoute::Hardware),
        "secureboot" | "secure-boot" => Some(PastorRoute::SecureBoot),
        "settings" => Some(PastorRoute::Settings),
        "snapshots" => Some(PastorRoute::Snapshots),
        "downgrade" => Some(PastorRoute::Downgrade),
        _ => {
            // If the path is simply /<pkg-name> (e.g. https://apps.parchlinux.com/firefox)
            let decoded = url_decode(path_segments[0]);
            let clean = clean_package_name(&decoded);
            if is_valid_identifier(&clean) {
                Some(PastorRoute::Details(clean))
            } else {
                None
            }
        }
    }
}

fn clean_package_name(raw: &str) -> String {
    let clean = raw.trim().trim_matches('/');
    clean.strip_suffix(".desktop").unwrap_or(clean).to_string()
}

fn is_valid_identifier(name: &str) -> bool {
    if name.is_empty() || name.len() > 128 {
        return false;
    }
    // Prevent path traversal and special characters
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        return false;
    }
    name.chars().all(|c| {
        c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' || c == '+' || c == '@'
    })
}

fn sanitize_query(query: &str) -> String {
    let trimmed = query.trim();
    if trimmed.len() > 256 {
        trimmed[..256].to_string()
    } else {
        trimmed.to_string()
    }
}

fn extract_named_param(query_str: &str, name: &str) -> Option<String> {
    for pair in query_str.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == name {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn extract_search_param(query_str: &str) -> Option<String> {
    for pair in query_str.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && (k == "q" || k == "query")
        {
            return Some(v.to_string());
        }
    }
    None
}

fn url_decode(s: &str) -> String {
    let mut result = String::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(val) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                result.push(val as char);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            result.push(' ');
            i += 1;
            continue;
        }
        result.push(bytes[i] as char);
        i += 1;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_install_route() {
        assert_eq!(
            parse_uri("pastor://install/firefox"),
            Some(PastorRoute::Install("firefox".to_string()))
        );
        assert_eq!(
            parse_uri("pastor://install/visual-studio-code-bin"),
            Some(PastorRoute::Install("visual-studio-code-bin".to_string()))
        );
        assert_eq!(
            parse_uri("pastor:install/spotify"),
            Some(PastorRoute::Install("spotify".to_string()))
        );
    }

    #[test]
    fn test_parse_details_route() {
        assert_eq!(
            parse_uri("pastor://details/gnome-disk-utility"),
            Some(PastorRoute::Details("gnome-disk-utility".to_string()))
        );
        assert_eq!(
            parse_uri("pastor://show/gparted.desktop"),
            Some(PastorRoute::Details("gparted".to_string()))
        );
        assert_eq!(
            parse_uri("appstream://org.mozilla.firefox"),
            Some(PastorRoute::Details("org.mozilla.firefox".to_string()))
        );
        assert_eq!(
            parse_uri("appstream:vlc.desktop"),
            Some(PastorRoute::Details("vlc".to_string()))
        );
    }

    #[test]
    fn test_parse_uninstall_and_hardware_routes() {
        assert_eq!(
            parse_uri("pastor://uninstall/firefox"),
            Some(PastorRoute::Uninstall("firefox".to_string()))
        );
        assert_eq!(
            parse_uri("pastor://remove/org.mozilla.firefox.desktop"),
            Some(PastorRoute::Uninstall("org.mozilla.firefox".to_string()))
        );
        assert_eq!(parse_uri("pastor://hardware"), Some(PastorRoute::Hardware));
        assert_eq!(parse_uri("pastor://drivers"), Some(PastorRoute::Hardware));
        assert_eq!(
            parse_uri("pastor://secureboot"),
            Some(PastorRoute::SecureBoot)
        );
        assert_eq!(
            parse_uri("pastor://secure-boot"),
            Some(PastorRoute::SecureBoot)
        );
    }

    #[test]
    fn test_parse_navigation_routes() {
        assert_eq!(parse_uri("pastor://updates"), Some(PastorRoute::Updates));
        assert_eq!(
            parse_uri("pastor://installed"),
            Some(PastorRoute::Installed)
        );
        assert_eq!(parse_uri("pastor://explore"), Some(PastorRoute::Explore));
        assert_eq!(parse_uri("pastor://settings"), Some(PastorRoute::Settings));
        assert_eq!(
            parse_uri("pastor://snapshots"),
            Some(PastorRoute::Snapshots)
        );
        assert_eq!(
            parse_uri("pastor://downgrade"),
            Some(PastorRoute::Downgrade)
        );
    }

    #[test]
    fn test_parse_search_route() {
        assert_eq!(
            parse_uri("pastor://search/disk%20utility"),
            Some(PastorRoute::Search("disk utility".to_string()))
        );
        assert_eq!(
            parse_uri("pastor://search?q=gparted"),
            Some(PastorRoute::Search("gparted".to_string()))
        );
        assert_eq!(
            parse_uri("pastor://search?query=text+editor"),
            Some(PastorRoute::Search("text editor".to_string()))
        );
    }

    #[test]
    fn test_apps_parchlinux_web_urls() {
        assert_eq!(
            parse_uri("https://apps.parchlinux.com/app/firefox"),
            Some(PastorRoute::Details("firefox".to_string()))
        );
        assert_eq!(
            parse_uri("https://apps.parchlinux.com/install/alacritty"),
            Some(PastorRoute::Install("alacritty".to_string()))
        );
        assert_eq!(
            parse_uri("https://apps.parchlinux.com/?app=gparted"),
            Some(PastorRoute::Details("gparted".to_string()))
        );
        assert_eq!(
            parse_uri("https://apps.parchlinux.com/?install=vlc"),
            Some(PastorRoute::Install("vlc".to_string()))
        );
        assert_eq!(
            parse_uri("https://apps.parchlinux.com/?search=terminal"),
            Some(PastorRoute::Search("terminal".to_string()))
        );
        assert_eq!(
            parse_uri("https://apps.parchlinux.com/search/code"),
            Some(PastorRoute::Search("code".to_string()))
        );
        assert_eq!(
            parse_uri("https://apps.parchlinux.com/calamares"),
            Some(PastorRoute::Details("calamares".to_string()))
        );
        assert_eq!(
            parse_uri("https://apps.parchlinux.com/updates"),
            Some(PastorRoute::Updates)
        );
        assert_eq!(
            parse_uri("https://apps.parchlinux.com/"),
            Some(PastorRoute::Explore)
        );
        assert_eq!(
            parse_uri("https://apps.parchlinux.com/app/../../etc/shadow"),
            None
        );
    }

    #[test]
    fn test_reject_malicious_and_invalid_uris() {
        assert_eq!(parse_uri("pastor://install/../../etc/passwd"), None);
        assert_eq!(parse_uri("pastor://install/rm%20-rf"), None);
        assert_eq!(parse_uri("pastor://install/curl|bash"), None);
        assert_eq!(parse_uri("pastor://exec/somecommand"), None);
        assert_eq!(parse_uri("pastor://evil"), None);
        assert_eq!(parse_uri("http://example.com"), None);
        assert_eq!(parse_uri(""), None);
    }
}
