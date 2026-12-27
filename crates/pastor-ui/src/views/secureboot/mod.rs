mod dialogs;
mod sections;

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::glib;
use pastor_core::{
    Bootloader, FirmwareState, PARCH_SECUREBOOT_PACKAGE, PackageId, PackageSource, ParchRepoType,
    SecureBootMode, SecureBootStatus, TxEventReceiver, detect_local_secureboot_status, tr,
};
use pastor_store::Store;

pub(super) fn esc(text: &str) -> glib::GString {
    glib::markup_escape_text(text)
}

pub(super) fn clear_box(b: &gtk4::Box) {
    while let Some(child) = b.first_child() {
        b.remove(&child);
    }
}

pub fn create_secureboot_view(
    store: Store,
    on_tx_start: impl Fn(TxEventReceiver) + 'static + Clone,
) -> gtk4::Widget {
    let content_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(18)
        .margin_top(16)
        .margin_bottom(28)
        .margin_start(16)
        .margin_end(16)
        .build();

    let header_group = adw::PreferencesGroup::new();
    let header_row = adw::ActionRow::builder()
        .title(&*esc(tr("Checking Secure Boot status…")))
        .subtitle(&*esc(tr(
            "Inspecting UEFI firmware state and parch-secureboot configuration",
        )))
        .build();
    let header_icon = gtk4::Image::builder()
        .icon_name(crate::icons::secureboot_icon())
        .pixel_size(24)
        .valign(gtk4::Align::Center)
        .build();
    header_row.add_prefix(&header_icon);

    let refresh_btn = gtk4::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text(tr("Refresh Status"))
        .css_classes(["flat", "circular"])
        .valign(gtk4::Align::Center)
        .build();
    refresh_btn.update_property(&[gtk4::accessible::Property::Label(tr("Refresh Status"))]);
    header_row.add_suffix(&refresh_btn);
    header_group.add(&header_row);
    content_box.append(&header_group);

    let banner_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(8)
        .visible(false)
        .build();
    content_box.append(&banner_box);

    let dynamic_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(18)
        .build();
    content_box.append(&dynamic_box);

    let clamp = adw::Clamp::builder()
        .maximum_size(840)
        .tightening_threshold(600)
        .vexpand(true)
        .build();
    clamp.set_child(Some(&content_box));

    let scrolled = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .vexpand(true)
        .child(&clamp)
        .build();

    let refresh_fn_slot: Rc<RefCell<Option<Rc<dyn Fn(bool)>>>> = Rc::new(RefCell::new(None));
    let show_reboot_steps: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));
    let last_error: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

    let load_status: Rc<dyn Fn(bool)> = {
        let store = store.clone();
        let header_row = header_row.clone();
        let header_icon = header_icon.clone();
        let banner_box = banner_box.clone();
        let dynamic_box = dynamic_box.clone();
        let on_tx = on_tx_start.clone();
        let refresh_slot = refresh_fn_slot.clone();
        let reboot_flag = show_reboot_steps.clone();
        let err_slot = last_error.clone();

        Rc::new(move |use_root: bool| {
            clear_box(&dynamic_box);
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
            let hr = header_row.clone();
            let hi = header_icon.clone();
            let bb = banner_box.clone();
            let db = dynamic_box.clone();
            let tx_cb = on_tx.clone();
            let rslot = refresh_slot.clone();
            let rflag = reboot_flag.clone();
            let eslot = err_slot.clone();

            glib::spawn_future_local(async move {
                let status_res: Result<SecureBootStatus, String> = if use_root {
                    s.secureboot_status_privileged()
                        .await
                        .map_err(|e| e.to_string())
                } else {
                    tokio::task::spawn_blocking(detect_local_secureboot_status)
                        .await
                        .map_err(|e| e.to_string())
                };

                clear_box(&db);
                clear_box(&bb);

                if let Some(err_msg) = eslot.borrow_mut().take() {
                    show_inline_error(&bb, &err_msg);
                }

                match status_res {
                    Ok(status) => {
                        render_status(&status, &hr, &hi, &bb, &db, &s, tx_cb, rslot, rflag, eslot);
                    }
                    Err(e) => {
                        hr.set_title(&esc(tr("Could not inspect Secure Boot")));
                        hr.set_subtitle(&esc(&e));
                        hi.set_icon_name(Some("dialog-error-symbolic"));
                        show_inline_error(&bb, &e);
                    }
                }
            });
        })
    };

    *refresh_fn_slot.borrow_mut() = Some(load_status.clone());
    refresh_btn.connect_clicked(move |_| {
        load_status(false);
    });

    if let Some(ref f) = *refresh_fn_slot.borrow() {
        f(false);
    }

    scrolled.upcast()
}

