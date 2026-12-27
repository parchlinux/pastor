pub mod device_group;

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::glib;
use pastor_core::{TxEventReceiver, tr};
use pastor_drivers::{Category, ProbeReport};
use pastor_store::Store;

pub fn create_drivers_view(
    store: Store,
    on_tx_start: impl Fn(TxEventReceiver) + 'static + Clone,
    on_open_secureboot: impl Fn() + 'static + Clone,
) -> gtk4::Widget {
    let content_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(18)
        .margin_top(16)
        .margin_bottom(28)
        .margin_start(16)
        .margin_end(16)
        .build();

    let summary_group = adw::PreferencesGroup::new();
    let summary_row = adw::ActionRow::builder()
        .title(tr("Scanning hardware…"))
        .subtitle(tr("Detecting GPU, network, audio, and Bluetooth devices"))
        .build();
    let summary_icon = gtk4::Image::builder()
        .icon_name("computer-symbolic")
        .pixel_size(24)
        .valign(gtk4::Align::Center)
        .build();
    summary_row.add_prefix(&summary_icon);

    let refresh_btn = gtk4::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text(tr("Rescan Hardware"))
        .css_classes(["flat", "circular"])
        .valign(gtk4::Align::Center)
        .build();
    summary_row.add_suffix(&refresh_btn);
    summary_group.add(&summary_row);
    content_box.append(&summary_group);

    let security_group = adw::PreferencesGroup::builder()
        .title(tr("Firmware & Boot Security"))
        .build();
    let sb_row = adw::ActionRow::builder()
        .title(tr("Secure Boot"))
        .subtitle(tr(
            "Inspect UEFI Secure Boot state and enable shim-based Secure Boot on demand",
        ))
        .activatable(true)
        .build();
    sb_row.add_prefix(&gtk4::Image::builder()
        .icon_name(crate::icons::secureboot_icon())
        .pixel_size(20)
        .valign(gtk4::Align::Center)
        .build());
    sb_row.add_suffix(&gtk4::Image::builder()
        .icon_name("go-next-symbolic")
        .pixel_size(16)
        .valign(gtk4::Align::Center)
        .css_classes(["dim-label"])
        .build());
    sb_row.connect_activated(move |_| {
        on_open_secureboot();
    });
    security_group.add(&sb_row);
    content_box.append(&security_group);

    let dynamic_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(18)
        .build();
    content_box.append(&dynamic_box);

    let clamp = adw::Clamp::builder()
        .maximum_size(960)
        .tightening_threshold(720)
        .vexpand(true)
        .build();
    clamp.set_child(Some(&content_box));

    let scrolled = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .vexpand(true)
        .child(&clamp)
        .build();

    let run_scan: Rc<RefCell<Option<Rc<dyn Fn(bool)>>>> = Rc::new(RefCell::new(None));
    let scan_fn: Rc<dyn Fn(bool)> = {
        let store = store.clone();
        let summary_row = summary_row.clone();
        let summary_icon = summary_icon.clone();
        let dynamic_box = dynamic_box.clone();
        let on_tx = on_tx_start.clone();

        Rc::new(move |force_refresh: bool| {
            while let Some(child) = dynamic_box.first_child() {
                dynamic_box.remove(&child);
            }
            summary_row.set_title(tr("Scanning hardware…"));
            summary_row.set_subtitle(tr("Detecting GPU, network, audio, and Bluetooth devices"));
            summary_icon.set_icon_name(Some("computer-symbolic"));

            let spinner = gtk4::Spinner::builder()
                .spinning(true)
                .width_request(32)
                .height_request(32)
                .margin_top(24)
                .margin_bottom(24)
                .halign(gtk4::Align::Center)
                .build();
            dynamic_box.append(&spinner);

            let s = store.clone();
            let sr = summary_row.clone();
            let si = summary_icon.clone();
            let db = dynamic_box.clone();
            let tx_cb = on_tx.clone();

            glib::spawn_future_local(async move {
                let report_res = s.probe_hardware(force_refresh).await;
                while let Some(child) = db.first_child() {
                    db.remove(&child);
                }
                match report_res {
                    Ok(report) => render_report(&report, &sr, &si, &db, &s, tx_cb),
                    Err(e) => {
                        sr.set_title(tr("Hardware scan failed"));
                        sr.set_subtitle(&e.to_string());
                        si.set_icon_name(Some("dialog-error-symbolic"));
                        let status = adw::StatusPage::builder()
                            .icon_name("dialog-error-symbolic")
                            .title(tr("Could not inspect hardware"))
                            .description(tr("Try refreshing again."))
                            .build();
                        db.append(&status);
                    }
                }
            });
        })
    };

    *run_scan.borrow_mut() = Some(scan_fn.clone());
    refresh_btn.connect_clicked(move |_| {
        scan_fn(true);
    });

    if let Some(ref f) = *run_scan.borrow() {
        f(false);
    }

    scrolled.upcast()
}

fn render_report(
    report: &ProbeReport,
    summary_row: &adw::ActionRow,
    summary_icon: &gtk4::Image,
    container: &gtk4::Box,
    store: &Store,
    on_tx_start: impl Fn(TxEventReceiver) + 'static + Clone,
) {
    let pending = report.pending_recommended_count();
    let sys_meta = format!(
        "{} · {} · {}",
        report.system.cpu, report.system.memory, report.system.kernel_version
    );

    if pending == 0 {
        summary_row.set_title(tr("All recommended drivers are ready"));
        summary_row.set_subtitle(&sys_meta);
        summary_icon.set_icon_name(Some("object-select-symbolic"));
    } else {
        summary_row.set_title(&format!("{pending} {}", tr("recommended driver(s) available")));
        summary_row.set_subtitle(&sys_meta);
        summary_icon.set_icon_name(Some("dialog-information-symbolic"));
    }

    let mut added_any = false;
    for cat in [
        Category::Gpu,
        Category::Network,
        Category::Audio,
        Category::Bluetooth,
    ] {
        if let Some(group) =
            device_group::build_category_group(cat, &report.devices, &report.profiles, store, on_tx_start.clone())
        {
            container.append(&group);
            added_any = true;
        }
    }

    if !added_any {
        let empty = adw::StatusPage::builder()
            .icon_name("computer-symbolic")
            .title(tr("No managed hardware detected"))
            .description(tr("No GPU, network, audio, or Bluetooth devices required attention."))
            .build();
        container.append(&empty);
    }
}
