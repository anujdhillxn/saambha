//! The components' look: the host's colours and lengths, which the widgets are laid out with and the
//! stylesheet (blocks.css) uses as var(--name), filled in here (GTK 4.14 has no CSS variables).

use gtk::gdk::RGBA;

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
    /// The size of badges' text.
    pub text_tiny: i32,
    /// The tallest an image is drawn, so a tall one doesn't fill the view.
    pub image_tallest: i32,
    /// The place of a component still to come.
    pub skeleton_height: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// Behind cards, tables' headings and skeletons.
    pub surface: RGBA,
    /// Behind neutral badges.
    pub badge: RGBA,
    pub border: RGBA,
    /// Text beside the main: headings, names, subtitles and captions.
    pub muted: RGBA,
    /// The tones of badges.
    pub good: RGBA,
    pub warn: RGBA,
    pub bad: RGBA,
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
    /// Of cards, tables, images and skeletons.
    pub card: i32,
    pub badge: i32,
}

impl Default for Theme {
    fn default() -> Theme {
        let grey = |level: f32| RGBA::new(level, level, level, 1.0);
        Theme {
            palette: Palette {
                surface: grey(0.18),
                badge: grey(0.23),
                border: grey(0.24),
                muted: grey(0.66),
                good: RGBA::new(0.57, 0.81, 0.61, 1.0),
                warn: RGBA::new(0.97, 0.88, 0.38, 1.0),
                bad: RGBA::new(0.99, 0.63, 0.63, 1.0),
            },
            spacing: Spacing { xxs: 2, xs: 4, s: 6, m: 8, l: 12 },
            radii: Radii { card: 12, badge: 10 },
            card_inset: 8,
            hairline: 1,
            text_small: 12,
            text_tiny: 11,
            image_tallest: 320,
            skeleton_height: 48,
        }
    }
}

impl Theme {
    /// The components' stylesheet.
    pub fn css(&self) -> String {
        let Theme { palette, spacing, radii, .. } = self;
        let px = |length: i32| format!("{length}px");
        fill(include_str!("blocks.css"), |name| match name {
            "surface" => palette.surface.to_string(),
            "badge" => palette.badge.to_string(),
            "border" => palette.border.to_string(),
            "muted" => palette.muted.to_string(),
            "good" => palette.good.to_string(),
            "warn" => palette.warn.to_string(),
            "bad" => palette.bad.to_string(),
            "space-xxs" => px(spacing.xxs),
            "space-s" => px(spacing.s),
            "space-m" => px(spacing.m),
            "radius-card" => px(radii.card),
            "radius-badge" => px(radii.badge),
            "card-inset" => px(self.card_inset),
            "hairline" => px(self.hairline),
            "text-small" => px(self.text_small),
            "text-tiny" => px(self.text_tiny),
            _ => panic!("no --{name} in the theme"),
        })
    }
}

/// [css] with each var(--name) the [value] of that name.
pub fn fill(css: &str, value: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = rest.find("var(--") {
        out.push_str(&rest[..at]);
        let name_end = rest[at..].find(')').map(|end| at + end).expect("a var() closed");
        out.push_str(&value(&rest[at + "var(--".len()..name_end]));
        rest = &rest[name_end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stylesheet_has_the_themes_colours_and_lengths() {
        let mut theme = Theme { hairline: 3, ..Theme::default() };
        theme.palette.border = RGBA::new(1.0, 0.0, 0.0, 1.0);
        let css = theme.css();
        assert!(css.contains("border: 3px solid rgb(255,0,0);"), "{css}");
        assert!(!css.contains("var("));
    }

    #[test]
    fn each_name_is_filled_in() {
        assert_eq!(fill("padding: 0 var(--a); margin: var(--bc);", |name| name.len().to_string()), "padding: 0 1; margin: 2;");
    }
}
