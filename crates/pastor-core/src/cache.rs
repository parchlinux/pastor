use std::fs::File;
use std::path::{Path, PathBuf};

/// Magic bytes of the validated binary cache container (see [`read_cache_file`]).
pub const CACHE_MAGIC: [u8; 8] = *b"PSTRCAT5";
/// Cache files larger than this are treated as corrupt and rejected outright.
const MAX_CACHE_BYTES: u64 = 256 * 1024 * 1024;

/// FNV-1a 64-bit hash, used as an integrity checksum for cache containers.
fn fnv1a(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in data {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Write `payload` to `path` inside a validated container:
/// `MAGIC (8B) | payload_len (u64 LE) | payload | checksum (u64 LE)`.
///
/// On load this lets us reject truncated or corrupted files *before* handing
/// any length field to bincode, so a corrupt cache can never make the app
/// attempt to allocate gigabytes (bincode trusts the encoded string/vec
/// lengths and aborts the process on huge allocations).
pub fn write_cache_file(path: &Path, payload: &[u8]) -> std::io::Result<()> {
    use std::io::Write;

    if payload.len() as u64 > MAX_CACHE_BYTES {
        return Err(std::io::Error::other("cache payload exceeds size limit"));
    }
    let mut file = std::io::BufWriter::new(File::create(path)?);
    file.write_all(&CACHE_MAGIC)?;
    file.write_all(&(payload.len() as u64).to_le_bytes())?;
    file.write_all(payload)?;
    file.write_all(&fnv1a(payload).to_le_bytes())?;
    file.flush()
}

/// Read back a container written by [`write_cache_file`], returning the
/// payload only if every structural and integrity check passes.
pub fn read_cache_file(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;

    let meta = path.metadata().ok()?;
    if meta.len() < 24 || meta.len() > MAX_CACHE_BYTES {
        return None;
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    std::fs::File::open(path).ok()?.read_to_end(&mut buf).ok()?;

    // The file can be truncated concurrently after `metadata()`; only ever
    // index into what we actually read.
    if buf.len() < 24 {
        return None;
    }

    if buf[..8] != CACHE_MAGIC {
        return None;
    }
    let payload_len = u64::from_le_bytes(buf[8..16].try_into().ok()?);
    // `checked_add` instead of `16 + payload_len + 8`: a corrupted length
    // near `u64::MAX` must not overflow and panic in debug builds.
    if payload_len.checked_add(24) != Some(buf.len() as u64) {
        return None;
    }
    let payload_end = 16 + payload_len as usize;
    let checksum = u64::from_le_bytes(buf[payload_end..].try_into().ok()?);
    if checksum != fnv1a(&buf[16..payload_end]) {
        return None;
    }
    buf.truncate(payload_end);
    buf.drain(0..16);
    Some(buf)
}

/// Get the base cache directory for Pastor (`$XDG_CACHE_HOME/pastor` or `~/.cache/pastor`).
pub fn pastor_cache_dir() -> PathBuf {
    let cache_home = std::env::var("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
            PathBuf::from(home).join(".cache")
        });
    cache_home.join("pastor")
}

/// Automatically detect and remove obsolete, legacy, or corrupted cache files in the given directory.
/// Keeps current v5 catalogs and removes older format binaries (v1-v4, unversioned) that waste disk space or cause conflicts.
pub fn cleanup_stale_caches_in(cache_dir: &Path) {
    if !cache_dir.is_dir() {
        return;
    }

    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let fname = entry.file_name().to_string_lossy().to_string();

        if path.is_file() {
            // 1. Obsolete ALPM catalogs: anything starting with "alpm_catalog" and ending with ".bin"
            // that is NOT the active "alpm_catalog_v6.bin"
            if fname.starts_with("alpm_catalog")
                && fname.ends_with(".bin")
                && fname != "alpm_catalog_v6.bin"
            {
                tracing::info!("Removing obsolete ALPM catalog cache: {:?}", path);
                let _ = std::fs::remove_file(&path);
                continue;
            }

            // 2. Obsolete Flatpak catalogs: older versions (flatpak_*.bin not starting with flatpak_v5_)
            if fname.starts_with("flatpak")
                && fname.ends_with(".bin")
                && !fname.starts_with("flatpak_v5_")
            {
                tracing::info!("Removing obsolete Flatpak catalog cache: {:?}", path);
                let _ = std::fs::remove_file(&path);
                continue;
            }

            // 3. Truncated or empty 0-byte cache files that were interrupted during generation
            if fname.ends_with(".bin")
                && let Ok(meta) = path.metadata()
                && meta.len() == 0
            {
                tracing::info!("Removing empty/truncated 0-byte cache file: {:?}", path);
                let _ = std::fs::remove_file(&path);
                continue;
            }
        }
    }

    // Clean up temporary files in screenshots or icons subdirectories if present
    for subdir_name in &["screenshots", "icons"] {
        let sub = cache_dir.join(subdir_name);
        if sub.is_dir()
            && let Ok(sub_entries) = std::fs::read_dir(&sub)
        {
            for sub_entry in sub_entries.flatten() {
                let spath = sub_entry.path();
                let sfname = sub_entry.file_name().to_string_lossy().to_string();
                if sfname.ends_with(".tmp") {
                    let _ = std::fs::remove_file(&spath);
                } else if let Ok(meta) = spath.metadata()
                    && meta.is_file()
                    && meta.len() == 0
                {
                    let _ = std::fs::remove_file(&spath);
                }
            }
        }
    }
}

/// Automatically detect and remove obsolete, legacy, or corrupted cache files in the default Pastor cache directory.
pub fn cleanup_stale_caches() {
    cleanup_stale_caches_in(&pastor_cache_dir());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cleanup_stale_caches() {
        let temp_dir =
            std::env::temp_dir().join(format!("pastor_test_cache_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);

        let v2_alpm = temp_dir.join("alpm_catalog_v2.bin");
        let v4_alpm = temp_dir.join("alpm_catalog_v4.bin");
        let v5_alpm = temp_dir.join("alpm_catalog_v5.bin");
        let v6_alpm = temp_dir.join("alpm_catalog_v6.bin");
        let old_flatpak = temp_dir.join("flatpak_flathub.bin");
        let v4_flatpak = temp_dir.join("flatpak_v4_flathub.bin");
        let v5_flatpak = temp_dir.join("flatpak_v5_flathub.bin");
        let zero_byte = temp_dir.join("corrupted.bin");

        let _ = std::fs::write(&v2_alpm, b"dummy v2 data");
        let _ = std::fs::write(&v4_alpm, b"dummy v4 data");
        let _ = std::fs::write(&v5_alpm, b"dummy v5 data");
        let _ = std::fs::write(&v6_alpm, b"dummy v6 data");
        let _ = std::fs::write(&old_flatpak, b"dummy old flatpak data");
        let _ = std::fs::write(&v4_flatpak, b"dummy v4 flatpak data");
        let _ = std::fs::write(&v5_flatpak, b"dummy v5 flatpak data");
        let _ = std::fs::write(&zero_byte, b"");

        cleanup_stale_caches_in(&temp_dir);

        assert!(!v2_alpm.exists(), "alpm_catalog_v2.bin should be deleted");
        assert!(!v4_alpm.exists(), "alpm_catalog_v4.bin should be deleted");
        assert!(!v5_alpm.exists(), "alpm_catalog_v5.bin should be deleted");
        assert!(v6_alpm.exists(), "alpm_catalog_v6.bin should be preserved");
        assert!(
            !old_flatpak.exists(),
            "flatpak_flathub.bin should be deleted"
        );
        assert!(
            !v4_flatpak.exists(),
            "flatpak_v4_flathub.bin should be deleted"
        );
        assert!(
            v5_flatpak.exists(),
            "flatpak_v5_flathub.bin should be preserved"
        );
        assert!(
            !zero_byte.exists(),
            "0-byte corrupted.bin should be deleted"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_cache_container_roundtrip() {
        let temp = std::env::temp_dir().join(format!("pastor_container_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp);
        let path = temp.join("roundtrip.bin");

        let payload: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
        write_cache_file(&path, &payload).expect("write should succeed");
        assert_eq!(read_cache_file(&path).as_deref(), Some(&payload[..]));

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn test_cache_container_rejects_corruption() {
        let temp = std::env::temp_dir().join(format!("pastor_corrupt_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp);
        let path = temp.join("corrupt.bin");

        let payload = b"hello pastor cache payload".to_vec();
        write_cache_file(&path, &payload).expect("write should succeed");
        let mut raw = std::fs::read(&path).expect("read back");

        // Flip one byte inside the payload: checksum must catch it.
        let flip_at = 16 + 3;
        raw[flip_at] ^= 0xFF;
        let _ = std::fs::write(&path, &raw);
        assert_eq!(read_cache_file(&path), None, "bit flip must be detected");

        // Truncated file must be rejected, not deserialized.
        write_cache_file(&path, &payload).expect("rewrite");
        let mut raw = std::fs::read(&path).expect("read back");
        raw.truncate(raw.len() - 5);
        let _ = std::fs::write(&path, &raw);
        assert_eq!(read_cache_file(&path), None, "truncation must be detected");

        // Wrong magic must be rejected before any length is trusted.
        write_cache_file(&path, &payload).expect("rewrite");
        let mut raw = std::fs::read(&path).expect("read back");
        raw[0] = b'X';
        let _ = std::fs::write(&path, &raw);
        assert_eq!(read_cache_file(&path), None, "bad magic must be detected");

        // The classic v4 failure mode: raw bincode with a garbage length
        // prefix must never be accepted as a container.
        let _ = std::fs::write(&path, bincode::serialize(&payload).unwrap());
        assert_eq!(read_cache_file(&path), None, "raw bincode must be rejected");

        // A corrupted `payload_len` near `u64::MAX` must be rejected without
        // overflowing the length arithmetic (which panics in debug builds).
        let mut huge = Vec::new();
        huge.extend_from_slice(&CACHE_MAGIC);
        huge.extend_from_slice(&u64::MAX.to_le_bytes());
        huge.extend_from_slice(b"0123456789abcdef");
        let _ = std::fs::write(&path, &huge);
        assert_eq!(read_cache_file(&path), None, "huge length must be rejected");

        let _ = std::fs::remove_dir_all(&temp);
    }
}
