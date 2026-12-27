use adw::prelude::*;

pub fn show_about_dialog(parent: &impl IsA<gtk4::Widget>) {
    let comments = pastor_core::tr("A complete store for Parch GNU/Linux.");
    let app_name = pastor_core::tr("Parch Store (Pastor)");
    let dev_name = pastor_core::tr("ParchLinux Team");
    let translator_credits = pastor_core::tr("translator-credits");

    let release_notes = "
<p>Version 0.6.0 adds opt-in UEFI Secure Boot management, cuts memory usage, and improves search responsiveness:</p>
<ul>
  <li>Secure Boot Manager: Integrated <code>parch-secureboot</code> via a modular view accessible from Hardware &amp; Drivers, System Tools, and <code>pastor://secureboot</code>. Supports GRUB (standard/UKI), rEFInd (UKI), non-interactive MOK password enrollment, rebuild/re-sign, and firmware-safe disable.</li>
  <li>Lower RAM Usage: Added a bounded scaled icon texture cache (max 2x size, capped at 256px), freed unbound list/grid row widgets immediately, released transient details/search views when switching sections, and fixed stale ALPM v5 cache cleanup.</li>
  <li>Smoother Search: Increased debounce to 650ms so search waits until you finish typing, skips automatic 1-character queries (Enter searches immediately), and shows an explicit error state on failure.</li>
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
        .release_notes_version("0.6.0")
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
