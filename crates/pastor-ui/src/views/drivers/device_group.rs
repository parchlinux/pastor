use adw::prelude::*;
use gtk4::glib;
use pastor_core::{TxEventReceiver, tr};
use pastor_drivers::{Category, DriverProfile, HardwareDevice};
use pastor_store::Store;

fn resolve_device_icon(category: Category, class_id: &str) -> &'static str {
    let candidates: &[&str] = match (category, class_id) {
        (Category::Gpu, _) => &["video-display-symbolic", "computer-symbolic"],
        (Category::Network, "0200") => &["network-wired-symbolic", "network-transmit-receive-symbolic"],
        (Category::Network, _) => &["network-wireless-symbolic", "network-transmit-receive-symbolic"],
        (Category::Audio, _) => &["audio-card-symbolic", "audio-speakers-symbolic"],
        (Category::Bluetooth, _) => &[
            "bluetooth-symbolic",
            "bluetooth-active-symbolic",
            "network-wireless-symbolic",
        ],
    };
    if let Some(display) = gtk4::gdk::Display::default() {
        let theme = gtk4::IconTheme::for_display(&display);
        for name in candidates {
            if theme.has_icon(name) {
                return name;
            }
        }
    }
    candidates[0]
}

pub fn build_category_group(
    category: Category,
    devices: &[HardwareDevice],
    profiles: &[DriverProfile],
    store: &Store,
    on_tx_start: impl Fn(TxEventReceiver) + 'static + Clone,
) -> Option<adw::PreferencesGroup> {
    let cat_devices: Vec<&HardwareDevice> =
        devices.iter().filter(|d| d.category == category).collect();
    let cat_profiles: Vec<&DriverProfile> =
        profiles.iter().filter(|p| p.category == category).collect();

    if cat_devices.is_empty() && cat_profiles.is_empty() {
        return None;
    }

    let group = adw::PreferencesGroup::builder()
        .title(tr(category.label()))
        .build();

    for dev in cat_devices {
        let mut sub_parts = vec![format!("{} · {}", dev.bus.to_uppercase(), dev.id)];
        if let Some(ref drv) = dev.driver_in_use {
            sub_parts.push(format!("{}: {}", tr("Active driver"), drv));
        }
        if let Some(ref extra) = dev.extra_status {
            sub_parts.push(extra.clone());
        }
        let esc_title = glib::markup_escape_text(&dev.name);
        let esc_sub = glib::markup_escape_text(&sub_parts.join(" · "));
        let row = adw::ActionRow::builder()
            .title(esc_title.as_str())
            .subtitle(esc_sub.as_str())
            .build();
        let icon_name = resolve_device_icon(category, &dev.class_id);
        row.add_prefix(&gtk4::Image::builder().icon_name(icon_name).build());
        group.add(&row);
    }

    for profile in cat_profiles {
        let mut sub = profile.description.clone();
        if !profile.warnings.is_empty() {
            sub.push_str(" (");
            sub.push_str(&profile.warnings.join(" "));
            sub.push(')');
        }
        let esc_title = glib::markup_escape_text(&profile.name);
        let esc_sub = glib::markup_escape_text(&sub);
        let row = adw::ActionRow::builder()
            .title(esc_title.as_str())
            .subtitle(esc_sub.as_str())
            .subtitle_lines(3)
            .build();

        if profile.installed {
            let status_lbl = gtk4::Label::builder()
                .label(tr("Installed"))
                .css_classes(["caption", "dim-label"])
                .valign(gtk4::Align::Center)
                .build();
            row.add_suffix(&status_lbl);

            if !profile.remove_actions.is_empty() {
                let rm_btn = gtk4::Button::builder()
                    .label(tr("Remove"))
                    .valign(gtk4::Align::Center)
                    .build();
                let s = store.clone();
                let job = profile.build_remove_job();
                let tx_cb = on_tx_start.clone();
                rm_btn.connect_clicked(move |btn| {
                    btn.set_sensitive(false);
                    let rx = s.run_driver_job(job.clone());
                    tx_cb(rx);
                });
                row.add_suffix(&rm_btn);
            }
        } else if !profile.install_actions.is_empty() {
            let btn = gtk4::Button::builder()
                .label(tr("Install"))
                .valign(gtk4::Align::Center)
                .build();
            if profile.recommended {
                btn.add_css_class("suggested-action");
            }
            let s = store.clone();
            let job = profile.build_install_job();
            let tx_cb = on_tx_start.clone();
            btn.connect_clicked(move |b| {
                b.set_sensitive(false);
                let rx = s.run_driver_job(job.clone());
                tx_cb(rx);
            });
            row.add_suffix(&btn);
        }

        group.add(&row);
    }

    Some(group)
}
