use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

use adw::prelude::*;
use gtk4::{glib, pango};
use pastor_core::{TransactionEvent, TransactionStep};
use tokio::sync::mpsc::Receiver;

#[derive(Clone)]
pub struct TransactionBar {
    container: gtk4::Box,
    status_label: gtk4::Label,
    progress_bar: gtk4::ProgressBar,
    spinner: gtk4::Spinner,
    log_buffer: gtk4::TextBuffer,
    text_view: gtk4::TextView,
    scrolled: gtk4::ScrolledWindow,
    expander: gtk4::Revealer,
    expand_btn: gtk4::ToggleButton,
    cancel_btn: gtk4::Button,
    active_ops: Arc<AtomicI32>,
}

impl TransactionBar {
    pub fn new() -> Self {
        let container = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(6)
            .margin_start(16)
            .margin_end(16)
            .margin_bottom(12)
            .margin_top(8)
            .visible(false)
            .css_classes(["card"])
            .build();

        let top_row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(12)
            .margin_top(8)
            .margin_bottom(8)
            .margin_start(12)
            .margin_end(12)
            .build();

        let spinner = gtk4::Spinner::builder().spinning(true).build();
        top_row.append(&spinner);

        let status_label = gtk4::Label::builder()
            .label(pastor_core::tr("Preparing transaction..."))
            .css_classes(["heading"])
            .halign(gtk4::Align::Start)
            .hexpand(true)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        top_row.append(&status_label);

        let cancel_btn = gtk4::Button::builder()
            .icon_name("process-stop-symbolic")
            .tooltip_text(pastor_core::tr("Cancel current transaction"))
            .css_classes(["flat", "circular"])
            .visible(false)
            .build();
        top_row.append(&cancel_btn);

        let expand_btn = gtk4::ToggleButton::builder()
            .icon_name("utilities-terminal-symbolic")
            .tooltip_text(pastor_core::tr("Show native transaction console"))
            .css_classes(["flat", "circular", "trx-expand-btn"])
            .build();
        expand_btn.update_property(&[gtk4::accessible::Property::Label(pastor_core::tr(
            "Show native transaction console",
        ))]);
        top_row.append(&expand_btn);

        let close_btn = gtk4::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(pastor_core::tr("Dismiss transaction"))
            .css_classes(["flat", "circular", "trx-close-btn"])
            .build();
        close_btn.update_property(&[gtk4::accessible::Property::Label(pastor_core::tr(
            "Dismiss transaction",
        ))]);
        let container_for_close = container.clone();
        close_btn.connect_clicked(move |_| {
            container_for_close.set_visible(false);
        });
        top_row.append(&close_btn);

        let progress_bar = gtk4::ProgressBar::builder()
            .fraction(0.0)
            .margin_start(12)
            .margin_end(12)
            .margin_bottom(8)
            .build();

        // Console expander
        let log_buffer = gtk4::TextBuffer::new(None);
        let text_view = gtk4::TextView::builder()
            .buffer(&log_buffer)
            .editable(false)
            .cursor_visible(false)
            .monospace(true)
            .wrap_mode(gtk4::WrapMode::WordChar)
            .css_classes(["console-box"])
            .top_margin(8)
            .bottom_margin(8)
            .left_margin(8)
            .right_margin(8)
            .build();

        let scrolled = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .propagate_natural_width(false)
            .propagate_natural_height(false)
            .min_content_height(140)
            .max_content_height(200)
            .child(&text_view)
            .build();

        let expander = gtk4::Revealer::builder()
            .transition_type(gtk4::RevealerTransitionType::SlideDown)
            .reveal_child(false)
            .child(&scrolled)
            .build();

        let expander_clone = expander.clone();
        expand_btn.connect_toggled(move |btn| {
            expander_clone.set_reveal_child(btn.is_active());
        });

        container.append(&top_row);
        container.append(&progress_bar);
        container.append(&expander);

        Self {
            container,
            status_label,
            progress_bar,
            spinner,
            log_buffer,
            text_view,
            scrolled,
            expander,
            expand_btn,
            cancel_btn,
            active_ops: Arc::new(AtomicI32::new(0)),
        }
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.container
    }

    pub fn toggle_console(&self) {
        let is_vis = self.container.is_visible();
        if !is_vis {
            self.container.set_visible(true);
            self.expand_btn.set_active(true);
        } else {
            let active = !self.expand_btn.is_active();
            self.expand_btn.set_active(active);
        }
    }

    #[allow(dead_code)]
    pub fn is_console_expanded(&self) -> bool {
        self.expand_btn.is_active()
    }

