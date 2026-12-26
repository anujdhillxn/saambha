//! A chart: its title over the drawing of it, and a legend under that if it has several series.

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use json_blocks::{Chart, Theme};

use crate::style::colour;
use crate::whole::{column, glib_escape, label};

/// How much of the room for a label its bars take.
const BARS: f64 = 0.8;

/// The widgets of a chart, which stay as it changes.
pub struct Drawing {
    title: gtk::Label,
    plot: Plot,
    legend: gtk::Label,
}

/// A chart's widget, which doesn't show one yet, and its parts.
pub fn chart(theme: &Theme) -> (gtk::Box, Drawing) {
    let column = column(theme.spacing.xs);
    let drawing = Drawing { title: label("", "ui-title"), plot: Plot::new(theme), legend: label("", "ui-legend") };
    column.append(&drawing.title);
    column.append(&drawing.plot);
    column.append(&drawing.legend);
    (column, drawing)
}

impl Drawing {
    pub fn show(&self, chart: &Chart) {
        self.title.set_label(&glib_escape(&chart.title));
        self.title.set_visible(!chart.title.is_empty());
        let several = chart.series.len() > 1;
        let theme = &self.plot.imp().theme.get();
        let names: Vec<_> = chart.series.iter().enumerate().filter(|_| several).map(|(i, series)| format!("{}\u{a0}{}", swatch(theme, i), glib_escape(&series.name))).collect();
        self.legend.set_label(&names.join("   "));
        self.legend.set_visible(several);
        self.plot.show(chart);
    }
}

/// The mark of the series [index], in its colour.
fn swatch(theme: &Theme, index: usize) -> String {
    let byte = |part: f32| (part * 255.0).round() as u8;
    let json_blocks::theme::Rgba { red, green, blue, .. } = theme.palette.of_series(index);
    format!("<span foreground=\"#{:02x}{:02x}{:02x}\">●</span>", byte(red), byte(green), byte(blue))
}

/// What [chart] has at the label [index], as markup.
fn reading(chart: &Chart, theme: &Theme, index: usize) -> String {
    let values = chart.series.iter().enumerate().map(|(i, series)| {
        let value = series.values[index].map_or_else(|| "–".into(), |value| chart.value(value));
        format!("{} {}: {}", swatch(theme, i), glib_escape(&series.name), glib_escape(&value))
    });
    std::iter::once(format!("<b>{}</b>", glib_escape(&chart.labels[index]))).chain(values).collect::<Vec<_>>().join("\n")
}

