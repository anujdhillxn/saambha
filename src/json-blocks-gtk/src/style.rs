//! The components' stylesheet (blocks.css), which has the theme's colours and lengths as var(--name),
//! filled in here (GTK 4.14 has no CSS variables).

use gtk::gdk::RGBA;
use json_blocks::Theme;
use json_blocks::theme::Rgba;

/// The components' stylesheet, with the look of [theme], to add to a display's styles.
pub fn css(theme: &Theme) -> String {
    let Theme { palette, spacing, radii, .. } = theme;
    let colour = |its| colour(its).to_string();
    let px = |length: i32| format!("{length}px");
    fill(include_str!("blocks.css"), |name| match name {
        "surface" => colour(palette.surface),
        "badge" => colour(palette.badge),
        "border" => colour(palette.border),
        "muted" => colour(palette.muted),
        "good" => colour(palette.good),
        "flash-time" => format!("{}ms", theme.flash_ms),
        "rise" => colour(palette.rise),
        "fall" => colour(palette.fall),
        "warn" => colour(palette.warn),
        "bad" => colour(palette.bad),
        "space-xxs" => px(spacing.xxs),
        "space-s" => px(spacing.s),
        "space-m" => px(spacing.m),
        "radius-card" => px(radii.card),
        "radius-badge" => px(radii.badge),
        "card-inset" => px(theme.card_inset),
        "hairline" => px(theme.hairline),
        "text-small" => px(theme.text_small),
        "text-tiny" => px(theme.text_tiny),
        _ => panic!("no --{name} in the theme"),
    })
}

pub fn colour(Rgba { red, green, blue, alpha }: Rgba) -> RGBA {
    RGBA::new(red, green, blue, alpha)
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
        theme.palette.border = Rgba::new(1.0, 0.0, 0.0, 1.0);
        let css = css(&theme);
        assert!(css.contains("border: 3px solid rgb(255,0,0);"), "{css}");
        assert!(css.contains(&format!("{}ms", theme.flash_ms)));
        assert!(!css.contains("var("));
    }

    #[test]
    fn each_name_is_filled_in() {
        assert_eq!(fill("padding: 0 var(--a); margin: var(--bc);", |name| name.len().to_string()), "padding: 0 1; margin: 2;");
    }
}
