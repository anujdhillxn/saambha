//! A column that keeps what's in it a readable width: as wide as it's given, up to the conversation's
//! widest, centred in what's left. Laid out from its own width, so it's centred whatever is around it.

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::ui::theme;

/// Where the child goes across a column [width] pixels wide: its left edge and its width.
pub fn span(width: i32) -> (i32, i32) {
    let inner = width.min(theme::CONVERSATION_WIDEST);
    ((width - inner) / 2, inner)
}

mod imp {
    use std::cell::Cell;

    use super::*;

    #[derive(Default)]
    pub struct Column {
        pub scrolled: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Column {
        const NAME: &'static str = "SaambhaColumn";
        type Type = super::Column;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Column {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Column {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = self.obj().first_child() else { return (0, 0, -1, -1) };
            let (minimum, natural, _, _) = match orientation {
                gtk::Orientation::Vertical if for_size >= 0 => child.measure(orientation, span(for_size).1),
                gtk::Orientation::Vertical if self.scrolled.get() => (0, 0, -1, -1),
                _ if self.scrolled.get() => (theme::CONVERSATION_NARROWEST, theme::CONVERSATION_NARROWEST, -1, -1),
                _ => child.measure(orientation, for_size),
            };
            (minimum, natural, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            if let Some(child) = self.obj().first_child() {
                let (x, inner) = span(width);
                child.size_allocate(&gtk::Allocation::new(x, 0, inner, height), -1);
            }
        }
    }
}

glib::wrapper! {
    pub struct Column(ObjectSubclass<imp::Column>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Column {
    pub fn new(child: &impl IsA<gtk::Widget>) -> Self {
        let column: Self = glib::Object::new();
        column.set_hexpand(true);
        child.set_parent(&column);
        column
    }

    /// A column a scroller holds, which can be long. It measures its child only for its height at a width:
    /// GTK also asks for sizes that are never shown, and each would lay out every message again. Its
    /// narrowest is its width in the card, so there GTK measures it at that one width.
    pub fn scrolled(child: &impl IsA<gtk::Widget>) -> Self {
        let column = Self::new(child);
        column.imp().scrolled.set(true);
        column
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_column_centres_the_conversation_at_its_widest() {
        assert_eq!(span(theme::CONVERSATION_WIDEST + 300), (150, theme::CONVERSATION_WIDEST));
    }

    #[test]
    fn a_narrow_column_is_all_conversation() {
        assert_eq!(span(theme::CONVERSATION_WIDTH), (0, theme::CONVERSATION_WIDTH));
    }
}
