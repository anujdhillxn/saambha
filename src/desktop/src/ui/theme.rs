//! The look of the dot, the chat panel and the log window, in one place: the colours, and the lengths
//! (spacing, insets, sizes, radii, type). The dot is drawn with them and the widgets are laid out with
//! them; the stylesheet (style.css) gets the colours as @define-color and the lengths as var(--name),
//! filled in here (GTK 4.14 has no CSS variables).

use gtk::gdk;
use json_blocks::theme::{Palette, Radii, Spacing};

use crate::status::State;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub red: f64,
    pub green: f64,
    pub blue: f64,
    pub alpha: f64,
}

impl Rgba {
    pub const fn hex(rgb: u32) -> Self {
        Self::hex_alpha(rgb, 1.0)
    }

    pub const fn hex_alpha(rgb: u32, alpha: f64) -> Self {
        Self {
            red: ((rgb >> 16) & 0xff) as f64 / 255.0,
            green: ((rgb >> 8) & 0xff) as f64 / 255.0,
            blue: (rgb & 0xff) as f64 / 255.0,
            alpha,
        }
    }

    /// This, with its alpha times [factor].
    pub fn fade(self, factor: f64) -> Self {
        Self { alpha: self.alpha * factor, ..self }
    }

    /// The colour [t] of the way from this to [to].
    pub fn mix(self, to: Self, t: f64) -> Self {
        let lerp = |a: f64, b: f64| a + (b - a) * t;
        Self {
            red: lerp(self.red, to.red),
            green: lerp(self.green, to.green),
            blue: lerp(self.blue, to.blue),
            alpha: lerp(self.alpha, to.alpha),
        }
    }

    fn css(self) -> String {
        let byte = |c: f64| (c * 255.0).round() as u8;
        format!("rgba({}, {}, {}, {})", byte(self.red), byte(self.green), byte(self.blue), self.alpha)
    }
}

impl From<Rgba> for json_blocks::theme::Rgba {
    fn from(color: Rgba) -> Self {
        Self::new(color.red as f32, color.green as f32, color.blue as f32, color.alpha as f32)
    }
}

pub const READY: Rgba = Rgba::hex(0x92cf9c);
pub const COLD: Rgba = Rgba::hex(0x8c8c8c);
pub const LISTENING: Rgba = Rgba::hex(0xfda1a0);
pub const WORKING: Rgba = Rgba::hex(0xf7e062);
pub const ASKING: Rgba = Rgba::hex(0x63d0df);
pub const STOP: Rgba = Rgba::hex(0xfda1a0);
pub const STOP_HOVER: Rgba = Rgba::hex(0xfeb6b5);

pub const FLASH_RISE: Rgba = Rgba::hex_alpha(0x40d96b, 0.4);
pub const FLASH_FALL: Rgba = Rgba::hex_alpha(0xf55252, 0.4);
pub const FLASH_MS: u64 = 800;
/// A chart's series, in order.
pub const SERIES: [Rgba; 8] = [
    Rgba::hex(0x3f8fd2), Rgba::hex(0xd9742b), Rgba::hex(0x3a9d5d), Rgba::hex(0xd4588c),
    Rgba::hex(0x8f72dc), Rgba::hex(0xa8862a), Rgba::hex(0x1f9c9c), Rgba::hex(0xd9534f),
];

pub const SURFACE: Rgba = Rgba::hex_alpha(0x232323, 0.98);
pub const SURFACE_DEEP: Rgba = Rgba::hex(0x1b1b1b);
pub const DISC: Rgba = Rgba::hex(0x1b1b1b);
pub const DISC_LIGHT: Rgba = Rgba::hex(0x2e2e2e);
pub const CONTROL: Rgba = Rgba::hex(0x2e2e2e);
pub const CONTROL_HOVER: Rgba = Rgba::hex(0x3a3a3a);
pub const BORDER: Rgba = Rgba::hex(0x3d3d3d);
pub const TEXT: Rgba = Rgba::hex(0xe7e7e7);
pub const TEXT_MUTED: Rgba = Rgba::hex(0xa8a8a8);
pub const TEXT_FAINT: Rgba = Rgba::hex(0x787878);
pub const ACCENT: Rgba = Rgba::hex(0x63d0df);
pub const ACCENT_HOVER: Rgba = Rgba::hex(0x7ad8e5);
pub const ON_ACCENT: Rgba = Rgba::hex(0x111111);
pub const SAID: Rgba = Rgba::hex(0x233b3f);
pub const SHADOW: Rgba = Rgba::hex_alpha(0x000000, 0.45);

/// The log window's size as it opens.
pub const LOGS_WIDTH: i32 = 1100;
pub const LOGS_HEIGHT: i32 = 650;

