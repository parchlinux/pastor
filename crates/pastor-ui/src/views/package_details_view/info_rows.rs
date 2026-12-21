use adw::prelude::*;
use gtk4::glib;
use pastor_core::Package;
use pastor_store::Store;

pub fn create_dependencies_group(
    pkg: &Package,
    store: &Store,
    on_select_package: impl Fn(Package) + 'static + Clone,
) -> Option<adw::PreferencesGroup> {
    if pkg.dependencies.is_empty() {
        return None;
    }

    let dep_group = adw::PreferencesGroup::builder()
        .title("Dependencies")
        .build();

    let expander = adw::ExpanderRow::builder()
        .title(format!("Dependencies ({})", pkg.dependencies.len()))
        .subtitle("Packages and runtimes required for functionality")
        .expanded(false)
        .build();
    let dep_icon = gtk4::Image::from_icon_name("system-run-symbolic");
    expander.add_prefix(&dep_icon);

    let dep_flow = gtk4::FlowBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .max_children_per_line(4)
        .min_children_per_line(1)
        .row_spacing(8)
        .column_spacing(8)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();

    for dep in &pkg.dependencies {
        let dep_clean = dep
            .split(['<', '>', '='])
            .next()
            .unwrap_or(dep)
            .trim()
            .to_string();
        let chip = gtk4::Button::builder()
            .label(&dep_clean)
            .css_classes(["dependency-tag", "flat"])
            .tooltip_text(format!("View package details for {dep_clean}"))
            .valign(gtk4::Align::Center)
            .build();

        let s = store.clone();
        let name = dep_clean.clone();
        let on_sel = on_select_package.clone();
        chip.connect_clicked(move |_| {
            let s_c = s.clone();
            let name_c = name.clone();
            let on_sel_c = on_sel.clone();
            glib::spawn_future_local(async move {
                if let Ok(results) = s_c.search_raw(&name_c).await
                    && let Some(target) = results
                        .into_iter()
                        .find(|p| p.name == name_c || p.id.name == name_c)
                {
                    on_sel_c(target);
                }
            });
        });
        dep_flow.insert(&chip, -1);
    }

    expander.add_row(&dep_flow);
    dep_group.add(&expander);
    Some(dep_group)
}
