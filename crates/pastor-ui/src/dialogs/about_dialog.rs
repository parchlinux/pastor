use adw::prelude::*;

pub fn show_about_dialog(parent: &impl IsA<gtk4::Widget>) {
    let comments = pastor_core::tr("A complete store for Parch GNU/Linux.");
    let app_name = pastor_core::tr("Parch Store (Pastor)");
    let dev_name = pastor_core::tr("ParchLinux Team");
    let translator_credits = pastor_core::tr("translator-credits");

    let release_notes = "
<p>Version 0.5.0 introduces native hardware management, a cleaner interface, and major performance fixes:</p>
<ul>
  <li>Native Hardware &amp; Drivers: Built-in sysfs PCI/USB probing (no external parchprobe binary), NVIDIA generation detection, hybrid GPU warnings, and unified worker execution with live TransactionBar progress.</li>
  <li>System Tools Hub: Grouped Parch Doctor, Snapshots, Downgrade, Deb Installer, AppImages, and Bulk Install into a dedicated hub to simplify the sidebar.</li>
  <li>Unified Libadwaita UI: Consistent page widths, calmer source labels, single global search bar, and a streamlined Parch Doctor summary.</li>
  <li>Search Memory &amp; Speed: Capped AUR and Flatpak results, lightweight candidate scoring before building Package structs, real background search cancellation, and deduplicated AppStream catalog storage.</li>
  <li>Reliability &amp; Desktop Integration: Fixed rootless ALPM update checks (default every 3 days), prevented Installed view from syncing repos, tightened AppImage detection and .desktop cleanup, and added pastor://uninstall and pastor://hardware routes.</li>
</ul>
";

    let about = adw::AboutDialog::builder()
        .application_name(app_name)
        .application_icon("com.parchlinux.pastor")
        .developer_name(dev_name)
        .version(env!("CARGO_PKG_VERSION"))
        .copyright("© 2026 ParchLinux Team")
        .website("https://parchlinux.com")
        .issue_url("https://github.com/parchlinux/pastor/issues")
        .support_url("https://forum.parchlinux.com")
        .comments(comments)
        .release_notes(release_notes.trim())
        .release_notes_version("0.5.0")
        .developers(vec![
            "Sohrab Behdani <behdanisohrab@gmail.com>",
            "ParchLinux Team <contact@parchlinux.com>",
        ])
        .designers(vec!["ParchLinux Design Team"])
        .artists(vec!["ParchLinux Artwork Team"])
        .translator_credits(translator_credits)
        .license_type(gtk4::License::Gpl30)
        .build();

    about.add_link(
        pastor_core::tr("Parch Apps Web"),
        "https://apps.parchlinux.com",
    );
    about.add_link(pastor_core::tr("Parch Wiki"), "https://wiki.parchlinux.com");
    about.add_link(
        pastor_core::tr("Parch Community Forum"),
        "https://forum.parchlinux.com",
    );
    about.add_link(
        pastor_core::tr("Source Repository"),
        "https://github.com/parchlinux/pastor",
    );

    if let Some(root) = parent.root()
        && let Ok(w) = root.downcast::<gtk4::Window>()
    {
        about.present(Some(&w));
        return;
    }
    about.present(gtk4::Window::NONE);
}