glib::wrapper! {
    /// The drawing of a chart's scale, labels and series, in an outline.
    pub struct Plot(ObjectSubclass<imp::Plot>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Plot {
    fn new(theme: &Theme) -> Plot {
        let plot: Plot = glib::Object::builder().property("hexpand", true).property("overflow", gtk::Overflow::Hidden)
            .property("css-classes", ["ui-chart"].as_slice()).property("has-tooltip", true).build();
        plot.imp().theme.set(*theme);
        let pointer = gtk::EventControllerMotion::new();
        pointer.connect_motion(glib::clone!(#[weak] plot, move |_, x, _| plot.point(Some(x))));
        pointer.connect_leave(glib::clone!(#[weak] plot, move |_| plot.point(None)));
        plot.add_controller(pointer);
        plot.connect_query_tooltip(|plot, x, _, _, tooltip| {
            let its = plot.imp();
            let (chart, index) = (its.chart.borrow(), its.nearest(f64::from(x)));
            tooltip.set_markup(index.map(|index| reading(&chart, &its.theme.get(), index)).as_deref());
            index.is_some()
        });
        plot
    }

    fn show(&self, chart: &Chart) {
        let its = self.imp();
        its.chart.replace(chart.clone());
        let name = if chart.title.is_empty() { "Chart" } else { &chart.title };
        self.update_property(&[gtk::accessible::Property::Label(name), gtk::accessible::Property::Description(&chart.description())]);
        self.queue_draw();
        if its.pointer.get().is_some() {
            self.trigger_tooltip_query();
        }
    }

    /// The pointer is at [x], or gone.
    fn point(&self, x: Option<f64>) {
        let its = self.imp();
        let nearest = |x: Option<f64>| x.and_then(|x| its.nearest(x));
        if nearest(its.pointer.replace(x)) != nearest(x) {
            self.queue_draw();
        }
    }
}

mod imp {
    use std::cell::{Cell, RefCell};

    use gtk::{cairo, gdk, graphene, pango};
    use json_blocks::{ChartKind, Scale, labels_shown};

    use super::*;

    #[derive(Default)]
    pub struct Plot {
        pub chart: RefCell<Chart>,
        pub theme: Cell<Theme>,
        /// How far along the pointer is, while it's on it.
        pub pointer: Cell<Option<f64>>,
        /// From where to where the labels run, as last drawn.
        across: Cell<(f64, f64)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Plot {
        const NAME: &'static str = "JsonBlocksPlot";
        type Type = super::Plot;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            // A generic one is left out of what AT-SPI shows.
            class.set_accessible_role(gtk::AccessibleRole::Img);
        }
    }

    impl ObjectImpl for Plot {}

    impl WidgetImpl for Plot {
        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let length = if orientation == gtk::Orientation::Vertical { self.theme.get().chart_height } else { 0 };
            (length, length, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let (widget, chart, theme) = (self.obj(), self.chart.borrow(), self.theme.get());
            let (width, height) = (f64::from(widget.width()), f64::from(widget.height()));
            let space = &theme.spacing;
            let (muted, hairline) = (widget.color(), f64::from(theme.hairline));
            let line = size(&self.words("0", width)).1;
            let Some(scale) = chart.scale((height / (3.0 * line)) as usize).filter(|_| width > 0.0) else {
                let words = self.words("No data", width);
                let (wide, high) = size(&words);
                put(snapshot, &words, (width - wide) / 2.0, (height - high) / 2.0, &muted);
                return;
            };

            let ticks: Vec<_> = scale.ticks.iter().map(|tick| (*tick, self.words(&format!("{}{}", scale.text(*tick), chart.unit), width / 3.0))).collect();
            let left = ticks.iter().map(|(_, words)| size(words).0).fold(0.0, f64::max) + f64::from(space.s);
            let inside = Inside { left, right: width - f64::from(space.xxs), top: line / 2.0, bottom: height - line - f64::from(space.xs), scale: &scale };
            self.across.set((inside.left, inside.right));
            for (tick, words) in &ticks {
                let (wide, y) = (size(words).0, inside.y(*tick));
                put(snapshot, words, left - f64::from(space.s) - wide, y - line / 2.0, &muted);
                fill(snapshot, &colour(theme.palette.border), left, y.round(), width - left, hairline);
            }

            let middles: Vec<f64> = (0..chart.labels.len()).map(|i| inside.x(chart.along(i))).collect();
            let start = |i: usize, wide: f64| (middles[i] - wide / 2.0).min(width - wide).max(0.0);
            let extent = |i: usize| {
                let wide = size(&self.words(&chart.labels[i], width)).0;
                (start(i, wide), start(i, wide) + wide)
            };
            for i in labels_shown(&middles, extent, f64::from(space.s)) {
                let words = self.words(&chart.labels[i], width);
                put(snapshot, &words, start(i, size(&words).0), height - line, &muted);
            }

            let pointed = self.pointer.get().and_then(|x| self.nearest(x));
            if let Some(i) = pointed {
                fill(snapshot, &muted, middles[i].round(), inside.top, hairline, inside.bottom - inside.top);
            }
            let cr = snapshot.append_cairo(&graphene::Rect::new(0.0, 0.0, width as f32, height as f32));
            for (at, series) in chart.series.iter().enumerate() {
                let json_blocks::theme::Rgba { red, green, blue, alpha } = theme.palette.of_series(at);
                cr.set_source_rgba(red.into(), green.into(), blue.into(), alpha.into());
                match chart.kind {
                    ChartKind::Line => {
                        cr.set_line_width(space.xxs.into());
                        cr.set_line_join(cairo::LineJoin::Round);
                        lines(&cr, &series.values, &middles, &inside, space.xxs.into());
                        if let Some((x, value)) = pointed.and_then(|i| Some((middles[i], series.values[i]?))) {
                            dot(&cr, x, inside.y(value), space.xs.into());
                        }
                    }
                    ChartKind::Bar => {
                        let group = BARS * (inside.right - inside.left) / middles.len() as f64;
                        let bar = group / chart.series.len() as f64;
                        for (middle, value) in middles.iter().zip(&series.values).filter_map(|(middle, value)| Some((middle, (*value)?))) {
                            let (from, to) = (inside.y(0.0), inside.y(value));
                            // Apart by a hairline, where they're wide enough to be.
                            cr.rectangle(middle - group / 2.0 + at as f64 * bar, from.min(to), (bar - hairline).max(bar / 2.0), (from - to).abs());
                        }
                        cr.fill().expect("a chart's bars drawn");
                    }
                }
            }
        }
    }

    impl Plot {
        /// The label nearest to [x], if the chart shows any.
        pub fn nearest(&self, x: f64) -> Option<usize> {
            let (chart, (left, right)) = (self.chart.borrow(), self.across.get());
            chart.nearest((x - left) / (right - left)).filter(|_| right > left && chart.series.iter().any(|series| series.values.iter().any(Option::is_some)))
        }

        /// [text] on a line, cut short if it's over [widest].
        fn words(&self, text: &str, widest: f64) -> pango::Layout {
            let words = self.obj().create_pango_layout(Some(text));
            words.set_single_paragraph_mode(true);
            if size(&words).0 > widest {
                words.set_ellipsize(pango::EllipsizeMode::End);
                words.set_width(pango::units_from_double(widest));
            }
            words
        }
    }

    /// Where the series are drawn.
    struct Inside<'a> {
        left: f64,
        right: f64,
        top: f64,
        bottom: f64,
        scale: &'a Scale,
    }

    impl Inside<'_> {
        fn x(&self, along: f64) -> f64 {
            self.left + along * (self.right - self.left)
        }

        fn y(&self, value: f64) -> f64 {
            self.bottom - self.scale.up(value) * (self.bottom - self.top)
        }
    }

    /// Lines through [values], broken at the gaps: one on its own is a dot of this [radius].
    fn lines(cr: &cairo::Context, values: &[Option<f64>], middles: &[f64], inside: &Inside, radius: f64) {
        let places: Vec<_> = middles.iter().zip(values).map(|(x, value)| value.map(|value| (*x, inside.y(value)))).collect();
        for run in places.split(Option::is_none) {
            if let [Some((x, y))] = run {
                dot(cr, *x, *y, radius);
            }
            for (x, y) in run.iter().flatten() {
                cr.line_to(*x, *y); // the first starts it
            }
            cr.stroke().expect("a chart's line drawn");
        }
    }

    fn dot(cr: &cairo::Context, x: f64, y: f64, radius: f64) {
        cr.arc(x, y, radius, 0.0, std::f64::consts::TAU);
        cr.fill().expect("a chart's dot drawn");
    }

    fn size(words: &pango::Layout) -> (f64, f64) {
        let (width, height) = words.pixel_size();
        (width.into(), height.into())
    }

    fn put(snapshot: &gtk::Snapshot, words: &pango::Layout, x: f64, y: f64, colour: &gdk::RGBA) {
        snapshot.save();
        snapshot.translate(&graphene::Point::new(x as f32, y as f32));
        snapshot.append_layout(words, colour);
        snapshot.restore();
    }

    fn fill(snapshot: &gtk::Snapshot, colour: &gdk::RGBA, x: f64, y: f64, width: f64, height: f64) {
        snapshot.append_color(colour, &graphene::Rect::new(x as f32, y as f32, width as f32, height as f32));
    }
}

#[cfg(test)]
mod tests {
    use json_blocks::{ChartKind, Series};

    use super::*;

    // COMP-17
    #[test]
    fn pointing_reads_each_series_there() {
        let series = |name: &str, values: &[Option<f64>]| Series { name: name.into(), values: values.to_vec() };
        let chart = Chart { kind: ChartKind::Line, title: String::new(), unit: "%".into(), labels: vec!["9 <am>".into(), "10".into()],
            series: vec![series("A&B", &[Some(1.5), Some(2.0)]), series("C", &[None, Some(3.0)])] };
        let theme = Theme::default();
        assert_eq!(reading(&chart, &theme, 0), format!("<b>9 &lt;am&gt;</b>\n{} A&amp;B: 1.5%\n{} C: –", swatch(&theme, 0), swatch(&theme, 1)));
        assert!(reading(&chart, &theme, 1).ends_with("C: 3%"));
        assert_ne!(swatch(&theme, 0), swatch(&theme, 1));
    }
}
