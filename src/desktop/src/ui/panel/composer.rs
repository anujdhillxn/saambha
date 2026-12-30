use gtk::pango;
use crate::agent::preferences::Picks;
use crate::agents::team::Worker;
use super::tasks::running;
use super::widgets::{clear, context_bar, drag_mark, effort_slider, harness_segments, icon_button, model_list};
use super::*;

const PLACEHOLDER: &str = "Type a command";

/// Inputs and panel callbacks for mounting the command composer.
pub(super) struct Footer {
    pub server: Server,
    pub state: Rc<PanelState>,
    pub sent: Box<dyn Fn()>,
    pub refresh: Box<dyn Fn()>,
    /// Told what a harness that couldn't run a command lacks.
    pub unready: Box<dyn Fn(&str)>,
}

/// The panel’s handle for focusing the input and updating it as the conversation changes.
pub(super) struct Composer {
    server: Server,
    state: Rc<PanelState>,
    sent: Box<dyn Fn()>,
    refresh: Box<dyn Fn()>,
    unready: Box<dyn Fn(&str)>,
    stop: gtk::Button,
    /// Pauses the reply being spoken, and carries it on.
    pause: gtk::ToggleButton,
    /// The command composer at the bottom, hidden while viewing a task's run list.
    footer: gtk::Box,
    /// What's typed: Enter sends it, Shift+Enter starts a new line.
    text: gtk::TextView,
    /// Shown in [text] while it's empty: the command the last reply offered (Tab takes it), else a hint.
    placeholder: gtk::Label,
    /// The command the last reply offered, if it did.
    next: RefCell<String>,
    attachments: gtk::Box,
    /// How full the model's context is: clicked, it compacts the conversation; its mark is dragged to
    /// set where conversations are compacted.
    context: gtk::Button,
    /// What the bar draws: the share used, and its colour.
    fill: Rc<std::cell::Cell<(f64, theme::Rgba)>>,
    /// Where on the bar its mark is: the share of the context past which conversations are compacted.
    mark: Rc<std::cell::Cell<f64>>,
    /// Whether the mark is being dragged, so it stays where it's dragged to.
    dragged: Rc<std::cell::Cell<bool>>,
    /// The context the bar shows, if any.
    shown_context: std::cell::Cell<Option<crate::agent::Context>>,
    model: gtk::Button,
    model_name: gtk::Label,
    model_arrow: gtk::Label,
    models: gtk::Box,
    models_popup: gtk::Popover,
    /// Whether main Saambha has harnesses, models or efforts to switch between.
    switchable: std::cell::Cell<bool>,
    /// Who works on the conversation shown, if it's an agent's task.
    worker: RefCell<Option<Worker>>,
    /// The conversation the chat shows (None: New conversation), which what's typed goes to.
    current: RefCell<Option<String>>,
}

