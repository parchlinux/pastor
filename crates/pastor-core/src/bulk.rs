use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::error::PastorError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BulkPackageSpec {
    pub name: String,
    pub source_hint: Option<String>,
}

/// Parses a comma-, newline-, or whitespace-separated list of package specs
/// (optionally prefixed with `arch:`, `flatpak:`, or `aur:`).
pub fn parse_bulk_query(raw: &str, default_source: Option<&str>) -> Vec<BulkPackageSpec> {
    let mut specs = Vec::new();
    let mut seen = BTreeSet::new();
    let default_hint = default_source
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());

    for token in raw.split([',', '\n', '\r', ' ', '\t']) {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            continue;
        }

        let (hint, name) = if let Some((prefix, rest)) = trimmed.split_once(':') {
            let p = prefix.trim().to_lowercase();
            if matches!(p.as_str(), "arch" | "parch" | "flatpak" | "aur") {
                (Some(p), rest.trim())
            } else {
                (default_hint.clone(), trimmed)
            }
        } else {
            (default_hint.clone(), trimmed)
        };

        if name.is_empty() || name.starts_with('-') {
            continue;
        }
        let key = format!("{}:{}", hint.as_deref().unwrap_or(""), name.to_lowercase());
        if seen.insert(key) {
            specs.push(BulkPackageSpec {
                name: name.to_string(),
                source_hint: hint,
            });
        }
    }

    specs
}

#[derive(Debug, Deserialize)]
struct TuxMatePresetFile {
    #[serde(default)]
    distro: Option<String>,
    #[serde(default)]
    packages: Vec<String>,
    #[serde(default)]
    apps: Vec<String>,
}

/// Parses a TuxMate exported JSON preset (`{ distro, packages }` or `{ apps }` or JSON array).
pub fn parse_tuxmate_json(json: &str) -> Result<Vec<BulkPackageSpec>, PastorError> {
    let trimmed = json.trim();
    if trimmed.is_empty() {
        return Err(PastorError::InvalidOperation("Empty JSON preset".into()));
    }

    if trimmed.starts_with('[') {
        let list: Vec<String> = serde_json::from_str(trimmed)
            .map_err(|e| PastorError::InvalidOperation(format!("Invalid JSON array: {e}")))?;
        return Ok(parse_bulk_query(&list.join(","), None));
    }

    let preset: TuxMatePresetFile = serde_json::from_str(trimmed)
        .map_err(|e| PastorError::InvalidOperation(format!("Invalid TuxMate preset JSON: {e}")))?;

    let source_hint = preset.distro.as_deref().map(|d| match d {
        "arch" | "parch" => "arch",
        "flatpak" => "flatpak",
        other => other,
    });

    let combined = if !preset.packages.is_empty() {
        preset.packages.join(",")
    } else {
        preset.apps.join(",")
    };

    Ok(parse_bulk_query(&combined, source_hint))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_bulk_query() {
        let specs = parse_bulk_query("firefox, flatpak:org.videolan.VLC, -rf, aur:yay-bin", Some("arch"));
        assert_eq!(specs.len(), 3);
        assert_eq!(specs[0].name, "firefox");
        assert_eq!(specs[0].source_hint.as_deref(), Some("arch"));
        assert_eq!(specs[1].name, "org.videolan.VLC");
        assert_eq!(specs[1].source_hint.as_deref(), Some("flatpak"));
        assert_eq!(specs[2].name, "yay-bin");
        assert_eq!(specs[2].source_hint.as_deref(), Some("aur"));
    }

    #[test]
    fn test_parse_tuxmate_json() {
        let json = r#"{"distro":"flatpak","packages":["org.mozilla.firefox","org.gimp.GIMP"]}"#;
        let specs = parse_tuxmate_json(json).unwrap();
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].source_hint.as_deref(), Some("flatpak"));
        assert_eq!(specs[1].name, "org.gimp.GIMP");
    }
}
