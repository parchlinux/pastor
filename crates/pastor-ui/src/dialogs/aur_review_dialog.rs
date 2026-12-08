use adw::prelude::*;
use pastor_aur::{ScanReport, TrustReport, TrustStatus};

/// Everything `show_aur_review_dialog` needs to render and act on an AUR
/// package review, gathered at scan time and passed as a single object.
pub struct AurReviewContext<'a> {
    pub pkg_name: &'a str,
    pub pkg_version: &'a str,
    pub trust: &'a TrustReport,
    pub scan_report: &'a ScanReport,
    pub diff_text: &'a str,
    pub missing_deps: &'a [String],
}

pub fn show_aur_review_dialog(
    parent: &impl IsA<gtk4::Widget>,
    ctx: AurReviewContext<'_>,
    on_confirm: impl FnOnce(bool) + 'static,
) {
    let AurReviewContext {
        pkg_name,
        pkg_version,
        trust,
        scan_report,
        diff_text,
        missing_deps,
    } = ctx;
    let window_title = format!("{}: {}", pastor_core::tr("AUR Security Review"), pkg_name);
    let window = adw::Window::builder()
        .title(&window_title)
        .default_width(840)
        .default_height(680)
        .modal(true)
        .build();

    if let Some(root) = parent.root()
        && let Ok(w) = root.downcast::<gtk4::Window>()
    {
        window.set_transient_for(Some(&w));
    }

    let toolbar_view = adw::ToolbarView::new();
    let header_bar = adw::HeaderBar::new();
    toolbar_view.add_top_bar(&header_bar);

    let main_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(16)
        .margin_top(16)
        .margin_bottom(20)
        .margin_start(20)
        .margin_end(20)
        .build();

    // -------------------------------------------------------------
    // 1. Maintainer Trust Banner
    // -------------------------------------------------------------
    let banner_frame = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(8)
        .css_classes(["card", "p-3"])
        .build();

    let (trust_title, trust_subtitle, trust_icon, trust_css) = match &trust.status {
        TrustStatus::MaintainerChanged { previous, current } => (
            pastor_core::tr("⚠️ Maintainer Identity Changed!").to_string(),
            format!(
                "{}: '{}' -> '{}'. {}",
                pastor_core::tr("Package maintainer changed"),
                previous,
                current,
                pastor_core::tr("This matches known 2026 supply-chain attack vectors. Please inspect the code changes carefully.")
            ),
            "dialog-warning-symbolic",
            "destructive-action",
        ),
        TrustStatus::FirstInstall => (
            pastor_core::tr("First Time Install: New Maintainer").to_string(),
            trust.details.clone(),
            "dialog-information-symbolic",
            "accent",
        ),
        TrustStatus::Orphaned { .. } => (
            pastor_core::tr("⚠️ Orphaned Package").to_string(),
            trust.details.clone(),
            "dialog-warning-symbolic",
            "destructive-action",
        ),
        TrustStatus::UnchangedMaintainer { maintainer } => (
            format!("{}: {}", pastor_core::tr("Verified Maintainer"), maintainer),
            pastor_core::tr("Maintainer identity matches previous install baseline. Showing diff against last known-good commit.").to_string(),
            "emblem-ok-symbolic",
            "success",
        ),
    };

    let banner_header = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(12)
        .build();

    let icon = gtk4::Image::builder()
        .icon_name(trust_icon)
        .pixel_size(28)
        .css_classes([trust_css])
        .build();

    let banner_text_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(4)
        .hexpand(true)
        .build();

    let title_lbl = gtk4::Label::builder()
        .label(&trust_title)
        .css_classes(["heading"])
        .halign(gtk4::Align::Start)
        .build();

    let subtitle_lbl = gtk4::Label::builder()
        .label(&trust_subtitle)
        .wrap(true)
        .css_classes(["caption", "dim-label"])
        .halign(gtk4::Align::Start)
        .build();

    banner_text_box.append(&title_lbl);
    banner_text_box.append(&subtitle_lbl);

    banner_header.append(&icon);
    banner_header.append(&banner_text_box);
    banner_frame.append(&banner_header);
    main_box.append(&banner_frame);

    // -------------------------------------------------------------
    // 2. Static Heuristic Scanner Findings
    // -------------------------------------------------------------
    let scanner_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(8)
        .css_classes(["card", "p-3"])
        .build();

    let scan_status_lbl = gtk4::Label::builder()
        .label(scan_report.summary_text())
        .css_classes(["heading"])
        .halign(gtk4::Align::Start)
        .build();
    scanner_box.append(&scan_status_lbl);

    if !scan_report.is_clean() {
        let findings_list = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();

        for finding in &scan_report.findings {
            let row = adw::ActionRow::builder()
                .title(format!(
                    "{}: {} ({}:{})",
                    finding.severity.badge_name(),
                    finding.title,
                    finding.file,
                    finding.line_number
                ))
                .subtitle(format!(
                    "{}\nLine: {}",
                    finding.description,
                    finding.line_content.trim()
                ))
                .build();

            let badge = gtk4::Label::builder()
                .label(finding.severity.badge_name())
                .css_classes(["caption", finding.severity.css_class()])
                .valign(gtk4::Align::Center)
                .build();
            row.add_suffix(&badge);
            findings_list.append(&row);
        }

        scanner_box.append(&findings_list);
    }
    main_box.append(&scanner_box);

    // -------------------------------------------------------------
    // 2b. Dependency disclosure: packages that will be installed as ROOT
    // -------------------------------------------------------------
    if !missing_deps.is_empty() {
        let deps_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .css_classes(["card", "p-3"])
            .build();

        let deps_title = gtk4::Label::builder()
            .label(pastor_core::tr(
                "Dependencies to be installed with elevated privileges",
            ))
            .css_classes(["heading"])
            .halign(gtk4::Align::Start)
            .wrap(true)
            .build();
        deps_box.append(&deps_title);

        let deps_body = gtk4::Label::builder()
            .label(missing_deps.join(", "))
            .css_classes(["caption"])
            .halign(gtk4::Align::Start)
            .wrap(true)
            .wrap_mode(gtk4::pango::WrapMode::WordChar)
            .build();
        deps_box.append(&deps_body);

        let deps_note = gtk4::Label::builder()
            .label(pastor_core::tr("These are official-repository packages required by the PKGBUILD. They will be installed via the pacman worker (marked as dependencies, removable later via `pacman -Qdt`). AUR dependencies are resolved and shown during the build."))
            .css_classes(["caption", "dim-label"])
            .halign(gtk4::Align::Start)
            .wrap(true)
            .build();
        deps_box.append(&deps_note);

        main_box.append(&deps_box);
    }

    // -------------------------------------------------------------
    // 3. Diff & Source Code Viewer (Monospace)
    // -------------------------------------------------------------
    let diff_title = gtk4::Label::builder()
        .label(pastor_core::tr("PKGBUILD / Commit Changes"))
        .css_classes(["heading"])
        .halign(gtk4::Align::Start)
        .build();
    main_box.append(&diff_title);

    let text_view = gtk4::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .left_margin(12)
        .right_margin(12)
        .top_margin(12)
        .bottom_margin(12)
        .build();

    let buffer = text_view.buffer();
    buffer.set_text(diff_text);

    let scrolled_diff = gtk4::ScrolledWindow::builder()
        .child(&text_view)
        .vexpand(true)
        .min_content_height(180)
        .css_classes(["card"])
        .build();
    main_box.append(&scrolled_diff);

    let has_critical = scan_report.has_critical();
    // S-004 gate: high-risk installs (first install / maintainer changed) must
    // scroll through the full PKGBUILD review before Proceed unlocks.
    let high_risk = matches!(
        &trust.status,
        TrustStatus::FirstInstall | TrustStatus::MaintainerChanged { .. }
    );

    if has_critical {
        let block_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(10)
            .css_classes(["card", "p-3", "destructive-action"])
            .build();

        let block_icon = gtk4::Image::builder()
            .icon_name("dialog-error-symbolic")
            .pixel_size(24)
            .build();

        let block_lbl = gtk4::Label::builder()
            .label(pastor_core::tr("⛔ Critical security threats detected in PKGBUILD / install script. Installation has been blocked for safety."))
            .wrap(true)
            .css_classes(["heading"])
            .halign(gtk4::Align::Start)
            .build();

        block_box.append(&block_icon);
        block_box.append(&block_lbl);
        main_box.append(&block_box);
    }

    // -------------------------------------------------------------
    // 4. Action Buttons & Confirmation
    // -------------------------------------------------------------
    let action_bar = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(12)
        .halign(gtk4::Align::End)
        .build();

    let cancel_btn = gtk4::Button::builder()
        .label(pastor_core::tr("Cancel"))
        .css_classes(["pill"])
        .build();

    let win_cancel = window.clone();
    cancel_btn.connect_clicked(move |_| {
        win_cancel.close();
    });

    let build_install_label = format!("{} v{}", pastor_core::tr("Build & Install"), pkg_version);
    let proceed_btn = gtk4::Button::builder()
        .label(&build_install_label)
        .css_classes(["suggested-action", "pill"])
        .sensitive(!has_critical)
        .build();

    if has_critical {
        proceed_btn.set_tooltip_text(Some(pastor_core::tr(
            "Installation is blocked due to critical security threats",
        )));
    } else if high_risk {
        proceed_btn.set_sensitive(false);
        proceed_btn.set_tooltip_text(Some(pastor_core::tr(
            "Scroll through the full PKGBUILD review below to continue",
        )));
        proceed_btn.update_property(&[gtk4::accessible::Property::Description(pastor_core::tr(
            "Scroll through the full PKGBUILD review to enable this button",
        ))]);

        let proceed_for_scroll = proceed_btn.clone();
        let unlocked = std::rc::Rc::new(std::cell::Cell::new(false));
        let unlocked_scroll = unlocked.clone();
        let vadj = scrolled_diff.vadjustment();
        vadj.connect_value_changed(move |adj| {
            if unlocked_scroll.get() {
                return;
            }
            let at_bottom = adj.value() + adj.page_size() >= adj.upper() - 4.0;
            if at_bottom {
                unlocked_scroll.set(true);
                proceed_for_scroll.set_sensitive(true);
                proceed_for_scroll.set_tooltip_text(None);
            }
        });
        // Short diffs that fit without scrolling unlock on the next idle tick.
        {
            let proceed_for_idle = proceed_btn.clone();
            let unlocked = unlocked.clone();
            let vadj = vadj.clone();
            glib::idle_add_local_once(move || {
                if unlocked.get() {
                    return;
                }
                let fits = vadj.upper() <= vadj.page_size() + 4.0 || vadj.page_size() == 0.0;
                if fits {
                    unlocked.set(true);
                    proceed_for_idle.set_sensitive(true);
                    proceed_for_idle.set_tooltip_text(None);
                }
            });
        }
    }

    let win_proceed = window.clone();
    let on_confirm_cell = std::rc::Rc::new(std::cell::RefCell::new(Some(on_confirm)));
    proceed_btn.connect_clicked(move |_| {
        win_proceed.close();
        if let Some(cb) = on_confirm_cell.borrow_mut().take() {
            cb(false);
        }
    });

    action_bar.append(&cancel_btn);
    action_bar.append(&proceed_btn);
    main_box.append(&action_bar);

    let scrolled_dialog = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .vexpand(true)
        .child(&main_box)
        .build();

    toolbar_view.set_content(Some(&scrolled_dialog));
    window.set_content(Some(&toolbar_view));
    window.present();
}
