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
    use super::*;

    #[derive(Default)]
    pub struct Column;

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
            let for_size = if orientation == gtk::Orientation::Vertical && for_size >= 0 { span(for_size).1 } else { for_size };
            let (minimum, natural, _, _) = child.measure(orientation, for_size);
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
