//! The artifact open in the main pane, and what's done about artifacts there.

use crate::artifacts::Listed;
use crate::ui::view::ArtifactPage;

use super::artifact_view::{ArtifactPane, ArtifactView};
use super::*;

impl Panel {
    /// Opens the artifact [slug] at [version] (None: its latest) in place of the conversation.
    pub(super) fn open_artifact(self: &Rc<Self>, slug: &str, version: Option<i64>) {
        self.state.artifact.replace(Some(Opening { slug: slug.into(), version }));
        self.show(None);
    }

    /// Goes back to the conversation from the artifact open, if there's one.
    pub(super) fn close_artifact(self: &Rc<Self>) {
        self.state.artifact.replace(None);
        if self.artifact.take().is_some() {
            self.artifact_pane.set_child(gtk::Widget::NONE);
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
                        undo.state.artifact.replace(opened);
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
        // Closed while it was read, it stays so.
        if let Some(page) = page.filter(|_| self.state.artifact.borrow().is_some()) {
            let mounted = self.artifact.borrow().is_some();
            if !mounted {
                self.artifact.replace(Some(self.mount_artifact()));
                self.show_sidebar();
            }
            let view: Rc<ArtifactView> = self.artifact.borrow().as_deref().cloned().expect("just mounted");
            view.show(page);
        } else {
            self.close_artifact();
        }
        self.artifacts.update(artifacts, self.state.artifact.borrow().as_ref().map(|open| open.slug.as_str()));
    }

    fn mount_artifact(self: &Rc<Self>) -> Mounted<Rc<ArtifactView>> {
        Mounted::new(|root| self.artifact_pane.set_child(Some(root)), ArtifactPane {
            server: self.server.clone(),
            pick: Box::new(glib::clone!(#[weak(rename_to = panel)] self, move |version| {
                let open = panel.state.artifact.borrow().clone();
                if let Some(open) = open { panel.open_artifact(&open.slug, version); }
            })),
            // So a view read before it was isn't shown.
            used: Rc::new(glib::clone!(#[weak(rename_to = panel)] self, move || panel.show(None))),
        })
    }

    /// Shows the Settings page picked, if [settings], else the artifact open or the conversation, with the toast
    /// over it.
    pub(super) fn show_main(&self, settings: bool) {
        let artifact = self.artifact.borrow().is_some();
        self.views.set_visible_child_name(if settings { "settings" } else if artifact { "artifact" } else { "chat" });
        let (over, toast) = (if artifact { &self.artifact_pane } else { &self.pane }, self.toast.widget());
        let was = toast.parent().and_downcast::<gtk::Overlay>().expect("the toast is over a pane");
        if was != *over {
            was.remove_overlay(toast);
            over.add_overlay(toast);
        }
    }
}
