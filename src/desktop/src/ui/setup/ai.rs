use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use super::{Picks, Wizard, column, label, note, probe, row, theme};

const PROVIDERS: [(&str, &str, &str); 4] = [
    ("codex", "Codex CLI", "OpenAI account · Prompts go to OpenAI. Charges may apply."),
    ("claude", "Claude Code", "Anthropic account · Prompts go to Anthropic. Charges may apply."),
    ("agy", "Antigravity CLI", "Google account · Prompts go to Google. Usage limits apply."),
    ("builtin", "Local model (Ollama)", "Uses your Ollama server. No hosted account required."),
];

/// What a harness's card says of its installation.
fn badge_text(s: &crate::settings::Settings, name: &str) -> &'static str {
    if probe::installed(s, name) { "Installed" } else { "Not installed" }
}

/// The command that installs [name], while it's a hosted harness that isn't installed.
fn install_command(s: &crate::settings::Settings, name: &str) -> Option<String> {
    super::install::command(s, name).filter(|_| !probe::installed(s, name))
}

pub(super) fn title(name: &str) -> &str {
    PROVIDERS.iter().find(|p| p.0 == name).map_or(name, |p| p.1)
}

impl Wizard {
    pub(super) fn ai(self: &Rc<Self>) {
        self.body.append(&label("Set up one or more AIs. You can mix cloud and local models."));
        for (name, title, description) in PROVIDERS {
            let item = column();
            item.add_css_class("setup-card");
            item.set_spacing(theme::SPACE_XS);
            let header = row();
            let heading = label(title);
            heading.add_css_class("heading");
            heading.set_hexpand(true);
            header.append(&heading);
            let badge = note(badge_text(&self.server.settings, name));
            badge.add_css_class("setup-badge");
            header.append(&badge);
            item.append(&header);
            item.append(&note(description));
            let details = column();
            details.set_margin_top(theme::SPACE_M);
            item.append(&details);
            self.body.append(&item);
            if self.server.services.harnesses.get(name).is_some() { self.details(name, &details, &badge); }
        }
        self.refresh();
    }

    /// A harness's details: its options once it's installed, else its *Install*.
    fn details(self: &Rc<Self>, name: &'static str, details: &gtk::Box, badge: &gtk::Label) {
        badge.set_text(badge_text(&self.server.settings, name));
        let Some(command) = install_command(&self.server.settings, name) else {
            return self.options(name, details);
        };
        let installed = glib::clone!(#[weak(rename_to = wizard)] self, #[weak] details, #[weak] badge, move || {
            if !probe::installed(&wizard.server.settings, name) { return; }
            while let Some(child) = details.first_child() { details.remove(&child); }
            wizard.details(name, &details, &badge);
        });
        details.append(&super::install::installer(super::install::Host::Wizard, self.server.runtime.clone(), command, note, installed));
    }

    fn refresh(&self) {
        let draft = self.draft.borrow();
        self.next.set_sensitive(draft.validated().is_some());
        self.error.set_text(if draft.validated().is_none() { "Test at least one connection to continue." } else { "" });
        for (name, button) in self.defaults.borrow().iter() {
            if let Some(button) = button.upgrade() {
                button.set_sensitive(draft.ready(name).is_some());
                button.set_label(if draft.default == *name && draft.ready(name).is_some() { "Default ✓" } else { "Make default" });
            }
        }
    }

    fn options(self: &Rc<Self>, name: &'static str, details: &gtk::Box) {
        let status = note("Loading models…");
        let fields = row();
        let actions = row();
        let test = gtk::Button::with_label("Test connection");
        let default = gtk::Button::with_label("Make default");
        self.defaults.borrow_mut().insert(name, default.downgrade());
        let login = gtk::Button::with_label("Sign in");
        login.set_visible(name != "builtin");
        actions.append(&login);
        actions.set_sensitive(false);
        test.set_sensitive(false);
        actions.append(&test);
        actions.append(&default);
        details.append(&fields);
        details.append(&note(&format!("Testing sends “{}”", probe::PROMPT)));
        test.add_css_class("setup-test");
        details.append(&actions);
        details.append(&status);
        default.connect_clicked(glib::clone!(#[weak(rename_to = wizard)] self, move |_| {
            wizard.draft.borrow_mut().default = name.into();
            wizard.refresh();
        }));
        let services = self.server.services.clone();
        let task = self.server.runtime.spawn(async move {
            let agent = services.harnesses.get(name).expect("installed harness");
            (services.harnesses.models_of(agent).await, agent.efforts, agent.model.clone())
        });
        self.running.borrow_mut().push(task.abort_handle());
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok((mut models, efforts, initial)) = task.await else { return };
            let Some(wizard) = weak.upgrade() else { return };
            let p = wizard.pick(name).unwrap_or_else(|| {
                let p = Picks { harness: name.into(), model: initial, effort: efforts[0].into() };
                wizard.draft.borrow_mut().picks.push(p.clone());
                p
            });
            if models.is_empty() { models.push(p.model.clone()); }
            let model = picker("Model", &models.iter().map(String::as_str).collect::<Vec<_>>(), &p.model);
            model.set_hexpand(true);
            let effort = picker("Effort", efforts, &p.effort);
            for (name, picker) in [("Model", &model), ("Effort", &effort)] {
                let field = column();
                field.set_spacing(theme::SPACE_XS);
                field.append(&note(name));
                field.append(picker);
                fields.append(&field);
            }
            let current = Picks { harness: name.into(), model: value(&model), effort: value(&effort) };
            if current != p { wizard.change(current); }
            status.set_text(if wizard.draft.borrow().ready(name).is_some() { "Ready" } else { "Not tested" });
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
                        wizard.draft.borrow_mut().update();
                        wizard.refresh();
                    });
                }));
            }
        });
    }

    fn pick(&self, name: &str) -> Option<Picks> {
        self.draft.borrow().picks.iter().find(|p| p.harness == name).cloned()
    }

    fn change(&self, p: Picks) {
        let mut d = self.draft.borrow_mut();
        if let Some(old) = d.picks.iter_mut().find(|old| old.harness == p.harness) {
            old.clone_from(&p);
            d.update();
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

#[cfg(test)]
mod tests {
    use super::*;

    // SETUP-2, SETUP-4
    #[test]
    fn a_missing_hosted_harness_offers_install_until_its_cli_appears() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("codex");
        let s = crate::settings::Settings::new(dir.path(), dir.path(),
            |key| (key == "SAAMBHA_CODEX_BIN").then(|| bin.display().to_string())).unwrap();
        assert_eq!(badge_text(&s, "codex"), "Not installed");
        assert!(install_command(&s, "codex").is_some_and(|c| c.contains("codex")));
        std::fs::write(&bin, "").unwrap();
        assert_eq!(badge_text(&s, "codex"), "Installed");
        assert_eq!(install_command(&s, "codex"), None);
        assert_eq!(install_command(&s, "builtin"), None, "the local model has no installer");
    }
}