    pub fn connect_cancel<F: Fn() + 'static>(&self, f: F) {
        self.cancel_btn.connect_clicked(move |_| {
            f();
        });
    }

    /// Show/hide the bar-level cancel affordance (previously dead code: the
    /// button was constructed hidden and never revealed).
    pub fn set_cancel_visible(&self, visible: bool) {
        self.cancel_btn.set_visible(visible);
    }

    /// Compact mode for narrow windows: the console stays reachable through the
    /// operations popover, so the bar keeps only status + progress + close.
    pub fn set_narrow(&self, narrow: bool) {
        self.expand_btn.set_visible(!narrow);
    }

    pub fn monitor_transaction(&self, mut rx: Receiver<TransactionEvent>) {
        self.container.remove_css_class("transaction-bar-failed");
        self.container.remove_css_class("transaction-bar-success");
        self.container.add_css_class("transaction-bar-active");
        self.container.set_visible(true);
        self.spinner.start();
        let active_ops = self.active_ops.clone();
        let was_active = active_ops.fetch_add(1, Ordering::SeqCst);

        // Only clear the log buffer and reset status if this is the only active transaction.
        // If another transaction is already in progress, append a queue delimiter without wiping out active logs.
        if was_active <= 0 {
            self.log_buffer.set_text("");
            self.progress_bar.set_fraction(0.0);
            self.status_label
                .set_text(pastor_core::tr("Transaction starting..."));
        } else {
            let mut end_iter = self.log_buffer.end_iter();
            self.log_buffer
                .insert(&mut end_iter, "\n--- Additional transaction queued ---\n");
        }

        let status_label = self.status_label.clone();
        let progress_bar = self.progress_bar.clone();
        let spinner = self.spinner.clone();
        let cancel_btn = self.cancel_btn.clone();
        let log_buffer = self.log_buffer.clone();
        let text_view = self.text_view.clone();
        let scrolled = self.scrolled.clone();
        let container = self.container.clone();
        let expander = self.expander.clone();

        glib::spawn_future_local(async move {
            let mut last_message = String::new();
            let mut terminal_hit = false;
            let mut has_failed = false;
            while let Some(evt) = rx.recv().await {
                let log_text = evt.log_message.trim();

                // If log_message has live details (e.g. download speeds or steps), display it directly in status label
                if !log_text.is_empty() {
                    status_label.set_text(log_text);
                } else {
                    status_label.set_text(&evt.step.description());
                }

                progress_bar.set_fraction(evt.progress_fraction as f64);

                if !log_text.is_empty() && log_text != last_message {
                    last_message = log_text.to_string();
                    let mut end_iter = log_buffer.end_iter();
                    log_buffer.insert(&mut end_iter, &format!("{}\n", log_text));

                    let mark = log_buffer.create_mark(None, &log_buffer.end_iter(), false);
                    text_view.scroll_to_mark(&mark, 0.0, true, 0.0, 1.0);
                    log_buffer.delete_mark(&mark);

                    let vadj = scrolled.vadjustment();
                    vadj.set_value(vadj.upper());

                    // Bound buffer growth to avoid high memory during huge system upgrades
                    if log_buffer.line_count() > 1000
                        && let Some(mut cutoff) = log_buffer.iter_at_line(200)
                    {
                        let mut start = log_buffer.start_iter();
                        log_buffer.delete(&mut start, &mut cutoff);
                    }
                }

                if matches!(evt.step, TransactionStep::Failed(_)) {
                    has_failed = true;
                    container.remove_css_class("transaction-bar-active");
                    container.add_css_class("transaction-bar-failed");
                }

                if matches!(
                    evt.step,
                    TransactionStep::Completed
                        | TransactionStep::Cancelled
                        | TransactionStep::Failed(_)
                ) {
                    terminal_hit = true;
                }
            }

            // The event stream only ends when the transaction owner closes the
            // channel, which is the true end of the transaction. A coordinated
            // batch (e.g. update_all) legitimately contains many intermediate
            // Completed events, one per package, so we must not stop early.
            let remaining = active_ops.fetch_sub(1, Ordering::SeqCst) - 1;
            if remaining <= 0 {
                active_ops.store(0, Ordering::SeqCst);
                spinner.stop();
                cancel_btn.set_visible(false);
                if !has_failed {
                    container.remove_css_class("transaction-bar-active");
                    container.add_css_class("transaction-bar-success");
                }
                // Hide after 15 seconds unless the user has the console open
                if terminal_hit {
                    let container_weak = container;
                    let expander_weak = expander;
                    glib::timeout_add_seconds_local_once(15, move || {
                        if !expander_weak.reveals_child() {
                            container_weak.set_visible(false);
                        }
                    });
                }
            }
        });
    }
}
