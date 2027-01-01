use std::{
    collections::HashMap,
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
};

use flate2::read::GzDecoder;
use pastor_core::{
    LocaleMatcher, LocalizedDescription, LocalizedField, PackageCategory, PackageIcon,
    pastor_cache_dir, read_cache_file, write_cache_file,
};
use quick_xml::{events::Event, reader::Reader};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AlpmAppMetadata {
    pub pkgname: String,
    pub id: String,
    pub name: String,
    pub summary: String,
    pub description: Option<String>,
    pub icon: Option<PackageIcon>,
    pub icon_cached_file: Option<String>,
    pub icon_theme_name: Option<String>,
    pub categories: Vec<PackageCategory>,
    pub screenshots: Vec<String>,
    pub homepage: Option<String>,
    pub license: Option<String>,
    pub developer: Option<String>,
    pub launchables: Vec<String>,
    pub provides_ids: Vec<String>,
    pub keywords: Vec<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct AlpmCatalog {
    /// Maps pkgname -> App metadata (single canonical copy per package)
    pub by_pkgname: HashMap<String, AlpmAppMetadata>,
    /// Maps desktop/appstream id aliases -> canonical key in `by_pkgname`
    pub by_id: HashMap<String, String>,
    pub icons_base: Option<PathBuf>,
}

#[derive(Serialize, Deserialize)]
struct AlpmCacheFile {
    signature: u64,
    catalog: AlpmCatalog,
}

#[derive(Serialize)]
struct AlpmCacheFileRef<'a> {
    signature: u64,
    catalog: &'a AlpmCatalog,
}

fn compute_swcatalog_signature() -> u64 {
    let mut sig: u64 = 0x53574b5744_u64.wrapping_add(6); // SWKWD v6 cache salt
    let matcher = LocaleMatcher::from_env();
    for byte in matcher.primary_locale().bytes() {
        sig = sig.wrapping_mul(31).wrapping_add(byte as u64);
    }
    let xml_dir = Path::new("/usr/share/swcatalog/xml");
    if let Ok(entries) = std::fs::read_dir(xml_dir) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata() {
                sig = sig.wrapping_add(meta.len());
                if let Ok(modified) = meta.modified()
                    && let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH)
                {
                    sig = sig
                        .wrapping_add(dur.as_secs())
                        .wrapping_add(dur.subsec_nanos() as u64);
                }
            }
        }
    }
    if let Ok(meta) = std::fs::metadata("/usr/share/applications")
        && let Ok(modified) = meta.modified()
        && let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH)
    {
        sig = sig
            .wrapping_add(dur.as_secs())
            .wrapping_add(dur.subsec_nanos() as u64);
    }
    sig
}

fn get_catalog_cache_file() -> PathBuf {
    let dir = pastor_cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    dir.join("alpm_catalog_v6.bin")
}

impl AlpmCatalog {
    pub fn load_from_cache() -> Option<Self> {
        let path = get_catalog_cache_file();
        if !path.is_file() {
            return None;
        }

        let cached: AlpmCacheFile =
            match read_cache_file(&path).and_then(|payload| bincode::deserialize(&payload).ok()) {
                Some(c) => c,
                None => {
                    tracing::warn!(
                        "ALPM binary cache is unreadable or corrupt; deleting it: {:?}",
                        path
                    );
                    let _ = std::fs::remove_file(&path);
                    return None;
                }
            };

        let current_sig = compute_swcatalog_signature();
        if cached.signature == current_sig && !cached.catalog.by_pkgname.is_empty() {
            tracing::info!(
                "AlpmCatalog loaded from binary cache: {} packages in <10ms",
                cached.catalog.by_pkgname.len()
            );
            Some(cached.catalog)
        } else {
            tracing::info!(
                "ALPM binary cache is stale (signature changed or empty); deleting old cache file: {:?}",
                path
            );
            let _ = std::fs::remove_file(&path);
            None
        }
    }

