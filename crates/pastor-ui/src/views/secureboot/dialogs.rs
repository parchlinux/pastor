use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::glib;
use pastor_core::{
    MIN_MOK_PASSWORD_LEN, TransactionStep, TxEventReceiver, tr, validate_mok_password,
};

use super::esc;

pub(super) fn show_alert(parent: &impl IsA<gtk4::Widget>, heading: &str, body: &str) {
    let dialog = adw::AlertDialog::builder()
        .heading(heading)
        .body(body)
        .default_response("ok")
        .close_response("ok")
        .build();
    dialog.add_response("ok", tr("OK"));
    dialog.present(Some(parent));
}

pub(super) fn show_mok_password_dialog(
    parent: &impl IsA<gtk4::Widget>,
    heading: &str,
    body: &str,
    on_confirm: impl Fn(String) + 'static,
) {
    let dialog = adw::AlertDialog::builder()
        .heading(heading)
        .body(body)
        .default_response("continue")
        .close_response("cancel")
        .build();
    dialog.add_response("cancel", tr("Cancel"));
    dialog.add_response("continue", tr("Continue"));
    dialog.set_response_appearance("continue", adw::ResponseAppearance::Suggested);
    dialog.set_response_enabled("continue", false);

    let box_content = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(8)
        .build();
    let list = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();

    let pw_row = adw::PasswordEntryRow::builder()
        .title(&*esc(tr("One-time password")))
        .build();
    let confirm_row = adw::PasswordEntryRow::builder()
        .title(&*esc(tr("Confirm password")))
        .build();
    list.append(&pw_row);
    list.append(&confirm_row);
    box_content.append(&list);

    let hint_lbl = gtk4::Label::builder()
        .label(&format!(
            "{} {MIN_MOK_PASSWORD_LEN} {}",
            tr("Minimum"),
            tr("characters. This password is not saved or logged.")
        ))
        .css_classes(["caption", "dim-label"])
        .halign(gtk4::Align::Start)
        .wrap(true)
        .build();
    box_content.append(&hint_lbl);
    dialog.set_extra_child(Some(&box_content));

    let validate = {
        let d = dialog.clone();
        let p = pw_row.clone();
        let c = confirm_row.clone();
        let h = hint_lbl.clone();
        Rc::new(move || {
            let pw = p.text();
            let cf = c.text();
            match validate_mok_password(&pw, &cf) {
                Ok(()) => {
                    h.remove_css_class("error");
                    h.set_text(tr("Password looks good."));
                    d.set_response_enabled("continue", true);
                }
                Err(msg) => {
                    if !cf.is_empty() || pw.chars().count() >= MIN_MOK_PASSWORD_LEN {
                        h.add_css_class("error");
                        h.set_text(&msg);
                    }
                    d.set_response_enabled("continue", false);
                }
            }
        })
    };

    {
        let v = validate.clone();
        pw_row.connect_changed(move |_| v());
    }
    {
        let v = validate;
        confirm_row.connect_changed(move |_| v());
    }

    let pw_resp = pw_row.clone();
    let confirm_resp = confirm_row.clone();
    dialog.connect_response(None, move |_, resp| {
        if resp == "continue" {
            let pw = pw_resp.text().to_string();
            let cf = confirm_resp.text().to_string();
            if validate_mok_password(&pw, &cf).is_ok() {
                on_confirm(pw);
            }
        }
    });

    dialog.present(Some(parent));
}

pub(super) fn forward_tx_and_refresh(
    mut rx: TxEventReceiver,
    on_tx_start: impl Fn(TxEventReceiver) + 'static,
    refresh_slot: Rc<RefCell<Option<Rc<dyn Fn(bool)>>>>,
    err_slot: Rc<RefCell<Option<String>>>,
    use_root_after: bool,
) {
    let (tx_to_bar, rx_to_bar) = tokio::sync::mpsc::channel(100);
    on_tx_start(rx_to_bar);

    glib::spawn_future_local(async move {
        let mut failed_msg = None;
        while let Some(evt) = rx.recv().await {
            if let TransactionStep::Failed(ref msg) = evt.step {
                failed_msg = Some(msg.clone());
            }
            let _ = tx_to_bar.send(evt).await;
        }
        if let Some(msg) = failed_msg {
            *err_slot.borrow_mut() = Some(msg);
        }
        if let Some(ref f) = *refresh_slot.borrow() {
            f(use_root_after && err_slot.borrow().is_none());
        }
    });
}
