use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use pastor_core::{
    Bootloader, FirmwareState, SecureBootMode, SecureBootStatus, TxEventReceiver, tr,
    validate_esp_path,
};
use pastor_store::Store;

use super::dialogs::{forward_tx_and_refresh, show_alert, show_mok_password_dialog};
use super::esc;

pub(super) fn render_setup_sections(
    container: &gtk4::Box,
    store: &Store,
    on_tx_start: impl Fn(TxEventReceiver) + 'static + Clone,
    refresh_slot: Rc<RefCell<Option<Rc<dyn Fn(bool)>>>>,
    reboot_flag: Rc<RefCell<bool>>,
    err_slot: Rc<RefCell<Option<String>>>,
) {
    let config_group = adw::PreferencesGroup::builder()
        .title(&*esc(tr("Configure Secure Boot")))
        .description(&*esc(tr(
            "Sets up shim-based Secure Boot as an opt-in firmware entry without changing your existing BootOrder.",
        )))
        .build();

    let bl_items = [tr("GRUB"), tr("rEFInd")];
    let bl_model = gtk4::StringList::new(&bl_items);
    let bl_row = adw::ComboRow::builder()
        .title(&*esc(tr("Bootloader")))
        .subtitle(&*esc(tr("Select the bootloader installed on this system")))
        .model(&bl_model)
        .selected(0)
        .build();
    config_group.add(&bl_row);

    let mode_items = [tr("Standard GRUB"), tr("UKI (Unified Kernel Image)")];
    let mode_model = gtk4::StringList::new(&mode_items);
    let mode_row = adw::ComboRow::builder()
        .title(&*esc(tr("Boot Mode")))
        .subtitle(&*esc(tr("GRUB supports both standard and UKI modes")))
        .model(&mode_model)
        .selected(0)
        .build();
    config_group.add(&mode_row);

    let esp_row = adw::EntryRow::builder()
        .title(&*esc(tr("ESP Mount Path (optional)")))
        .build();
    esp_row.set_tooltip_text(Some(tr(
        "Leave empty to auto-detect /efi, /boot/efi, or /boot",
    )));
    config_group.add(&esp_row);

    // Enforce rEFInd -> UKI constraint directly in the UI.
    {
        let mr = mode_row.clone();
        bl_row.connect_selected_notify(move |row| {
            if row.selected() == 1 {
                mr.set_selected(1);
                mr.set_sensitive(false);
                mr.set_subtitle(&esc(tr("rEFInd requires UKI mode")));
            } else {
                mr.set_sensitive(true);
                mr.set_subtitle(&esc(tr("GRUB supports both standard and UKI modes")));
            }
        });
    }

    container.append(&config_group);

    let checklist_group = adw::PreferencesGroup::builder()
        .title(&*esc(tr("Before You Enable")))
        .build();
    let checklist_row = adw::ActionRow::builder()
        .title(&*esc(tr("MOK enrollment happens on next reboot")))
        .subtitle(&*esc(tr(
            "You will choose a one-time password now, then select \"Parch Linux Secure Boot\" in your firmware boot menu to enroll the key before turning on Secure Boot in BIOS/UEFI.",
        )))
        .build();
    checklist_row.add_prefix(&gtk4::Image::from_icon_name("dialog-information-symbolic"));
    checklist_group.add(&checklist_row);
    container.append(&checklist_group);

    let action_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .halign(gtk4::Align::End)
        .margin_top(4)
        .build();
    let enable_btn = gtk4::Button::builder()
        .label(tr("Enable Secure Boot"))
        .css_classes(["suggested-action", "pill"])
        .build();
    action_box.append(&enable_btn);
    container.append(&action_box);

    let s = store.clone();
    enable_btn.connect_clicked(move |btn| {
        let bl = if bl_row.selected() == 1 {
            Bootloader::Refind
        } else {
            Bootloader::Grub
        };
        let mode = if bl == Bootloader::Refind || mode_row.selected() == 1 {
            SecureBootMode::Uki
        } else {
            SecureBootMode::Grub
        };
        let esp_raw = esp_row.text().trim().to_string();
        let esp = if esp_raw.is_empty() {
            None
        } else {
            if let Err(err) = validate_esp_path(&esp_raw) {
                show_alert(btn, tr("Invalid ESP Path"), &err);
                return;
            }
            Some(esp_raw)
        };

        let s_in = s.clone();
        let tx_in = on_tx_start.clone();
        let rs_in = refresh_slot.clone();
        let rf_in = reboot_flag.clone();
        let es_in = err_slot.clone();
        show_mok_password_dialog(
            btn,
            tr("Set One-Time MOK Password"),
            tr("Enter a one-time password (at least 8 characters). You will type it once in MokManager on next reboot."),
            move |password| {
                *rf_in.borrow_mut() = true;
                let rx = s_in.secureboot_enable(bl, mode, esp.clone(), password);
                forward_tx_and_refresh(rx, tx_in.clone(), rs_in.clone(), es_in.clone(), true);
            },
        );
    });
}

