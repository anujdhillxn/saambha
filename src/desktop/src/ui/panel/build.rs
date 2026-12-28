use crate::ui::column::Column;
use super::finder::Finder;
use super::widgets::{bar, icon_button};
use super::*;

impl Panel {
    /// The card, its sidebar open or not as kept in [listing]; [close] puts it away, [pop] moves it
    /// into its window or back, [logs] opens the detailed logs, and [resized] is told when its size changes.
    pub fn new(server: Server, state: Rc<PanelState>, listing: Saved<bool>, close: impl Fn() + 'static, pop: impl Fn() + 'static,
               logs: impl Fn() + 'static, resized: impl Fn() + 'static) -> Rc<Self> {
        let sidebar = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["sidebar"]).width_request(theme::SIDEBAR_WIDTH)
            .hexpand(false) // its width, however its rows expand: opening it mustn't narrow the conversation
            .visible(listing.load().unwrap_or(true)).build();
        let new_button = icon_button(icon::NEW, "New conversation");
        let sections = gtk::Stack::builder().vexpand(true).build();
        let (list, settings) = SettingsSection::widgets(server.clone(), state.clone());
        let place = || gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        let conversations = place();
        let tasks = place();
        let artifacts = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
        let finder = Finder::new();
        new_button.update_property(&[gtk::accessible::Property::Label("New conversation")]);
        let found = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        found.append(&finder.entry);
        found.append(&conversations);
        for (section, content, buttons) in [
            (Section::Conversations, found.upcast::<gtk::Widget>(), vec![finder.search.clone(), finder.show.clone(), new_button.clone()]),
            (Section::Tasks, tasks.clone().upcast(), vec![]), (Section::Artifacts, artifacts.clone().upcast(), vec![]),
            (Section::Settings, list.upcast(), vec![]),
        ] {
            let page = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
            let title = gtk::Label::builder().label(section.name()).css_classes(["sidebar-title"]).xalign(0.0).hexpand(true).build();
            page.append(&bar(&std::iter::once(title.upcast()).chain(buttons.into_iter().map(|button| button.upcast())).collect::<Vec<_>>()));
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
        let tasks_button = tasks_button.clone();
        let rail_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["rail"]).spacing(theme::RAIL_GAP)
            .width_request(theme::RAIL_WIDTH).hexpand(false).build();
        for button in &rail {
            if button == settings_button {
                rail_box.append(&logs_button);
            }
            rail_box.append(button);
        }

        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();

