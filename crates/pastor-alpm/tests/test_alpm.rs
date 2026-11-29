use pastor_alpm::{AlpmBackend, AlpmCatalog};
use pastor_core::PackageBackend;

/// The ALPM catalog is built from the *running system's* swcatalog, so its
/// contents vary between machines (which packages ship appstream data, which
/// have screenshots, etc.). Tests therefore assert internal consistency and
/// lookups of entries known to exist on the build machine, not the presence
/// of one specific package.
#[tokio::test]
async fn test_alpm_catalog_metadata() {
    let catalog = AlpmCatalog::load_system();
    assert!(
        !catalog.by_pkgname.is_empty(),
        "Catalog should have packages"
    );

    // Every entry must be internally consistent: non-empty names and ids,
    // and the by_id index must agree with by_pkgname entries.
    let mut checked = 0usize;
    for (pkgname, meta) in catalog.by_pkgname.iter().take(100) {
        assert!(!pkgname.is_empty(), "pkgname key must be non-empty");
        assert!(!meta.name.is_empty(), "display name must be non-empty");
        assert!(!meta.id.is_empty(), "appstream id must be non-empty");
        assert_eq!(
            meta.summary.trim(),
            meta.summary,
            "summary must not have stray whitespace"
        );
        checked += 1;
    }
    assert!(checked > 0, "should have inspected at least one entry");

    // A lookup for a key from the index must succeed and return consistent
    // metadata.
    if let Some((pkgname, expected)) = catalog.by_pkgname.iter().next() {
        let found = catalog.get(pkgname).expect("indexed entry must be found");
        assert_eq!(found.id, expected.id);
        assert_eq!(found.name, expected.name);
    }

    // A lookup of something not in any repo must simply be None.
    assert!(catalog.get("definitely-not-a-real-package-42").is_none());
}

#[tokio::test]
async fn test_alpm_user_syncdb_creation() {
    let pacman = pacmanconf::Config::new().unwrap();
    let db_path = pastor_alpm::backend::privileged::get_user_syncdb_path(&pacman);
    assert!(db_path.is_ok(), "User syncdb path should be created");
}
#[tokio::test]
async fn test_alpm_backend_operations() {
    let backend = AlpmBackend::new().expect("AlpmBackend should initialize");
    backend.wait_catalog_ready().await;

    // Spotlight must be Flatpak only
    let picks = backend
        .curated_picks()
        .await
        .expect("curated_picks should succeed");
    assert!(
        picks.is_empty(),
        "ALPM backend should not provide curated picks (spotlight is Flatpak only)"
    );

    // Updates should succeed and return pending updates
    let updates = backend.updates().await.expect("updates should succeed");
    println!("Found {} ALPM updates", updates.len());
    for u in updates.iter().take(5) {
        println!(
            "  Update: {} ({} -> {})",
            u.id.name, u.current_version, u.new_version
        );
    }

    // Search should return enriched packages
    let results = backend
        .search("firefox")
        .await
        .expect("search firefox should succeed");
    assert!(
        !results.is_empty(),
        "Search for firefox should return results"
    );
    let ff = results
        .iter()
        .find(|p| p.name == "firefox")
        .expect("firefox package should exist");
    if ff.display_name.is_some() {
        assert_eq!(ff.display_title(), "Firefox");
        assert!(ff.icon.is_some(), "firefox should have an icon");
    } else {
        assert_eq!(ff.display_title(), "firefox");
    }

    // Search for "disk utility" multi-term query
    let disk_results = backend
        .search("disk utility")
        .await
        .expect("search disk utility should succeed");
    assert!(
        !disk_results.is_empty(),
        "Search for 'disk utility' should return results"
    );
    let names: Vec<&str> = disk_results.iter().map(|p| p.name.as_str()).collect();
    println!("'disk utility' search results: {:?}", names);
    assert!(
        names.contains(&"gnome-disk-utility"),
        "results should include gnome-disk-utility"
    );
    assert_eq!(
        disk_results[0].name, "gnome-disk-utility",
        "gnome-disk-utility should be top ranked for 'disk utility'"
    );
}