impl Component<Rc<Composer>> for Footer {
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, Rc<Composer>) {
        let Self { server, state, sent, refresh, unready } = self;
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
        scope.listen(&state.buffer, changed);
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
        let mark: Rc<std::cell::Cell<f64>> = Rc::default();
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

        scope.defer(glib::clone!(#[strong] models_popup, move || models_popup.unparent()));
        let composer = Rc::new(Composer {
            server, state, sent, refresh, unready, footer, stop, pause, text, placeholder, next: RefCell::default(), attachments,
            context, fill, mark, dragged: Rc::default(), shown_context: Default::default(), model, model_name, model_arrow,
            models, models_popup, switchable: Default::default(), worker: RefCell::default(), current: RefCell::default(),
        });
        composer.show_pictures();
        let bar = composer.context.child().and_downcast::<gtk::DrawingArea>().expect("the context bar");
        drag_mark(&bar, composer.mark.clone(), composer.dragged.clone(), glib::clone!(#[weak] composer, move |to| {
            composer.mark.set(to);
            composer.show_context();
        }), glib::clone!(#[weak] composer, move |to| composer.server.set_auto_compact(&composer.picks().pair(), to)));
        composer.context.connect_clicked(glib::clone!(#[weak] composer, move |_| if !composer.dragged.get() && let Some(conversation) = composer.current() {
            composer.server.compact(conversation);
        }));
        composer.stop.connect_clicked(glib::clone!(#[weak] composer, move |_| composer.server.stop(composer.current().as_deref())));
        composer.pause.connect_toggled(glib::clone!(#[weak] composer, move |pause| composer.server.pause_speech(pause.is_active())));
        // Ctrl+V with a picture on the clipboard attaches it; otherwise the entry pastes text as usual.
        let paste = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        paste.connect_key_pressed(glib::clone!(#[weak] composer, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, modifiers| {
            if matches!(key, gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter) && !modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
                composer.send();
                return glib::Propagation::Stop;
            }
            // Tab in an empty field takes the command the last reply offered.
            if key == gtk::gdk::Key::Tab && composer.text.buffer().char_count() == 0 {
                let next = composer.next.borrow().clone();
                if !next.is_empty() {
                    composer.text.buffer().set_text(&next);
                    return glib::Propagation::Stop;
                }
            }
            let ctrl_v = modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK) && matches!(key, gtk::gdk::Key::v | gtk::gdk::Key::V);
            let clipboard = composer.text.clipboard();
            if !ctrl_v || !clipboard.formats().contains_type(gtk::gdk::Texture::static_type()) {
                return glib::Propagation::Proceed;
            }
            let composer = Rc::downgrade(&composer);
            glib::spawn_future_local(async move {
                match clipboard.read_texture_future().await {
                    Ok(Some(texture)) => {
                        if let Some(composer) = composer.upgrade() { composer.attach(&texture); }
                    }
                    Ok(None) => {}
                    Err(e) => log::warn!("Can't read the pasted picture: {e}"),
                }
            });
            glib::Propagation::Stop
        }));
        composer.text.add_controller(paste);
        send_button.connect_clicked(glib::clone!(#[weak] composer, move |_| composer.send()));
        composer.model.connect_clicked(glib::clone!(#[weak] composer, move |_| {
            if composer.worker.borrow().is_none() {
                composer.models_popup.popup();
            }
        }));
        (composer.footer.clone().upcast(), composer)
    }
}

impl Composer {
    pub(super) fn current(&self) -> Option<String> { self.current.borrow().clone() }

    /// What the conversation shown runs with, or the one its next message starts.
    fn picks(&self) -> Picks { self.server.picks(self.current().as_deref()) }

    pub(super) fn focus(&self) { self.text.grab_focus(); }

    pub(super) fn offer(&self, next: String) {
        self.placeholder.set_label(if next.is_empty() { PLACEHOLDER } else { &next });
        self.next.replace(next);
    }

    pub(super) fn activity(&self, speaking: bool, working: bool) {
        self.stop.set_visible(speaking || working);
        if !speaking {
            self.pause.set_active(false);
        }
        self.pause.set_visible(speaking);
    }

    pub(super) fn update(&self, visible: bool, context: Option<crate::agent::Context>, worker: Option<Worker>) {
        let footer_was_visible = self.footer.get_visible();
        self.footer.set_visible(visible);
        if !footer_was_visible && visible {
            self.text.grab_focus();
        }
        self.shown_context.set(context);
        self.show_context();
        self.worker.replace(worker);
        self.show_running();
    }

    /// How full the shown context is, against the mark, which is where the shown conversation's model has it.
    fn show_context(&self) {
        if !self.dragged.get() {
            self.mark.set(self.server.auto_compact(&self.picks().pair()));
        }
        let context = self.shown_context.get();
        if let Some(context) = context {
            let fill = chat::fill(context, self.mark.get());
            let color = match fill.level {
                "roomy" => theme::READY,
                "filling" => theme::WORKING,
                _ => theme::STOP,
            };
            self.fill.set((fill.share, color));
            self.context.set_tooltip_text(Some(&fill.tip));
            if let Some(bar) = self.context.child() {
                bar.queue_draw();
            }
        }
        self.context.set_visible(context.is_some());
    }

    /// The chat shows [current] (None: *New conversation*): the input shows its unsent text and pictures,
    /// keeping those of the one shown until now.
    pub(super) fn shows(self: &Rc<Self>, current: Option<String>) {
        self.current.replace(current.clone());
        let Some(draft) = self.state.drafts.borrow_mut().switch(current.as_deref(), self.input()) else { return };
        self.set_input(draft);
    }

    fn input(&self) -> drafts::Draft {
        let buffer = self.text.buffer();
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string();
        drafts::Draft { text, pictures: self.state.attached.borrow().clone() }
    }

    fn set_input(self: &Rc<Self>, draft: drafts::Draft) {
        self.text.buffer().set_text(&draft.text);
        self.state.attached.replace(draft.pictures);
        self.show_pictures();
    }

    /// Puts [message] back to be changed, before what's typed and pasted already.
    pub(super) fn edit(self: &Rc<Self>, message: drafts::Draft) {
        let at = message.text.chars().count() as i32;
        self.set_input(message.then(self.input()));
        self.text.buffer().place_cursor(&self.text.buffer().iter_at_offset(at));
        self.show_cursor();
    }

    /// Adds [text] after what's typed already.
    pub(super) fn use_again(self: &Rc<Self>, text: &str) {
        self.set_input(self.input().then(drafts::Draft { text: text.into(), pictures: Vec::new() }));
        self.show_cursor();
    }

    /// Puts the keyboard where the cursor is, in view.
    fn show_cursor(&self) {
        self.text.grab_focus();
        self.text.scroll_mark_onscreen(&self.text.buffer().get_insert());
    }

    fn show_pictures(self: &Rc<Self>) {
        clear(&self.attachments);
        let pictures = self.state.attached.borrow();
        self.attachments.set_visible(!pictures.is_empty());
        for path in pictures.iter() {
            self.add_picture(path.clone());
        }
    }

    /// Keeps a pasted picture in a file, to send with the command, and shows it above the entry.
    fn attach(self: &Rc<Self>, texture: &gtk::gdk::Texture) {
        let dir = glib::user_data_dir().join("saambha/attachments");
        let path = dir.join(format!("{}.png", glib::real_time()));
        if let Err(e) = std::fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|()| texture.save_to_png(&path).map_err(|e| e.to_string())) {
            log::error!("Can't keep the pasted picture: {e}");
            return;
        }
        self.state.attached.borrow_mut().push(path);
        self.show_pictures();
        self.text.grab_focus();
    }

    /// Shows the picture in [path] above the entry, to send with the command.
    fn add_picture(self: &Rc<Self>, path: std::path::PathBuf) {
        let thumbnail = gtk::Picture::for_filename(&path);
        thumbnail.set_size_request(theme::ATTACHMENT_SIZE, theme::ATTACHMENT_SIZE);
        thumbnail.set_content_fit(gtk::ContentFit::Cover);
        let remove = gtk::Button::builder().label("×").tooltip_text("Remove").valign(gtk::Align::Start).build();
        let chip = gtk::Box::builder().spacing(theme::SPACE_XXS).build();
        chip.append(&thumbnail);
        chip.append(&remove);
        remove.connect_clicked(glib::clone!(#[weak(rename_to = composer)] self, #[weak] chip, #[strong] path, move |_| {
            composer.state.attached.borrow_mut().retain(|p| *p != path);
            composer.attachments.remove(&chip);
            composer.attachments.set_visible(!composer.state.attached.borrow().is_empty());
        }));
        self.attachments.append(&chip);
    }

    /// Runs what's typed, with any pictures pasted, as a command: it shows with the history, kept as it's
    /// sent, and so does the reply.
    fn send(self: &Rc<Self>) {
        let buffer = self.text.buffer();
        let typed = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).trim().to_string();
        let pictures = std::mem::take(&mut *self.state.attached.borrow_mut());
        if typed.is_empty() && pictures.is_empty() {
            return;
        }
        buffer.set_text("");
        clear(&self.attachments);
        self.attachments.set_visible(false);
        let text = drafts::Draft { text: typed, pictures }.message();
        let conversation = self.current();
        let beside = self.state.beside(conversation.as_deref());
        let (composer, server) = (Rc::downgrade(self), self.server.clone());
        // An agent's harness is its AGENT.md's, not one picked here.
        let harness = self.worker.borrow().is_none().then(|| self.picks().harness);
        (self.sent)();
        glib::spawn_future_local(async move {
            let ran = server.send_command(beside, conversation.as_deref(), &text, crate::services::Source::Typed).await;
            if let Some(composer) = composer.upgrade() { (composer.refresh)(); }
            if !ran && let Some(harness) = harness && let Some(why) = server.unready(&harness).await && let Some(composer) = composer.upgrade() {
                (composer.unready)(&why);
            }
        });
    }

    /// Lists the current harness's models again and offers them, keeping the keyboard where it is.
    pub(super) fn refresh_choices(self: &Rc<Self>) {
        let (composer, server, conversation, harness) = (Rc::downgrade(self), self.server.clone(), self.current(), self.picks().harness);
        glib::spawn_future_local(async move {
            let models = server.models(conversation).await;
            let Some(composer) = composer.upgrade() else { return };
            if composer.picks().harness == harness {
                composer.show_choices(models);
            }
        });
    }

    /// Names the harness, model and effort the next command runs with on the button, which offers
    /// them to switch unless an agent's task is shown: that runs as its AGENT.md says.
    fn show_running(&self) {
        let Picks { harness, model, effort } = self.picks();
        let (label, tip) = running(self.worker.borrow().as_ref(), &harness, &model, &effort);
        self.model_name.set_label(&label);
        self.model.set_tooltip_text(Some(&tip));
        let switchable = self.switchable.get() && self.worker.borrow().is_none();
        self.model_arrow.set_visible(switchable);
        self.model.set_sensitive(switchable);
        if !switchable {
            self.models_popup.popdown();
        }
    }

    /// Offers the harnesses and [models] (the current harness's) to switch to, and a slider for its
    /// efforts, each under its heading; with nothing to switch, the harness and model are only named.
    /// The popup stays open on a switch, so several can be made in a row.
    fn show_choices(self: &Rc<Self>, models: Vec<String>) {
        let Picks { harness, model, effort } = self.picks();
        let offered = self.server.harnesses();
        let efforts = offered.iter().find(|its| its.name == harness).map(|its| its.efforts.clone()).unwrap_or_default();
        let harnesses: Vec<String> = offered.into_iter().filter(|harness| harness.offered).map(|harness| harness.name).collect();
        self.switchable.set(harnesses.len() > 1 || !models.is_empty() || efforts.len() > 1);
        self.show_running();
        clear(&self.models);
        let heading = |text: &str| gtk::Label::builder().label(text).css_classes(["heading"]).halign(gtk::Align::Center).build();
        self.models.append(&heading("Harness"));
        let segments = harness_segments(&harnesses, &harness, glib::clone!(#[weak(rename_to = composer)] self, move |name| {
            composer.server.switch_harness(name, composer.current().as_deref());
            composer.refresh_choices();
            (composer.refresh)(); // the context is the new model's
        }));
        self.models.append(&segments);
        self.models.append(&heading("Model"));
        let list = model_list(models, &model, glib::clone!(#[weak(rename_to = composer)] self, move |name| {
            let model = name.to_string();
            let (before, hidden) = (composer.picks(), composer.server.properties(&composer.picks().pair()).hidden);
            let (composer, server, conversation) = (Rc::downgrade(&composer), composer.server.clone(), composer.current());
            glib::spawn_future_local(async move {
                server.switch_model(&model, conversation).await;
                let Some(composer) = composer.upgrade() else { return };
                // The one switched from may be hidden from the list, and the new one start at another effort.
                if !hidden && composer.picks() == (Picks { model, ..before }) {
                    composer.show_running();
                } else {
                    composer.refresh_choices();
                }
                (composer.refresh)();
            });
        }));
        let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(true).propagate_natural_height(true)
            .max_content_width(theme::CONVERSATION_WIDTH).max_content_height(theme::MODEL_LIST_HEIGHT).child(&list).build();
        self.models.append(&scroll);
        if efforts.len() > 1 {
            self.models.append(&heading("Effort"));
            // Keep the slider in place while dragging. Only the button's label follows.
            let slider = effort_slider(efforts, &effort, glib::clone!(#[weak(rename_to = composer)] self, move |picked| {
                if picked != composer.picks().effort {
                    composer.server.switch_effort(picked, composer.current().as_deref());
                    composer.show_running();
                }
            }));
            self.models.append(&slider);
        }
    }
}
