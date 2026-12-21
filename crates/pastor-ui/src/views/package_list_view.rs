use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::glib;
use pastor_core::{Package, PackageIcon, PackageSource, TxEventReceiver};
use pastor_store::Store;

use super::package_row::PackageRowWidgets;
use crate::models::{PackageObject, TxMonitor};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceFilter {
    All,
    Official,
    Aur,
    Flatpak,
    Updates,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortMode {
    NameAsc,
    NameDesc,
    SizeDesc,
}

/// Heuristic: does this entry look like an application rather than a system
/// library? AppStream-matched packages (display_name set), grouped/categorized
/// packages, and all non-ALPM sources count.
fn is_app_like(p: &Package) -> bool {
    if p.display_name.is_some() || !p.categories.is_empty() {
        return true;
    }
    match p.id.source {
        PackageSource::Aur
        | PackageSource::Flatpak { .. }
        | PackageSource::Waydroid
        | PackageSource::Bootc => true,
        PackageSource::Parch(_) | PackageSource::Arch(_) => {
            matches!(p.icon, Some(PackageIcon::LocalPath(_)))
        }
    }
}

fn matches_filter(p: &Package, f: SourceFilter) -> bool {
    match f {
        SourceFilter::All => true,
        SourceFilter::Official => matches!(
            p.id.source,
            PackageSource::Parch(_) | PackageSource::Arch(_)
        ),
        SourceFilter::Aur => matches!(p.id.source, PackageSource::Aur),
        SourceFilter::Flatpak => matches!(p.id.source, PackageSource::Flatpak { .. }),
        SourceFilter::Updates => p.state == pastor_core::PackageState::UpdateAvailable,
    }
}

/// A virtualized package list (`gtk4::ListView` + `gio::ListStore<PackageObject>`).
/// Data is refreshed in place via `set_packages`: the widget tree is never
/// rebuilt, so a 1000+ package list stays responsive across refreshes.
pub struct PackageListView {
    pub widget: gtk4::Widget,
    pub set_packages: Rc<dyn Fn(Vec<Package>)>,
}

/// Shared dependencies of a package list view: the data store, the live
/// transaction monitor, and the two callbacks that open details and start
/// transaction bars. Grouped so view constructors stay readable.
pub struct PackageListActions {
    pub store: Store,
    pub monitor: TxMonitor,
    pub on_select: Rc<dyn Fn(Package)>,
    pub on_transaction_start: Rc<dyn Fn(TxEventReceiver)>,
}

pub fn create_package_list_view(
    title: &str,
    description: &str,
    packages: Vec<Package>,
    actions: PackageListActions,
    default_apps_only: bool,
) -> PackageListView {
    let PackageListActions {
        store,
        monitor,
        on_select,
        on_transaction_start,
    } = actions;
    let content_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(12)
        .margin_top(16)
        .margin_bottom(24)
        .margin_start(16)
        .margin_end(16)
        .vexpand(true)
        .build();

    let model = gtk4::gio::ListStore::new::<PackageObject>();
    let selection = gtk4::NoSelection::new(Some(model.clone()));

    // Per-list-item slots for the currently bound row widgets, keyed by the
    // ListItem pointer (stable while the item exists). All access happens on
    // the GTK main thread; entries are cleared on unbind and item destroy so
    // recycled rows never leak monitor handlers.
    let cells: Rc<RefCell<HashMap<usize, Rc<PackageRowWidgets>>>> =
        Rc::new(RefCell::new(HashMap::new()));

    let factory = gtk4::SignalListItemFactory::new();
    {
        let cells = cells.clone();
        factory.connect_setup(move |_, list_item| {
            let list_item = list_item.downcast_ref::<gtk4::ListItem>().unwrap();
            let key = list_item.as_ptr() as usize;
            let placeholder = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .css_classes(["card"])
                .margin_top(4)
                .margin_bottom(4)
                .build();
            list_item.set_child(Some(&placeholder));

            let cells = cells.clone();
            placeholder.connect_destroy(move |_| {
                cells.borrow_mut().remove(&key);
            });
        });
    }
    {
        let cells = cells.clone();
        let store = store.clone();
        let monitor = monitor.clone();
        let on_sel_list = on_select.clone();
        let on_tx_list = on_transaction_start.clone();
        factory.connect_bind(move |_, list_item| {
            let list_item = list_item.downcast_ref::<gtk4::ListItem>().unwrap();
            let key = list_item.as_ptr() as usize;

            if let Some(old) = cells.borrow_mut().remove(&key) {
                old.unbind();
            }

            let Some(pkg_obj) = list_item.item().and_downcast::<PackageObject>() else {
                return;
            };
            let pkg = pkg_obj.package();
            let widgets = Rc::new(PackageRowWidgets::build(
                &pkg,
                &store,
                &monitor,
                on_sel_list.clone(),
                on_tx_list.clone(),
            ));
            widgets.bind();

            if let Some(placeholder) = list_item.child().and_downcast::<gtk4::Box>() {
                while let Some(child) = placeholder.first_child() {
                    placeholder.remove(&child);
                }
                placeholder.append(widgets.root());
            }
            cells.borrow_mut().insert(key, widgets);
        });
    }
    {
        let cells = cells.clone();
        factory.connect_unbind(move |_, list_item| {
            let list_item = list_item.downcast_ref::<gtk4::ListItem>().unwrap();
            let key = list_item.as_ptr() as usize;
            if let Some(old) = cells.borrow_mut().remove(&key) {
                old.unbind();
            }
        });
    }

    let list_view = gtk4::ListView::new(Some(selection.clone()), Some(factory));
    let sw_list = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .vexpand(true)
        .child(&list_view)
        .build();

    // Grid View implementation (EXP-GRID)
    let grid_cells: Rc<RefCell<HashMap<usize, Rc<PackageRowWidgets>>>> =
        Rc::new(RefCell::new(HashMap::new()));
    let grid_factory = gtk4::SignalListItemFactory::new();
    {
        let cells = grid_cells.clone();
        grid_factory.connect_setup(move |_, list_item| {
            let list_item = list_item.downcast_ref::<gtk4::ListItem>().unwrap();
            let key = list_item.as_ptr() as usize;
            let placeholder = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .halign(gtk4::Align::Fill)
                .valign(gtk4::Align::Start)
                .hexpand(true)
                .margin_top(3)
                .margin_bottom(3)
                .margin_start(3)
                .margin_end(3)
                .build();
            list_item.set_child(Some(&placeholder));

            let cells = cells.clone();
            placeholder.connect_destroy(move |_| {
                cells.borrow_mut().remove(&key);
            });
        });
    }
    {
        let cells = grid_cells.clone();
        let store = store.clone();
        let monitor = monitor.clone();
        let on_sel = on_select.clone();
        let on_tx = on_transaction_start.clone();
        grid_factory.connect_bind(move |_, list_item| {
            let list_item = list_item.downcast_ref::<gtk4::ListItem>().unwrap();
            let key = list_item.as_ptr() as usize;

            if let Some(old) = cells.borrow_mut().remove(&key) {
                old.unbind();
            }

            let Some(pkg_obj) = list_item.item().and_downcast::<PackageObject>() else {
                return;
            };
            let pkg = pkg_obj.package();
            let widgets = Rc::new(PackageRowWidgets::build_card(
                &pkg,
                &store,
                &monitor,
                on_sel.clone(),
                on_tx.clone(),
            ));
            widgets.bind();

            if let Some(placeholder) = list_item.child().and_downcast::<gtk4::Box>() {
                while let Some(child) = placeholder.first_child() {
                    placeholder.remove(&child);
                }
                placeholder.append(widgets.root());
            }
            cells.borrow_mut().insert(key, widgets);
        });
    }
    {
        let cells = grid_cells.clone();
        grid_factory.connect_unbind(move |_, list_item| {
            let list_item = list_item.downcast_ref::<gtk4::ListItem>().unwrap();
            let key = list_item.as_ptr() as usize;
            if let Some(old) = cells.borrow_mut().remove(&key) {
                old.unbind();
            }
        });
    }

    // Only attach the selection model to the active view to avoid binding both factories at once.
    let grid_view = gtk4::GridView::builder()
        .factory(&grid_factory)
        .min_columns(2)
        .max_columns(7)
        .enable_rubberband(false)
        .build();

    let sw_grid = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .vexpand(true)
        .child(&grid_view)
        .build();

    let view_stack = gtk4::Stack::builder()
        .transition_type(gtk4::StackTransitionType::Crossfade)
        .vhomogeneous(false)
        .hhomogeneous(false)
        .interpolate_size(true)
        .vexpand(true)
        .build();
    view_stack.add_named(&sw_list, Some("list"));
    view_stack.add_named(&sw_grid, Some("grid"));

    // ----- Filter / sort / view bar: responsive wrapping FlowBox (no horizontal overflow on mobile) -----
    let controls_bar = gtk4::FlowBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .max_children_per_line(3)
        .min_children_per_line(1)
        .row_spacing(6)
        .column_spacing(8)
        .homogeneous(false)
        .valign(gtk4::Align::Center)
        .margin_bottom(6)
        .build();

    let filter_items = [
        pastor_core::tr("All Sources"),
        pastor_core::tr("Applications"),
        pastor_core::tr("Official"),
        pastor_core::tr("AUR"),
        pastor_core::tr("Flatpak"),
        pastor_core::tr("Updates"),
    ];
    let filter_strings = gtk4::StringList::new(&filter_items);
    let filter_dropdown = gtk4::DropDown::builder()
        .model(&filter_strings)
        .hexpand(true)
        .tooltip_text(pastor_core::tr("Filter by source"))
        .build();
    filter_dropdown.update_property(&[gtk4::accessible::Property::Label(pastor_core::tr(
        "Filter by source",
    ))]);

    let sort_items = [
        pastor_core::tr("Name (A-Z)"),
        pastor_core::tr("Name (Z-A)"),
        pastor_core::tr("Size (largest first)"),
    ];
    let sort_strings = gtk4::StringList::new(&sort_items);
    let sort_dropdown = gtk4::DropDown::builder()
        .model(&sort_strings)
        .hexpand(true)
        .build();
    let sort_tip = pastor_core::tr("Sort packages");
    sort_dropdown.set_tooltip_text(Some(sort_tip));
    sort_dropdown.update_property(&[gtk4::accessible::Property::Label(sort_tip)]);

    // View Switcher (List vs Grid)
    let view_switch_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .css_classes(["linked"])
        .valign(gtk4::Align::Center)
        .build();

    let btn_view_list = gtk4::ToggleButton::builder()
        .icon_name("view-list-symbolic")
        .tooltip_text(pastor_core::tr("List view"))
        .active(true)
        .build();
    btn_view_list.update_property(&[gtk4::accessible::Property::Label(pastor_core::tr(
        "List view",
    ))]);

    let btn_view_grid = gtk4::ToggleButton::builder()
        .icon_name("view-grid-symbolic")
        .tooltip_text(pastor_core::tr("Grid view"))
        .group(&btn_view_list)
        .build();
    btn_view_grid.update_property(&[gtk4::accessible::Property::Label(pastor_core::tr(
        "Grid view",
    ))]);

    {
        let vs = view_stack.clone();
        let lv = list_view.clone();
        let gv = grid_view.clone();
        let sel = selection.clone();
        btn_view_list.connect_toggled(move |btn| {
            if btn.is_active() {
                gv.set_model(None::<&gtk4::NoSelection>);
                lv.set_model(Some(&sel));
                vs.set_visible_child_name("list");
            }
        });
    }
    {
        let vs = view_stack.clone();
        let lv = list_view.clone();
        let gv = grid_view.clone();
        let sel = selection.clone();
        btn_view_grid.connect_toggled(move |btn| {
            if btn.is_active() {
                lv.set_model(None::<&gtk4::NoSelection>);
                gv.set_model(Some(&sel));
                vs.set_visible_child_name("grid");
            }
        });
    }

    view_switch_box.append(&btn_view_list);
    view_switch_box.append(&btn_view_grid);

    controls_bar.append(&filter_dropdown);
    controls_bar.append(&sort_dropdown);
    controls_bar.append(&view_switch_box);

    let count_lbl = gtk4::Label::builder()
        .css_classes(["caption", "dim-label"])
        .halign(gtk4::Align::Start)
        .build();

    let empty_status = adw::StatusPage::builder()
        .icon_name("system-search-symbolic")
        .title(pastor_core::tr(title))
        .description(pastor_core::tr(description))
        .vexpand(true)
        .visible(false)
        .build();

    let search_filter_entry = gtk4::SearchEntry::builder()
        .placeholder_text(pastor_core::tr("Filter packages by name or description..."))
        .hexpand(true)
        .margin_bottom(4)
        .build();
    search_filter_entry.update_property(&[gtk4::accessible::Property::Label(pastor_core::tr(
        "Filter packages by name or description...",
    ))]);

    content_box.append(&search_filter_entry);
    content_box.append(&controls_bar);
    content_box.append(&count_lbl);
    content_box.append(&view_stack);
    content_box.append(&empty_status);
    let clamp = adw::Clamp::builder()
        .maximum_size(1080)
        .tightening_threshold(720)
        .vexpand(true)
        .build();
    clamp.set_child(Some(&content_box));

    // ----- State + in-place refresh -----
    let all_packages: Rc<RefCell<Vec<Package>>> = Rc::new(RefCell::new(Vec::new()));
    let current_filter: Rc<RefCell<SourceFilter>> = Rc::new(RefCell::new(SourceFilter::All));
    let apps_only: Rc<RefCell<bool>> = Rc::new(RefCell::new(default_apps_only));
    let current_sort: Rc<RefCell<SortMode>> = Rc::new(RefCell::new(SortMode::NameAsc));
    let current_query: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));

    let apply = {
        let model = model.clone();
        let all = all_packages.clone();
        let filter = current_filter.clone();
        let apps = apps_only.clone();
        let sort = current_sort.clone();
        let query_cell = current_query.clone();
        let count_lbl = count_lbl.clone();
        let empty_status = empty_status.clone();
        let view_stack = view_stack.clone();
        let controls_bar = controls_bar.clone();
        let search_filter_entry_c = search_filter_entry.clone();

        move || {
            let f = *filter.borrow();
            let apps_only = *apps.borrow();
            let s = *sort.borrow();
            let q = query_cell.borrow().trim().to_lowercase();

            let all_ref = all.borrow();
            let total = all_ref.len();
            // Filter and sort lightweight indices instead of cloning the full Package list twice.
            let mut indices: Vec<usize> = all_ref
                .iter()
                .enumerate()
                .filter(|(_, p)| {
                    if !matches_filter(p, f) || (apps_only && !is_app_like(p)) {
                        return false;
                    }
                    if q.is_empty() {
                        return true;
                    }
                    p.name.to_lowercase().contains(&q)
                        || p.id.name.to_lowercase().contains(&q)
                        || p.display_name
                            .as_deref()
                            .map(|d| d.to_lowercase().contains(&q))
                            .unwrap_or(false)
                        || p.summary.to_lowercase().contains(&q)
                })
                .map(|(i, _)| i)
                .collect();
            match s {
                SortMode::NameAsc => indices.sort_by(|&a, &b| {
                    all_ref[a]
                        .display_title()
                        .to_lowercase()
                        .cmp(&all_ref[b].display_title().to_lowercase())
                }),
                SortMode::NameDesc => indices.sort_by(|&a, &b| {
                    all_ref[b]
                        .display_title()
                        .to_lowercase()
                        .cmp(&all_ref[a].display_title().to_lowercase())
                }),
                SortMode::SizeDesc => indices.sort_by(|&a, &b| {
                    all_ref[b]
                        .size_installed
                        .unwrap_or(0)
                        .cmp(&all_ref[a].size_installed.unwrap_or(0))
                }),
            }
            let shown = indices.len();

            model.remove_all();
            for i in indices {
                model.append(&PackageObject::new(all_ref[i].clone()));
            }
            drop(all_ref);

            let text = if pastor_core::is_persian() {
                if shown == total {
                    format!("{total} بسته")
                } else {
                    format!("{shown} از {total} بسته")
                }
            } else if shown == total {
                format!("{total} packages")
            } else {
                format!("{shown} of {total} packages")
            };
            count_lbl.set_text(&text);
            let has_any = total > 0;
            search_filter_entry_c.set_visible(has_any);
            controls_bar.set_visible(has_any);
            count_lbl.set_visible(has_any);
            view_stack.set_visible(has_any && shown > 0);
            empty_status.set_visible(!has_any || shown == 0);
        }
    };

    {
        let query_cell = current_query;
        let apply = apply.clone();
        search_filter_entry.connect_search_changed(move |entry| {
            *query_cell.borrow_mut() = entry.text().to_string();
            apply();
        });
    }

    let set_packages: Rc<dyn Fn(Vec<Package>)> = {
        let all = all_packages.clone();
        let apply = apply.clone();
        Rc::new(move |pkgs| {
            *all.borrow_mut() = pkgs;
            apply();
        })
    };

    set_packages(packages);

    // ----- Wire filter dropdown -----
    {
        let filter = current_filter.clone();
        let apps = apps_only.clone();
        let apply = apply.clone();
        filter_dropdown.connect_selected_notify(move |dd| {
            match dd.selected() {
                0 => {
                    *filter.borrow_mut() = SourceFilter::All;
                    *apps.borrow_mut() = false;
                }
                1 => {
                    *filter.borrow_mut() = SourceFilter::All;
                    *apps.borrow_mut() = true;
                }
                2 => {
                    *filter.borrow_mut() = SourceFilter::Official;
                    *apps.borrow_mut() = false;
                }
                3 => {
                    *filter.borrow_mut() = SourceFilter::Aur;
                    *apps.borrow_mut() = false;
                }
                4 => {
                    *filter.borrow_mut() = SourceFilter::Flatpak;
                    *apps.borrow_mut() = false;
                }
                5 => {
                    *filter.borrow_mut() = SourceFilter::Updates;
                    *apps.borrow_mut() = false;
                }
                _ => {}
            }
            apply();
        });
    }

    if default_apps_only {
        filter_dropdown.set_selected(1);
    }

    {
        let sort = current_sort.clone();
        let apply = apply.clone();
        sort_dropdown.connect_selected_notify(move |dd| {
            *sort.borrow_mut() = match dd.selected() {
                1 => SortMode::NameDesc,
                2 => SortMode::SizeDesc,
                _ => SortMode::NameAsc,
            };
            apply();
        });
    }

    PackageListView {
        widget: clamp.upcast(),
        set_packages,
    }
}

