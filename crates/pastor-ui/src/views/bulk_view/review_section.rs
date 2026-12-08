use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::glib;
use pastor_core::{
    tr, BulkPackageSpec, Package, PackageId, PackageSource, PackageState, TransactionStep,
};
use pastor_store::Store;

fn source_label(source: &PackageSource) -> &'static str {
    match source {
        PackageSource::Parch(_) | PackageSource::Arch(_) => tr("Official Repository"),
        PackageSource::Flatpak { .. } => tr("Flatpak"),
        PackageSource::Aur => tr("AUR"),
        _ => tr("Package"),
    }
}

pub fn populate_review_view(
    container: &gtk4::Box,
    store: Store,
    resolved: Vec<(BulkPackageSpec, Option<Package>)>,
    on_back_to_input: Rc<dyn Fn()>,
) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }

    let found_count = resolved.iter().filter(|(_, p)| p.is_some()).count();
    let header_group = adw::PreferencesGroup::builder()
        .title(tr("Bulk Install Queue"))
        .description(format!(
            "{}: {} / {}",
            tr("Resolved"),
            found_count,
            resolved.len()
        ))
        .build();

    let selected_ids: Rc<RefCell<Vec<(PackageId, bool)>>> = Rc::new(RefCell::new(Vec::new()));
    let install_btn = gtk4::Button::builder()
        .height_request(44)
        .css_classes(["suggested-action"])
        .build();

    let update_btn_label = {
        let btn = install_btn.clone();
        let sel = selected_ids.clone();
        Rc::new(move || {
            let count = sel.borrow().iter().filter(|(_, checked)| *checked).count();
            btn.set_label(&format!("{} ({count})", tr("Install Selected")));
            btn.set_sensitive(count > 0);
        })
    };

    for (spec, pkg_opt) in resolved {
        if let Some(pkg) = pkg_opt {
            let is_installed = pkg.state == PackageState::Installed;
            let idx = selected_ids.borrow().len();
            selected_ids.borrow_mut().push((pkg.id.clone(), !is_installed));

            let subtitle = if is_installed {
                format!("{} • {} • {}", source_label(&pkg.id.source), pkg.version, tr("Already installed"))
            } else {
                format!("{} • {} • {}", source_label(&pkg.id.source), pkg.version, pkg.summary)
            };

            let row = adw::ActionRow::builder()
                .title(&pkg.name)
                .subtitle(&subtitle)
                .use_markup(false)
                .build();

            let check = gtk4::CheckButton::builder()
                .active(!is_installed)
                .sensitive(!is_installed)
                .valign(gtk4::Align::Center)
                .build();

            let sel_c = selected_ids.clone();
            let upd_c = update_btn_label.clone();
            check.connect_toggled(move |cb| {
                if let Some(entry) = sel_c.borrow_mut().get_mut(idx) {
                    entry.1 = cb.is_active();
                }
                upd_c();
            });

            row.add_prefix(&check);
            header_group.add(&row);
        } else {
            let row = adw::ActionRow::builder()
                .title(&spec.name)
                .subtitle(tr("Not found in enabled repositories, Flatpak, or AUR"))
                .use_markup(false)
                .build();
            let warn = gtk4::Image::builder()
                .icon_name("dialog-warning-symbolic")
                .valign(gtk4::Align::Center)
                .build();
            row.add_prefix(&warn);
            header_group.add(&row);
        }
    }

    container.append(&header_group);
    update_btn_label();

    let status_label = gtk4::Label::builder()
        .halign(gtk4::Align::Start)
        .wrap(true)
        .visible(false)
        .css_classes(["dim-label"])
        .build();
    container.append(&status_label);

    let actions_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(12)
        .halign(gtk4::Align::End)
        .margin_top(6)
        .build();

    let edit_btn = gtk4::Button::builder()
        .label(tr("Edit List"))
        .height_request(44)
        .build();
    {
        let back = on_back_to_input;
        edit_btn.connect_clicked(move |_| back());
    }

    {
        let sel = selected_ids;
        let st = status_label;
        let ib = install_btn.clone();
        let eb = edit_btn.clone();
        install_btn.connect_clicked(move |_| {
            let ids: Vec<PackageId> = sel
                .borrow()
                .iter()
                .filter(|(_, checked)| *checked)
                .map(|(id, _)| id.clone())
                .collect();
            if ids.is_empty() {
                return;
            }

            ib.set_sensitive(false);
            eb.set_sensitive(false);
            st.set_label(tr("Starting bulk installation..."));
            st.set_visible(true);

            let store_c = store.clone();
            let st_ui = st.clone();
            let ib_ui = ib.clone();
            let eb_ui = eb.clone();

            glib::MainContext::default().spawn_local(async move {
                let mut rx = store_c.install_batch(ids);
                while let Some(evt) = rx.recv().await {
                    match evt.step {
                        TransactionStep::Completed => {
                            st_ui.set_label(tr("Bulk installation completed successfully."));
                            break;
                        }
                        TransactionStep::Failed(err) => {
                            st_ui.set_label(&format!("{}: {}", tr("Installation failed"), err));
                            break;
                        }
                        _ => {
                            st_ui.set_label(&evt.log_message);
                        }
                    }
                }
                ib_ui.set_sensitive(true);
                eb_ui.set_sensitive(true);
            });
        });
    }

    actions_box.append(&edit_btn);
    actions_box.append(&install_btn);
    container.append(&actions_box);
}
