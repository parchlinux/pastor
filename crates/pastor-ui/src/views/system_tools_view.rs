use std::rc::Rc;

use adw::prelude::*;
use pastor_core::tr;

pub struct SystemToolsActions {
    pub on_doctor: Rc<dyn Fn()>,
    pub on_snapshots: Rc<dyn Fn()>,
    pub on_downgrade: Rc<dyn Fn()>,
    pub on_secureboot: Rc<dyn Fn()>,
    pub on_deb: Rc<dyn Fn()>,
    pub on_appimages: Rc<dyn Fn()>,
    pub on_bulk: Rc<dyn Fn()>,
}

fn tool_row(title: &str, subtitle: &str, icon_name: &str, on_click: Rc<dyn Fn()>) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(subtitle)
        .activatable(true)
        .build();

    let icon = gtk4::Image::builder()
        .icon_name(icon_name)
        .pixel_size(20)
        .valign(gtk4::Align::Center)
        .build();
    row.add_prefix(&icon);

    let chevron = gtk4::Image::builder()
        .icon_name("go-next-symbolic")
        .pixel_size(16)
        .valign(gtk4::Align::Center)
        .css_classes(["dim-label"])
        .build();
    row.add_suffix(&chevron);

    row.connect_activated(move |_| {
        on_click();
    });

    row
}

pub fn create_system_tools_view(actions: SystemToolsActions) -> gtk4::Widget {
    let content_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(20)
        .margin_top(20)
        .margin_bottom(28)
        .margin_start(16)
        .margin_end(16)
        .build();

    let health_group = adw::PreferencesGroup::builder()
        .title(tr("Maintenance & Recovery"))
        .build();
    health_group.add(&tool_row(
        tr("Parch Doctor"),
        tr("Check .pacnew files, orphaned packages, cache size, and locks"),
        &crate::icons::doctor_icon(),
        actions.on_doctor,
    ));
    health_group.add(&tool_row(
        tr("Snapshots"),
        tr("Create, browse, and restore Btrfs system snapshots"),
        &crate::icons::snapshot_icon(),
        actions.on_snapshots,
    ));
    health_group.add(&tool_row(
        tr("Downgrade Tool"),
        tr("Restore an earlier cached version of an installed package"),
        "edit-undo-symbolic",
        actions.on_downgrade,
    ));
    health_group.add(&tool_row(
        tr("Secure Boot"),
        tr("Set up and manage shim-based UEFI Secure Boot with parch-secureboot"),
        &crate::icons::secureboot_icon(),
        actions.on_secureboot,
    ));
    content_box.append(&health_group);

    let packages_group = adw::PreferencesGroup::builder()
        .title(tr("Package Formats & Batch"))
        .build();
    packages_group.add(&tool_row(
        tr("Deb Installer"),
        tr("Inspect and install local Debian .deb packages"),
        &crate::icons::deb_icon(),
        actions.on_deb,
    ));
    packages_group.add(&tool_row(
        tr("AppImages"),
        tr("Manage standalone AppImage applications"),
        &crate::icons::appimage_icon(),
        actions.on_appimages,
    ));
    packages_group.add(&tool_row(
        tr("Bulk Install"),
        tr("Install multiple packages at once from a list"),
        &crate::icons::bulk_icon(),
        actions.on_bulk,
    ));
    content_box.append(&packages_group);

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

    scrolled.upcast()
}
