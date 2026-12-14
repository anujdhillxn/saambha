use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use super::{Picks, Wizard, column, label, probe, row, theme};

impl Wizard {
    pub(super) fn ai(self: &Rc<Self>) {
        self.body.append(&label(&format!("Select one or more. Each test sends “{}”", probe::PROMPT)));
        for (name, title, description) in [
            ("codex", "Codex CLI", "OpenAI account · prompts sent to OpenAI · usage may be billed"),
            ("claude", "Claude Code", "Anthropic account · prompts sent to Anthropic · usage may be billed"),
            ("agy", "Antigravity CLI", "Google account · prompts sent to Google · usage limits apply"),
            ("builtin", "Local model (Ollama)", "Uses your configured Ollama server · no hosted account required"),
        ] {
            let check = gtk::CheckButton::with_label(title);
            check.add_css_class("heading");
            let item = column();
            item.set_spacing(theme::SPACE_XS);
            item.append(&check);
            let hint = label(description);
            hint.add_css_class("dim-label");
            item.append(&hint);
            let details = column();
            item.append(&details);
            self.body.append(&item);
            self.body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            check.set_active(self.draft.borrow().selected.iter().any(|p| p.harness == name));
            let Some(agent) = self.server.services.harnesses.get(name).filter(|_| probe::installed(&self.server.settings, name)) else {
                check.set_sensitive(check.is_active());
                check.connect_toggled(glib::clone!(#[weak(rename_to = wizard)] self, move |check| {
                    check.set_sensitive(false);
                    let mut draft = wizard.draft.borrow_mut();
                    draft.selected.retain(|p| p.harness != name);
                    draft.update(name);
                    drop(draft);
                    wizard.refresh();
                }));
                item.append(&label("CLI not found. Install it and restart Saambha."));
                continue;
            };
            let initial = Picks { harness: name.into(), model: agent.model.clone(), effort: agent.efforts[0].into() };
            check.connect_toggled(glib::clone!(#[weak(rename_to = wizard)] self, #[weak] details, move |check| {
                {
                    let mut d = wizard.draft.borrow_mut();
                    d.selected.retain(|p| p.harness != name);
                    if check.is_active() { d.selected.push(initial.clone()); }
                    d.update(name);
                }
                while let Some(child) = details.first_child() { details.remove(&child); }
                if check.is_active() { wizard.options(name, &details); }
                wizard.refresh();
            }));
            if check.is_active() { self.options(name, &details); }
        }
        self.refresh();
    }

    fn refresh(&self) {
        let draft = self.draft.borrow();
        self.next.set_sensitive(draft.validated().is_some());
        self.error.set_text(if draft.ready(&draft.default).is_none() { "Test at least one connection to continue." }
            else if draft.validated().is_none() { "Test the remaining selections or choose Set up later." } else { "" });
        for (name, button) in self.defaults.borrow().iter() {
            if let Some(button) = button.upgrade() {
                button.set_sensitive(draft.ready(name).is_some());
                button.set_label(if draft.default == *name && draft.ready(name).is_some() { "Default ✓" } else { "Make default" });
            }
        }
    }

    fn options(self: &Rc<Self>, name: &'static str, details: &gtk::Box) {
        let status = label("Loading models…");
        let fields = row();
        let actions = row();
        let test = gtk::Button::with_label("Test connection");
        let later = gtk::Button::with_label("Set up later");
        let default = gtk::Button::with_label("Make default");
        self.defaults.borrow_mut().insert(name, default.downgrade());
        let login = gtk::Button::with_label("Sign in");
        login.set_visible(name != "builtin");
        actions.append(&login);
        actions.set_sensitive(false);
        test.set_sensitive(false);
        actions.append(&test);
        actions.append(&later);
        actions.append(&default);
        details.append(&fields);
        details.append(&actions);
        details.append(&status);
        default.connect_clicked(glib::clone!(#[weak(rename_to = wizard)] self, move |_| {
            wizard.draft.borrow_mut().default = name.into();
            wizard.refresh();
        }));
        later.connect_clicked(glib::clone!(#[weak(rename_to = wizard)] self, #[weak] status, move |_| {
            let mut d = wizard.draft.borrow_mut();
            d.ready.retain(|p| p.harness != name);
            d.update(name);
            d.deferred.push(name.into());
            drop(d);
            status.set_text("Deferred · return in Settings → Manage AI");
            wizard.refresh();
        }));
        let services = self.server.services.clone();
        let task = self.server.runtime.spawn(async move {
            let agent = services.harnesses.get(name).expect("installed harness");
            (services.harnesses.models_of(agent).await, agent.efforts)
        });
        self.running.borrow_mut().push(task.abort_handle());
        let weak = Rc::downgrade(self);
        let container = details.downgrade();
        glib::spawn_future_local(async move {
            let Ok((mut models, efforts)) = task.await else { return };
            let (Some(wizard), Some(_details)) = (weak.upgrade(), container.upgrade()) else { return };
            let Some(p) = wizard.pick(name) else { return };
            if models.is_empty() { models.push(p.model.clone()); }
            let model = picker("Model", &models.iter().map(String::as_str).collect::<Vec<_>>(), &p.model);
            model.set_hexpand(true);
            let effort = picker("Effort", efforts, &p.effort);
            fields.append(&model);
            fields.append(&effort);
            let current = Picks { harness: name.into(), model: value(&model), effort: value(&effort) };
            if current != p { wizard.change(current); }
            status.set_text(if wizard.draft.borrow().ready(name).is_some() { "Ready" }
                else if wizard.draft.borrow().deferred.contains(&name.to_string()) { "Deferred" }
                else { "Not tested" });
            for picker in [&model, &effort] {
                picker.connect_selected_notify(glib::clone!(#[weak] wizard, #[weak] model, #[weak] effort, #[weak] status, move |_| {
                    wizard.change(Picks { harness: name.into(), model: value(&model), effort: value(&effort) });
                    status.set_text("Not tested");
                }));
            }
            actions.set_sensitive(true);
            test.set_sensitive(true);
            for (button, sign_in) in [(&test, false), (&login, true)] {
                button.connect_clicked(glib::clone!(#[weak] wizard, #[weak] status, #[weak] fields, #[weak] actions, move |button| {
                    let Some(p) = wizard.pick(name) else { return };
                    {
                        let mut d = wizard.draft.borrow_mut();
                        d.ready.retain(|old| old.harness != name);
                        d.deferred.retain(|n| n != name);
                    }
                    wizard.refresh();
                    status.set_text(if sign_in { "Complete sign-in in your browser…" } else { "Testing…" });
                    fields.set_sensitive(false);
                    actions.set_sensitive(false);
                    let s = wizard.server.settings.clone();
                    let job = wizard.server.runtime.spawn(async move {
                        if sign_in { probe::sign_in(&s, name).await } else { probe::check(&s, &p).await }
                    });
                    wizard.running.borrow_mut().push(job.abort_handle());
                    let weak = Rc::downgrade(&wizard);
                    let target = button.downgrade();
                    let parent = actions.parent().expect("options").downgrade();
                    glib::spawn_future_local(async move {
                        let Ok(result) = job.await else { return };
                        let (Some(wizard), Some(button), Some(parent)) = (weak.upgrade(), target.upgrade(), parent.upgrade()) else { return };
                        if actions.parent().as_ref() != Some(&parent) { return; }
                        fields.set_sensitive(true);
                        actions.set_sensitive(true);
                        match result {
                            Ok(()) if sign_in => {
                                status.set_text("Signed in. Test the connection to continue.");
                            }
                            Ok(()) => {
                                if let Some(p) = wizard.pick(name) {
                                    wizard.draft.borrow_mut().ready.push(p);
                                }
                                status.set_text("Ready");
                            }
                            Err(why) => {
                                status.set_text(&why);
                                if !sign_in { button.set_label("Retry"); }
                            }
                        }
                        wizard.draft.borrow_mut().update(name);
                        wizard.refresh();
                    });
                }));
            }
        });
    }

    fn pick(&self, name: &str) -> Option<Picks> {
        self.draft.borrow().selected.iter().find(|p| p.harness == name).cloned()
    }

    fn change(&self, p: Picks) {
        let mut d = self.draft.borrow_mut();
        if let Some(old) = d.selected.iter_mut().find(|old| old.harness == p.harness) {
            old.clone_from(&p);
            d.update(&p.harness);
        }
        drop(d);
        self.refresh();
    }
}

fn picker(name: &str, choices: &[&str], current: &str) -> gtk::DropDown {
    let picker = gtk::DropDown::from_strings(choices);
    picker.set_selected(choices.iter().position(|c| *c == current).unwrap_or(0) as u32);
    picker.update_property(&[gtk::accessible::Property::Label(name)]);
    picker
}

fn value(picker: &gtk::DropDown) -> String {
    picker.selected_item().and_downcast::<gtk::StringObject>().expect("a model or effort").string().into()
}