pub const SETUP_WIDTH: i32 = 680;
pub const SETUP_HEIGHT: i32 = 646;
const SETUP_INSET: i32 = 26;
const SETUP_TITLE: i32 = 26;
const SETUP_BODY: i32 = 15;

// Spacing: every gap, inset and margin is one of these steps.
pub const SPACE_XXS: i32 = 2;
pub const SPACE_XS: i32 = 4;
pub const SPACE_S: i32 = 6;
pub const SPACE_M: i32 = 8;
pub const SPACE_L: i32 = 12;
pub const SPACE_XL: i32 = 16;

/// How far in from the panel's sides its content starts: the chat's bubbles, the text box, the
/// headers' first and last glyphs, the conversations' names.
pub const EDGE: i32 = SPACE_XL;
/// Between the items in a row.
pub const GAP: i32 = SPACE_M;
/// How far in an agent's task is listed from the conversation that started it.
pub const NEST: i32 = SPACE_L;
/// How far from its right edge a sidebar title too long for its row fades out.
pub const TITLE_FADE: i32 = 2 * SPACE_XL;
pub const ICON: i32 = 16;
/// A sidebar row's time line, as tall as the controls revealed on it, so revealing them keeps the row's height.
pub const ROW_CONTROL: i32 = ICON + 2 * SPACE_XXS;
/// Below each message in the chat, besides the chat's spacing: together they're as tall as its buttons.
pub const MESSAGE_ROOM: i32 = ROW_CONTROL - SPACE_S;
/// Around each thing in a header (an icon by its button's padding, the rest by their margins), and
/// nothing more between them: any two side by side are twice this apart.
pub const ICON_PAD: i32 = SPACE_S;
/// How long a mark takes to fade into another, as the stylesheet's transitions do (ms).
pub const FADE_MS: u32 = 150;
/// The headers' height: a button and its rail-sized clearance above and below.
pub const BAR: i32 = ICON + 2 * ICON_PAD + 2 * RAIL_PAD;
/// The borders' width: the card's, and the lines between its parts.
pub const HAIRLINE: i32 = 1;
/// The headers' sides: their first and last things then sit on EDGE.
pub const BAR_INSET: i32 = EDGE - ICON_PAD;
/// The conversations list's sides, and each row's: a name then starts on EDGE.
pub const LIST_INSET: i32 = SPACE_M;
pub const ROW_INSET: i32 = EDGE - LIST_INSET;
/// Inside a bubble, a text box or a button with words.
pub const FIELD_X: i32 = SPACE_L;
pub const FIELD_Y: i32 = SPACE_M;
pub const ATTACHMENT_SIZE: i32 = 48;

/// The bar showing how full the model's context is, and the mark on it where it's compacted.
pub const CONTEXT_BAR_WIDTH: i32 = 96;
pub const CONTEXT_BAR_HEIGHT: i32 = SPACE_XS;
pub const CONTEXT_MARK_HEIGHT: i32 = SPACE_L;
pub const CONTEXT_MARK_WIDTH: i32 = SPACE_XXS;
/// How far either side of the mark a press takes hold of it.
pub const CONTEXT_MARK_REACH: i32 = SPACE_S;

pub const SIDEBAR_WIDTH: i32 = 210;
/// Around the rail's buttons from its sides.
pub const RAIL_PAD: i32 = SPACE_XS;
/// Between consecutive rail buttons: matches the gap from the header's sidebar toggle across the hairline.
pub const RAIL_GAP: i32 = 2 * RAIL_PAD + HAIRLINE;
/// The rail of the sidebar's sections, left of it, its hairline border and all: a button and its pad
/// either side, so the button sits on whole pixels.
pub const RAIL_WIDTH: i32 = ICON + 2 * ICON_PAD + 2 * RAIL_PAD + HAIRLINE;
/// The mark on a rail button whose section has something unread.
pub const MARK: i32 = SPACE_S;
/// The working indicator's dots, three across an icon's width.
pub const WORKING_DOT: i32 = 3;
/// The dot's working dots: their radius, how far from the disc's centre they sit (just outside its
/// rim), and how far apart they are around it (radians), all before the dot's scale.
pub const DOT_WORKING_RADIUS: f64 = 2.0;
pub const DOT_WORKING_REACH: f64 = 23.75;
pub const DOT_WORKING_APART: f64 = 0.4;
/// The most characters of the harness and model shown, past which it's cut short: so the footer's row fits
/// beside Send, Stop and Pause whatever the font.
pub const MODEL_NAME_CHARS: i32 = 12;
/// The width the sidebar's search input asks for, in characters: less than the sidebar's whatever the font, as it
/// fills that anyway.
pub const SEARCH_CHARS: i32 = 1;
/// The conversation's side of the panel.
pub const CONVERSATION_WIDTH: i32 = 400;
/// The conversation's narrowest, in a window: what the card's hairlines leave it there.
pub const CONVERSATION_NARROWEST: i32 = CONVERSATION_WIDTH - 2 * HAIRLINE;
pub const PANEL_TALLEST: i32 = 740;
/// Leave room for the harness and effort controls when the model list scrolls.
pub const MODEL_LIST_HEIGHT: i32 = PANEL_TALLEST / 2;
/// The conversation's widest, in a window wider than the card: still a readable line.
pub const CONVERSATION_WIDEST: i32 = 900;