pub(super) fn render_configured_sections(
    status: &SecureBootStatus,
    container: &gtk4::Box,
    store: &Store,
    on_tx_start: impl Fn(TxEventReceiver) + 'static + Clone,
    refresh_slot: Rc<RefCell<Option<Rc<dyn Fn(bool)>>>>,
    reboot_flag: Rc<RefCell<bool>>,
    err_slot: Rc<RefCell<Option<String>>>,
) {
    let status_group = adw::PreferencesGroup::builder()
        .title(&*esc(tr("Configuration Status")))
        .build();

    status_group.add(&kv_row(
        tr("Firmware State"),
        status.firmware_state.as_display_str(),
    ));
    status_group.add(&kv_row(
        tr("Bootloader"),
        status
            .bootloader
            .map(Bootloader::as_display_str)
            .unwrap_or("Not configured"),
    ));
    status_group.add(&kv_row(
        tr("Boot Mode"),
        status
            .mode
            .map(SecureBootMode::as_display_str)
            .unwrap_or("Not configured"),
    ));
    status_group.add(&kv_row(
        tr("ESP Mount Path"),
        status.esp.as_deref().unwrap_or("Not configured"),
    ));
    status_group.add(&kv_row(
        tr("MOK Key Files"),
        if status.mok_present {
            tr("Present in /etc/parch-secureboot")
        } else {
            tr("Not created")
        },
    ));
    let enroll_str = match status.mok_enrolled {
        Some(true) => tr("Enrolled"),
        Some(false) => tr("Not detected"),
        None => tr("Unknown"),
    };
    status_group.add(&kv_row(tr("MOK Enrollment"), enroll_str));
    if status.mode == Some(SecureBootMode::Grub) || status.grub_gpg_key_present {
        status_group.add(&kv_row(
            tr("GRUB File-Signing Key"),
            if status.grub_gpg_key_present {
                tr("Present")
            } else {
                tr("Not detected")
            },
        ));
    }
    container.append(&status_group);

    let actions_group = adw::PreferencesGroup::builder()
        .title(&*esc(tr("Actions")))
        .build();

    if status.needs_mok_enrollment() {
        let enroll_row = adw::ActionRow::builder()
            .title(&*esc(tr("Enroll MOK Key")))
            .subtitle(&*esc(tr(
                "Queue the Parch MOK certificate for enrollment on next reboot",
            )))
            .build();
        let enroll_btn = gtk4::Button::builder()
            .label(tr("Enroll MOK"))
            .css_classes(["suggested-action"])
            .valign(gtk4::Align::Center)
            .build();
        let s = store.clone();
        let tx_cb = on_tx_start.clone();
        let rslot = refresh_slot.clone();
        let rflag = reboot_flag;
        let eslot = err_slot.clone();
        enroll_btn.connect_clicked(move |btn| {
            let s_in = s.clone();
            let tx_in = tx_cb.clone();
            let rs_in = rslot.clone();
            let rf_in = rflag.clone();
            let es_in = eslot.clone();
            show_mok_password_dialog(
                btn,
                tr("Enroll MOK Certificate"),
                tr("Enter a one-time password (at least 8 characters) to confirm enrollment in MokManager on next reboot."),
                move |password| {
                    *rf_in.borrow_mut() = true;
                    let rx = s_in.secureboot_enroll(password);
                    forward_tx_and_refresh(rx, tx_in.clone(), rs_in.clone(), es_in.clone(), true);
                },
            );
        });
        enroll_row.add_suffix(&enroll_btn);
        actions_group.add(&enroll_row);
    }

    let update_row = adw::ActionRow::builder()
        .title(&*esc(tr("Rebuild & Re-sign Boot Files")))
        .subtitle(&*esc(tr(
            "Regenerate and sign kernel, bootloader, or UKI images with your MOK key",
        )))
        .build();
    let update_btn = gtk4::Button::builder()
        .label(tr("Rebuild & Re-sign"))
        .valign(gtk4::Align::Center)
        .build();
    {
        let s = store.clone();
        let tx_cb = on_tx_start.clone();
        let rslot = refresh_slot.clone();
        let eslot = err_slot.clone();
        update_btn.connect_clicked(move |_| {
            let rx = s.secureboot_update();
            forward_tx_and_refresh(rx, tx_cb.clone(), rslot.clone(), eslot.clone(), true);
        });
    }
    update_row.add_suffix(&update_btn);
    actions_group.add(&update_row);

    let can_disable = status.can_disable();
    let disable_subtitle = if status.firmware_state == FirmwareState::Enabled {
        tr("Turn off Secure Boot in your firmware settings (BIOS/UEFI) before disabling it here.")
    } else {
        tr("Removes EFI files and the firmware boot entry. Signing keys in /etc/parch-secureboot are preserved.")
    };
    let disable_row = adw::ActionRow::builder()
        .title(&*esc(tr("Disable Secure Boot")))
        .subtitle(&*esc(disable_subtitle))
        .build();
    let disable_btn = gtk4::Button::builder()
        .label(tr("Disable"))
        .css_classes(["destructive-action"])
        .valign(gtk4::Align::Center)
        .sensitive(can_disable)
        .build();
    if can_disable {
        let s = store.clone();
        disable_btn.connect_clicked(move |btn| {
            let dialog = adw::AlertDialog::builder()
                .heading(tr("Disable Parch Secure Boot?"))
                .body(tr(
                    "This removes the Parch Secure Boot EFI files and firmware entry. Your signing keys in /etc/parch-secureboot will be kept.",
                ))
                .default_response("cancel")
                .close_response("cancel")
                .build();
            dialog.add_response("cancel", tr("Cancel"));
            dialog.add_response("disable", tr("Disable"));
            dialog.set_response_appearance("disable", adw::ResponseAppearance::Destructive);

            let s_in = s.clone();
            let tx_in = on_tx_start.clone();
            let rs_in = refresh_slot.clone();
            let es_in = err_slot.clone();
            dialog.connect_response(None, move |_, resp| {
                if resp == "disable" {
                    let rx = s_in.secureboot_disable();
                    forward_tx_and_refresh(rx, tx_in.clone(), rs_in.clone(), es_in.clone(), true);
                }
            });
            dialog.present(Some(btn));
        });
    }
    disable_row.add_suffix(&disable_btn);
    actions_group.add(&disable_row);

    container.append(&actions_group);

    if status.needs_mok_enrollment() {
        container.append(&build_reboot_instructions_group());
    }
}

pub(super) fn build_reboot_instructions_group() -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(&*esc(tr("Next Steps After Reboot")))
        .build();
    let steps = [
        tr("1. Reboot and open the firmware one-time boot menu."),
        tr("2. Select \"Parch Linux Secure Boot\"."),
        tr("3. Confirm MOK enrollment in MokManager using the one-time password."),
        tr("4. Enable Secure Boot in firmware settings and boot that entry again."),
    ];
    for step in steps {
        let row = adw::ActionRow::builder().title(&*esc(step)).build();
        group.add(&row);
    }
    group
}

fn kv_row(title: &str, value: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(&*esc(title)).build();
    let val_lbl = gtk4::Label::builder()
        .label(value)
        .css_classes(["dim-label"])
        .valign(gtk4::Align::Center)
        .wrap(true)
        .build();
    row.add_suffix(&val_lbl);
    row
}
