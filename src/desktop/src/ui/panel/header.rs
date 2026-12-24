use super::widgets::{bar, icon_button};
use super::*;
use crate::status::State;
use crate::ui::dot;
use gtk::pango;

const POP_OUT: &str = "Pop out";
const POP_IN: &str = "Back to the card";

/// Card actions supplied by the panel; native window controls act on their own window.
pub(super) struct Header {
    pub close: Box<dyn Fn()>,
    /// Moves the chat from the stage into its own window or back.
    pub pop: Box<dyn Fn()>,
    pub sidebar: Box<dyn Fn()>,
    pub details: Box<dyn Fn()>,
}

/// The panel’s handle for naming the current view and making its header the window’s title bar.
pub(super) struct Bar {
    list_button: gtk::Button,
    /// Beside a task’s name, folds its details away without hiding its runs.
    toggle: gtk::Button,
    title: gtk::Label,
    pop: gtk::Button,
    /// Dismisses the card on the stage; the window has its own close button.
    close: gtk::Button,
    header: gtk::Box,
    /// Wraps the header for dragging and maximizing only in the window, never on the stage.
    handle: gtk::WindowHandle,
    /// Minimize, maximize and quit replace the card’s close button in the window.
    controls: [gtk::Button; 3],
    /// Stands in for the desktop dot in the window: a state colour or a running-count badge.
    doing: gtk::DrawingArea,
    doing_state: Rc<std::cell::Cell<(State, usize)>>,
}

impl Component<Bar> for Header {
    fn build(self, _: Rc<Scope>) -> (gtk::Widget, Bar) {
        let list_button = icon_button(icon::CONVERSATIONS, "");
        let close = icon_button(icon::CLOSE, "Close");
        let pop = icon_button(icon::POP_OUT, POP_OUT);
        let doing_state = Rc::new(std::cell::Cell::new((State::Ready, 0)));
        let doing = gtk::DrawingArea::builder()
            .content_width(theme::ICON)
            .content_height(theme::ICON)
            .valign(gtk::Align::Center)
            .accessible_role(gtk::AccessibleRole::Img)
            .visible(false)
            .build();
        doing.set_draw_func(glib::clone!(#[strong] doing_state, move |_, cr, width, height| {
            let (state, running) = doing_state.get();
            let (cx, cy, size) = (f64::from(width) / 2.0, f64::from(height) / 2.0, f64::from(width.min(height)));
            if state == State::Working && let Some(count) = dot::badge_text(running) {
                dot::draw_badge(cr, cx, cy, size / 2.0 - 0.5, &count);
                return;
            }
            let color = theme::state(state);
            cr.arc(cx, cy, size / 4.0, 0.0, std::f64::consts::TAU);
            cr.set_source_rgba(color.red, color.green, color.blue, color.alpha);
            let _ = cr.fill();
        }));
        // The box takes the spare width so the toggle sits right after the title.
        let title = gtk::Label::builder().css_classes(["title"]).xalign(0.0).ellipsize(pango::EllipsizeMode::End).build();
        let toggle = icon_button(icon::COLLAPSE, "Hide the task's details");
        toggle.set_visible(false);
        toggle.add_css_class("toggle");
        let named = gtk::Box::builder().hexpand(true).build();
        named.append(&title);
        named.append(&toggle);
        let controls = [icon_button(icon::MINIMIZE, "Minimize"), icon_button(icon::MAXIMIZE, "Maximize"), icon_button(icon::QUIT, "Close the window")];
        let mut parts: Vec<gtk::Widget> = vec![list_button.clone().upcast(), named.upcast(), doing.clone().upcast(), pop.clone().upcast(), close.clone().upcast()];
        parts.extend(controls.iter().map(|button| button.clone().upcast()));
        let header = bar(&parts);
        let [minimize, maximize, quit] = &controls;
        let window = |button: &gtk::Button| button.root().and_downcast::<gtk::Window>().expect("the header is in a window");
        minimize.connect_clicked(move |button| window(button).minimize());
        maximize.connect_clicked(move |button| {
            let window = window(button);
            window.set_maximized(!window.is_maximized());
        });
        quit.connect_clicked(move |button| window(button).close());
        for button in &controls {
            button.set_visible(false);
        }
        header.add_css_class("header");
        close.connect_clicked(move |_| (self.close)());
        pop.connect_clicked(move |_| (self.pop)());
        list_button.connect_clicked(move |_| (self.sidebar)());
        toggle.connect_clicked(move |_| (self.details)());
        (header.clone().upcast(), Bar {
            header, handle: gtk::WindowHandle::new(), list_button, title, toggle, pop, close, controls, doing, doing_state,
        })
    }
}

impl Bar {
    pub fn set_windowed(&self, card: &gtk::Box, windowed: bool) {
        let (glyph, tip) = if windowed { (icon::POP_IN, POP_IN) } else { (icon::POP_OUT, POP_OUT) };
        self.pop.set_child(Some(&icon::new(glyph)));
        self.pop.set_tooltip_text(Some(tip));
        self.close.set_visible(!windowed);
        self.doing.set_visible(windowed);
        for button in &self.controls {
            button.set_visible(windowed);
        }
        if windowed {
            card.remove(&self.header);
            self.handle.set_child(Some(&self.header));
            card.prepend(&self.handle);
        } else {
            card.remove(&self.handle);
            self.handle.set_child(None::<&gtk::Widget>);
            card.prepend(&self.header);
        }
    }

    pub fn sidebar_open(&self, listed: bool) {
        self.list_button.set_tooltip_text(Some(if listed { "Hide the sidebar" } else { "Show the sidebar" }));
        mark_on(&self.list_button, listed);
    }

    pub fn show_activity(&self, status: &Activity) {
        let (state, line) = status.look();
        let running = status.running_count();
        let described = dot::status_line(&line, running);
        let look_changed = self.doing_state.replace((state, running)) != (state, running);
        self.doing.set_tooltip_text(Some(&described));
        self.doing.update_property(&[gtk::accessible::Property::Description(&described)]);
        if look_changed {
            self.doing.queue_draw();
        }
    }

    pub fn name(&self, title: &str) {
        self.title.set_label(title);
        self.title.set_tooltip_text(Some(title));
    }

    pub fn task_details(&self, collapsed: Option<bool>) {
        self.toggle.set_visible(collapsed.is_some());
        let Some(collapsed) = collapsed else { return };
        self.toggle.set_child(Some(&icon::new(if collapsed { icon::EXPAND } else { icon::COLLAPSE })));
        self.toggle.set_tooltip_text(Some(if collapsed { "Show the task's details" } else { "Hide the task's details" }));
    }
}