    pub fn save_to_cache(&self) {
        let path = get_catalog_cache_file();
        let sig = compute_swcatalog_signature();
        let data = AlpmCacheFileRef {
            signature: sig,
            catalog: self,
        };
        if let Ok(payload) = bincode::serialize(&data)
            && write_cache_file(&path, &payload).is_ok()
        {
            tracing::info!("AlpmCatalog binary cache written to {:?}", path);
        }
    }

    pub fn load_system() -> Self {
        if let Some(cached) = Self::load_from_cache() {
            return cached;
        }

        let catalog = Self::parse_system_raw();
        catalog.save_to_cache();
        catalog
    }

    pub fn parse_system_raw() -> Self {
        let mut catalog = Self::default();

        let icons_dir = Path::new("/usr/share/swcatalog/icons");
        if icons_dir.is_dir() {
            catalog.icons_base = Some(icons_dir.to_path_buf());
        }

        let xml_dir = Path::new("/usr/share/swcatalog/xml");
        if xml_dir.is_dir()
            && let Ok(entries) = std::fs::read_dir(xml_dir)
        {
            for entry in entries.flatten() {
                let path = entry.path();
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                if name.ends_with(".xml.gz") {
                    if let Ok(file) = File::open(&path) {
                        let gz = GzDecoder::new(BufReader::new(file));
                        catalog.parse_xml(BufReader::new(gz));
                    }
                } else if name.ends_with(".xml")
                    && let Ok(file) = File::open(&path)
                {
                    catalog.parse_xml(BufReader::new(file));
                }
            }
        }

        // Also enrich with /usr/share/applications/*.desktop if any apps are missing
        catalog.enrich_from_desktop_files(Path::new("/usr/share/applications"));

        tracing::info!(
            "AlpmCatalog loaded: {} packages with AppStream/desktop metadata",
            catalog.by_pkgname.len()
        );

        catalog
    }

    pub fn get(&self, name: &str) -> Option<AlpmAppMetadata> {
        let resolve = |key: &str| -> Option<&AlpmAppMetadata> {
            self.by_pkgname
                .get(key)
                .or_else(|| self.by_id.get(key).and_then(|pk| self.by_pkgname.get(pk)))
        };

        let mut meta = resolve(name)
            .or_else(|| {
                let clean = name.strip_suffix(".desktop").unwrap_or(name);
                resolve(clean)
            })
            .or_else(|| {
                let lower = name.to_lowercase();
                resolve(&lower).or_else(|| {
                    let clean = lower.strip_suffix(".desktop").unwrap_or(&lower);
                    resolve(clean)
                })
            })
            .cloned()?;

        if let Some(ref cached_file) = meta.icon_cached_file {
            let base = self
                .icons_base
                .as_deref()
                .unwrap_or_else(|| Path::new("/usr/share/swcatalog/icons"));
            if let Some(local_path) = resolve_cached_icon(base, cached_file) {
                meta.icon = Some(PackageIcon::LocalPath(local_path));
            }
        }
        if meta.icon.is_none()
            && let Some(ref theme_name) = meta.icon_theme_name
        {
            meta.icon = Some(PackageIcon::Themed(theme_name.clone()));
        }

        Some(meta)
    }

