//! A sidebar title on one line, drawn in its own bounds: one too long for its row is cut off and fades
//! out at the right, through a mask rather than a painted gradient, so it fades into whatever the row's
//! background is (normal, hovered or selected).

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{glib, graphene, gsk, pango};

use crate::ui::theme;

/// Where a title [natural] pixels wide, shown [width] wide, starts fading: none if it fits.
fn fade_from(width: i32, natural: i32) -> Option<i32> {
    (natural > width).then(|| (width - theme::TITLE_FADE).max(0))
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Faded {
        pub title: std::cell::RefCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Faded {
        const NAME: &'static str = "SaambhaFaded";
        type Type = super::Faded;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            // Styled as the label it reads as, so the row's text colour and font reach it.
            class.set_css_name("label");
            class.set_accessible_role(gtk::AccessibleRole::Label);
        }
    }

    impl ObjectImpl for Faded {}

    impl Faded {
        fn layout(&self) -> pango::Layout {
            self.obj().create_pango_layout(Some(&self.title.borrow()))
        }
    }

    impl WidgetImpl for Faded {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let (width, height) = self.layout().pixel_size();
            // Asks for no width of its own, so a long title never widens the panel.
            if orientation == gtk::Orientation::Horizontal { (0, width, -1, -1) } else { (height, height, -1, -1) }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let widget = self.obj();
            let layout = self.layout();
            let (width, height) = (widget.width(), widget.height());
            let bounds = graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
            let top = (height - layout.pixel_size().1) as f32 / 2.0;
            let draw = |snapshot: &gtk::Snapshot| {
                snapshot.save();
                snapshot.translate(&graphene::Point::new(0.0, top));
                snapshot.append_layout(&layout, &widget.color());
                snapshot.restore();
            };
            snapshot.push_clip(&bounds);
            match fade_from(width, layout.pixel_size().0) {
                None => draw(snapshot),
                Some(from) => {
                    snapshot.push_mask(gsk::MaskMode::Alpha);
                    snapshot.append_linear_gradient(
                        &bounds,
                        &graphene::Point::new(from as f32, 0.0),
                        &graphene::Point::new(width as f32, 0.0),
                        &[gsk::ColorStop::new(0.0, gtk::gdk::RGBA::BLACK), gsk::ColorStop::new(1.0, gtk::gdk::RGBA::TRANSPARENT)],
                    );
                    snapshot.pop();
                    draw(snapshot);
                    snapshot.pop();
                }
            }
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    pub struct Faded(ObjectSubclass<imp::Faded>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Faded {
    /// [title], filling what's left of its row, read out whole.
    pub fn new(title: &str) -> Self {
        let faded: Self = glib::Object::builder().property("hexpand", true).build();
        faded.imp().title.replace(title.to_string());
        faded.update_property(&[gtk::accessible::Property::Label(title)]);
        faded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_that_fits_does_not_fade() {
        assert_eq!(fade_from(200, 200), None);
        assert_eq!(fade_from(200, 120), None);
    }

    #[test]
    fn a_title_too_long_fades_over_its_last_stretch() {
        assert_eq!(fade_from(200, 400), Some(200 - theme::TITLE_FADE));
    }

    #[test]
    fn a_row_narrower_than_the_fade_fades_all_of_it() {
        assert_eq!(fade_from(theme::TITLE_FADE / 2, 400), Some(0));
    }
}