pub fn create_loading_view(title: &str, description: &str) -> gtk4::Widget {
    let scrolled = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .build();

    let content_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(16)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(16)
        .margin_end(16)
        .build();

    let esc_title = glib::markup_escape_text(title);
    let esc_desc = glib::markup_escape_text(description);
    let group = adw::PreferencesGroup::builder()
        .title(esc_title.as_str())
        .description(esc_desc.as_str())
        .build();

    let spinner_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(12)
        .margin_top(48)
        .margin_bottom(48)
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .build();

    let spinner = gtk4::Spinner::builder()
        .spinning(true)
        .width_request(40)
        .height_request(40)
        .build();

    let loading_lbl = gtk4::Label::builder()
        .label("Searching repositories, AUR, and Flathub catalog…")
        .css_classes(["dim-label", "caption"])
        .build();

    spinner_box.append(&spinner);
    spinner_box.append(&loading_lbl);
    group.add(&spinner_box);
    content_box.append(&group);

    let clamp = adw::Clamp::builder()
        .maximum_size(1080)
        .tightening_threshold(720)
        .build();
    clamp.set_child(Some(&content_box));
    scrolled.set_child(Some(&clamp));
    scrolled.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pastor_core::{PackageCategory, PackageId, PackageSource, PackageState};

    #[test]
    fn test_grid_card_measurements() {
        if !gtk4::is_initialized_main_thread() && (gtk4::is_initialized() || gtk4::init().is_err())
        {
            return;
        }
        let store = Store::empty();
        let monitor = TxMonitor::new(&store);
        let pkg = Package {
            id: PackageId {
                name: "test-app".to_string(),
                source: PackageSource::Arch("extra".to_string()),
            },
            name: "test-app".to_string(),
            display_name: None,
            version: "1.0.0".to_string(),
            installed_version: None,
            summary: "Test application".to_string(),
            description: None,
            icon: None,
            screenshots: vec![],
            homepage: None,
            license: None,
            maintainer: None,
            categories: vec![PackageCategory::Internet],
            size_installed: None,
            size_download: None,
            dependencies: vec![],
            changelog: None,
            state: PackageState::NotInstalled,
        };

        let card =
            PackageRowWidgets::build_card(&pkg, &store, &monitor, Rc::new(|_| {}), Rc::new(|_| {}));
        let (min_w, _, _, _) = card.root().measure(gtk4::Orientation::Horizontal, -1);
        let (min_h, _, _, _) = card.root().measure(gtk4::Orientation::Vertical, 160);

        assert!(
            min_w <= 160,
            "Card min width exceeds target column width: {min_w}"
        );
        assert!(
            (100..=240).contains(&min_h),
            "Card min height out of expected range: {min_h}"
        );
    }
}
