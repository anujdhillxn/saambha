use super::widgets::{clear, effort_slider, harness_segments, model_list};
use super::*;

impl Panel {
    pub(super) fn connect_composer(self: &Rc<Self>, send_button: &gtk::Button) {
        let panel = self;
        // Ctrl+V with a picture on the clipboard attaches it; otherwise the entry pastes text as usual.
        let paste = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        paste.connect_key_pressed(glib::clone!(#[weak] panel, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, modifiers| {
            if matches!(key, gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter) && !modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
                panel.send();
                return glib::Propagation::Stop;
            }
            // Tab in an empty field takes the command the last reply offered.
            if key == gtk::gdk::Key::Tab && panel.text.buffer().char_count() == 0 {
                let next = panel.next.borrow().clone();
                if !next.is_empty() {
                    panel.text.buffer().set_text(&next);
                    return glib::Propagation::Stop;
                }
            }
            let ctrl_v = modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK) && matches!(key, gtk::gdk::Key::v | gtk::gdk::Key::V);
            let clipboard = panel.text.clipboard();
            if !ctrl_v || !clipboard.formats().contains_type(gtk::gdk::Texture::static_type()) {
                return glib::Propagation::Proceed;
            }
            let panel = Rc::downgrade(&panel);
            glib::spawn_future_local(async move {
                match clipboard.read_texture_future().await {
                    Ok(Some(texture)) => {
                        if let Some(panel) = panel.upgrade() { panel.attach(&texture); }
                    }
                    Ok(None) => {}
                    Err(e) => log::warn!("Can't read the pasted picture: {e}"),
                }
            });
            glib::Propagation::Stop
        }));
        panel.text.add_controller(paste);
        send_button.connect_clicked(glib::clone!(#[weak] panel, move |_| panel.send()));
        panel.model.connect_clicked(glib::clone!(#[weak] panel, move |_| {
            if panel.worker.borrow().is_none() {
                panel.models_popup.popup();
            }
        }));
    }

    /// How full the shown context is, against the mark.
    pub(super) fn show_context(&self) {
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

    pub(super) fn show_pictures(self: &Rc<Self>) {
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
        thumbnail.set_size_request(48, 48);
        thumbnail.set_content_fit(gtk::ContentFit::Cover);
        let remove = gtk::Button::builder().label("×").tooltip_text("Remove").valign(gtk::Align::Start).build();
        let chip = gtk::Box::builder().spacing(2).build();
        chip.append(&thumbnail);
        chip.append(&remove);
        remove.connect_clicked(glib::clone!(#[weak(rename_to = panel)] self, #[weak] chip, #[strong] path, move |_| {
            panel.state.attached.borrow_mut().retain(|p| *p != path);
            panel.attachments.remove(&chip);
            panel.attachments.set_visible(!panel.state.attached.borrow().is_empty());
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
        let text = with_pictures(&typed, &pictures);
        let conversation = self.current.borrow().clone();
        let (panel, server) = (Rc::downgrade(self), self.server.clone());
        self.scroll_to_end();
        glib::spawn_future_local(async move {
            server.send_command(conversation.as_deref(), &text, crate::services::Source::Typed).await;
            if let Some(panel) = panel.upgrade() { panel.show(None); }
        });
    }

    /// Lists the current harness's models again and offers them, keeping the keyboard where it is.
    pub(super) fn refresh_choices(self: &Rc<Self>) {
        let (panel, server) = (Rc::downgrade(self), self.server.clone());
        glib::spawn_future_local(async move {
            let harness = server.harness().0;
            let models = server.models().await;
            let Some(panel) = panel.upgrade() else { return };
            if panel.server.harness().0 == harness {
                panel.show_choices(models);
            }
        });
    }

    /// Names the harness, model and effort the next command runs with on the button, which offers
    /// them to switch unless an agent's task is shown: that runs as its AGENT.md says.
    pub(super) fn show_running(&self) {
        let ((harness, _), model, (effort, _)) = (self.server.harness(), self.server.model(), self.server.effort());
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
        let ((harness, harnesses), model, (effort, efforts)) = (self.server.harness(), self.server.model(), self.server.effort());
        self.switchable.set(harnesses.len() > 1 || !models.is_empty() || efforts.len() > 1);
        self.show_running();
        clear(&self.models);
        let heading = |text: &str| gtk::Label::builder().label(text).css_classes(["heading"]).halign(gtk::Align::Center).build();
        self.models.append(&heading("Harness"));
        let segments = harness_segments(&harnesses, &harness, glib::clone!(#[weak(rename_to = panel)] self, move |name| {
            panel.server.switch_harness(name);
            panel.refresh_choices();
        }));
        self.models.append(&segments);
        self.models.append(&heading("Model"));
        let list = model_list(models, &model, glib::clone!(#[weak(rename_to = panel)] self, move |name| {
            let model = name.to_string();
            let (panel, server) = (Rc::downgrade(&panel), panel.server.clone());
            glib::spawn_future_local(async move {
                server.switch_model(&model).await;
                let Some(panel) = panel.upgrade() else { return };
                if panel.server.model() == model {
                    panel.show_running();
                } else {
                    panel.refresh_choices();
                }
            });
        }));
        let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(true).propagate_natural_height(true)
            .max_content_width(theme::CONVERSATION_WIDTH).max_content_height(theme::MODEL_LIST_HEIGHT).child(&list).build();
        self.models.append(&scroll);
        if efforts.len() > 1 {
            self.models.append(&heading("Effort"));
            // Keep the slider in place while dragging. Only the button's label follows.
            let slider = effort_slider(efforts, &effort, glib::clone!(#[weak(rename_to = panel)] self, move |picked| {
                if picked != panel.server.effort().0 {
                    panel.server.switch_effort(picked);
                    panel.show_running();
                }
            }));
            self.models.append(&slider);
        }
    }
}

/// A command and the pictures pasted into it, which the agent reads from their files.
fn with_pictures(typed: &str, pictures: &[std::path::PathBuf]) -> String {
    if pictures.is_empty() {
        return typed.to_string();
    }
    let files: Vec<String> = pictures.iter().map(|p| p.display().to_string()).collect();
    format!("{typed}\n\n[Pasted pictures, read them to see them: {}]", files.join(", ")).trim().to_string()
}
