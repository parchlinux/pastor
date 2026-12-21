pub mod actions;
pub mod info_rows;
pub mod screenshots;
pub mod share;

use adw::prelude::*;
use gtk4::glib;
use pastor_core::{Package, PackageIcon, PackageSource, ParchRepoType, TxEventReceiver, format_size, tr};
use pastor_store::Store;

use crate::models::TxMonitor;

pub use screenshots::create_screenshot_widget;

fn build_app_icon(pkg: &Package, size: i32) -> gtk4::Image {
    match &pkg.icon {
        Some(PackageIcon::LocalPath(path)) => {
            let img = gtk4::Image::from_file(path);
            img.set_pixel_size(size);
            img
        }
        Some(PackageIcon::Themed(name)) => gtk4::Image::builder()
            .icon_name(crate::icons::resolve_package_theme_icon(name))
            .pixel_size(size)
            .build(),
        _ => gtk4::Image::builder()
            .icon_name("application-x-executable")
            .pixel_size(size)
            .build(),
    }
}

fn source_label(source: &PackageSource) -> String {
    match source {
        PackageSource::Parch(ParchRepoType::World) => "Parch World".to_string(),
        PackageSource::Parch(ParchRepoType::Void) => "Parch Void".to_string(),
        PackageSource::Arch(repo) => format!("Arch ({repo})"),
        PackageSource::Aur => "AUR".to_string(),
        PackageSource::Flatpak { remote } => format!("Flatpak ({remote})"),
        PackageSource::Bootc => "bootc".to_string(),
        PackageSource::Waydroid => "Waydroid".to_string(),
    }
}

fn security_label(source: &PackageSource) -> &'static str {
    match source {
        PackageSource::Flatpak { .. } => tr("Sandboxed"),
        PackageSource::Bootc => tr("Immutable"),
        PackageSource::Aur => tr("Community PKGBUILD"),
        _ => tr("Official Repo"),
    }
}

fn clean_maintainer(raw: Option<&str>) -> String {
    let val = raw.unwrap_or("ParchLinux Contributors");
    if let Some((name, _)) = val.split_once('<') {
        name.trim().to_string()
    } else {
        val.trim().to_string()
    }
}

fn stat_cell(label: &str, value: &str) -> gtk4::Box {
    let cell = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(4)
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .hexpand(true)
        .margin_top(6)
        .margin_bottom(6)
        .build();

    let lbl = gtk4::Label::builder()
        .label(label)
        .css_classes(["store-stat-label"])
        .halign(gtk4::Align::Center)
        .build();

    let val = gtk4::Label::builder()
        .label(value)
        .css_classes(["store-stat-value"])
        .halign(gtk4::Align::Center)
        .wrap(true)
        .justify(gtk4::Justification::Center)
        .build();

    cell.append(&lbl);
    cell.append(&val);
    cell
}

fn info_kv(label: &str, value: &str) -> gtk4::Box {
    let box_v = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(3)
        .hexpand(true)
        .margin_top(4)
        .margin_bottom(4)
        .build();

    let k = gtk4::Label::builder()
        .label(label)
        .css_classes(["caption", "dim-label"])
        .halign(gtk4::Align::Start)
        .build();

    let v = gtk4::Label::builder()
        .label(value)
        .halign(gtk4::Align::Start)
        .selectable(true)
        .wrap(true)
        .wrap_mode(gtk4::pango::WrapMode::WordChar)
        .build();

    box_v.append(&k);
    box_v.append(&v);
    box_v
}

