//! A selectable label whose lines neither wrap nor widen what holds them: those too long for its place are cut off
//! and fade out at the right, each on its own, so one that fits by a longer one stays whole.

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{glib, pango};

use super::faded::{Band, fade, fade_from};

/// Where each line of [layout] ends, down from its top, and where it fades from if it's too long for [width].
fn lines(layout: &pango::Layout, width: i32) -> Vec<(f32, Option<i32>)> {
    let mut lines = Vec::new();
    let mut line = layout.iter();
    loop {
        let (_, extents) = line.line_extents();
        let end = pango::units_to_double(line.line_yrange().1).round() as f32;
        let natural = pango::units_to_double(extents.x() + extents.width()).ceil() as i32;
        lines.push((end, fade_from(width, natural)));
        if !line.next_line() {
            return lines;
        }
    }
}

/// [lines] drawn [top] down from the top of a place [height] tall, as bands filling it.
fn bands(lines: &[(f32, Option<i32>)], top: f32, height: f32) -> Vec<Band> {
    let mut from = 0.0;
    let mut bands: Vec<Band> = lines.chunk_by(|a, b| a.1 == b.1).map(|alike| {
        let (end, fades_from) = alike[alike.len() - 1];
        let height = top + end - from;
        from = top + end;
        Band { height, fades_from }
    }).collect();
    bands.last_mut().expect("a layout has a line").height += height - from;
    bands
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct FadedLabel {
        pub label: std::cell::OnceCell<gtk::Label>,
    }

    impl FadedLabel {
        fn label(&self) -> &gtk::Label {
            self.label.get().expect("made with its label")
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FadedLabel {
        const NAME: &'static str = "SaambhaFadedLabel";
        type Type = super::FadedLabel;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for FadedLabel {
        fn dispose(&self) {
            self.label().unparent();
        }
    }

    impl WidgetImpl for FadedLabel {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            // Asks for no width of its own, so a long line never widens the panel.
            if orientation == gtk::Orientation::Horizontal { (0, 0, -1, -1) } else { self.label().measure(orientation, -1) }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let (_, whole, _, _) = self.label().measure(gtk::Orientation::Horizontal, -1);
            self.label().allocate(whole.max(width), height, baseline, None);
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let (widget, label) = (self.obj(), self.label());
            let bands = bands(&lines(&label.layout(), widget.width()), label.layout_offsets().1 as f32, widget.height() as f32);
            fade(snapshot, widget.width(), &bands, |snapshot| widget.snapshot_child(label, snapshot));
        }
    }
}

glib::wrapper! {
    pub struct FadedLabel(ObjectSubclass<imp::FadedLabel>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl FadedLabel {
    pub fn new(label: &gtk::Label) -> Self {
        // Hidden past its bounds from the pointer too, which is then on what's beside it.
        let faded: Self = glib::Object::builder().property("overflow", gtk::Overflow::Hidden).build();
        label.set_parent(&faded);
        faded.imp().label.set(label.clone()).expect("a label of its own");
        faded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // CHAT-44
    #[test]
    fn only_the_lines_too_long_fade() {
        let band = |height, fades_from| Band { height, fades_from };
        assert_eq!(bands(&[(10.0, None)], 2.0, 14.0), [band(14.0, None)]);
        assert_eq!(bands(&[(10.0, None), (20.0, None), (30.0, Some(8)), (40.0, None)], 2.0, 44.0),
            [band(22.0, None), band(10.0, Some(8)), band(12.0, None)]);
    }
}
