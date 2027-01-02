use super::widgets::{bar, icon_button};
use super::*;
use crate::status::State;
use crate::ui::dot;
use crate::ui::view::ArtifactPage;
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
    /// None is the latest version, followed as it changes.
    pub pick: Box<dyn Fn(Option<i64>)>,
    pub restore: Box<dyn Fn()>,
    pub chatting: bool,
    pub chat: Box<dyn Fn(bool)>,
    pub hosts: host_switcher::HostSwitcher,
}

/// The panel’s handle for naming the current view and making its header the window’s title bar.
pub(super) struct Bar {
    list_button: gtk::Button,
    /// Beside a task’s name, folds its details away without hiding its runs.
    toggle: gtk::Button,
    title: gtk::Label,
    restore: gtk::Button,
    versions: gtk::DropDown,
    chat: gtk::ToggleButton,
    listed: Rc<RefCell<Vec<i64>>>,
    /// Blocked while the versions are listed, as GTK's selection changes then too.
    picked: glib::SignalHandlerId,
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
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, Bar) {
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
        let restore = gtk::Button::builder().label("Restore").css_classes(["primary"]).tooltip_text("Save this version as the latest").visible(false).build();
        let versions = gtk::DropDown::builder().tooltip_text("Version").visible(false).build();
        versions.update_property(&[gtk::accessible::Property::Label("Version")]);
        let chat = gtk::ToggleButton::builder().child(&icon::new(icon::CHATS)).css_classes(["icon"]).tooltip_text("Chat")
            .active(self.chatting).visible(false).build();
        chat.update_property(&[gtk::accessible::Property::Label("Chat")]);
        let (host, ()) = self.hosts.build(scope);
        let controls = [icon_button(icon::MINIMIZE, "Minimize"), icon_button(icon::MAXIMIZE, "Maximize"), icon_button(icon::QUIT, "Close the window")];
        let mut parts: Vec<gtk::Widget> = vec![list_button.clone().upcast(), named.upcast(), restore.clone().upcast(), versions.clone().upcast(),
            host, doing.clone().upcast(), chat.clone().upcast(), pop.clone().upcast(), close.clone().upcast()];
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
        restore.connect_clicked(move |_| (self.restore)());
        chat.connect_toggled(move |chat| (self.chat)(chat.is_active()));
        let listed = Rc::new(RefCell::new(Vec::new()));
        let picked = versions.connect_selected_notify(glib::clone!(#[strong] listed, move |versions| {
            let at = versions.selected() as usize;
            let version = listed.borrow().get(at).copied();
            if version.is_some() { (self.pick)(version.filter(|_| at > 0)); }
        }));
        (header.clone().upcast(), Bar {
            restore, versions, chat, listed, picked, header, handle: gtk::WindowHandle::new(), list_button, title, toggle, pop, close, controls, doing, doing_state,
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

    /// Shows the chat beside the artifact, as its button does.
    pub fn open_chat(&self) {
        self.chat.set_active(true);
    }

    pub fn show_artifact(&self, page: Option<&ArtifactPage>) {
        self.chat.set_visible(page.is_some());
        self.restore.set_visible(page.is_some_and(|page| !page.latest()));
        self.versions.set_visible(page.is_some_and(|page| page.versions.len() > 1));
        let Some(page) = page else { return };
        self.versions.block_signal(&self.picked);
        if *self.listed.borrow() != page.versions {
            self.listed.replace(page.versions.clone());
            let names: Vec<String> = page.versions.iter().map(|version| format!("v{version}")).collect();
            self.versions.set_model(Some(&gtk::StringList::new(&names.iter().map(String::as_str).collect::<Vec<_>>())));
        }
        self.versions.set_selected(page.versions.iter().position(|version| *version == page.version).map_or(gtk::INVALID_LIST_POSITION, |at| at as u32));
        self.versions.unblock_signal(&self.picked);
    }

    pub fn task_details(&self, collapsed: Option<bool>) {
        self.toggle.set_visible(collapsed.is_some());
        let Some(collapsed) = collapsed else { return };
        self.toggle.set_child(Some(&icon::new(if collapsed { icon::EXPAND } else { icon::COLLAPSE })));
        self.toggle.set_tooltip_text(Some(if collapsed { "Show the task's details" } else { "Hide the task's details" }));
    }
}