pub fn create_package_details_view(
    pkg: Package,
    store: Store,
    monitor: TxMonitor,
    on_select_package: impl Fn(Package) + 'static + Clone,
    on_downgrade: impl Fn(String) + 'static + Clone,
    on_transaction_start: impl Fn(TxEventReceiver) + 'static + Clone,
) -> gtk4::Widget {
    let scrolled = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .vexpand(true)
        .build();

    let clamp = adw::Clamp::builder()
        .maximum_size(940)
        .tightening_threshold(640)
        .build();

    let root = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(22)
        .margin_top(24)
        .margin_bottom(40)
        .margin_start(20)
        .margin_end(20)
        .build();

    // =========================================================================
    // 1. Apple-style Hero Header: clean icon + title/subtitle + compact actions
    // =========================================================================
    let hero_row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(22)
        .valign(gtk4::Align::Center)
        .build();

    let icon_frame = gtk4::Box::builder()
        .css_classes(["store-app-icon"])
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::Center)
        .build();
    let icon_img = build_app_icon(&pkg, crate::icons::ICON_SIZE_XL);
    icon_frame.append(&icon_img);
    hero_row.append(&icon_frame);

    let hero_meta = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(6)
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .build();

    let title_lbl = gtk4::Label::builder()
        .label(pkg.display_title())
        .css_classes(["store-detail-title"])
        .halign(gtk4::Align::Start)
        .wrap(true)
        .wrap_mode(gtk4::pango::WrapMode::WordChar)
        .build();
    hero_meta.append(&title_lbl);

    let subtitle_text = if !pkg.summary.trim().is_empty() {
        pkg.summary.trim().to_string()
    } else {
        clean_maintainer(pkg.maintainer.as_deref())
    };
    let subtitle_lbl = gtk4::Label::builder()
        .label(&subtitle_text)
        .css_classes(["dim-label", "store-detail-subtitle"])
        .halign(gtk4::Align::Start)
        .wrap(true)
        .wrap_mode(gtk4::pango::WrapMode::WordChar)
        .lines(2)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    hero_meta.append(&subtitle_lbl);

    let actions_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(10)
        .margin_top(10)
        .halign(gtk4::Align::Start)
        .valign(gtk4::Align::Center)
        .build();

    actions::setup_actions(
        &actions_box,
        &pkg,
        &store,
        &monitor,
        on_downgrade,
        on_transaction_start,
    );
    hero_meta.append(&actions_box);
    hero_row.append(&hero_meta);
    root.append(&hero_row);

    // =========================================================================
    // 2. Clean Stats Strip (Apple App Store style, separated by hairlines)
    // =========================================================================
    root.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

    let stats_strip = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .homogeneous(false)
        .spacing(8)
        .build();

    let v_sep = || {
        gtk4::Separator::builder()
            .orientation(gtk4::Orientation::Vertical)
            .valign(gtk4::Align::Center)
            .height_request(28)
            .width_request(1)
            .build()
    };

    let size_text = pkg
        .size_download
        .or(pkg.size_installed)
        .map(format_size)
        .unwrap_or_else(|| tr("Varies").to_string());
    let lic_text = pkg.license.as_deref().unwrap_or("Open Source");
    let src_short = match &pkg.id.source {
        PackageSource::Parch(_) => "Parch",
        PackageSource::Arch(_) => "Arch",
        PackageSource::Aur => "AUR",
        PackageSource::Flatpak { .. } => "Flatpak",
        PackageSource::Bootc => "bootc",
        PackageSource::Waydroid => "Waydroid",
    };

    stats_strip.append(&stat_cell(tr("SECURITY"), security_label(&pkg.id.source)));
    stats_strip.append(&v_sep());
    stats_strip.append(&stat_cell(tr("SIZE"), &size_text));
    stats_strip.append(&v_sep());
    stats_strip.append(&stat_cell(tr("VERSION"), &pkg.version));
    stats_strip.append(&v_sep());
    stats_strip.append(&stat_cell(tr("LICENSE"), lic_text));
    stats_strip.append(&v_sep());
    stats_strip.append(&stat_cell(tr("SOURCE"), src_short));
    root.append(&stats_strip);

    root.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

    // =========================================================================
    // 3. Full-width Screenshot Preview Gallery (never squished!)
    // =========================================================================
    if !pkg.screenshots.is_empty() {
        let shot_section = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(12)
            .build();

        let shot_heading = gtk4::Label::builder()
            .label(tr("Preview"))
            .css_classes(["title-3"])
            .halign(gtk4::Align::Start)
            .build();
        shot_section.append(&shot_heading);

        let carousel = adw::Carousel::builder()
            .spacing(16)
            .allow_mouse_drag(true)
            .allow_scroll_wheel(true)
            .hexpand(true)
            .height_request(340)
            .build();

        let n_shots = pkg.screenshots.len() as u32;
        for url in &pkg.screenshots {
            let slide = create_screenshot_widget(url);
            carousel.append(&slide);
        }

        let overlay = gtk4::Overlay::builder()
            .child(&carousel)
            .css_classes(["store-preview-frame"])
            .build();

        if n_shots > 1 {
            let prev_btn = gtk4::Button::builder()
                .icon_name("go-previous-symbolic")
                .css_classes(["osd", "circular", "carousel-arrow-btn"])
                .halign(gtk4::Align::Start)
                .valign(gtk4::Align::Center)
                .margin_start(12)
                .tooltip_text(tr("Previous screenshot"))
                .build();
            let next_btn = gtk4::Button::builder()
                .icon_name("go-next-symbolic")
                .css_classes(["osd", "circular", "carousel-arrow-btn"])
                .halign(gtk4::Align::End)
                .valign(gtk4::Align::Center)
                .margin_end(12)
                .tooltip_text(tr("Next screenshot"))
                .build();

            {
                let c = carousel.clone();
                prev_btn.connect_clicked(move |_| {
                    let cur = c.position().round() as u32;
                    let prev = if cur > 0 {
                        cur - 1
                    } else {
                        c.n_pages().saturating_sub(1)
                    };
                    c.scroll_to(&c.nth_page(prev), true);
                });
            }
            {
                let c = carousel.clone();
                next_btn.connect_clicked(move |_| {
                    let n = c.n_pages();
                    if n > 0 {
                        let cur = c.position().round() as u32;
                        c.scroll_to(&c.nth_page((cur + 1) % n), true);
                    }
                });
            }

            overlay.add_overlay(&prev_btn);
            overlay.add_overlay(&next_btn);
        }

        shot_section.append(&overlay);

        if n_shots > 1 {
            let dots = adw::CarouselIndicatorDots::builder()
                .carousel(&carousel)
                .halign(gtk4::Align::Center)
                .build();
            shot_section.append(&dots);
        }

        root.append(&shot_section);
        root.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
    }

    // =========================================================================
    // 4. About Section (clean editorial paragraph, no heavy card chrome)
    // =========================================================================
    let about_section = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(10)
        .build();

    let about_heading = gtk4::Label::builder()
        .label(tr("About"))
        .css_classes(["title-3"])
        .halign(gtk4::Align::Start)
        .build();
    about_section.append(&about_heading);

    let body_text = pkg
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&pkg.summary);
    let about_body = gtk4::Label::builder()
        .label(glib::markup_escape_text(body_text).as_str())
        .use_markup(false)
        .halign(gtk4::Align::Start)
        .wrap(true)
        .wrap_mode(gtk4::pango::WrapMode::WordChar)
        .selectable(true)
        .css_classes(["store-about-body"])
        .build();
    about_body.set_label(body_text);
    about_section.append(&about_body);
    root.append(&about_section);

    // =========================================================================
    // 5. What's New (only when real changelog exists)
    // =========================================================================
    if let Some(ref changelog) = pkg.changelog
        && !changelog.trim().is_empty()
    {
        root.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
        let wn = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .build();
        wn.append(
            &gtk4::Label::builder()
                .label(tr("What's New"))
                .css_classes(["title-3"])
                .halign(gtk4::Align::Start)
                .build(),
        );
        wn.append(
            &gtk4::Label::builder()
                .label(changelog.trim())
                .halign(gtk4::Align::Start)
                .wrap(true)
                .wrap_mode(gtk4::pango::WrapMode::WordChar)
                .css_classes(["dim-label", "store-about-body"])
                .build(),
        );
        root.append(&wn);
    }

    // =========================================================================
    // 6. Information Grid (clean 2-column Apple App Store spec grid)
    // =========================================================================
    root.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));

    let info_section = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(12)
        .build();
    info_section.append(
        &gtk4::Label::builder()
            .label(tr("Information"))
            .css_classes(["title-3"])
            .halign(gtk4::Align::Start)
            .build(),
    );

    let info_grid = gtk4::Grid::builder()
        .column_spacing(32)
        .row_spacing(12)
        .column_homogeneous(true)
        .build();

    let dev_display = clean_maintainer(pkg.maintainer.as_deref());
    let dl_size = pkg
        .size_download
        .map(format_size)
        .unwrap_or_else(|| tr("Varies").to_string());
    let inst_size = pkg
        .size_installed
        .map(format_size)
        .unwrap_or_else(|| tr("Varies").to_string());

    info_grid.attach(&info_kv(tr("Developer"), &dev_display), 0, 0, 1, 1);
    info_grid.attach(&info_kv(tr("Version"), &pkg.version), 1, 0, 1, 1);
    info_grid.attach(&info_kv(tr("Package"), &pkg.id.name), 0, 1, 1, 1);
    info_grid.attach(&info_kv(tr("License"), lic_text), 1, 1, 1, 1);
    info_grid.attach(&info_kv(tr("Source"), &source_label(&pkg.id.source)), 0, 2, 1, 1);
    info_grid.attach(&info_kv(tr("Download Size"), &dl_size), 1, 2, 1, 1);
    info_grid.attach(&info_kv(tr("Installed Size"), &inst_size), 0, 3, 1, 1);
    info_grid.attach(&info_kv(tr("Architecture"), std::env::consts::ARCH), 1, 3, 1, 1);

    info_section.append(&info_grid);
    root.append(&info_section);

    // =========================================================================
    // 7. Dependencies (only when present, compact flow)
    // =========================================================================
    if let Some(dep_group) = info_rows::create_dependencies_group(&pkg, &store, on_select_package) {
        root.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
        root.append(&dep_group);
    }

    clamp.set_child(Some(&root));
    scrolled.set_child(Some(&clamp));

    // Responsive adjustment for narrow/mobile viewports
    let bin = adw::BreakpointBin::builder()
        .width_request(200)
        .height_request(200)
        .hexpand(true)
        .vexpand(true)
        .build();

    let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        580.0,
        adw::LengthUnit::Px,
    ));
    {
        let r = root.clone();
        let i = icon_img.clone();
        let hr = hero_row.clone();
        let c_opt = info_grid.clone();
        bp.connect_apply(move |_| {
            r.set_margin_start(14);
            r.set_margin_end(14);
            hr.set_spacing(14);
            i.set_pixel_size(72);
            c_opt.set_column_spacing(16);
        });
    }
    {
        let r = root;
        let i = icon_img;
        let hr = hero_row;
        let c_opt = info_grid;
        bp.connect_unapply(move |_| {
            r.set_margin_start(20);
            r.set_margin_end(20);
            hr.set_spacing(22);
            i.set_pixel_size(96);
            c_opt.set_column_spacing(32);
        });
    }
    bin.add_breakpoint(bp);
    bin.set_child(Some(&scrolled));
    bin.upcast()
}
