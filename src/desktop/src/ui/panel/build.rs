use gtk::pango;
use crate::ui::column::Column;
use super::widgets::{bar, context_bar, drag_mark, fitted, icon_button};
use super::*;

impl Panel {
    /// The card, its sidebar open or not as kept in [listing]; [close] puts it away, [pop] moves it
    /// into its window or back, [logs] opens the detailed logs, and [resized] is told when its size changes.
    pub fn new(server: Server, state: Rc<PanelState>, listing: Saved<bool>, close: impl Fn() + 'static, pop: impl Fn() + 'static,
               logs: impl Fn() + 'static, resized: impl Fn() + 'static) -> Rc<Self> {
        let seen_file = Saved::new(glib::user_data_dir().join("saambha/tasks_seen.json"));
        let pinned_file: Saved<HashSet<String>> = listing.sibling("pinned.json");
        let conversations = gtk::ListBox::builder().css_classes(["conversations"]).build();
        conversations.set_placeholder(Some(&gtk::Label::builder().label("No conversations yet").css_classes(["empty"]).margin_top(theme::SPACE_L).build()));
        let sidebar = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["sidebar"]).width_request(theme::SIDEBAR_WIDTH)
            .hexpand(false) // its width, however its rows expand: opening it mustn't narrow the conversation
            .visible(listing.load().unwrap_or(true)).build();
        let tasks = gtk::ListBox::builder().css_classes(["conversations"]).build();
        tasks.set_placeholder(Some(&gtk::Label::builder().label("No tasks yet").css_classes(["empty"]).margin_top(theme::SPACE_L).build()));
        let new_button = icon_button(icon::NEW, "New conversation");
        let sections = gtk::Stack::builder().vexpand(true).build();
        let agents = AgentsSection::new(server.clone());
        let settings = SettingsSection::new(server.clone(), state.clone());
        let scrolled = |list: &gtk::ListBox| gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(list).build();
        for (section, content, extra) in [(Section::Conversations, scrolled(&conversations), Some(new_button.clone().upcast::<gtk::Widget>())),
                                          (Section::Tasks, scrolled(&tasks), None), (Section::Agents, agents.root.clone(), None),
                                          (Section::Settings, settings.list.clone(), None)] {
            let page = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
            let title = gtk::Label::builder().label(section.name()).css_classes(["sidebar-title"]).xalign(0.0).hexpand(true).build();
            page.append(&bar(&std::iter::once(title.upcast()).chain(extra).collect::<Vec<_>>()));
            page.append(&content);
            sections.add_named(&page, Some(section.name()));
        }
        sidebar.append(&sections);
        let rail = Section::ALL.map(|section| {
            let button = icon_button(section.icon(), section.name());
            button.set_halign(gtk::Align::Center);
            button.update_property(&[gtk::accessible::Property::Label(section.name())]);
            button
        });
        let tasks_mark = gtk::Box::builder().css_classes(["mark"]).width_request(theme::MARK).height_request(theme::MARK)
            .halign(gtk::Align::End).valign(gtk::Align::Start).can_target(false).visible(false).build();
        let [_, tasks_button, _, settings_button] = &rail;
        // Above Settings, at the rail's foot: it opens a window of its own rather than a section.
        let logs_button = icon_button(icon::LOGS, "Logs");
        logs_button.set_halign(gtk::Align::Center);
        logs_button.update_property(&[gtk::accessible::Property::Label("Logs")]);
        logs_button.set_vexpand(true);
        logs_button.set_valign(gtk::Align::End);
        let marked = gtk::Overlay::builder().child(&icon::new(icon::TASKS)).can_target(false).build();
        marked.add_overlay(&tasks_mark);
        tasks_button.set_child(Some(&marked));
        let rail_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["rail"]).spacing(theme::RAIL_GAP)
            .width_request(theme::RAIL_WIDTH).hexpand(false).build();
        for button in &rail {
            if button == settings_button {
                rail_box.append(&logs_button);
            }
            rail_box.append(button);
        }

        let title = fitted(gtk::Label::builder().css_classes(["title"]).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build());
        let list_button = icon_button(icon::CONVERSATIONS, "");
        let close_button = icon_button(icon::CLOSE, "Close");
        let pop_button = icon_button(icon::POP_OUT, POP_OUT);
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
        // As wide as its name, so the toggle sits right after it, ellipsized when there isn't room:
        // the box it's in takes what's left of the header.
        title.set_hexpand(false);
        title.set_max_width_chars(-1);
        let toggle = icon_button(icon::COLLAPSE, "Hide the task's details");
        toggle.set_visible(false);
        toggle.add_css_class("toggle");
        let named = gtk::Box::builder().hexpand(true).build();
        named.append(&title);
        named.append(&toggle);
        let controls = [icon_button(icon::MINIMIZE, "Minimize"), icon_button(icon::MAXIMIZE, "Maximize"), icon_button(icon::QUIT, "Close the window")];
        let mut parts: Vec<gtk::Widget> = vec![list_button.clone().upcast(), named.upcast(), doing.clone().upcast(), pop_button.clone().upcast(), close_button.clone().upcast()];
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

        let chat = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["chat"]).spacing(theme::SPACE_S).build();
        let working = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["steps"]).spacing(theme::SPACE_XS).visible(false).build();
        let watching = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["steps"]).spacing(theme::SPACE_XS).visible(false).build();
        chat.append(&working);
        chat.append(&watching);
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&Column::new(&chat))
            .build();

        let text = gtk::TextView::builder().buffer(&state.buffer).wrap_mode(gtk::WrapMode::WordChar).accepts_tab(false).hexpand(true).build();
        // As wide as the field, whatever it says (an offered command can be long): cut short past that.
        let placeholder = gtk::Label::builder().label(PLACEHOLDER).css_classes(["placeholder"]).xalign(0.0)
            .halign(gtk::Align::Fill).valign(gtk::Align::Start).can_target(false)
            .ellipsize(pango::EllipsizeMode::End).max_width_chars(1).hexpand(true).build();
        placeholder.set_visible(state.buffer.char_count() == 0);
        let changed = state.buffer.connect_changed(glib::clone!(#[weak] placeholder, move |buffer| placeholder.set_visible(buffer.char_count() == 0)));
        let field = gtk::Overlay::builder().child(&gtk::ScrolledWindow::builder()
            .child(&text).hscrollbar_policy(gtk::PolicyType::Never).build()).build();
        // One line high, whatever is typed: more lines scroll.
        let line_height = text.create_pango_layout(Some("Ag")).pixel_size().1;
        if let Some(scroller) = field.child().and_downcast::<gtk::ScrolledWindow>() {
            scroller.set_min_content_height(line_height);
            scroller.set_max_content_height(line_height);
        }
        field.add_overlay(&placeholder);
        let suggested = placeholder.clone();
        field.add_css_class("field");
        field.set_hexpand(true);
        let send_button = icon_button(icon::SEND, "Send");
        send_button.add_css_class("primary");
        let stop = icon_button(icon::STOP, "Stop");
        for button in [&send_button, &stop] {
            button.add_css_class("action");
        }
        stop.add_css_class("stop");
        stop.set_visible(false);
        let pause = gtk::ToggleButton::builder().child(&icon::new(icon::PAUSE)).css_classes(["icon", "action"]).tooltip_text("Pause the reply").visible(false).build();
        pause.connect_toggled(|pause| {
            let paused = pause.is_active();
            pause.set_child(Some(&icon::new(if paused { icon::PLAY } else { icon::PAUSE })));
            pause.set_tooltip_text(Some(if paused { "Carry on with the reply" } else { "Pause the reply" }));
        });
        let models = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        let fill: Rc<std::cell::Cell<(f64, theme::Rgba)>> = Rc::new(std::cell::Cell::new((0.0, theme::READY)));
        let mark = Rc::new(std::cell::Cell::new(server.auto_compact()));
        let context = gtk::Button::builder().child(&context_bar(fill.clone(), mark.clone())).css_classes(["context"])
            .valign(gtk::Align::Center).visible(false).build();
        context.update_property(&[gtk::accessible::Property::Label("Context")]);
        // Offering nothing to switch to until the models are listed (see show_choices).
        let (model_name, model_arrow) = (gtk::Label::builder().ellipsize(pango::EllipsizeMode::End).max_width_chars(theme::MODEL_NAME_CHARS).build(), gtk::Label::builder().label("▾").visible(false).build());
        let model_parts = gtk::Box::builder().spacing(theme::SPACE_XS).build();
        model_parts.append(&model_name);
        model_parts.append(&model_arrow);
        let model = gtk::Button::builder().child(&model_parts).css_classes(["meta", "model"]).tooltip_text("Harness, model and effort").sensitive(false).build();
        // Over the panel, above the model and lined up with its right edge (the panel's content edge),
        // so choosing one changes nothing in the panel's layout and nothing sticks out of it.
        let models_popup = gtk::Popover::builder().child(&models).css_classes(["models"]).position(gtk::PositionType::Top)
            .halign(gtk::Align::End).has_arrow(false).build();
        models_popup.set_parent(&model);
        let meta = gtk::Box::builder().spacing(theme::SPACE_L).build();
        meta.append(&context);
        model.set_hexpand(true);
        model.set_halign(gtk::Align::End); // on the right, with or without the context bar
        meta.append(&model);
        let actions = gtk::Box::builder().spacing(theme::SPACE_XS).build();
        for button in [send_button.upcast_ref::<gtk::Widget>(), stop.upcast_ref(), pause.upcast_ref()] {
            actions.append(button);
        }
        meta.append(&actions);
        let footer = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["footer"]).spacing(theme::SPACE_S).build();
        let attachments = gtk::Box::builder().spacing(theme::GAP).visible(false).build();
        for part in [attachments.upcast_ref::<gtk::Widget>(), field.upcast_ref(), meta.upcast_ref()] {
            footer.append(part);
        }

        let main = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
        let pinned = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["pinned"]).visible(false).build();
        let toast = Toast::new(std::time::Duration::from_secs(server.settings.toast_seconds));
        let pane = gtk::Overlay::builder().child(&scroller).vexpand(true).build();
        pane.add_overlay(toast.widget());
        // The conversation's parts kept a readable width, centred, in a wide window.
        main.append(&Column::new(&pinned));
        main.append(&pane);
        main.append(&Column::new(&footer));
        let body = gtk::Box::builder().css_classes(["body"]).vexpand(true).build();
        body.append(&rail_box);
        body.append(&sidebar);
        let views = gtk::Stack::builder().hexpand(true).vexpand(true).build();
        views.add_named(&main, Some("chat"));
        views.add_named(&settings.view, Some("settings"));
        body.append(&views);
        // The header spans the card, above the conversations as well as the conversation.
        header.add_css_class("header");
        let card = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["card"]).overflow(gtk::Overflow::Hidden).build();
        card.append(&header);
        card.append(&body);
        let handle = gtk::WindowHandle::new();

        let panel = Rc::new(Panel {
            server, card, sidebar, sections, rail, agents, settings, views, state, changed: Some(changed), tasks_mark, conversations, list_button, listing, resized: Box::new(resized), title, pop: pop_button, close: close_button.clone(), header, handle, controls, doing, doing_state, stop, pause, chat, working, working_on: RefCell::new(Vec::new()), watching, watching_on: RefCell::new(Vec::new()), activity: RefCell::default(), scroller, stick: Rc::new(std::cell::Cell::new(true)), anchor: Rc::default(), loading: Rc::default(), toast, pinned_sessions: RefCell::new(pinned_file.load().unwrap_or_default()), pinned_file, pending_deletes: RefCell::new(HashSet::new()), expanded_conversations: RefCell::new(HashSet::new()), expanded_task_runs: RefCell::new(HashSet::new()), nested_subtasks: RefCell::new(HashSet::new()), pinned, footer, placeholder: suggested, next: RefCell::default(), toggle: toggle.clone(), collapsed: Saved::new(glib::user_data_dir().join("saambha/tasks_collapsed.json")), text, attachments, context, fill, mark, shown_context: std::cell::Cell::default(), model, model_name,
            model_arrow, models, models_popup, switchable: Default::default(), worker: RefCell::default(), listed: RefCell::new(Vec::new()), shown: Rc::default(), window: Rc::default(), reading: Default::default(), current: RefCell::new(None), rendered: RefCell::new(None), refreshes: Default::default(), refreshed: Default::default(),
            seen: RefCell::new(seen_file.load().unwrap_or_default()), seen_file, tasks, tasks_listed: RefCell::new(Vec::new()),
        });
        panel.show_sidebar();
        panel.show_pictures();
        panel.list_button.connect_clicked(glib::clone!(#[weak] panel, move |_| panel.set_listed(!panel.sidebar.get_visible())));
        for (button, section) in panel.rail.iter().zip(Section::ALL) {
            button.connect_clicked(glib::clone!(#[weak] panel, move |_| {
                panel.state.section.set(section);
                panel.set_listed(true);
            }));
        }
        close_button.connect_clicked(move |_| close());
        panel.pop.connect_clicked(move |_| pop());
        logs_button.connect_clicked(move |_| logs());
        let bar = panel.context.child().and_downcast::<gtk::DrawingArea>().expect("the context bar");
        let dragged = drag_mark(&bar, panel.mark.clone(), glib::clone!(#[weak] panel, move |to| {
            panel.mark.set(to);
            panel.show_context();
        }), glib::clone!(#[weak] panel, move |to| panel.server.set_auto_compact(to)));
        panel.context.connect_clicked(glib::clone!(#[weak] panel, move |_| if !dragged.get() {
            panel.server.compact();
        }));
        panel.toggle.connect_clicked(glib::clone!(#[weak] panel, move |_| {
            let Some(name) = panel.shown.borrow().as_ref().and_then(|shown| match shown {
                Shown::Task { name, .. } => Some(name.clone()),
                Shown::Conversation { .. } => None,
            }) else { return };
            let mut collapsed = panel.collapsed.load().unwrap_or_default();
            if !collapsed.remove(&name) {
                collapsed.insert(name.clone());
            }
            panel.collapsed.save(&collapsed);
            panel.fold(&name);
        }));
        new_button.connect_clicked(glib::clone!(#[weak] panel, move |_| {
            panel.state.viewing.replace(None);
            panel.server.new_conversation();
            panel.show(None);
            panel.focus();
        }));
        panel.tasks.connect_row_activated(glib::clone!(#[weak] panel, move |_, row| {
            let task = panel.tasks_listed.borrow().get(row.index() as usize).map(|task| (task.name.clone(), task.last));
            let Some((name, last)) = task else { return };
            panel.open_task(&name, last);
        }));
        // Tasks run on their own: look for what they've said now and then.
        // The whole view, as a refresh of its own would drop one already asked for.
        glib::timeout_add_seconds_local(10, glib::clone!(#[weak] panel, #[upgrade_or] glib::ControlFlow::Break, move || {
            if panel.card.is_mapped() {
                panel.show(None);
            }
            glib::ControlFlow::Continue
        }));
        panel.conversations.connect_row_activated(glib::clone!(#[weak] panel, move |_, row| {
            let session = panel.listed.borrow().get(row.index() as usize).and_then(|item| match item {
                SidebarRow::Conversation(listed) => Some(listed.session.clone()),
                SidebarRow::Subtask(listed) => Some(listed.session.clone()),
                SidebarRow::Heading(_) => None,
            });
            if let Some(session) = session {
                panel.state.viewing.replace(None);
                panel.server.resume(&session);
                panel.show(None);
                panel.focus();
            }
        }));
        // The rows before those shown, once scrolled up to, or while what's shown doesn't fill the chat;
        // and those after, once scrolled down to, if they were let go.
        panel.scroller.connect_edge_reached(glib::clone!(#[weak] panel, move |_, edge| match edge {
            gtk::PositionType::Top => panel.show_older(),
            gtk::PositionType::Bottom => panel.show_newer(),
            _ => {}
        }));
        let adjustment = panel.scroller.vadjustment();
        adjustment.connect_changed(glib::clone!(#[weak] panel, move |adjustment| {
            if adjustment.upper() <= adjustment.page_size() {
                panel.show_older();
            }
        }));
        // As the chat grows, its end stays in view if it was, and otherwise what's in view stays.
        adjustment.connect_upper_notify(glib::clone!(#[weak] panel, move |adjustment| {
            if panel.stick.get() {
                panel.scroll_to(adjustment, end(adjustment));
            } else if let Some(from_end) = panel.anchor.take() {
                panel.scroll_to(adjustment, adjustment.upper() - from_end);
            }
        }));
        adjustment.connect_page_size_notify(glib::clone!(#[weak] panel, move |adjustment| {
            if panel.stick.get() {
                panel.scroll_to(adjustment, end(adjustment));
            }
        }));
        adjustment.connect_value_changed(glib::clone!(#[weak] panel, move |adjustment| {
            panel.stick.set(adjustment.value() >= end(adjustment) - 1.0 && !panel.window.borrow().later);
        }));
        panel.stop.connect_clicked(glib::clone!(#[weak] panel, move |_| panel.server.stop(panel.server.open_conversation().as_deref())));
        panel.pause.connect_toggled(glib::clone!(#[weak] panel, move |pause| panel.server.pause_speaking(pause.is_active())));
        panel.connect_composer(&send_button);
        panel
    }
}