    pub fn parse_xml<R: std::io::BufRead>(&mut self, buf_reader: R) {
        let mut reader = Reader::from_reader(buf_reader);
        reader.config_mut().trim_text(true);

        let matcher = LocaleMatcher::from_env();
        let mut buf = Vec::with_capacity(4096);
        let mut in_component = false;
        let mut in_provides = false;
        let mut comp = AlpmAppMetadata::default();

        let mut loc_name = LocalizedField::new();
        let mut loc_summary = LocalizedField::new();
        let mut loc_desc = LocalizedDescription::new();
        let mut loc_developer = LocalizedField::new();

        let mut current_tag = String::new();
        let mut current_type = String::new();
        let mut current_lang: Option<String> = None;
        let mut current_text = String::new();

        while let Ok(event) = reader.read_event_into(&mut buf) {
            match event {
                Event::Start(ref e) => {
                    let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
                    current_tag = name.clone();
                    current_type.clear();
                    current_lang = None;

                    if in_component {
                        for attr in e.attributes().flatten() {
                            let key = String::from_utf8_lossy(attr.key.as_ref());
                            let val = String::from_utf8_lossy(&attr.value);
                            if key == "xml:lang" {
                                current_lang = Some(val.trim().to_string());
                            } else if key == "type" {
                                current_type = val.to_string();
                            }
                        }
                    }

                    if name == "component" {
                        in_component = true;
                        comp = AlpmAppMetadata::default();
                        loc_name = LocalizedField::new();
                        loc_summary = LocalizedField::new();
                        loc_desc = LocalizedDescription::new();
                        loc_developer = LocalizedField::new();
                    } else if name == "provides" {
                        in_provides = true;
                    } else if name == "description" && in_component {
                        let is_tagged = current_lang.is_some();
                        let lang_score = matcher.score(current_lang.as_deref());
                        loc_desc.start_description_tag(is_tagged, lang_score);
                    }
                    current_text.clear();
                }
                Event::Text(ref e) if in_component => {
                    if let Ok(txt) = e.unescape() {
                        current_text.push_str(&txt);
                    }
                }
                Event::End(ref e) => {
                    let name_bytes = e.name();
                    let name = String::from_utf8_lossy(name_bytes.as_ref()).to_string();

                    if name == "component" {
                        if let Some(n) = loc_name.take() {
                            comp.name = n;
                        }
                        if let Some(s) = loc_summary.take() {
                            comp.summary = s;
                        }
                        if let Some(d) = loc_desc.finish() {
                            comp.description = Some(d);
                        }
                        if let Some(dev) = loc_developer.take() {
                            comp.developer = Some(dev);
                        }
                        self.index_component(comp.clone());
                        in_component = false;
                    } else if name == "provides" {
                        in_provides = false;
                    } else if in_component {
                        let text = current_text.trim();
                        match name.as_str() {
                            "pkgname" => {
                                if !text.is_empty() {
                                    comp.pkgname = text.to_string();
                                }
                            }
                            "id" => {
                                if in_provides {
                                    if !text.is_empty() {
                                        comp.provides_ids.push(text.to_string());
                                    }
                                } else if comp.id.is_empty() && !text.is_empty() {
                                    comp.id = text.to_string();
                                }
                            }
                            "launchable" => {
                                if !text.is_empty() {
                                    comp.launchables.push(text.to_string());
                                }
                            }
                            "name" => {
                                if let Some(score) = matcher.score(current_lang.as_deref()) {
                                    loc_name.update(score, text);
                                }
                            }
                            "summary" => {
                                if let Some(score) = matcher.score(current_lang.as_deref()) {
                                    loc_summary.update(score, text);
                                }
                            }
                            "p" | "li" => {
                                let has_lang = current_lang.is_some();
                                let p_score = matcher.score(current_lang.as_deref());
                                loc_desc.add_paragraph(has_lang, p_score, text);
                            }
                            "description" => {
                                loc_desc.end_description_tag();
                            }
                            "developer_name" => {
                                if let Some(score) = matcher.score(current_lang.as_deref()) {
                                    loc_developer.update(score, text);
                                }
                            }
                            "project_license" => {
                                if !text.is_empty() {
                                    comp.license = Some(text.to_string());
                                }
                            }
                            "url" => {
                                if current_type == "homepage" && !text.is_empty() {
                                    comp.homepage = Some(text.to_string());
                                }
                            }
                            "category" => {
                                if let Some(cat) = parse_category(text)
                                    && !comp.categories.contains(&cat)
                                {
                                    comp.categories.push(cat);
                                }
                            }
                            "keyword" => {
                                if !text.is_empty() {
                                    let kw_lower = text.to_lowercase();
                                    if !comp.keywords.contains(&kw_lower) {
                                        comp.keywords.push(kw_lower);
                                    }
                                }
                            }
                            "screenshot" | "image" => {
                                if (text.starts_with("http://") || text.starts_with("https://"))
                                    && (current_type == "source"
                                        || current_type.is_empty()
                                        || comp.screenshots.is_empty())
                                    && !comp.screenshots.contains(&text.to_string())
                                {
                                    comp.screenshots.push(text.to_string());
                                }
                            }
                            "icon" if !text.is_empty() => {
                                if current_type == "stock" {
                                    comp.icon = Some(PackageIcon::Themed(text.to_string()));
                                } else if current_type == "cached" {
                                    let clean_icon =
                                        if let Some((_, icon_part)) = text.split_once('_') {
                                            icon_part
                                                .strip_suffix(".jxl")
                                                .or_else(|| icon_part.strip_suffix(".png"))
                                                .or_else(|| icon_part.strip_suffix(".svg"))
                                                .unwrap_or(icon_part)
                                        } else {
                                            text.strip_suffix(".jxl")
                                                .or_else(|| text.strip_suffix(".png"))
                                                .or_else(|| text.strip_suffix(".svg"))
                                                .unwrap_or(text)
                                        };
                                    comp.icon_cached_file = Some(text.to_string());
                                    comp.icon_theme_name = Some(clean_icon.to_string());
                                } else if current_type == "remote"
                                    && (text.starts_with("http://") || text.starts_with("https://"))
                                {
                                    if comp.icon.is_none() {
                                        comp.icon = Some(PackageIcon::RemoteUrl(text.to_string()));
                                    }
                                } else if comp.icon.is_none() && !text.contains('/') {
                                    comp.icon = Some(PackageIcon::Themed(text.to_string()));
                                }
                            }
                            _ => {}
                        }
                    }
                    current_tag.clear();
                    current_text.clear();
                }
                Event::Eof => break,
                _ => {}
            }
            buf.clear();
        }
    }

