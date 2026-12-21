pub mod actions;
pub mod header;
pub mod info_rows;
pub mod screenshots;
pub mod share;

use adw::prelude::*;
use pastor_core::{Package, TxEventReceiver};
use pastor_store::Store;

use crate::models::TxMonitor;

pub use screenshots::create_screenshot_widget;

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
        .maximum_size(1040)
        .tightening_threshold(720)
        .build();

    let content_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(20)
        .margin_top(16)
        .margin_bottom(28)
        .margin_start(16)
        .margin_end(16)
        .build();

    // 1. Hero Header (icon, title, meta, badges, primary actions)
    let (hero_widgets, actions_box) =
        header::create_hero_box(&pkg, &store, on_select_package.clone());

    actions::setup_actions(
        &actions_box,
        &pkg,
        &store,
        &monitor,
        on_downgrade,
        on_transaction_start,
    );
    content_box.append(&hero_widgets.hero_box);

    // 2. Horizontal Metadata Strip (Security, Size, Version, License, Source)
    let context_bar = info_rows::create_context_bar(&pkg);
    content_box.append(&context_bar);

    // 3. Two-column body on desktop (Screenshots left, About + Details right); stacks on narrow screens
    let body_layout = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(20)
        .halign(gtk4::Align::Fill)
        .build();

    let has_screenshots = !pkg.screenshots.is_empty();
    if has_screenshots {
        let primary_col = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .hexpand(true)
            .valign(gtk4::Align::Start)
            .build();

        let carousel_group = adw::PreferencesGroup::builder()
            .title(pastor_core::tr("Screenshots"))
            .build();

        let carousel = adw::Carousel::builder()
            .spacing(16)
            .allow_mouse_drag(true)
            .allow_scroll_wheel(true)
            .hexpand(true)
            .build();

        let n_shots = pkg.screenshots.len() as u32;
        for url in &pkg.screenshots {
            let slide_card = create_screenshot_widget(url);
            carousel.append(&slide_card);
        }

        let carousel_overlay = gtk4::Overlay::builder()
            .child(&carousel)
            .build();

        if n_shots > 1 {
            let prev_btn = gtk4::Button::builder()
                .icon_name("go-previous-symbolic")
                .css_classes(["osd", "circular", "carousel-arrow-btn"])
                .halign(gtk4::Align::Start)
                .valign(gtk4::Align::Center)
                .margin_start(8)
                .tooltip_text(pastor_core::tr("Previous screenshot"))
                .build();
            let next_btn = gtk4::Button::builder()
                .icon_name("go-next-symbolic")
                .css_classes(["osd", "circular", "carousel-arrow-btn"])
                .halign(gtk4::Align::End)
                .valign(gtk4::Align::Center)
                .margin_end(8)
                .tooltip_text(pastor_core::tr("Next screenshot"))
                .build();

            {
                let c = carousel.clone();
                prev_btn.connect_clicked(move |_| {
                    let cur = c.position().round() as u32;
                    let prev = if cur > 0 { cur - 1 } else { c.n_pages().saturating_sub(1) };
                    c.scroll_to(&c.nth_page(prev), true);
                });
            }
            {
                let c = carousel.clone();
                next_btn.connect_clicked(move |_| {
                    let n = c.n_pages();
                    if n > 0 {
                        let cur = c.position().round() as u32;
                        let next = (cur + 1) % n;
                        c.scroll_to(&c.nth_page(next), true);
                    }
                });
            }

            carousel_overlay.add_overlay(&prev_btn);
            carousel_overlay.add_overlay(&next_btn);
        }

        let dots = adw::CarouselIndicatorDots::builder()
            .carousel(&carousel)
            .halign(gtk4::Align::Center)
            .margin_top(6)
            .build();

        let carousel_container = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .build();
        carousel_container.append(&carousel_overlay);
        if n_shots > 1 {
            carousel_container.append(&dots);
        }
        carousel_group.add(&carousel_container);
        primary_col.append(&carousel_group);
        body_layout.append(&primary_col);
    }

    let side_col = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(16)
        .valign(gtk4::Align::Start)
        .hexpand(!has_screenshots)
        .width_request(if has_screenshots { 300 } else { -1 })
        .build();

    let about_group = info_rows::create_about_group(&pkg);
    side_col.append(&about_group);

    let specs_group = info_rows::create_specs_group(&pkg);
    side_col.append(&specs_group);

    body_layout.append(&side_col);
    content_box.append(&body_layout);

    // 4. What's New Section (only when real changelog notes exist)
    if let Some(whats_new_group) = info_rows::create_whats_new_group(&pkg) {
        content_box.append(&whats_new_group);
    }

    // 5. Dependencies Section
    if let Some(dep_group) = info_rows::create_dependencies_group(&pkg, &store, on_select_package) {
        content_box.append(&dep_group);
    }

    clamp.set_child(Some(&content_box));
    scrolled.set_child(Some(&clamp));

    // Responsive BreakpointBin: stacks body vertically below 780px and tightens hero below 580px
    let bin = adw::BreakpointBin::builder()
        .width_request(200)
        .height_request(200)
        .hexpand(true)
        .vexpand(true)
        .build();

    let stack_bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        780.0,
        adw::LengthUnit::Px,
    ));
    {
        let bl = body_layout.clone();
        let sc = side_col.clone();
        stack_bp.connect_apply(move |_| {
            bl.set_orientation(gtk4::Orientation::Vertical);
            sc.set_hexpand(true);
            sc.set_width_request(-1);
        });
    }
    {
        let bl = body_layout.clone();
        let sc = side_col.clone();
        stack_bp.connect_unapply(move |_| {
            bl.set_orientation(gtk4::Orientation::Horizontal);
            sc.set_hexpand(!has_screenshots);
            sc.set_width_request(if has_screenshots { 300 } else { -1 });
        });
    }
    bin.add_breakpoint(stack_bp);

    let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        580.0,
        adw::LengthUnit::Px,
    ));

    let hw_c = hero_widgets.clone();
    let cbox_c = content_box.clone();
    bp.connect_apply(move |_| {
        hw_c.set_narrow(true);
        cbox_c.set_margin_start(12);
        cbox_c.set_margin_end(12);
    });

    let hw_u = hero_widgets.clone();
    let cbox_u = content_box.clone();
    bp.connect_unapply(move |_| {
        hw_u.set_narrow(false);
        cbox_u.set_margin_start(16);
        cbox_u.set_margin_end(16);
    });

    bin.add_breakpoint(bp);
    bin.set_child(Some(&scrolled));

    bin.upcast()
}
