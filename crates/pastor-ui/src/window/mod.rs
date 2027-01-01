use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::{gio, glib};
use pastor_core::{Package, PackageCategory, TxEventReceiver};
use pastor_store::Store;

use crate::models::{TxMonitor, TxPhase};
use crate::views::PackageListActions;
use crate::{
    dialogs::show_shortcuts_dialog,
    views::{
        TransactionBar, create_explore_view, create_loading_view, create_package_details_view,
        create_package_list_view, create_updates_view,
    },
};

pub mod actions;
pub mod operations_popover;
pub mod search;
pub mod sidebar;

use actions::setup_app_actions;
use operations_popover::create_operations_popover;
use search::{NavState, setup_search_controller};
use sidebar::build_sidebar;

#[derive(Clone)]
pub struct MainWindow {
    window: adw::ApplicationWindow,
    show_updates_fn: Rc<dyn Fn()>,
    show_explore_fn: Rc<dyn Fn()>,
    show_hardware_fn: Rc<dyn Fn()>,
    show_secureboot_fn: Rc<dyn Fn()>,
    show_installed_fn: Rc<dyn Fn()>,
    show_settings_fn: Rc<dyn Fn()>,
    show_snapshots_fn: Rc<dyn Fn()>,
    show_downgrade_fn: Rc<dyn Fn()>,
    show_search_fn: Rc<dyn Fn(String)>,
    open_package_fn: Rc<dyn Fn(String)>,
    open_deb_file_fn: Rc<dyn Fn(std::path::PathBuf)>,
    open_appimage_file_fn: Rc<dyn Fn(std::path::PathBuf)>,
    open_bulk_install_fn: Rc<dyn Fn(Vec<pastor_core::BulkPackageSpec>)>,
}