    fn index_component(&mut self, mut comp: AlpmAppMetadata) {
        if comp.pkgname.is_empty() && !comp.id.is_empty() {
            let clean = comp.id.strip_suffix(".desktop").unwrap_or(&comp.id);
            if let Some(last) = clean.rsplit('.').next() {
                comp.pkgname = last.to_lowercase();
            } else {
                comp.pkgname = clean.to_lowercase();
            }
        }

        let canonical_key = if !comp.pkgname.is_empty() {
            comp.pkgname.clone()
        } else if !comp.id.is_empty() {
            comp.id
                .strip_suffix(".desktop")
                .unwrap_or(&comp.id)
                .to_lowercase()
        } else {
            return;
        };

        let lower_key = canonical_key.to_lowercase();
        if !self.by_pkgname.contains_key(&canonical_key) {
            self.by_pkgname.insert(canonical_key.clone(), comp.clone());
        }
        if lower_key != canonical_key {
            self.by_id
                .entry(lower_key)
                .or_insert_with(|| canonical_key.clone());
        }

        let insert_alias = |by_id: &mut HashMap<String, String>, raw: &str| {
            let clean = raw.strip_suffix(".desktop").unwrap_or(raw);
            for alias in [raw.to_string(), raw.to_lowercase(), clean.to_string(), clean.to_lowercase()] {
                if !alias.is_empty() && alias != canonical_key {
                    by_id.entry(alias).or_insert_with(|| canonical_key.clone());
                }
            }
            if let Some(last) = clean.rsplit('.').next() {
                let last_l = last.to_lowercase();
                if !last_l.is_empty() && last_l != canonical_key {
                    by_id.entry(last_l).or_insert_with(|| canonical_key.clone());
                }
            }
        };

        if !comp.id.is_empty() {
            insert_alias(&mut self.by_id, &comp.id);
        }
        for launch in &comp.launchables {
            insert_alias(&mut self.by_id, launch);
        }
        for prov in &comp.provides_ids {
            insert_alias(&mut self.by_id, prov);
        }
    }

    fn enrich_from_desktop_files(&mut self, dir: &Path) {
        if !dir.is_dir() {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };

        let matcher = LocaleMatcher::from_env();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("desktop") {
                continue;
            }

            let file_stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue;
            };