/// The tallest a reply's image is drawn, so a tall one doesn't fill the chat.
pub const IMAGE_TALLEST: i32 = 320;

/// A chart's drawing, whatever is in it: as wide as it gets in the card, a readable shape.
pub const CHART_HEIGHT: i32 = 160;

/// The place of a reply's component still to come: a small card's height.
pub const SKELETON_HEIGHT: i32 = 48;

pub const RADIUS_CARD: i32 = 18;
pub const RADIUS_BUBBLE: i32 = 16;
pub const RADIUS_FIELD: i32 = 12;
pub const RADIUS_CONTROL: i32 = 10;
/// A bubble's corner toward who said it.
pub const RADIUS_TAIL: i32 = SPACE_XS;

/// A Settings page's title, clearly above its field labels (TEXT_BODY).
pub const TEXT_TITLE: i32 = 18;
pub const TEXT_BODY: i32 = 13;
pub const TEXT_SMALL: i32 = 12;
pub const TEXT_TINY: i32 = 11;

/// The lengths, by the names the stylesheet uses them by.
const LENGTHS: [(&str, i32); 35] = [
    ("space-xxs", SPACE_XXS), ("space-xs", SPACE_XS), ("space-s", SPACE_S), ("space-m", SPACE_M), ("space-l", SPACE_L),
    ("space-xl", SPACE_XL), ("edge", EDGE), ("gap", GAP), ("icon", ICON), ("row-control", ROW_CONTROL), ("icon-pad", ICON_PAD), ("bar", BAR),
    ("bar-inset", BAR_INSET), ("list-inset", LIST_INSET), ("row-inset", ROW_INSET), ("field-x", FIELD_X), ("field-y", FIELD_Y),
    ("sidebar-width", SIDEBAR_WIDTH), ("conversation-width", CONVERSATION_WIDTH), ("panel-tallest", PANEL_TALLEST),
    ("radius-card", RADIUS_CARD), ("radius-bubble", RADIUS_BUBBLE), ("radius-field", RADIUS_FIELD),
    ("radius-control", RADIUS_CONTROL), ("radius-tail", RADIUS_TAIL),
    ("setup-inset", SETUP_INSET), ("setup-title", SETUP_TITLE), ("setup-body", SETUP_BODY),
    ("text-title", TEXT_TITLE), ("text-body", TEXT_BODY), ("text-small", TEXT_SMALL), ("text-tiny", TEXT_TINY),
    ("hairline", HAIRLINE), ("rail-pad", RAIL_PAD), ("mark", MARK),
];

/// The colour of what Saambha is doing.
pub fn state(state: State) -> Rgba {
    match state {
        State::Ready => READY,
        State::Cold => COLD,
        State::Listening => LISTENING,
        State::Working => WORKING,
        State::Asking => ASKING,
    }
}

/// The stylesheet: the colours defined ahead of it, each var(--name) in it the length of that name, and a
/// reply's components' after it.
pub fn stylesheet() -> String {
    let named = [
        ("ready", READY),
        ("cold", COLD),
        ("listening", LISTENING),
        ("working", WORKING),
        ("asking", ASKING),
        ("stop", STOP),
        ("stop_hover", STOP_HOVER),
        ("surface", SURFACE),
        ("surface_deep", SURFACE_DEEP),
        ("control", CONTROL),
        ("control_hover", CONTROL_HOVER),
        ("border", BORDER),
        ("text", TEXT),
        ("text_muted", TEXT_MUTED),
        ("text_faint", TEXT_FAINT),
        ("accent", ACCENT),
        ("accent_hover", ACCENT_HOVER),
        ("on_accent", ON_ACCENT),
        ("said", SAID),
        ("shadow", SHADOW),
    ];
    let mut css: String = named.iter().map(|(name, color)| format!("@define-color {name} {};\n", color.css())).collect();
    css.push_str(&with_lengths(include_str!("style.css")));
    css.push_str(&json_blocks_gtk::css(&blocks()));
    css
}