impl MainWindow {
    pub fn new(app: &adw::Application, store: Store) -> Self {
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title(pastor_core::tr("Parch Store"))
            .default_width(1080)
            .default_height(720)
            .width_request(360)
            .height_request(400)
            .build();

        // Minimize / hide to tray on close request rather than terminating
        window.connect_close_request(|w| {
            w.set_visible(false);
            #[cfg(target_os = "linux")]
            unsafe {
                libc::malloc_trim(0);
            }
            glib::Propagation::Stop
        });

        let split_view = adw::OverlaySplitView::builder()
            .min_sidebar_width(180.0)
            .max_sidebar_width(320.0)
            .sidebar_width_fraction(0.25)
            .sidebar_width_unit(adw::LengthUnit::Px)
            .enable_hide_gesture(true)
            .enable_show_gesture(true)
            .collapsed(false)
            .show_sidebar(true)
            .build();

        // -------------------------
        // SIDEBAR
        // -------------------------
        let sidebar = build_sidebar();
        split_view.set_sidebar(Some(&sidebar.toolbar));

        // -------------------------
        // CONTENT AREA
        // -------------------------
        let content_toolbar = adw::ToolbarView::new();
        let content_header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .centering_policy(adw::CenteringPolicy::Loose)
            .build();

        // Sidebar Reveal Button on content header (visible when sidebar is collapsed)
        let reveal_sidebar_btn = gtk4::Button::builder()
            .icon_name(crate::icons::sidebar_toggle_icon())
            .css_classes(["flat"])
            .tooltip_text(pastor_core::tr("Open Sidebar (F9)"))
            .visible(false)
            .valign(gtk4::Align::Center)
            .build();
        reveal_sidebar_btn.update_property(&[gtk4::accessible::Property::Label(pastor_core::tr(
            "Open sidebar",
        ))]);
        content_header.pack_start(&reveal_sidebar_btn);

        // Standard GNOME HeaderBar Back Button
        let header_back_btn = gtk4::Button::builder()
            .icon_name("go-previous-symbolic")
            .css_classes(["flat"])
            .tooltip_text(pastor_core::tr("Back"))
            .visible(false)
            .build();
        header_back_btn.update_property(&[gtk4::accessible::Property::Label(pastor_core::tr(
            "Go back",
        ))]);
        content_header.pack_start(&header_back_btn);

        // Dynamic AdwWindowTitle for modern GNOME header
        let window_title = adw::WindowTitle::builder()
            .title(pastor_core::tr("Explore"))
            .subtitle("")
            .build();
        content_header.set_title_widget(Some(&window_title));

        // Connect Sidebar Buttons
        {
            let sv = split_view.clone();
            sidebar.collapse_btn.connect_clicked(move |_| {
                sv.set_show_sidebar(false);
            });
        }
        {
            let sv = split_view.clone();
            reveal_sidebar_btn.connect_clicked(move |_| {
                sv.set_show_sidebar(true);
            });
        }

        let sync_sidebar_buttons = {
            let sv = split_view.clone();
            let rev = reveal_sidebar_btn.clone();
            let col = sidebar.collapse_btn.clone();
            Rc::new(move || {
                let open = sv.shows_sidebar() && !sv.is_collapsed();
                if rev.is_visible() == open {
                    rev.set_visible(!open);
                }
                if col.is_visible() != open {
                    col.set_visible(open);
                }
            })
        };

        {
            let ssb = sync_sidebar_buttons.clone();
            split_view.connect_show_sidebar_notify(move |_| {
                ssb();
            });
        }
        {
            let ssb = sync_sidebar_buttons.clone();
            split_view.connect_collapsed_notify(move |_| {
                ssb();
            });
        }

        let content_container = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .build();

        let content_stack = gtk4::Stack::builder()
            .transition_type(gtk4::StackTransitionType::Crossfade)
            .vexpand(true)
            .build();

        let transaction_bar = TransactionBar::new();

        // Adaptive mode: Base layout is mobile-first collapsed (< 768 px, POCO F1 at 360 px).
        // Desktop breakpoint applies on viewports >= 768 px: uncollapses split view, shows
        // sidebar side-by-side, and switches header centering to strict.
        let desktop_bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MinWidth,
            768.0,
            adw::LengthUnit::Px,
        ));
        desktop_bp.add_setter(&split_view, "collapsed", Some(&false.into()));
        desktop_bp.add_setter(&split_view, "show-sidebar", Some(&true.into()));
        desktop_bp.add_setter(
            &content_header,
            "centering-policy",
            Some(&adw::CenteringPolicy::Strict.into()),
        );
        {
            let w = window.clone();
            let bar = transaction_bar.clone();
            desktop_bp.connect_apply(move |_| {
                w.remove_css_class("pastor-narrow");
                bar.set_narrow(false);
            });
        }
        {
            let w = window.clone();
            let bar = transaction_bar.clone();
            desktop_bp.connect_unapply(move |_| {
                w.add_css_class("pastor-narrow");
                bar.set_narrow(true);
            });
        }
        window.add_breakpoint(desktop_bp);

        content_container.append(&content_stack);
        content_container.append(transaction_bar.widget());

        // Toasts for terminal transaction outcomes
        let toast_overlay = adw::ToastOverlay::new();
        toast_overlay.set_child(Some(&content_container));

        content_toolbar.set_content(Some(&toast_overlay));

        split_view.set_content(Some(&content_toolbar));
        window.set_content(Some(&split_view));

        // Shared Navigation Controller State
        let store_rc = store.clone();
        let tx_monitor = TxMonitor::new(&store_rc);
        let content_stack_rc = content_stack.clone();
        let tx_bar_rc = transaction_bar.clone();

        let current_page_name = Rc::new(RefCell::new("explore".to_string()));
        let nav_history: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));

        let active_section_title = Rc::new(RefCell::new(pastor_core::tr("Explore").to_string()));
        let active_section_sub = Rc::new(RefCell::new("".to_string()));

        let sync_title = {
            let wt = window_title.clone();
            let cur_t = active_section_title.clone();
            let cur_s = active_section_sub.clone();
            Rc::new(move || {
                let title = cur_t.borrow().clone();
                let sub = cur_s.borrow().clone();
                wt.set_title(&title);
                wt.set_subtitle(&sub);
            })
        };

        {
            let sync = sync_title.clone();
            split_view.connect_show_sidebar_notify(move |_| {
                sync();
            });
        }
        {
            let sync = sync_title.clone();
            split_view.connect_collapsed_notify(move |_| {
                sync();
            });
        }

        // Holder for the Installed view's in-place data setter (kept alive while
        // the keep-alive "installed" stack child exists).
        let installed_setter: crate::slots::PackageVecSlot = Rc::new(RefCell::new(None));

        let go_back = {
            let history_rc = nav_history.clone();
            let content_stack_b = content_stack.clone();
            let page_ref = current_page_name.clone();
            let back_btn_clone = header_back_btn.clone();
            let cur_t = active_section_title.clone();
            let cur_s = active_section_sub.clone();
            let sync_fn = sync_title.clone();
            Rc::new(move || {
                let (prev_opt, is_empty) = {
                    let mut hist = history_rc.borrow_mut();
                    let prev = hist.pop();
                    let empty = hist.is_empty();
                    (prev, empty)
                };
                if let Some(prev) = prev_opt {
                    content_stack_b.set_visible_child_name(&prev);
                    *page_ref.borrow_mut() = prev.clone();
                    if is_empty {
                        back_btn_clone.set_visible(false);
                    }
                    let (t, s) = match prev.as_str() {
                        "explore" => (pastor_core::tr("Explore").to_string(), "".to_string()),
                        "installed" => (
                            pastor_core::tr("Installed Software").to_string(),
                            "".to_string(),
                        ),
                        "updates" => (pastor_core::tr("Updates").to_string(), "".to_string()),
                        "immutable" => (
                            pastor_core::tr("Immutable Base OS").to_string(),
                            "".to_string(),
                        ),
                        "snapshots" => (
                            pastor_core::tr("Btrfs Snapshots").to_string(),
                            "".to_string(),
                        ),
                        "downgrade" => (
                            pastor_core::tr("Downgrade Tool").to_string(),
                            "".to_string(),
                        ),
                        "settings" => (pastor_core::tr("Settings").to_string(), "".to_string()),
                        "doctor" => (pastor_core::tr("Parch Doctor").to_string(), "".to_string()),
                        "deb" => (pastor_core::tr("Deb Installer").to_string(), "".to_string()),
                        "appimage" => (pastor_core::tr("AppImages").to_string(), "".to_string()),
                        "bulk" => (pastor_core::tr("Bulk Install").to_string(), "".to_string()),
                        "tools" => (pastor_core::tr("System Tools").to_string(), "".to_string()),
                        "hardware" => (pastor_core::tr("Hardware & Drivers").to_string(), "".to_string()),
                        "secureboot" => (pastor_core::tr("Secure Boot").to_string(), "".to_string()),
                        _ => (prev.clone(), "".to_string()),
                    };
                    *cur_t.borrow_mut() = t;
                    *cur_s.borrow_mut() = s;
                    sync_fn();
                } else if page_ref.borrow().as_str() == "search" {
                    content_stack_b.set_visible_child_name("explore");
                    *page_ref.borrow_mut() = "explore".to_string();
                    back_btn_clone.set_visible(false);
                    *cur_t.borrow_mut() = pastor_core::tr("Explore").to_string();
                    *cur_s.borrow_mut() = "".to_string();
                    sync_fn();
                }
            })
        };

        // Wire HeaderBar Back Button
        {
            let go_back_btn = go_back.clone();
            header_back_btn.connect_clicked(move |_| {
                go_back_btn();
            });
        }

        // Global Keyboard Shortcuts
        let key_controller = gtk4::EventControllerKey::new();
        let search_entry_focus = sidebar.search_entry.clone();
        let sv_key = split_view.clone();
        let go_back_key = go_back.clone();
        let back_btn_key = header_back_btn.clone();
        let win_key = window.clone();

        key_controller.connect_key_pressed(move |_, keyval, _, state| {
            let ctrl = state.contains(gtk4::gdk::ModifierType::CONTROL_MASK);
            let alt = state.contains(gtk4::gdk::ModifierType::ALT_MASK);

            if ctrl
                && (keyval == gtk4::gdk::Key::f
                    || keyval == gtk4::gdk::Key::F
                    || keyval == gtk4::gdk::Key::k
                    || keyval == gtk4::gdk::Key::K)
            {
                if !sv_key.shows_sidebar() {
                    sv_key.set_show_sidebar(true);
                }
                search_entry_focus.grab_focus();
                search_entry_focus.select_region(0, -1);
                gtk4::glib::Propagation::Stop
            } else if keyval == gtk4::gdk::Key::F9
                || (ctrl && (keyval == gtk4::gdk::Key::b || keyval == gtk4::gdk::Key::B))
            {
                sv_key.set_show_sidebar(!sv_key.shows_sidebar());
                gtk4::glib::Propagation::Stop
            } else if (alt && keyval == gtk4::gdk::Key::Left)
                || (alt && keyval == gtk4::gdk::Key::BackSpace)
            {
                if back_btn_key.is_visible() {
                    go_back_key();
                    gtk4::glib::Propagation::Stop
                } else {
                    gtk4::glib::Propagation::Proceed
                }
            } else if (ctrl
                && (keyval == gtk4::gdk::Key::question || keyval == gtk4::gdk::Key::slash))
                || (ctrl && keyval == gtk4::gdk::Key::F1)
            {
                show_shortcuts_dialog(&win_key);
                gtk4::glib::Propagation::Stop
            } else if ctrl
                && (keyval == gtk4::gdk::Key::q
                    || keyval == gtk4::gdk::Key::Q
                    || keyval == gtk4::gdk::Key::w
                    || keyval == gtk4::gdk::Key::W)
            {
                win_key.close();
                gtk4::glib::Propagation::Stop
            } else {
                gtk4::glib::Propagation::Proceed
            }
        });
        window.add_controller(key_controller);

        // Helper to switch page views. `Some(widget)` replaces/creates the named
        // child; `None` only reveals an existing keep-alive view.
        let navigate_to_view = {
            let content_stack = content_stack_rc.clone();
            let page_ref = current_page_name.clone();
            let history_rc = nav_history.clone();
            let back_btn = header_back_btn.clone();
            let cur_t = active_section_title.clone();
            let cur_s = active_section_sub.clone();
            let sync_fn = sync_title.clone();
            let sv_nav = split_view.clone();
            Rc::new(move |name: &str, widget: Option<gtk4::Widget>| {
                if sv_nav.is_collapsed() {
                    sv_nav.set_show_sidebar(false);
                }
                let cur = page_ref.borrow().clone();
                if cur != name {
                    if name == "details"
                        || name == "snapshots"
                        || name == "downgrade"
                        || name == "settings"
                        || (cur == "hardware" && name == "secureboot")
                        || (cur == "tools"
                            && (name == "doctor"
                                || name == "deb"
                                || name == "appimage"
                                || name == "bulk"
                                || name == "secureboot"))
                    {
                        history_rc.borrow_mut().push(cur);
                        back_btn.set_visible(true);
                    } else if name == "explore"
                        || name == "installed"
                        || name == "updates"
                        || name == "immutable"
                        || name == "tools"
                        || name == "hardware"
                        || name == "doctor"
                        || name == "deb"
                        || name == "appimage"
                        || name == "bulk"
                        || name == "secureboot"
                    {
                        history_rc.borrow_mut().clear();
                        back_btn.set_visible(false);
                        // Release heavy transient views when returning to a top-level section.
                        for transient in ["details", "search"] {
                            if let Some(child) = content_stack.child_by_name(transient) {
                                content_stack.remove(&child);
                            }
                        }
                    }
                }
                let (t, s) = match name {
                    "explore" => (pastor_core::tr("Explore"), ""),
                    "installed" => (pastor_core::tr("Installed Software"), ""),
                    "updates" => (pastor_core::tr("Updates"), ""),
                    "immutable" => (pastor_core::tr("Immutable Base OS"), ""),
                    "snapshots" => (pastor_core::tr("Btrfs Snapshots"), ""),
                    "downgrade" => (pastor_core::tr("Downgrade Tool"), ""),
                    "settings" => (pastor_core::tr("Settings"), ""),
                    "doctor" => (pastor_core::tr("Parch Doctor"), ""),
                    "deb" => (pastor_core::tr("Deb Installer"), ""),
                    "appimage" => (pastor_core::tr("AppImages"), ""),
                    "bulk" => (pastor_core::tr("Bulk Install"), ""),
                    "tools" => (pastor_core::tr("System Tools"), ""),
                    "hardware" => (pastor_core::tr("Hardware & Drivers"), ""),
                    "secureboot" => (pastor_core::tr("Secure Boot"), ""),
                    _ => (name, ""),
                };
                *cur_t.borrow_mut() = t.to_string();
                *cur_s.borrow_mut() = s.to_string();
                sync_fn();

                match widget {
                    Some(w) => {
                        if let Some(existing) = content_stack.child_by_name(name) {
                            content_stack.remove(&existing);
                        }
                        content_stack.add_named(&w, Some(name));
                        content_stack.set_visible_child_name(name);
                    }
                    None => {
                        if content_stack.child_by_name(name).is_some() {
                            content_stack.set_visible_child_name(name);
                        }
                    }
                }
                *page_ref.borrow_mut() = name.to_string();
            })
        };

        let on_tx_start = {
            let tx_bar = tx_bar_rc.clone();

            move |mut rx: TxEventReceiver| {
                let (tx_to_bar, rx_to_bar) = tokio::sync::mpsc::channel(100);
                tx_bar.monitor_transaction(rx_to_bar);

                glib::spawn_future_local(async move {
                    while let Some(evt) = rx.recv().await {
                        let _ = tx_to_bar.send(evt).await;
                    }
                });
            }
        };

        // Open details view callback
        let on_select_pkg_holder: crate::slots::PackageSlot = Rc::new(RefCell::new(None));

        let on_select_pkg = {
            let nav = navigate_to_view.clone();
            let store = store_rc.clone();
            let monitor = tx_monitor.clone();
            let on_tx = on_tx_start.clone();
            let go_back_pkg = go_back.clone();
            let cur_t = active_section_title.clone();
            let cur_s = active_section_sub.clone();
            let sync_fn = sync_title.clone();
            let holder_for_closure = on_select_pkg_holder.clone();

            move |pkg: Package| {
                *cur_t.borrow_mut() = pkg.display_title().to_string();
                *cur_s.borrow_mut() = format!("v{}", pkg.version);
                sync_fn();

                let nav_dw = nav.clone();
                let store_dw = store.clone();
                let tx_dw = on_tx.clone();
                let go_back_c = go_back_pkg.clone();
                let on_downgrade = move |pkg_name: String| {
                    let go_back_d = go_back_c.clone();
                    let down_view = crate::views::create_downgrade_view(
                        store_dw.clone(),
                        Some(pkg_name),
                        move || {
                            go_back_d();
                        },
                        tx_dw.clone(),
                    );
                    nav_dw("downgrade", Some(down_view));
                };

                let holder_c = holder_for_closure.clone();
                let on_sel_recurse = move |target_p: Package| {
                    if let Some(cb) = holder_c.borrow().as_ref() {
                        cb(target_p);
                    }
                };

                let details_view = create_package_details_view(
                    pkg,
                    store.clone(),
                    monitor.clone(),
                    on_sel_recurse,
                    on_downgrade,
                    on_tx.clone(),
                );
                nav("details", Some(details_view));
            }
        };

        *on_select_pkg_holder.borrow_mut() = Some(Rc::new(on_select_pkg.clone()));

        // Header Operations Button + Popover
        let (header_ops_btn, update_ops_ui) =
            create_operations_popover(&store_rc, &transaction_bar, on_select_pkg.clone());
        content_header.pack_end(&header_ops_btn);

        // Hamburger Menu in Header (System Tools & Preferences)
        let tools_menu_btn = gtk4::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .tooltip_text(pastor_core::tr("Menu and Preferences"))
            .build();

        let menu_model = gio::Menu::new();
        menu_model.append(Some(pastor_core::tr("Settings")), Some("app.settings"));
        menu_model.append(
            Some(pastor_core::tr("Snapper Snapshots")),
            Some("app.snapshots"),
        );
        menu_model.append(
            Some(pastor_core::tr("Downgrade Tool")),
            Some("app.downgrade"),
        );
        menu_model.append(
            Some(pastor_core::tr("Parch Mirror Manager")),
            Some("app.mirrors"),
        );
        menu_model.append(
            Some(pastor_core::tr("Keyboard Shortcuts")),
            Some("app.shortcuts"),
        );
        menu_model.append(
            Some(pastor_core::tr("About Parch Store")),
            Some("app.about"),
        );
        tools_menu_btn.set_menu_model(Some(&menu_model));
        content_header.pack_end(&tools_menu_btn);

        content_toolbar.add_top_bar(&content_header);

        let on_category_select = {
            let nav_inner_c = navigate_to_view.clone();
            let store_inner_c = store_rc.clone();
            let monitor_inner_c = tx_monitor.clone();
            let on_sel_inner_c = on_select_pkg.clone();
            let on_tx_inner_c = on_tx_start.clone();
            let cur_t = active_section_title.clone();
            let cur_s = active_section_sub.clone();
            let sync_fn = sync_title.clone();
            let page_ref_guard = current_page_name.clone();
            move |cat: PackageCategory| {
                let nav_inner = nav_inner_c.clone();
                let store_inner = store_inner_c.clone();
                let monitor_inner = monitor_inner_c.clone();
                let on_sel_inner = on_sel_inner_c.clone();
                let on_tx_inner = on_tx_inner_c.clone();
                let page_guard = page_ref_guard.clone();
                *cur_t.borrow_mut() = cat.title().to_string();
                *cur_s.borrow_mut() = pastor_core::tr("Category").to_string();
                sync_fn();
                nav_inner(
                    "category",
                    Some(create_loading_view(
                        cat.title(),
                        &format!(
                            "{} {}…",
                            pastor_core::tr("Fetching applications:"),
                            cat.title()
                        ),
                    )),
                );
                glib::spawn_future_local(async move {
                    if let Ok(pkgs) = store_inner.get_by_category(cat).await {
                        if page_guard.borrow().as_str() != "category" {
                            return;
                        }
                        let list_view = create_package_list_view(
                            cat.title(),
                            pastor_core::tr("Browse applications in this category"),
                            pkgs,
                            PackageListActions {
                                store: store_inner,
                                monitor: monitor_inner,
                                on_select: Rc::new(on_sel_inner),
                                on_transaction_start: Rc::new(on_tx_inner),
                            },
                            false,
                        )
                        .widget;
                        if page_guard.borrow().as_str() != "category" {
                            return;
                        }
                        nav_inner("category", Some(list_view));
                    }
                });
            }
        };

        // In-place data refresh for the keep-alive Installed view.
        let refresh_installed_data = {
            let store = store_rc.clone();
            let setter = installed_setter.clone();
            Rc::new(move || {
                let s = store.clone();
                let setter = setter.clone();
                glib::spawn_future_local(async move {
                    if let Ok(mut pkgs) = s.get_installed().await {
                        // Include any actively installing packages in the list as live rows
                        let active = s.get_active_transactions();
                        for act in active {
                            if !pkgs.iter().any(|p| p.id == act.package_id)
                                && let Ok(Some(pkg)) = s.get_package(&act.package_id).await
                            {
                                pkgs.insert(0, pkg);
                            }
                        }
                        if let Some(set) = setter.borrow().as_ref() {
                            set(pkgs);
                        }
                    }
                });
            })
        };

        // Build (or reveal + refresh) the keep-alive Installed view.
        let show_installed_impl = {
            let nav = navigate_to_view.clone();
            let store = store_rc.clone();
            let monitor = tx_monitor.clone();
            let sel = on_select_pkg.clone();
            let tx = on_tx_start.clone();
            let setter = installed_setter.clone();
            let refresh_data = refresh_installed_data.clone();
            Rc::new(move || {
                if setter.borrow().is_some() {
                    nav("installed", None);
                    refresh_data();
                } else {
                    nav(
                        "installed",
                        Some(create_loading_view(
                            pastor_core::tr("Installed Software"),
                            pastor_core::tr(
                                "Scanning installed packages and Flatpaks on your system…",
                            ),
                        )),
                    );
                    let s = store.clone();
                    let monitor = monitor.clone();
                    let sel = sel.clone();
                    let tx = tx.clone();
                    let nav_c = nav.clone();
                    let setter = setter.clone();
                    glib::spawn_future_local(async move {
                        if let Ok(mut pkgs) = s.get_installed().await {
                            let active = s.get_active_transactions();
                            for act in active {
                                if !pkgs.iter().any(|p| p.id == act.package_id)
                                    && let Ok(Some(pkg)) = s.get_package(&act.package_id).await
                                {
                                    pkgs.insert(0, pkg);
                                }
                            }
                            let view = create_package_list_view(
                                pastor_core::tr("Installed Software"),
                                pastor_core::tr(
                                    "Applications and system packages currently installed on your ParchLinux system",
                                ),
                                pkgs,
                                PackageListActions {
                                    store: s,
                                    monitor,
                                    on_select: Rc::new(sel),
                                    on_transaction_start: Rc::new(tx),
                                },
                                true,
                            );
                            *setter.borrow_mut() = Some(view.set_packages.clone());
                            nav_c("installed", Some(view.widget));
                        }
                    });
                }
            })
        };

        // Connect Transaction Bar Cancel Button
        {
            let store_cancel = store_rc.clone();
            transaction_bar.connect_cancel(move || {
                let active = store_cancel.get_active_transactions();
                let sc = store_cancel.clone();
                glib::spawn_future_local(async move {
                    for tx in active {
                        let _ = sc.cancel_installation(&tx.package_id).await;
                    }
                });
            });
        }

        // Initial sync of ops UI
        update_ops_ui();

        // Setup App Actions
        setup_app_actions(
            app,
            &window,
            &split_view,
            &store_rc,
            navigate_to_view.clone(),
            go_back.clone(),
            on_tx_start.clone(),
        );

        // Reactive stream: single TxMonitor drives ops popover, cancel affordance,
        // toasts, and installed-view refresh.
        {
            let upd1 = update_ops_ui.clone();
            let bar1 = transaction_bar.clone();
            let monitor_for_started = tx_monitor.clone();
            monitor_for_started.connect_started(move |_| {
                upd1();
                bar1.set_cancel_visible(true);
            });

            let upd2 = update_ops_ui.clone();
            let monitor_for_progress = tx_monitor.clone();
            monitor_for_progress.connect_progress(move |_| {
                upd2();
            });

            let upd3 = update_ops_ui.clone();
            let bar3 = transaction_bar.clone();
            let toast_overlay_c = toast_overlay.clone();
            let page_chk = current_page_name.clone();
            let refresh_installed = refresh_installed_data.clone();
            let monitor_for_count = tx_monitor.clone();
            let monitor_in = monitor_for_count.clone();
            monitor_for_count.connect_terminal(move |key, phase| {
                upd3();
                if monitor_in.active_count() == 0 {
                    bar3.set_cancel_visible(false);
                }

                if *page_chk.borrow() == "installed" && phase == TxPhase::Success {
                    refresh_installed();
                }

                // Toast feedback for terminal outcomes (install/remove paths only;
                // batch update_all events do not pass through the broadcast bus).
                let tx_name = monitor_in
                    .tx_for_key(key)
                    .map(|tx| tx.property::<String>("name"))
                    .unwrap_or_else(|| key.to_string());
                match phase {
                    TxPhase::Success => {
                        let toast = adw::Toast::new(&format!("✓ {}", tx_name));
                        toast.set_timeout(4);
                        toast_overlay_c.add_toast(toast);
                    }
                    TxPhase::Failed => {
                        let detail = monitor_in
                            .tx_for_key(key)
                            .map(|tx| tx.property::<String>("log"))
                            .unwrap_or_default();
                        let title = if detail.is_empty() {
                            format!("Failed: {}", tx_name)
                        } else {
                            let first_line = detail.lines().next().unwrap_or("").to_string();
                            let mut line = first_line;
                            if line.len() > 160 {
                                line.truncate(160);
                                line.push('…');
                            }
                            format!("Failed: {}: {}", tx_name, line)
                        };
                        let toast = adw::Toast::new(&title);
                        toast.set_timeout(6);
                        toast.set_priority(adw::ToastPriority::High);
                        toast_overlay_c.add_toast(toast);
                    }
                    TxPhase::Cancelled | TxPhase::Active => {}
                }
            });
        }

        // Keep-alive show impls: create the view on first visit, reveal + refresh
        // on subsequent visits (data refreshes in place, widget tree is reused).
        let show_explore_impl: Rc<dyn Fn()> = {
            let nav = navigate_to_view.clone();
            let stack = content_stack_rc.clone();
            let store = store_rc.clone();
            let monitor = tx_monitor.clone();
            let on_sel = on_select_pkg.clone();
            let on_cat_c = on_category_select.clone();
            let on_tx = on_tx_start.clone();
            let nav_list = sidebar.nav_list.clone();
            Rc::new(move || {
                if let Some(row) = nav_list.row_at_index(0) {
                    nav_list.select_row(Some(&row));
                }
                if stack.child_by_name("explore").is_some() {
                    nav("explore", None);
                } else {
                    let explore = create_explore_view(
                        store.clone(),
                        monitor.clone(),
                        on_sel.clone(),
                        on_cat_c.clone(),
                        on_tx.clone(),
                    );
                    nav("explore", Some(explore));
                }
            })
        };

        let updates_refresh_holder: crate::slots::RefreshSlot = Rc::new(RefCell::new(None));
        let show_updates_impl: Rc<dyn Fn()> = {
            let nav = navigate_to_view.clone();
            let store = store_rc.clone();
            let monitor = tx_monitor.clone();
            let on_sel = on_select_pkg.clone();
            let on_tx = on_tx_start.clone();
            let nav_list = sidebar.nav_list.clone();
            let holder = updates_refresh_holder.clone();
            Rc::new(move || {
                if let Some(row) = nav_list.row_at_index(2) {
                    nav_list.select_row(Some(&row));
                }
                if let Some(refresh) = holder.borrow().as_ref() {
                    nav("updates", None);
                    refresh();
                } else {
                    let updates_view = create_updates_view(
                        store.clone(),
                        monitor.clone(),
                        on_sel.clone(),
                        on_tx.clone(),
                    );
                    *holder.borrow_mut() = Some(updates_view.refresh.clone());
                    nav("updates", Some(updates_view.widget));
                }
            })
        };

        // Initial explore view
        show_explore_impl();

        // Connect Sidebar Nav List
        {
            let split_for_nav = split_view.clone();
            let show_explore = show_explore_impl.clone();
            let show_installed = show_installed_impl.clone();
            let show_updates = show_updates_impl.clone();
            let sys_list_for_nav = sidebar.system_list.clone();
            let cat_list_for_nav = sidebar.cat_list.clone();

            sidebar.nav_list.connect_row_activated(move |_, row| {
                if split_for_nav.is_collapsed() {
                    split_for_nav.set_show_sidebar(false);
                }
                sys_list_for_nav.select_row(Option::<&gtk4::ListBoxRow>::None);
                cat_list_for_nav.select_row(Option::<&gtk4::ListBoxRow>::None);
                match row.index() {
                    0 => show_explore(),
                    1 => show_installed(),
                    2 => show_updates(),
                    _ => {}
                }
            });
        }

        let deb_view_handle = {
            let on_sel_deb = on_select_pkg.clone();
            crate::views::create_deb_view(
                store_rc.clone(),
                Rc::new(move |pkg| {
                    on_sel_deb(pkg);
                }),
            )
        };

        let appimage_view_handle = {
            let on_sel_app = on_select_pkg.clone();
            crate::views::create_appimage_view(
                store_rc.clone(),
                Rc::new(move |pkg| {
                    on_sel_app(pkg);
                }),
            )
        };

        let bulk_view_handle = crate::views::create_bulk_view(store_rc.clone());

        // System list navigation (Parch Doctor, Snapshots, Deb Installer, AppImages, Bulk Install)
        {
            let split_for_sys = split_view.clone();
            let nav = navigate_to_view.clone();
            let store = store_rc.clone();
            let on_tx = on_tx_start.clone();
            let go_back_sys = go_back.clone();
            let app_handle_sys = app.clone();
            let nav_list_for_sys = sidebar.nav_list.clone();
            let cat_list_for_sys = sidebar.cat_list.clone();
            let deb_handle_sys = deb_view_handle.clone();
            let appimage_handle_sys = appimage_view_handle.clone();
            let bulk_handle_sys = bulk_view_handle.clone();

            sidebar.system_list.connect_row_activated(move |_, row| {
                if split_for_sys.is_collapsed() {
                    split_for_sys.set_show_sidebar(false);
                }
                nav_list_for_sys.select_row(Option::<&gtk4::ListBoxRow>::None);
                cat_list_for_sys.select_row(Option::<&gtk4::ListBoxRow>::None);
                if row.index() == 0 {
                    let s_sb = store.clone();
                    let tx_sb = on_tx.clone();
                    let nav_sb = nav.clone();
                    let view = crate::views::drivers::create_drivers_view(
                        store.clone(),
                        on_tx.clone(),
                        move || {
                            let sb_view = crate::views::create_secureboot_view(
                                s_sb.clone(),
                                tx_sb.clone(),
                            );
                            nav_sb("secureboot", Some(sb_view));
                        },
                    );
                    nav("hardware", Some(view));
                } else if row.index() == 1 {
                    let s = store.clone();
                    let s_sb = store.clone();
                    let go_back_c = go_back_sys.clone();
                    let on_tx_c = on_tx.clone();
                    let tx_sb = on_tx.clone();
                    let nav_doc = nav.clone();
                    let nav_sb = nav.clone();
                    let app_snap = app_handle_sys.clone();
                    let app_down = app_handle_sys.clone();
                    let nav_deb = nav.clone();
                    let deb_h = deb_handle_sys.clone();
                    let nav_app = nav.clone();
                    let app_h = appimage_handle_sys.clone();
                    let nav_bulk = nav.clone();
                    let bulk_h = bulk_handle_sys.clone();

                    let tools_view = crate::views::system_tools_view::create_system_tools_view(
                        crate::views::system_tools_view::SystemToolsActions {
                            on_doctor: Rc::new(move || {
                                let doc_view = crate::views::create_doctor_view(
                                    s.clone(),
                                    {
                                        let gb = go_back_c.clone();
                                        move || gb()
                                    },
                                    on_tx_c.clone(),
                                );
                                nav_doc("doctor", Some(doc_view));
                            }),
                            on_snapshots: Rc::new(move || {
                                app_snap.activate_action("snapshots", None);
                            }),
                            on_downgrade: Rc::new(move || {
                                app_down.activate_action("downgrade", None);
                            }),
                            on_secureboot: Rc::new(move || {
                                let sb_view = crate::views::create_secureboot_view(
                                    s_sb.clone(),
                                    tx_sb.clone(),
                                );
                                nav_sb("secureboot", Some(sb_view));
                            }),
                            on_deb: Rc::new(move || {
                                nav_deb("deb", Some(deb_h.root.clone().upcast()));
                            }),
                            on_appimages: Rc::new(move || {
                                app_h.refresh_list();
                                nav_app("appimage", Some(app_h.root.clone().upcast()));
                            }),
                            on_bulk: Rc::new(move || {
                                nav_bulk("bulk", Some(bulk_h.root.clone().upcast()));
                            }),
                        },
                    );
                    nav("tools", Some(tools_view));
                }
            });
        }

        let open_bulk_install_fn: Rc<dyn Fn(Vec<pastor_core::BulkPackageSpec>)> = {
            let nav = navigate_to_view.clone();
            let bulk_handle = bulk_view_handle;
            let nav_list = sidebar.nav_list.clone();
            let cat_list = sidebar.cat_list.clone();
            let sys_list = sidebar.system_list.clone();
            Rc::new(move |specs: Vec<pastor_core::BulkPackageSpec>| {
                nav_list.select_row(Option::<&gtk4::ListBoxRow>::None);
                cat_list.select_row(Option::<&gtk4::ListBoxRow>::None);
                if let Some(row) = sys_list.row_at_index(1) {
                    sys_list.select_row(Some(&row));
                }
                nav("bulk", Some(bulk_handle.root.clone().upcast()));
                bulk_handle.load_specs(specs);
            })
        };

        let open_deb_file_fn: Rc<dyn Fn(std::path::PathBuf)> = {
            let nav = navigate_to_view.clone();
            let deb_handle = deb_view_handle;
            let nav_list = sidebar.nav_list.clone();
            let cat_list = sidebar.cat_list.clone();
            let sys_list = sidebar.system_list.clone();
            Rc::new(move |path: std::path::PathBuf| {
                nav_list.select_row(Option::<&gtk4::ListBoxRow>::None);
                cat_list.select_row(Option::<&gtk4::ListBoxRow>::None);
                if let Some(row) = sys_list.row_at_index(1) {
                    sys_list.select_row(Some(&row));
                }
                nav("deb", Some(deb_handle.root.clone().upcast()));
                deb_handle.load_file(path);
            })
        };

        let open_appimage_file_fn: Rc<dyn Fn(std::path::PathBuf)> = {
            let nav = navigate_to_view.clone();
            let app_handle_v = appimage_view_handle;
            let nav_list = sidebar.nav_list.clone();
            let cat_list = sidebar.cat_list.clone();
            let sys_list = sidebar.system_list.clone();
            Rc::new(move |path: std::path::PathBuf| {
                nav_list.select_row(Option::<&gtk4::ListBoxRow>::None);
                cat_list.select_row(Option::<&gtk4::ListBoxRow>::None);
                if let Some(row) = sys_list.row_at_index(1) {
                    sys_list.select_row(Some(&row));
                }
                nav("appimage", Some(app_handle_v.root.clone().upcast()));
                app_handle_v.load_file(path);
            })
        };

        let app_handle = app.clone();
        let show_settings_fn: Rc<dyn Fn()> = {
            let a = app_handle.clone();
            Rc::new(move || {
                a.activate_action("settings", None);
            })
        };

        let show_snapshots_fn: Rc<dyn Fn()> = {
            let a = app_handle.clone();
            Rc::new(move || {
                a.activate_action("snapshots", None);
            })
        };

        let show_downgrade_fn: Rc<dyn Fn()> = {
            let a = app_handle.clone();
            Rc::new(move || {
                a.activate_action("downgrade", None);
            })
        };

        // Setup Search and Package navigation
        let search_controller = setup_search_controller(
            &sidebar.search_entry,
            &store_rc,
            &tx_monitor,
            navigate_to_view.clone(),
            on_select_pkg.clone(),
            on_tx_start.clone(),
            NavState {
                current_page_name: current_page_name.clone(),
                active_section_title: active_section_title.clone(),
                active_section_sub: active_section_sub.clone(),
                sync_title: sync_title.clone(),
                go_back: go_back.clone(),
            },
        );

        // Categories list selection
        {
            let nav = navigate_to_view.clone();
            let store = store_rc.clone();
            let monitor = tx_monitor.clone();
            let on_sel = on_select_pkg.clone();
            let on_tx = on_tx_start.clone();
            let split_for_cat = split_view.clone();
            let wt_cat = window_title.clone();
            let active_cats_click = sidebar.active_categories.clone();
            let page_ref_for_cat = current_page_name.clone();
            let nav_list_for_cat = sidebar.nav_list.clone();
            let sys_list_for_cat = sidebar.system_list.clone();

            sidebar.cat_list.connect_row_activated(move |_, row| {
                if split_for_cat.is_collapsed() {
                    split_for_cat.set_show_sidebar(false);
                }
                nav_list_for_cat.select_row(Option::<&gtk4::ListBoxRow>::None);
                sys_list_for_cat.select_row(Option::<&gtk4::ListBoxRow>::None);
                let idx = row.index() as usize;
                if let Some(cat) = active_cats_click.get(idx) {
                    let cat = *cat;
                    wt_cat.set_subtitle(cat.title());
                    let nav_c = nav.clone();
                    let store_c = store.clone();
                    let monitor_c = monitor.clone();
                    let on_sel_c = on_sel.clone();
                    let on_tx_c = on_tx.clone();

                    nav_c(
                        "category",
                        Some(create_loading_view(
                            cat.title(),
                            &format!(
                                "{} {}…",
                                pastor_core::tr("Fetching applications:"),
                                cat.title()
                            ),
                        )),
                    );

                    let page_ref_cat = page_ref_for_cat.clone();
                    glib::spawn_future_local(async move {
                        if let Ok(pkgs) = store_c.get_by_category(cat).await {
                            if page_ref_cat.borrow().as_str() != "category" {
                                return;
                            }
                            let list_view = create_package_list_view(
                                cat.title(),
                                pastor_core::tr("Browse applications in this category"),
                                pkgs,
                                PackageListActions {
                                    store: store_c,
                                    monitor: monitor_c,
                                    on_select: Rc::new(on_sel_c),
                                    on_transaction_start: Rc::new(on_tx_c),
                                },
                                false,
                            )
                            .widget;
                            if page_ref_cat.borrow().as_str() != "category" {
                                return;
                            }
                            nav_c("category", Some(list_view));
                        }
                    });
                }
            });
        }

        let show_secureboot_fn: Rc<dyn Fn()> = {
            let nav = navigate_to_view.clone();
            let store = store_rc.clone();
            let on_tx = on_tx_start.clone();
            let nav_list = sidebar.nav_list.clone();
            let cat_list = sidebar.cat_list.clone();
            let sys_list = sidebar.system_list.clone();
            Rc::new(move || {
                nav_list.select_row(Option::<&gtk4::ListBoxRow>::None);
                cat_list.select_row(Option::<&gtk4::ListBoxRow>::None);
                if let Some(row) = sys_list.row_at_index(0) {
                    sys_list.select_row(Some(&row));
                }
                let view = crate::views::create_secureboot_view(store.clone(), on_tx.clone());
                nav("secureboot", Some(view));
            })
        };

        let show_hardware_fn: Rc<dyn Fn()> = {
            let nav = navigate_to_view.clone();
            let store = store_rc.clone();
            let on_tx = on_tx_start.clone();
            let nav_list = sidebar.nav_list.clone();
            let cat_list = sidebar.cat_list.clone();
            let sys_list = sidebar.system_list.clone();
            let open_sb = show_secureboot_fn.clone();
            Rc::new(move || {
                nav_list.select_row(Option::<&gtk4::ListBoxRow>::None);
                cat_list.select_row(Option::<&gtk4::ListBoxRow>::None);
                if let Some(row) = sys_list.row_at_index(0) {
                    sys_list.select_row(Some(&row));
                }
                let sb_cb = open_sb.clone();
                let view = crate::views::drivers::create_drivers_view(
                    store.clone(),
                    on_tx.clone(),
                    move || sb_cb(),
                );
                nav("hardware", Some(view));
            })
        };

        Self {
            window,
            show_updates_fn: show_updates_impl,
            show_explore_fn: show_explore_impl,
            show_hardware_fn,
            show_secureboot_fn,
            show_installed_fn: show_installed_impl,
            show_settings_fn,
            show_snapshots_fn,
            show_downgrade_fn,
            show_search_fn: search_controller.show_search_fn,
            open_package_fn: search_controller.open_package_fn,
            open_deb_file_fn,
            open_appimage_file_fn,
            open_bulk_install_fn,
        }
    }

    pub fn present(&self) {
        self.window.present();
    }

    pub fn show_explore(&self) {
        self.window.present();
        (self.show_explore_fn)();
    }

    pub fn show_hardware(&self) {
        self.window.present();
        (self.show_hardware_fn)();
    }

    pub fn show_secureboot(&self) {
        self.window.present();
        (self.show_secureboot_fn)();
    }

    pub fn show_installed(&self) {
        self.window.present();
        (self.show_installed_fn)();
    }

    pub fn show_updates(&self) {
        self.window.present();
        (self.show_updates_fn)();
    }

    pub fn show_settings(&self) {
        self.window.present();
        (self.show_settings_fn)();
    }

    pub fn show_snapshots(&self) {
        self.window.present();
        (self.show_snapshots_fn)();
    }

    pub fn show_downgrade(&self) {
        self.window.present();
        (self.show_downgrade_fn)();
    }

    pub fn show_search(&self, query: &str) {
        self.window.present();
        (self.show_search_fn)(query.to_string());
    }

    pub fn open_package(&self, pkg_name: &str) {
        self.window.present();
        (self.open_package_fn)(pkg_name.to_string());
    }

    pub fn open_deb_file(&self, path: std::path::PathBuf) {
        self.window.present();
        (self.open_deb_file_fn)(path);
    }

    pub fn open_appimage_file(&self, path: std::path::PathBuf) {
        self.window.present();
        (self.open_appimage_file_fn)(path);
    }

    pub fn open_bulk_install(&self, specs: Vec<pastor_core::BulkPackageSpec>) {
        self.window.present();
        (self.open_bulk_install_fn)(specs);
    }

    pub fn destroy(&self) {
        self.window.destroy();
    }

    pub fn handle_uri(&self, uri: &str) {
        self.window.present();
        let lower_uri = uri.to_lowercase();
        if lower_uri.ends_with(".deb") || lower_uri.ends_with(".appimage") {
            let file = gtk4::gio::File::for_uri(uri);
            let resolved = file.path().or_else(|| {
                let p = std::path::PathBuf::from(uri);
                p.is_file().then_some(p)
            });
            if let Some(path) = resolved {
                if lower_uri.ends_with(".deb") {
                    self.open_deb_file(path);
                } else {
                    self.open_appimage_file(path);
                }
                return;
            }
        }
        match crate::uri_handler::parse_uri(uri) {
            Some(crate::uri_handler::PastorRoute::Install(pkg))
            | Some(crate::uri_handler::PastorRoute::Uninstall(pkg)) => {
                self.open_package(&pkg);
            }
            Some(crate::uri_handler::PastorRoute::Hardware) => {
                self.show_hardware();
            }
            Some(crate::uri_handler::PastorRoute::SecureBoot) => {
                self.show_secureboot();
            }
            Some(crate::uri_handler::PastorRoute::Details(pkg)) => {
                self.open_package(&pkg);
            }
            Some(crate::uri_handler::PastorRoute::Search(query)) => {
                self.show_search(&query);
            }
            Some(crate::uri_handler::PastorRoute::Updates) => {
                self.show_updates();
            }
            Some(crate::uri_handler::PastorRoute::Installed) => {
                self.show_installed();
            }
            Some(crate::uri_handler::PastorRoute::Explore) => {
                self.show_explore();
            }
            Some(crate::uri_handler::PastorRoute::Settings) => {
                self.show_settings();
            }
            Some(crate::uri_handler::PastorRoute::Snapshots) => {
                self.show_snapshots();
            }
            Some(crate::uri_handler::PastorRoute::Downgrade) => {
                self.show_downgrade();
            }
            Some(crate::uri_handler::PastorRoute::BulkInstall {
                packages,
                source_hint,
            }) => {
                let specs = packages
                    .into_iter()
                    .map(|name| pastor_core::BulkPackageSpec {
                        name,
                        source_hint: source_hint.clone(),
                    })
                    .collect();
                self.open_bulk_install(specs);
            }
            None => {
                tracing::warn!("Received unsupported or invalid URI: {}", uri);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pastor_core::{PackageId, PackageSource, PackageState};

    #[test]
    fn test_window_min_width_at_360() {
        if !gtk4::is_initialized_main_thread() && (gtk4::is_initialized() || gtk4::init().is_err())
        {
            return;
        }
        let app = adw::Application::new(Some("com.parchlinux.test_min_width"), Default::default());
        let store = Store::empty();
        let main_win = MainWindow::new(&app, store);

        let split_view = main_win
            .window
            .content()
            .and_downcast::<adw::OverlaySplitView>()
            .unwrap();

        let (sv_min, _, _, _) = split_view.measure(gtk4::Orientation::Horizontal, -1);
        let (win_min, _, _, _) = main_win.window.measure(gtk4::Orientation::Horizontal, -1);

        assert!(
            sv_min <= 360,
            "OverlaySplitView requested {sv_min}px which exceeds 360px available width"
        );
        assert!(
            win_min <= 360,
            "ApplicationWindow requested {win_min}px which exceeds 360px minimum width"
        );

        // Navigate to Doctor view and verify it stays <= 360px
        let doc_view = crate::views::create_doctor_view(Store::empty(), || {}, |_| {});
        if let Some(content) = split_view.content()
            && let Some(tb) = content.downcast_ref::<adw::ToolbarView>()
            && let Some(overlay) = tb.content().and_downcast::<adw::ToastOverlay>()
            && let Some(box_container) = overlay.child().and_downcast::<gtk4::Box>()
            && let Some(stack) = box_container.first_child().and_downcast::<gtk4::Stack>()
        {
            stack.add_named(&doc_view, Some("doctor"));
            stack.set_visible_child_name("doctor");
        }

        let (sv_doc_min, _, _, _) = split_view.measure(gtk4::Orientation::Horizontal, -1);
        assert!(
            sv_doc_min <= 360,
            "OverlaySplitView with DoctorView requested {sv_doc_min}px which exceeds 360px width"
        );

        // Verify window size allocations across responsive breakpoints
        main_win.window.allocate(1080, 720, -1, None);
        main_win.window.allocate(768, 720, -1, None);
        main_win.window.allocate(500, 700, -1, None);
        main_win.window.allocate(360, 600, -1, None);
    }

    #[test]
    fn test_category_grid_view_layout() {
        if !gtk4::is_initialized_main_thread() && (gtk4::is_initialized() || gtk4::init().is_err())
        {
            return;
        }
        let app = adw::Application::new(Some("com.parchlinux.test_cat_grid"), Default::default());
        let provider = gtk4::CssProvider::new();
        provider.load_from_data(crate::styles::APP_CSS);
        if let Some(display) = gtk4::gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        let store = Store::empty();
        let pkgs = vec![
            Package {
                id: PackageId {
                    name: "app-1".to_string(),
                    source: PackageSource::Arch("extra".to_string()),
                },
                name: "app-1".to_string(),
                display_name: Some("App One".to_string()),
                version: "1.0".to_string(),
                installed_version: None,
                summary: "App one summary".to_string(),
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
            },
            Package {
                id: PackageId {
                    name: "app-2".to_string(),
                    source: PackageSource::Arch("extra".to_string()),
                },
                name: "app-2".to_string(),
                display_name: Some("App Two".to_string()),
                version: "1.0".to_string(),
                installed_version: None,
                summary: "App two summary".to_string(),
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
            },
        ];

        let main_win = MainWindow::new(&app, store.clone());
        main_win.window.set_default_size(1920, 1080);
        main_win.window.present();

        let split_view = main_win
            .window
            .content()
            .and_downcast::<adw::OverlaySplitView>()
            .unwrap();
        split_view.set_collapsed(false);
        split_view.set_show_sidebar(true);

        let list_view = crate::views::create_package_list_view(
            "Internet & Web",
            "Browse applications",
            pkgs,
            PackageListActions {
                store,
                monitor: TxMonitor::new(&Store::empty()),
                on_select: Rc::new(|_| {}),
                on_transaction_start: Rc::new(|_| {}),
            },
            false,
        );

        if let Some(content) = split_view.content()
            && let Some(tb) = content.downcast_ref::<adw::ToolbarView>()
            && let Some(overlay) = tb.content().and_downcast::<adw::ToastOverlay>()
            && let Some(box_container) = overlay.child().and_downcast::<gtk4::Box>()
            && let Some(stack) = box_container.first_child().and_downcast::<gtk4::Stack>()
        {
            stack.add_named(&list_view.widget, Some("category"));
            stack.set_visible_child_name("category");
        }

        // Switch to grid view
        fn switch_to_grid(w: &gtk4::Widget) {
            if let Ok(s) = w.clone().downcast::<gtk4::Stack>()
                && s.child_by_name("grid").is_some()
            {
                s.set_visible_child_name("grid");
                return;
            }
            let mut c = w.first_child();
            while let Some(child) = c {
                switch_to_grid(&child);
                c = child.next_sibling();
            }
        }
        switch_to_grid(&list_view.widget);

        let ctx = glib::MainContext::default();
        for _ in 0..10 {
            ctx.iteration(true);
        }

        fn check_grid(w: &gtk4::Widget) {
            if let Ok(g) = w.clone().downcast::<gtk4::GridView>() {
                let (min_w, _, _, _) = g.measure(gtk4::Orientation::Horizontal, -1);
                assert!(min_w > 0, "Grid view measured valid width");
                return;
            }
            let mut c = w.first_child();
            while let Some(child) = c {
                check_grid(&child);
                c = child.next_sibling();
            }
        }
        check_grid(&list_view.widget);
    }
}