            let mut in_desktop_entry = false;
            let mut loc_name = LocalizedField::new();
            let mut loc_comment = LocalizedField::new();
            let mut icon = String::new();
            let mut categories_str = String::new();
            let mut nodisplay = false;

            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with('[') && trimmed.ends_with(']') {
                    in_desktop_entry = trimmed == "[Desktop Entry]";
                    continue;
                }
                if !in_desktop_entry {
                    continue;
                }

                if let Some((k, v)) = trimmed.split_once('=') {
                    let k = k.trim();
                    let v = v.trim();
                    if k == "Name" {
                        if let Some(s) = matcher.score(None) {
                            loc_name.update(s, v);
                        }
                    } else if let Some(lang) =
                        k.strip_prefix("Name[").and_then(|s| s.strip_suffix(']'))
                    {
                        if let Some(s) = matcher.score(Some(lang)) {
                            loc_name.update(s, v);
                        }
                    } else if k == "Comment" {
                        if let Some(s) = matcher.score(None) {
                            loc_comment.update(s, v);
                        }
                    } else if let Some(lang) =
                        k.strip_prefix("Comment[").and_then(|s| s.strip_suffix(']'))
                    {
                        if let Some(s) = matcher.score(Some(lang)) {
                            loc_comment.update(s, v);
                        }
                    } else if k == "Icon" && icon.is_empty() {
                        icon = v.to_string();
                    } else if k == "Categories" {
                        categories_str = v.to_string();
                    } else if k == "NoDisplay" && v.eq_ignore_ascii_case("true") {
                        nodisplay = true;
                    }
                }
            }

            let name = loc_name.take().unwrap_or_default();
            let comment = loc_comment.take().unwrap_or_default();

            if nodisplay || name.is_empty() {
                continue;
            }

            let mut categories = Vec::new();
            for part in categories_str.split(';') {
                if let Some(cat) = parse_category(part.trim())
                    && !categories.contains(&cat)
                {
                    categories.push(cat);
                }
            }
            if categories.is_empty() {
                categories.push(PackageCategory::Utilities);
            }

            let icon_obj = if !icon.is_empty() {
                if icon.starts_with('/') && Path::new(&icon).is_file() {
                    Some(PackageIcon::LocalPath(icon))
                } else {
                    Some(PackageIcon::Themed(icon))
                }
            } else {
                Some(PackageIcon::Themed("package-x-generic".to_string()))
            };

            let meta = AlpmAppMetadata {
                pkgname: file_stem.to_string(),
                id: format!("{}.desktop", file_stem),
                name,
                summary: comment,
                description: None,
                icon: icon_obj,
                icon_cached_file: None,
                icon_theme_name: None,
                categories,
                screenshots: vec![],
                homepage: None,
                license: None,
                developer: None,
                launchables: vec![format!("{}.desktop", file_stem)],
                provides_ids: vec![],
                keywords: vec![],
            };

            let canonical = file_stem.to_string();
            let lower = file_stem.to_lowercase();
            self.by_pkgname.entry(canonical.clone()).or_insert(meta);
            if lower != canonical {
                self.by_id
                    .entry(lower)
                    .or_insert_with(|| canonical.clone());
            }
            self.by_id
                .entry(format!("{}.desktop", file_stem))
                .or_insert(canonical);
        }
    }
}

pub fn parse_category(cat: &str) -> Option<PackageCategory> {
    match cat.to_lowercase().as_str() {
        "development" | "programming" | "ide" | "building" | "debugger" => {
            Some(PackageCategory::Development)
        }
        "game" | "games" | "arcade" | "action" | "adventure" | "strategy" | "puzzle" => {
            Some(PackageCategory::Games)
        }
        "graphics" | "2dgraphics" | "rastergraphics" | "vectorgraphics" | "photography" => {
            Some(PackageCategory::Graphics)
        }
        "network" | "internet" | "webbrowser" | "email" | "chat" | "instantmessaging" => {
            Some(PackageCategory::Internet)
        }
        "audiovideo" | "audio" | "video" | "multimedia" | "music" | "player" | "recorder" => {
            Some(PackageCategory::Multimedia)
        }
        "office" | "wordprocessor" | "spreadsheet" | "presentation" | "finance" => {
            Some(PackageCategory::Office)
        }
        "system" | "settings" | "hardware" | "terminalemulator" | "packagemanager" => {
            Some(PackageCategory::System)
        }
        "utility" | "utilities" | "accessories" | "archiving" | "compression" | "filemanager" => {
            Some(PackageCategory::Utilities)
        }
        _ => None,
    }
}

