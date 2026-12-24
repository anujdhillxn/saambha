//! A component owns a mounted view and its UI work. Only UI work belongs to its scope:
//! dropping a local waiter detaches, rather than cancels, the runtime job it awaits.
use std::{cell::RefCell, rc::Rc};
use gtk::{glib, prelude::*};

pub(super) struct Component<T> {
    pub state: T,
    scope: Rc<Scope>,
}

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

    pub fn listen(&self, object: &impl IsA<glib::Object>, id: glib::SignalHandlerId) {
        let object = object.as_ref();
        self.defer(glib::clone!(#[weak] object, move || object.disconnect(id)));
    }
}

impl<T> Component<T> {
    pub fn mount(view: &gtk::ScrolledWindow, scope: Rc<Scope>, root: &impl IsA<gtk::Widget>, state: T) -> Self {
        view.set_child(Some(root));
        view.vadjustment().set_value(0.);
        Self { state, scope }
    }
}

impl<T> Drop for Component<T> {
    fn drop(&mut self) {
        for source in self.scope.sources.take() { source.destroy(); }
        for cleanup in self.scope.cleanup.take() { cleanup(); }
    }
}

type Build = dyn Fn(&Rc<Scope>, &gtk::Window, &Rc<Slot>) -> gtk::Widget;

pub(super) struct Slot {
    view: glib::WeakRef<gtk::ScrolledWindow>,
    current: RefCell<Option<Component<()>>>,
    build: Box<Build>,
}

impl Slot {
    pub fn new(view: &gtk::ScrolledWindow, build: impl Fn(&Rc<Scope>, &gtk::Window, &Rc<Self>) -> gtk::Widget + 'static) -> Rc<Self> {
        let slot = Rc::new(Self { view: view.downgrade(), current: RefCell::default(), build: Box::new(build) });
        view.connect_map(glib::clone!(#[strong] slot, move |_| slot.reload()));
        view.connect_unmap(glib::clone!(#[strong] slot, move |view| {
            slot.current.take();
            view.set_child(gtk::Widget::NONE);
        }));
        slot
    }

    pub fn reload(self: &Rc<Self>) {
        let Some(view) = self.view.upgrade().filter(|v| v.is_mapped()) else { return };
        self.current.take();
        let scope = Rc::default();
        let root = (self.build)(&scope, &view.root().and_downcast::<gtk::Window>().unwrap(), self);
        self.current.replace(Some(Component::mount(&view, scope, &root, ())));
    }
}