        let main = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
        let pinned = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["pinned"]).visible(false).build();
        let toast = Toast::new(std::time::Duration::from_secs(server.settings.toast_seconds));
        let pane = gtk::Overlay::builder().child(&scroller).vexpand(true).overflow(gtk::Overflow::Hidden).build();
        // The conversation's parts kept a readable width, centred, in a wide window.
        main.append(&Column::new(&pinned));
        main.append(&pane);
        let body = gtk::Box::builder().css_classes(["body"]).vexpand(true).build();
        body.append(&rail_box);
        body.append(&sidebar);
        let views = gtk::Stack::builder().hexpand(true).vexpand(true).build();
        let artifact_pane = gtk::Overlay::builder().hexpand(true).visible(false).build();
        let side = gtk::Overlay::builder().hexpand(true).build();
        side.add_overlay(&main);
        side.set_measure_overlay(&main, true);
        let split = gtk::Box::default();
        split.append(&artifact_pane);
        split.append(&side);
        views.add_named(&split, Some("chat"));
        views.add_named(&settings, Some("settings"));
        body.append(&views);
        // The header spans the card, above the conversations as well as the conversation.
        let card = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["card"]).overflow(gtk::Overflow::Hidden).build();
        card.append(&body);

        let side_chat = listing.sibling("artifact_chat.json");
        let panel = Rc::new_cyclic(|panel: &std::rc::Weak<Self>| Panel {
            message_bar: MessageBar::new(&pane,
                glib::clone!(#[strong] panel, move |widget| panel.upgrade()?.content()?.message_at(widget)),
                glib::clone!(#[strong] panel, move |message| panel.upgrade().and_then(|panel| panel.content()).map(|chat| chat.text(message)).unwrap_or_default()),
                glib::clone!(#[strong] panel, move |act, message| if let Some(panel) = panel.upgrade() { panel.act_on(act, message); })),
            header: Mounted::new(|root| card.prepend(root), header::Header {
                close: Box::new(close), pop: Box::new(pop),
                sidebar: Box::new(glib::clone!(#[strong] panel, move || if let Some(panel) = panel.upgrade() {
                    panel.set_listed(!panel.sidebar.get_visible());
                })),
                details: Box::new(glib::clone!(#[strong] panel, move || if let Some(panel) = panel.upgrade() { panel.toggle_details(); })),
                pick: Box::new(glib::clone!(#[strong] panel, move |version| if let Some(panel) = panel.upgrade() { panel.pick_version(version); })),
                restore: Box::new(glib::clone!(#[strong] panel, move || if let Some(panel) = panel.upgrade() { panel.restore_version(); })),
                chatting: side_chat.load().unwrap_or(true),
                chat: Box::new(glib::clone!(#[strong] panel, move |open| if let Some(panel) = panel.upgrade() { panel.set_side_chat(open); })),
            }),
            composer: Mounted::new(|root| main.append(&Column::new(root)), composer::Footer {
                server: server.clone(), state: state.clone(),
                sent: Box::new(glib::clone!(#[strong] panel, move || if let Some(panel) = panel.upgrade() { panel.scroll_to_end(); })),
                refresh: Box::new(glib::clone!(#[strong] panel, move || if let Some(panel) = panel.upgrade() { panel.show(None); })),
                unready: Box::new(glib::clone!(#[strong] panel, move |why| if let Some(panel) = panel.upgrade() { panel.show_unready(why); })),
            }),
            conversations: Mounted::new(|root| conversations.append(root), conversations::ConversationList {
                server: server.clone(), finder, pins: listing.sibling("pinned.json"),
                opened: Box::new(glib::clone!(#[strong] panel, move || if let Some(panel) = panel.upgrade() {
                    panel.state.viewing.replace(None);
                    panel.close_artifact();
                    panel.show(None);
                    panel.focus();
                })),
                delete: Box::new(glib::clone!(#[strong] panel, move |session, title| if let Some(panel) = panel.upgrade() {
                    panel.delete_conversation(session, title);
                })),
                open_in_artifact: Box::new(glib::clone!(#[strong] panel, move |session, slug| if let Some(panel) = panel.upgrade() {
                    panel.open_in_artifact(&session, &slug);
                })),
            }),
            tasks: Mounted::new(|root| tasks.append(root), task_list::TaskList {
                server: server.clone(), button: tasks_button, mark: tasks_mark,
                open: Box::new(glib::clone!(#[strong] panel, move |name| if let Some(panel) = panel.upgrade() { panel.open_task(name); })),
            }),
            artifacts: Mounted::new(|root| artifacts.set_child(Some(root)), artifact_list::ArtifactList {
                server: server.clone(),
                open: Box::new(glib::clone!(#[strong] panel, move |slug| if let Some(panel) = panel.upgrade() { panel.open_artifact(slug, None); })),
                delete: Box::new(glib::clone!(#[strong] panel, move |artifact| if let Some(panel) = panel.upgrade() { panel.delete_artifact(artifact); })),
            }),
            switcher: Mounted::new(|root| main.prepend(root), side_chat::SideChatBar {
                pick: Box::new(glib::clone!(#[strong] panel, move |session| if let Some(panel) = panel.upgrade() { panel.pick_chat(session); })),
                new: Box::new(glib::clone!(#[strong] panel, move || if let Some(panel) = panel.upgrade() { panel.new_chat(); })),
            }),
            artifact: RefCell::default(), artifact_pane, side, main: main.clone(), side_chat, open: Rc::new(std::cell::Cell::new(true)), pane,
            server, card, sidebar, sections, rail, views, state, listing, resized: Box::new(resized), content: Place::new(&scroller), activity: RefCell::default(), scroller, toast, expanded_task_runs: RefCell::default(), runs_page: Default::default(), run_subtask_pages: RefCell::default(), pinned, collapsed: Saved::new(glib::user_data_dir().join("saambha/tasks_collapsed.json")), shown: RefCell::default(), rendered: RefCell::new(None), refreshes: Default::default(), refreshed: Default::default(),
        });
        panel.pane.add_overlay(panel.toast.widget());
        let adjustment = panel.scroller.vadjustment();
        adjustment.connect_value_changed(glib::clone!(#[weak] panel, move |_| panel.message_bar.settle()));
        adjustment.connect_changed(glib::clone!(#[weak] panel, move |_| panel.message_bar.settle()));
        panel.show_sidebar();
        for (button, section) in panel.rail.iter().zip(Section::ALL) {
            button.connect_clicked(glib::clone!(#[weak] panel, move |_| panel.open_section(section)));
        }
        logs_button.connect_clicked(move |_| logs());
        new_button.connect_clicked(glib::clone!(#[weak] panel, move |_| {
            panel.state.viewing.replace(None);
            panel.server.services.new_conversation();
            panel.show(None);
            panel.focus();
        }));
        // Tasks run on their own: look for what they've said now and then.
        // The whole view, as a refresh of its own would drop one already asked for.
        glib::timeout_add_seconds_local(10, glib::clone!(#[weak] panel, #[upgrade_or] glib::ControlFlow::Break, move || {
            if panel.card.is_mapped() {
                panel.show(None);
            }
            glib::ControlFlow::Continue
        }));
        panel
    }
}
