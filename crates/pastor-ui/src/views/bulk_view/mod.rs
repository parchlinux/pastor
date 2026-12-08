pub mod review_section;

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::{gio, glib};
use pastor_core::{parse_bulk_query, parse_tuxmate_json, tr, BulkPackageSpec};
use pastor_store::Store;

use review_section::populate_review_view;

#[derive(Clone)]
pub struct BulkViewHandle {
    pub root: gtk4::Box,
    load_fn: Rc<dyn Fn(Vec<BulkPackageSpec>)>,
}

impl BulkViewHandle {
    pub fn load_specs(&self, specs: Vec<BulkPackageSpec>) {
        (self.load_fn)(specs);
    }
}

pub fn create_bulk_view(store: Store) -> BulkViewHandle {
    let root = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .hexpand(true)
        .vexpand(true)
        .build();

    let stack = gtk4::Stack::builder()
        .transition_type(gtk4::StackTransitionType::Crossfade)
        .hexpand(true)
        .vexpand(true)
        .build();

    // 1. Input / TuxMate Import State
    let input_scrolled = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .hexpand(true)
        .build();
    let input_clamp = adw::Clamp::builder()
        .maximum_size(760)
        .tightening_threshold(500)
        .margin_top(20)
        .margin_bottom(28)
        .margin_start(16)
        .margin_end(16)
        .build();
    let input_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(16)
        .build();

    let intro_group = adw::PreferencesGroup::builder()
        .title(tr("Bulk Install"))
        .description(tr(
            "Install multiple applications at once from Official Repositories, Flatpak, or AUR, or import a TuxMate preset.",
        ))
        .build();

    let text_view = gtk4::TextView::builder()
        .wrap_mode(gtk4::WrapMode::WordChar)
        .top_margin(12)
        .bottom_margin(12)
        .left_margin(12)
        .right_margin(12)
        .height_request(150)
        .build();
    let text_frame = gtk4::Frame::builder()
        .child(&text_view)
        .css_classes(["view"])
        .build();
    intro_group.add(&text_frame);
    input_box.append(&intro_group);

    let input_err_label = gtk4::Label::builder()
        .halign(gtk4::Align::Start)
        .wrap(true)
        .visible(false)
        .css_classes(["error"])
        .build();
    input_box.append(&input_err_label);

    let input_actions = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(12)
        .halign(gtk4::Align::End)
        .build();

    let import_btn = gtk4::Button::builder()
        .label(tr("Import TuxMate JSON..."))
        .height_request(44)
        .build();
    let resolve_btn = gtk4::Button::builder()
        .label(tr("Resolve Packages"))
        .height_request(44)
        .css_classes(["suggested-action"])
        .build();

    input_actions.append(&import_btn);
    input_actions.append(&resolve_btn);
    input_box.append(&input_actions);

    input_clamp.set_child(Some(&input_box));
    input_scrolled.set_child(Some(&input_clamp));
    stack.add_named(&input_scrolled, Some("input"));

    // 2. Resolving State
    let loading_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(14)
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::Center)
        .margin_top(32)
        .margin_bottom(32)
        .margin_start(24)
        .margin_end(24)
        .build();
    let spinner = gtk4::Spinner::builder()
        .spinning(true)
        .width_request(36)
        .height_request(36)
        .build();
    let loading_lbl = gtk4::Label::builder()
        .label(tr("Resolving packages across Official Repositories, Flatpak, and AUR..."))
        .wrap(true)
        .justify(gtk4::Justification::Center)
        .css_classes(["title-4"])
        .build();
    loading_box.append(&spinner);
    loading_box.append(&loading_lbl);
    stack.add_named(&loading_box, Some("loading"));

    // 3. Review State
    let review_scrolled = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .hexpand(true)
        .build();
    let review_clamp = adw::Clamp::builder()
        .maximum_size(760)
        .tightening_threshold(500)
        .margin_top(20)
        .margin_bottom(28)
        .margin_start(16)
        .margin_end(16)
        .build();
    let review_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(16)
        .build();
    review_clamp.set_child(Some(&review_box));
    review_scrolled.set_child(Some(&review_clamp));
    stack.add_named(&review_scrolled, Some("review"));

    stack.set_visible_child_name("input");
    root.append(&stack);

    let req_id: Rc<RefCell<u64>> = Rc::new(RefCell::new(0));
    let back_to_input: Rc<dyn Fn()> = {
        let s = stack.clone();
        Rc::new(move || s.set_visible_child_name("input"))
    };

    let trigger_resolve: Rc<dyn Fn(Vec<BulkPackageSpec>)> = {
        let store = store;
        let stack = stack;
        let review_box = review_box;
        let req_cell = req_id;
        let back = back_to_input;

        Rc::new(move |specs: Vec<BulkPackageSpec>| {
            if specs.is_empty() {
                back();
                return;
            }
            let next_id = {
                let mut g = req_cell.borrow_mut();
                *g += 1;
                *g
            };
            stack.set_visible_child_name("loading");

            let store_c = store.clone();
            let stack_c = stack.clone();
            let rev_c = review_box.clone();
            let req_c = req_cell.clone();
            let back_c = back.clone();

            glib::MainContext::default().spawn_local(async move {
                let resolved = store_c.resolve_bulk_specs(&specs).await;
                if *req_c.borrow() != next_id {
                    return;
                }
                populate_review_view(&rev_c, store_c, resolved, back_c);
                stack_c.set_visible_child_name("review");
            });
        })
    };

    {
        let tv = text_view;
        let err_lbl = input_err_label.clone();
        let trig = trigger_resolve.clone();
        resolve_btn.connect_clicked(move |_| {
            let buf = tv.buffer();
            let text = buf.text(&buf.start_iter(), &buf.end_iter(), false);
            let specs = parse_bulk_query(&text, None);
            if specs.is_empty() {
                err_lbl.set_label(tr("Enter at least one package name."));
                err_lbl.set_visible(true);
                return;
            }
            err_lbl.set_visible(false);
            trig(specs);
        });
    }

    {
        let err_lbl = input_err_label;
        let trig = trigger_resolve.clone();
        import_btn.connect_clicked(move |btn| {
            let filter = gtk4::FileFilter::new();
            filter.set_name(Some(tr("TuxMate Preset (*.json)")));
            filter.add_pattern("*.json");
            let filters = gio::ListStore::new::<gtk4::FileFilter>();
            filters.append(&filter);

            let dialog = gtk4::FileDialog::builder()
                .title(tr("Import TuxMate Preset"))
                .modal(true)
                .filters(&filters)
                .default_filter(&filter)
                .build();
            let win = btn.root().and_then(|r| r.downcast::<gtk4::Window>().ok());
            let err_c = err_lbl.clone();
            let trig_c = trig.clone();

            dialog.open(win.as_ref(), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res {
                    if let Some(path) = file.path() {
                        match std::fs::read_to_string(&path)
                            .map_err(|e| e.to_string())
                            .and_then(|raw| parse_tuxmate_json(&raw).map_err(|e| e.to_string()))
                        {
                            Ok(specs) if !specs.is_empty() => {
                                err_c.set_visible(false);
                                trig_c(specs);
                            }
                            Ok(_) => {
                                err_c.set_label(tr("Preset file contains no packages."));
                                err_c.set_visible(true);
                            }
                            Err(e) => {
                                err_c.set_label(&e);
                                err_c.set_visible(true);
                            }
                        }
                    }
                }
            });
        });
    }

    BulkViewHandle {
        root,
        load_fn: trigger_resolve,
    }
}
