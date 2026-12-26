//! The components' look: the host's colours and lengths, for a renderer to lay them out and style them with.

/// A colour, each part from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub red: f32,
    pub green: f32,
    pub blue: f32,
    pub alpha: f32,
}

impl Rgba {
    pub const fn new(red: f32, green: f32, blue: f32, alpha: f32) -> Rgba {
        Rgba { red, green, blue, alpha }
    }
}

/// Colours, and lengths in pixels. By default, a dark theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub palette: Palette,
    pub spacing: Spacing,
    pub radii: Radii,
    /// Inside a card, from its sides.
    pub card_inset: i32,
    /// The width of borders and of a table's lines.
    pub hairline: i32,
    /// The size of headings, names, subtitles and captions.
    pub text_small: i32,
    /// The size of badges' text, and a chart's.
    pub text_tiny: i32,
    /// The tallest an image is drawn, so a tall one doesn't fill the view.
    pub image_tallest: i32,
    /// A chart's drawing, whatever is in it.
    pub chart_height: i32,
    /// The place of a component still to come.
    pub skeleton_height: i32,
    pub flash_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// Behind cards, tables' headings and skeletons.
    pub surface: Rgba,
    /// Behind neutral badges.
    pub badge: Rgba,
    pub border: Rgba,
    /// Text beside the main: headings, names, subtitles and captions.
    pub muted: Rgba,
    /// The tones of badges.
    pub good: Rgba,
    pub warn: Rgba,
    pub bad: Rgba,
    pub rise: Rgba,
    pub fall: Rgba,
    /// A chart's series, in order: each seen on light and dark.
    pub series: [Rgba; 8],
}

impl Palette {
    /// The colour of the series [index] of a chart: past those there are, they come again, each time more muted.
    pub fn of_series(&self, index: usize) -> Rgba {
        let own = 0.6f32.powi((index / self.series.len()) as i32);
        let (its, muted) = (self.series[index % self.series.len()], self.muted);
        let mix = |its: f32, muted: f32| its * own + muted * (1.0 - own);
        Rgba::new(mix(its.red, muted.red), mix(its.green, muted.green), mix(its.blue, muted.blue), mix(its.alpha, muted.alpha))
    }
}

/// Every gap and inset is one of these steps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spacing {
    pub xxs: i32,
    pub xs: i32,
    pub s: i32,
    pub m: i32,
    pub l: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Radii {
    /// Of cards, tables, charts, images and skeletons.
    pub card: i32,
    pub badge: i32,
}

impl Default for Theme {
    fn default() -> Theme {
        let grey = |level: f32| Rgba::new(level, level, level, 1.0);
        Theme {
            palette: Palette {
                surface: grey(0.18),
                badge: grey(0.23),
                border: grey(0.24),
                muted: grey(0.66),
                good: Rgba::new(0.57, 0.81, 0.61, 1.0),
                warn: Rgba::new(0.97, 0.88, 0.38, 1.0),
                bad: Rgba::new(0.99, 0.63, 0.63, 1.0),
                rise: Rgba::new(0.25, 0.85, 0.42, 0.4),
                fall: Rgba::new(0.96, 0.32, 0.32, 0.4),
                series: [
                    Rgba::new(0.25, 0.56, 0.82, 1.0), Rgba::new(0.85, 0.45, 0.17, 1.0), Rgba::new(0.23, 0.62, 0.36, 1.0), Rgba::new(0.83, 0.35, 0.55, 1.0),
                    Rgba::new(0.56, 0.45, 0.86, 1.0), Rgba::new(0.66, 0.53, 0.16, 1.0), Rgba::new(0.12, 0.61, 0.61, 1.0), Rgba::new(0.85, 0.33, 0.31, 1.0),
                ],
            },
            spacing: Spacing { xxs: 2, xs: 4, s: 6, m: 8, l: 12 },
            radii: Radii { card: 12, badge: 10 },
            card_inset: 8,
            hairline: 1,
            text_small: 12,
            text_tiny: 11,
            image_tallest: 320,
            chart_height: 160,
            skeleton_height: 48,
            flash_ms: 800,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // COMP-17
    #[test]
    fn each_series_has_its_own_colour() {
        let palette = Theme::default().palette;
        let colours: Vec<_> = (0..24).map(|index| palette.of_series(index)).collect();
        assert_eq!(colours[..8], palette.series);
        assert!(colours.iter().enumerate().all(|(i, colour)| !colours[..i].contains(colour)));
    }
}