fn show_inline_error(banner_box: &gtk4::Box, message: &str) {
    let group = adw::PreferencesGroup::new();
    let row = adw::ActionRow::builder()
        .title(&*esc(tr("Secure Boot Error")))
        .subtitle(&*esc(message))
        .build();
    let icon = gtk4::Image::builder()
        .icon_name("dialog-error-symbolic")
        .pixel_size(20)
        .valign(gtk4::Align::Center)
        .css_classes(["error"])
        .build();
    row.add_prefix(&icon);
    group.add(&row);
    banner_box.append(&group);
    banner_box.set_visible(true);
}

#[allow(clippy::too_many_arguments)]
fn render_status(
    status: &SecureBootStatus,
    header_row: &adw::ActionRow,
    header_icon: &gtk4::Image,
    banner_box: &gtk4::Box,
    container: &gtk4::Box,
    store: &Store,
    on_tx_start: impl Fn(TxEventReceiver) + 'static + Clone,
    refresh_slot: Rc<RefCell<Option<Rc<dyn Fn(bool)>>>>,
    reboot_flag: Rc<RefCell<bool>>,
    err_slot: Rc<RefCell<Option<String>>>,
) {
    if !status.is_supported_platform() {
        header_row.set_title(&esc(tr("Secure Boot not supported")));
        header_row.set_subtitle(&esc(tr("Requires a booted x86_64 UEFI system")));
        header_icon.set_icon_name(Some("dialog-information-symbolic"));

        let page = adw::StatusPage::builder()
            .icon_name("computer-symbolic")
            .title(tr("UEFI x86_64 Required"))
            .description(tr(
                "Parch Secure Boot setup requires an x86_64 system booted in UEFI mode.",
            ))
            .build();
        container.append(&page);
        return;
    }

    let fw_enabled = status.firmware_state == FirmwareState::Enabled;
    header_icon.set_icon_name(Some(&crate::icons::secureboot_state_icon(
        fw_enabled,
        status.mok_enrolled,
    )));
    let fw_title = match status.firmware_state {
        FirmwareState::Enabled => tr("Secure Boot is enabled in firmware"),
        FirmwareState::Disabled => tr("Secure Boot is disabled in firmware"),
        FirmwareState::Unknown => tr("Secure Boot firmware state unknown"),
    };
    header_row.set_title(&esc(fw_title));

    if !status.installed {
        render_not_installed(header_row, container, store, on_tx_start, refresh_slot, err_slot);
        return;
    }

    if status.needs_root_for_config {
        header_row.set_subtitle(&esc(tr(
            "Administrator access is required to read /etc/parch-secureboot",
        )));
        render_root_status_banner(banner_box, refresh_slot.clone());
    } else if status.is_configured() {
        let bl = status
            .bootloader
            .map(Bootloader::as_display_str)
            .unwrap_or("Unknown");
        let md = status
            .mode
            .map(SecureBootMode::as_display_str)
            .unwrap_or("Unknown");
        header_row.set_subtitle(&esc(&format!("{bl} · {md}")));
    } else {
        header_row.set_subtitle(&esc(tr("Not yet configured on this system")));
    }

    if *reboot_flag.borrow() {
        container.append(&sections::build_reboot_instructions_group());
    }

    if status.is_configured() {
        sections::render_configured_sections(
            status,
            container,
            store,
            on_tx_start,
            refresh_slot,
            reboot_flag,
            err_slot,
        );
    } else {
        sections::render_setup_sections(
            container,
            store,
            on_tx_start,
            refresh_slot,
            reboot_flag,
            err_slot,
        );
    }
}

