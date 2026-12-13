//! A reusable floating toast overlay at the bottom of the conversation pane: a short message, an
//! optional action button (such as Undo), and a close button, auto-dismissing after a few seconds.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{glib, pango};

use crate::ui::icon;
use crate::ui::panel::widgets::icon_button;
use crate::ui::theme;

const TOAST_DURATION: Duration = Duration::from_secs(5);

/// An action offered on a toast (e.g. Undo).
pub struct ToastAction {
    pub label: String,
    pub run: Box<dyn FnOnce()>,
}

struct Active {
    generation: u64,
    timer: Option<glib::SourceId>,
    action: Option<Box<dyn FnOnce()>>,
    on_dismiss: Option<Box<dyn FnOnce()>>,
}

pub struct Toast {
    container: gtk::Box,
    message: gtk::Label,
    action_button: gtk::Button,
    generation: Cell<u64>,
    active: RefCell<Option<Active>>,
}

impl Toast {
    pub fn new() -> Rc<Self> {
        let message = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build();
        let action_button = gtk::Button::builder().css_classes(["toast-action"]).visible(false).build();
        let close_button = icon_button(icon::QUIT, "Dismiss");
        close_button.add_css_class("toast-close");
        let container = gtk::Box::builder()
            .css_classes(["toast"])
            .spacing(theme::GAP)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::End)
            .margin_bottom(theme::SPACE_M)
            .margin_start(theme::EDGE)
            .margin_end(theme::EDGE)
            .visible(false)
            .build();
        container.append(&message);
        container.append(&action_button);
        container.append(&close_button);

        let toast = Rc::new(Self {
            container,
            message,
            action_button,
            generation: Cell::new(0),
            active: RefCell::new(None),
        });
        toast.action_button.connect_clicked(glib::clone!(#[weak] toast, move |_| toast.trigger_action()));
        close_button.connect_clicked(glib::clone!(#[weak] toast, move |_| toast.dismiss()));
        toast
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.container
    }

    pub fn is_visible(&self) -> bool {
        self.container.get_visible()
    }

    /// Shows a toast with [message], optional [action], and optional [on_dismiss] callback.
    /// Any currently visible toast is dismissed first (running its dismiss callback).
    pub fn show(self: &Rc<Self>, message: &str, action: Option<ToastAction>, on_dismiss: Option<Box<dyn FnOnce()>>) {
        self.show_for(message, action, on_dismiss, TOAST_DURATION);
    }

    /// Like [Toast::show], with an explicit auto-dismiss [duration].
    pub fn show_for(
        self: &Rc<Self>,
        message: &str,
        action: Option<ToastAction>,
        on_dismiss: Option<Box<dyn FnOnce()>>,
        duration: Duration,
    ) {
        self.dismiss();
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        self.message.set_label(message);
        let action_run = match action {
            Some(ToastAction { label, run }) => {
                self.action_button.set_label(&label);
                self.action_button.set_visible(true);
                Some(run)
            }
            None => {
                self.action_button.set_visible(false);
                None
            }
        };
        let timer = glib::timeout_add_local_once(duration, glib::clone!(#[weak(rename_to = toast)] self, move || {
            toast.expire(generation);
        }));
        *self.active.borrow_mut() = Some(Active {
            generation,
            timer: Some(timer),
            action: action_run,
            on_dismiss,
        });
        self.container.set_visible(true);
    }

    /// Dismisses the current toast, cancelling its timer and running its dismiss callback.
    pub fn dismiss(&self) {
        let Some(mut active) = self.active.borrow_mut().take() else { return };
        if let Some(id) = active.timer.take() {
            id.remove();
        }
        self.container.set_visible(false);
        if let Some(on_dismiss) = active.on_dismiss.take() {
            on_dismiss();
        }
    }

    fn trigger_action(&self) {
        let Some(mut active) = self.active.borrow_mut().take() else { return };
        if let Some(id) = active.timer.take() {
            id.remove();
        }
        self.container.set_visible(false);
        if let Some(run) = active.action.take() {
            run();
        }
    }

    fn expire(&self, generation: u64) {
        let active = {
            let mut slot = self.active.borrow_mut();
            match slot.as_ref() {
                Some(active) if active.generation == generation => slot.take(),
                _ => None,
            }
        };
        let Some(mut active) = active else { return };
        active.timer = None;
        self.container.set_visible(false);
        if let Some(on_dismiss) = active.on_dismiss.take() {
            on_dismiss();
        }
    }
}