fn get_cache_icon_dir() -> PathBuf {
    let dir = pastor_cache_dir().join("icons");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn convert_jxl_to_png(
    jxl_path: &Path,
    png_path: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let img = jxl_oxide::JxlImage::builder().open(jxl_path)?;
    let render = img.render_frame(0)?;
    let fb = render.image_all_channels();
    let (width, height, channels) = (fb.width(), fb.height(), fb.channels());
    let buf = fb.buf();
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let idx = (x + y * width) * channels;
            let r = (buf[idx].clamp(0.0, 1.0) * 255.0) as u8;
            let g = if channels > 1 {
                (buf[idx + 1].clamp(0.0, 1.0) * 255.0) as u8
            } else {
                r
            };
            let b = if channels > 2 {
                (buf[idx + 2].clamp(0.0, 1.0) * 255.0) as u8
            } else {
                r
            };
            let a = if channels > 3 {
                (buf[idx + 3].clamp(0.0, 1.0) * 255.0) as u8
            } else {
                255
            };
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    let tmp_path = png_path.with_extension("png.tmp");
    image::save_buffer(
        &tmp_path,
        &rgba,
        width as u32,
        height as u32,
        image::ExtendedColorType::Rgba8,
    )?;
    std::fs::rename(&tmp_path, png_path)?;
    Ok(())
}

fn resolve_cached_icon(base: &Path, icon_file: &str) -> Option<String> {
    let cache_dir = get_cache_icon_dir();
    let stem = icon_file
        .strip_suffix(".jxl")
        .or_else(|| icon_file.strip_suffix(".png"))
        .or_else(|| icon_file.strip_suffix(".svg"))
        .unwrap_or(icon_file);

    // 1. Fast path: already converted PNG in ~/.cache/pastor/icons/
    let cached_png = cache_dir.join(format!("{stem}.png"));
    if cached_png.is_file() {
        if let Ok(meta) = cached_png.metadata()
            && meta.len() > 0
        {
            return Some(cached_png.to_string_lossy().to_string());
        }
        let _ = std::fs::remove_file(&cached_png);
    }

    if !base.is_dir() {
        return None;
    }

    let mut repo_dirs: Vec<PathBuf> = vec![
        base.join("archlinux-arch-extra"),
        base.join("archlinux-arch-multilib"),
        base.join("archlinux-arch-core"),
    ];

    // Discover any other repo directories in base (e.g. parchlinux-parch)
    if let Ok(entries) = std::fs::read_dir(base) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && !repo_dirs.iter().any(|d| d == &path) {
                repo_dirs.push(path);
            }
        }
    }

    // 2. Try exact filename first, then alternate extensions (.png, .svg, .jxl) for compatibility
    let mut filenames: Vec<String> = vec![icon_file.to_string()];
    for ext in ["png", "svg", "jxl"] {
        let alt = format!("{stem}.{ext}");
        if !filenames.iter().any(|f| f == &alt) {
            filenames.push(alt);
        }
    }

    for repo_dir in &repo_dirs {
        for size in &["128x128", "64x64", "48x48"] {
            for fname in &filenames {
                let candidate = repo_dir.join(size).join(fname);
                if !candidate.is_file() {
                    continue;
                }
                if fname.ends_with(".png") || fname.ends_with(".svg") {
                    return Some(candidate.to_string_lossy().to_string());
                }
                if fname.ends_with(".jxl")
                    && convert_jxl_to_png(&candidate, &cached_png).is_ok()
                {
                    return Some(cached_png.to_string_lossy().to_string());
                }
            }
        }
    }
    None
}
