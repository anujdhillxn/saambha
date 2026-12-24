use std::{cell::RefCell, rc::Rc};
use gtk::{glib, prelude::*};

/// A component builds its widgets from its data and returns any handle its parent needs.
pub(super) trait Component<T = ()> {
    fn build(self, scope: Rc<Scope>) -> (gtk::Widget, T);
}

/// A scope owns the UI work of one mount. Ending a local waiter detaches,
/// rather than cancels, the runtime job it awaits.
#[derive(Default)]
pub(super) struct Scope {
    sources: RefCell<Vec<glib::Source>>,
    cleanup: RefCell<Vec<Box<dyn FnOnce()>>>,
}

impl Scope {
    pub fn defer(&self, cleanup: impl FnOnce() + 'static) {
        self.cleanup.borrow_mut().push(Box::new(cleanup));
    }

    /// Includes timers awaited with glib::timeout_future.
    pub fn spawn(&self, future: impl Future<Output = ()> + 'static) -> glib::Source {
        let source = glib::spawn_future_local(future).source().clone();
        let mut sources = self.sources.borrow_mut();
        sources.retain(|s| !s.is_destroyed());
        sources.push(source.clone());
        source
    }

    pub fn abort_on_end<T>(&self, job: &tokio::task::JoinHandle<T>) {
        let abort = job.abort_handle();
        self.defer(move || abort.abort());
    }

    pub fn listen(&self, object: &impl IsA<glib::Object>, id: glib::SignalHandlerId) {
        let object = object.as_ref();
        self.defer(glib::clone!(#[weak] object, move || object.disconnect(id)));
    }
}

pub(super) struct Mounted<T> {
    handle: T,
    scope: Rc<Scope>,
}

impl<T> Mounted<T> {
    pub fn new(attach: impl FnOnce(&gtk::Widget), component: impl Component<T>) -> Self {
        let scope = Rc::default();
        let (root, handle) = component.build(Rc::clone(&scope));
        attach(&root);
        Self { handle, scope }
    }
}

impl<T> std::ops::Deref for Mounted<T> {
    type Target = T;
    fn deref(&self) -> &T { &self.handle }
}

impl<T> Drop for Mounted<T> {
    fn drop(&mut self) {
        for source in self.scope.sources.take() { source.destroy(); }
        for cleanup in self.scope.cleanup.take() { cleanup(); }
    }
}

/// A parent's place for one child. Replacing or removing it ends its scope
/// even if callbacks still hold the handle.
pub(super) struct Place<T = ()> {
    view: gtk::ScrolledWindow,
    current: RefCell<Option<Mounted<T>>>,
}

impl<T> Place<T> {
    pub fn new(view: &gtk::ScrolledWindow) -> Self {
        Self { view: view.clone(), current: RefCell::default() }
    }

    pub fn show(&self, component: impl Component<T>) -> T where T: Clone {
        self.empty();
        self.view.vadjustment().set_value(0.);
        let mounted = Mounted::new(|root| self.view.set_child(Some(root)), component);
        let handle = mounted.handle.clone();
        self.current.replace(Some(mounted));
        handle
    }

    pub fn shown(&self) -> Option<T> where T: Clone {
        self.current.borrow().as_ref().map(|m| m.handle.clone())
    }

    pub fn empty(&self) {
        self.current.take();
        self.view.set_child(gtk::Widget::NONE);
    }
}

impl<T> Drop for Place<T> {
    fn drop(&mut self) {
        self.empty();
    }
}

/// Keep a section alive only until its view is unmapped, breaking the reference back to the view.
pub(super) fn while_mapped<T: 'static>(view: &gtk::ScrolledWindow, mount: impl Fn(&gtk::ScrolledWindow) -> T + 'static) -> Rc<RefCell<Option<T>>> {
    let current = Rc::new(RefCell::new(None));
    view.connect_map(glib::clone!(#[strong] current, move |view| { current.replace(Some(mount(view))); }));
    view.connect_unmap(glib::clone!(#[strong] current, move |_| { current.take(); }));
    current
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ending_a_mount_cancels_its_registered_job() {
        let mount = Mounted { handle: (), scope: Rc::default() };
        let job = tokio::spawn(std::future::pending::<()>());
        mount.scope.abort_on_end(&job);
        drop(mount);
        assert!(job.await.unwrap_err().is_cancelled());
    }

    #[test]
    fn ending_a_mount_runs_cleanup_even_with_a_live_scope_reference() {
        let scope = Rc::new(Scope::default());
        let count = Rc::new(std::cell::Cell::new(0));
        scope.defer(glib::clone!(#[strong] count, move || count.set(count.get() + 1)));
        drop(Mounted { handle: (), scope: scope.clone() });
        assert_eq!(count.get(), 1);
        assert!(scope.cleanup.borrow().is_empty());
    }
}