/// [css] with each var(--name) the length of that name, in pixels.
fn with_lengths(css: &str) -> String {
    json_blocks_gtk::fill(css, |name| {
        let length = LENGTHS.iter().find(|(known, _)| *known == name).unwrap_or_else(|| panic!("no length --{name} in theme.rs"));
        format!("{}px", length.1)
    })
}

/// The look of a reply's components.
pub fn blocks() -> json_blocks::Theme {
    json_blocks::Theme {
        palette: Palette {
            surface: CONTROL.into(),
            badge: CONTROL_HOVER.into(),
            border: BORDER.into(),
            muted: TEXT_MUTED.into(),
            good: READY.into(),
            warn: ASKING.into(),
            bad: STOP.into(),
            rise: FLASH_RISE.into(),
            fall: FLASH_FALL.into(),
            series: SERIES.map(Into::into),
        },
        spacing: Spacing { xxs: SPACE_XXS, xs: SPACE_XS, s: SPACE_S, m: SPACE_M, l: SPACE_L },
        radii: Radii { card: RADIUS_FIELD, badge: RADIUS_CONTROL },
        card_inset: ROW_INSET,
        hairline: HAIRLINE,
        text_small: TEXT_SMALL,
        text_tiny: TEXT_TINY,
        image_tallest: IMAGE_TALLEST,
        chart_height: CHART_HEIGHT,
        skeleton_height: SKELETON_HEIGHT,
        flash_ms: FLASH_MS,
    }
}

/// Styles the app's windows on [display]: its own look, the same on every desktop.
pub fn apply(display: &gdk::Display) {
    let settings = gtk::Settings::for_display(display);
    settings.set_gtk_theme_name(Some("Adwaita"));
    settings.set_gtk_application_prefer_dark_theme(true);
    // Messages take the keyboard when clicked, for Ctrl+C to copy what's selected in them, without
    // being selected whole when they do.
    settings.set_gtk_label_select_on_focus(false);
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&stylesheet());
    gtk::style_context_add_provider_for_display(display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_from_hex() {
        assert_eq!(Rgba::hex_alpha(0xff8000, 0.5), Rgba { red: 1.0, green: 128.0 / 255.0, blue: 0.0, alpha: 0.5 });
    }

    #[test]
    fn the_stylesheet_names_the_colours() {
        assert!(stylesheet().starts_with("@define-color ready rgba(146, 207, 156, 1);\n"));
    }

    #[test]
    fn the_stylesheet_has_the_lengths_filled_in() {
        assert_eq!(with_lengths("padding: 0 var(--bar-inset); min-height: var(--bar);"), "padding: 0 10px; min-height: 36px;");
        assert!(!stylesheet().contains("var("));
    }

    #[test]
    fn a_replys_components_have_the_panels_look() {
        let css = stylesheet();
        assert!(css.contains(".ui-table {\n  border: 1px solid rgb(61,61,61);\n  border-radius: 12px;"), "{css}");
    }

    // COMP-17
    #[test]
    fn a_charts_series_are_seen_on_light_and_dark() {
        let light = |color: Rgba| {
            let linear = |part: f64| if part <= 0.04045 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) };
            0.2126 * linear(color.red) + 0.7152 * linear(color.green) + 0.0722 * linear(color.blue)
        };
        let contrast = |a: Rgba, b: Rgba| (light(a).max(light(b)) + 0.05) / (light(a).min(light(b)) + 0.05);
        for (i, color) in SERIES.into_iter().enumerate() {
            for behind in [Rgba::hex(0xffffff), SURFACE, CONTROL] {
                assert!(contrast(color, behind) >= 3.0, "series {i} is {} on {behind:?}", contrast(color, behind));
            }
        }
    }

    #[test]
    fn every_length_is_used() {
        let css = include_str!("style.css");
        let code = [
            include_str!("panel.rs"), include_str!("panel/build.rs"), include_str!("panel/composer.rs"),
            include_str!("desktop.rs"), include_str!("icon.rs"), include_str!("logs.rs"),
        ].concat();
        let theme = include_str!("theme.rs");
        for (name, _) in LENGTHS {
            let constant = name.to_uppercase().replace('-', "_");
            let derived = theme.matches(&format!("= {constant};")).count() + theme.matches(&format!(" {constant} ")).count() > 0;
            assert!(css.contains(&format!("var(--{name})")) || code.contains(&format!("theme::{constant}")) || derived, "--{name} isn't used");
        }
    }

    #[test]
    fn halfway_between_two_colours() {
        assert_eq!(Rgba::hex(0x000000).mix(Rgba::hex_alpha(0xffffff, 0.0), 0.5), Rgba { red: 0.5, green: 0.5, blue: 0.5, alpha: 0.5 });
    }
}
