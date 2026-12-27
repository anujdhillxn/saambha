//! The artifact open in the main pane, with its conversation in the chat beside it, and what's done about
//! artifacts there.

use crate::artifacts::Listed;
use crate::ui::view::ArtifactPage;

use super::artifact_view::{ArtifactPane, ArtifactView};
use super::*;

impl Panel {
    /// Opens the artifact [slug] at [version] (None: its latest) in place of the conversation.
    pub(super) fn open_artifact(self: &Rc<Self>, slug: &str, version: Option<i64>) {
        let conversation = self.server.services.artifact_conversation(slug);
        self.set_opening(Some(Opening { slug: slug.into(), version, conversation }));
        self.show(None);
    }

    pub(super) fn pick_version(self: &Rc<Self>, version: Option<i64>) {
        let open = self.state.artifact.borrow().clone();
        if let Some(open) = open { self.open_artifact(&open.slug, version); }
    }

    pub(super) fn restore_version(self: &Rc<Self>) {
        let open = self.state.artifact.borrow().clone();
        let Some((slug, version)) = open.and_then(|open| Some((open.slug, open.version?))) else { return };
        self.server.services.restore_artifact(&slug, version);
        self.open_artifact(&slug, None);
    }

    pub(super) fn set_side_chat(self: &Rc<Self>, open: bool) {
        self.side_chat.save(&open);
        self.show_sidebar();
    }

    /// [opening] is the artifact open from now on, or none is: messages in its conversation are about it.
    fn set_opening(&self, opening: Option<Opening>) {
        let older = opening.as_ref().and_then(|open| Some((open.slug.clone(), open.version?)));
        self.server.services.artifact_chats.view(older);
        self.state.artifact.replace(opening);
    }

    /// The conversation the chat shows: the open artifact's, else the one open.
    pub(super) fn current(&self) -> Option<String> {
        let beside = self.state.artifact.borrow().as_ref().map(|open| open.conversation.clone());
        beside.or_else(|| self.server.services.open.shown())
    }

    /// Goes back to the conversation from the artifact open, if there's one, once the panel is shown again.
    pub(super) fn close_artifact(self: &Rc<Self>) {
        self.set_opening(None);
        if self.artifact.take().is_some() {
            self.artifact_pane.set_child(gtk::Widget::NONE);
            self.header.show_artifact(None);
            self.show_sidebar();
        }
    }

    /// Removes [artifact] from the list immediately, closing it if it's open, with an Undo toast that
    /// deletes it with its versions on dismiss.
    pub(super) fn delete_artifact(self: &Rc<Self>, artifact: Listed) {
        let opened = self.state.artifact.borrow().clone().filter(|open| open.slug == artifact.slug);
        if opened.is_some() {
            self.close_artifact();
        }
        self.artifacts.hide(&artifact);
        self.show(None);
        let message = format!("Deleted {}", artifact.title);
        let (undo, commit, deleted) = (self.clone(), self.clone(), artifact.clone());
        self.toast.show(
            &message,
            Some(ToastAction {
                label: "Undo".into(),
                run: Box::new(move || {
                    undo.artifacts.restore(&artifact);
                    // Open again, unless something else has been since.
                    if undo.state.section.get() == Section::Artifacts && undo.state.artifact.borrow().is_none() {
                        undo.set_opening(opened);
                    }
                    undo.show(None);
                }),
            }),
            Some(Box::new(move || {
                commit.artifacts.commit(&deleted);
                commit.show(None);
            })),
        );
    }

    /// Lists [artifacts], and shows the one open as [page]; if it's gone, the conversation.
    pub(super) fn show_artifacts(self: &Rc<Self>, artifacts: Vec<Listed>, page: Option<ArtifactPage>) {
        if let Some(page) = page {
            let mounted = self.artifact.borrow().is_some();
            if !mounted {
                self.artifact.replace(Some(self.mount_artifact()));
                self.show_sidebar();
            }
            let view: Rc<ArtifactView> = self.artifact.borrow().as_deref().cloned().expect("just mounted");
            self.header.show_artifact(Some(&page));
            view.show(page);
        } else {
            self.close_artifact();
        }
        self.artifacts.update(artifacts, self.state.artifact.borrow().as_ref().map(|open| open.slug.as_str()));
    }

    fn mount_artifact(self: &Rc<Self>) -> Mounted<Rc<ArtifactView>> {
        Mounted::new(|root| self.artifact_pane.set_child(Some(root)), ArtifactPane {
            server: self.server.clone(),
            open: self.open.clone(),
        })
    }

    /// Whether the chat is beside an artifact, rather than on its own or put away.
    pub(super) fn beside(&self) -> bool {
        self.artifact.borrow().is_some() && self.side_chat.load().unwrap_or(true)
    }

    /// Shows the Settings page picked, if [settings], else the conversation, beside the artifact open if there's
    /// one (unless it's put away then), with the toast over what's first.
    pub(super) fn show_main(&self, settings: bool) {
        let (artifact, beside) = (self.artifact.borrow().is_some(), self.beside());
        self.views.set_visible_child_name(if settings { "settings" } else { "chat" });
        self.artifact_pane.set_visible(artifact);
        self.side.set_visible(!artifact || beside);
        if self.side.has_css_class("beside") != beside {
            if beside { self.side.add_css_class("beside") } else { self.side.remove_css_class("beside") }
            // Beside the artifact it's as wide as in the card, however wide its messages would be.
            self.side.set_width_request(if beside { theme::CONVERSATION_WIDTH } else { -1 });
            self.side.set_measure_overlay(&self.main, !beside);
            self.side.set_hexpand(!beside);
            (self.resized)();
        }
        let (over, toast) = (if artifact { &self.artifact_pane } else { &self.pane }, self.toast.widget());
        let was = toast.parent().and_downcast::<gtk::Overlay>().expect("the toast is over a pane");
        if was != *over {
            was.remove_overlay(toast);
            over.add_overlay(toast);
        }
    }
}