fn render_not_installed(
    header_row: &adw::ActionRow,
    container: &gtk4::Box,
    store: &Store,
    on_tx_start: impl Fn(TxEventReceiver) + 'static + Clone,
    refresh_slot: Rc<RefCell<Option<Rc<dyn Fn(bool)>>>>,
    err_slot: Rc<RefCell<Option<String>>>,
) {
    header_row.set_subtitle(&esc(tr("parch-secureboot is not installed")));
    let page = adw::StatusPage::builder()
        .icon_name(crate::icons::secureboot_icon())
        .title(tr("Install Secure Boot Manager"))
        .description(tr(
            "Install the optional parch-secureboot package to set up shim-based Secure Boot for GRUB or rEFInd.",
        ))
        .build();

    let install_btn = gtk4::Button::builder()
        .label(tr("Install parch-secureboot"))
        .css_classes(["suggested-action", "pill"])
        .halign(gtk4::Align::Center)
        .build();
    let s = store.clone();
    install_btn.connect_clicked(move |btn| {
        btn.set_sensitive(false);
        let s_in = s.clone();
        let tx_in = on_tx_start.clone();
        let rs_in = refresh_slot.clone();
        let es_in = err_slot.clone();
        let b = btn.clone();
        glib::spawn_future_local(async move {
            let pkg_id = match s_in.search_raw(PARCH_SECUREBOOT_PACKAGE).await {
                Ok(results) => results
                    .into_iter()
                    .find(|p| {
                        p.id.name == PARCH_SECUREBOOT_PACKAGE
                            && matches!(p.id.source, PackageSource::Parch(_) | PackageSource::Arch(_))
                    })
                    .map(|p| p.id)
                    .unwrap_or_else(|| PackageId {
                        source: PackageSource::Parch(ParchRepoType::World),
                        name: PARCH_SECUREBOOT_PACKAGE.to_string(),
                    }),
                Err(_) => PackageId {
                    source: PackageSource::Parch(ParchRepoType::World),
                    name: PARCH_SECUREBOOT_PACKAGE.to_string(),
                },
            };
            let rx = s_in.install(pkg_id);
            dialogs::forward_tx_and_refresh(rx, tx_in, rs_in, es_in, false);
            b.set_sensitive(true);
        });
    });
    page.set_child(Some(&install_btn));
    container.append(&page);
}

fn render_root_status_banner(
    banner_box: &gtk4::Box,
    refresh_slot: Rc<RefCell<Option<Rc<dyn Fn(bool)>>>>,
) {
    let auth_group = adw::PreferencesGroup::new();
    let auth_row = adw::ActionRow::builder()
        .title(&*esc(tr("Full Configuration Status")))
        .subtitle(&*esc(tr(
            "Some details in /etc/parch-secureboot require root permissions to read.",
        )))
        .build();
    let inspect_btn = gtk4::Button::builder()
        .label(tr("Inspect as Admin"))
        .css_classes(["suggested-action"])
        .valign(gtk4::Align::Center)
        .build();
    inspect_btn.connect_clicked(move |_| {
        if let Some(ref f) = *refresh_slot.borrow() {
            f(true);
        }
    });
    auth_row.add_suffix(&inspect_btn);
    auth_group.add(&auth_row);
    banner_box.append(&auth_group);
    banner_box.set_visible(true);
}
