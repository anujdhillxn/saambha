//! The chat in an ordinary window, out of its card: titled Saambha, with the app's icon, moved, resized,
//! maximized and made fullscreen as any other, and where it was left (and whether the chat was in it)
//! kept for next time.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, glib};

use crate::ui::layout::Point;
use crate::ui::saved::Saved;
use crate::ui::theme;
use crate::ui::x11;

/// The app's id, which its icon and desktop entry are named by (see scripts/install.sh).
pub const ICON: &str = "dev.saambha.desktop";
/// The app's icon, at the sizes title bars, Alt+Tab and docks ask for.
const ICONS: [&[u8]; 5] = [
    include_bytes!("../../icons/icon-16.png"), include_bytes!("../../icons/icon-32.png"), include_bytes!("../../icons/icon-48.png"),
    include_bytes!("../../icons/icon-64.png"), include_bytes!("../../icons/icon-128.png"),
];
/// After the window's size last changes, before it's kept: not at every step of a drag.
const KEEP_AFTER: Duration = Duration::from_millis(500);

/// What's kept of the window.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Placement {
    /// Whether the chat is in it.
    pub windowed: bool,
    pub width: i32,
    pub height: i32,
    /// Where it was, where the window manager lets an app say (X11).
    pub at: Option<Point>,
    pub maximized: bool,
}

impl Default for Placement {
    /// At first as big as the card with the conversations listed.
    fn default() -> Self {
        Placement {
            windowed: false,
            width: theme::CONVERSATION_WIDTH + theme::SIDEBAR_WIDTH,
            height: theme::PANEL_TALLEST,
            at: None,
            maximized: false,
        }
    }
}

/// Whether the window is to be fullscreen after [key], if it changes: F11 toggles it, Escape leaves it.
pub fn fullscreen_after(key: gdk::Key, fullscreen: bool) -> Option<bool> {
    match key {
        gdk::Key::F11 => Some(!fullscreen),
        gdk::Key::Escape if fullscreen => Some(false),
        _ => None,
    }
}

/// The space either side of the conversation, in a side [width] pixels wide: it stays a readable width, centred.
pub fn column_margin(width: i32) -> i32 {
    ((width - theme::CONVERSATION_WIDEST) / 2).max(0)
}

/// Pictures, each its width, height and pixels (4 bytes each, blue, green, red and alpha, not
/// premultiplied), as _NET_WM_ICON has them: each its width, its height, then its pixels as ARGB numbers.
fn wm_icon<'a>(pictures: impl IntoIterator<Item = (usize, usize, &'a [u8])>) -> Vec<std::ffi::c_long> {
    pictures.into_iter().flat_map(|(width, height, pixels)| {
        let argb = pixels.as_chunks::<4>().0.iter().map(|p| std::ffi::c_long::from(u32::from_le_bytes(*p)));
        [width as std::ffi::c_long, height as std::ffi::c_long].into_iter().chain(argb).collect::<Vec<_>>()
    }).collect()
}

/// The app's icon, for X11's _NET_WM_ICON.
fn app_icon() -> Vec<std::ffi::c_long> {
    let pictures: Vec<(usize, usize, Vec<u8>)> = ICONS.iter().map(|png| {
        let texture = gdk::Texture::from_bytes(&glib::Bytes::from_static(png)).expect("the app's icon is a PNG");
        let mut downloader = gdk::TextureDownloader::new(&texture);
        downloader.set_format(gdk::MemoryFormat::B8g8r8a8);
        let (bytes, stride) = downloader.download_bytes();
        let (width, height) = (texture.width() as usize, texture.height() as usize);
        let pixels = bytes.chunks(stride).take(height).flat_map(|row| &row[..4 * width]).copied().collect();
        (width, height, pixels)
    }).collect();
    wm_icon(pictures.iter().map(|(width, height, pixels)| (*width, *height, pixels.as_slice())))
}

pub struct ChatWindow {
    window: gtk::ApplicationWindow,
    saved: Saved<Placement>,
    placement: Cell<Placement>,
    keeping: RefCell<Option<glib::SourceId>>,
}

impl ChatWindow {
    /// The window, not shown yet; [closed] is told when it's closed from its title bar, and [resized]
    /// its width whenever its size changes.
    pub fn new(app: &gtk::Application, saved: Saved<Placement>, closed: impl Fn() + 'static, resized: impl Fn(i32) + 'static) -> Rc<Self> {
        let placement = saved.load().unwrap_or_default();
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("Saambha")
            .icon_name(ICON)
            .default_width(placement.width)
            .default_height(placement.height)
            .build();
        let me = Rc::new(ChatWindow { window, saved, placement: Cell::new(placement), keeping: RefCell::default() });
        me.window.connect_close_request(move |_| {
            closed();
            glib::Propagation::Stop
        });
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(|controller, key, _, _| {
            let window = controller.widget().and_downcast::<gtk::Window>().expect("the window");
            match fullscreen_after(key, window.is_fullscreen()) {
                Some(fullscreen) => {
                    window.set_fullscreened(fullscreen);
                    glib::Propagation::Stop
                }
                None => glib::Propagation::Proceed,
            }
        });
        me.window.add_controller(keys);
        let resized = Rc::new(resized);
        me.window.connect_realize(move |window| {
            let resized = resized.clone();
            window.surface().expect("a realized window").connect_layout(move |_, width, _| resized(width));
            if x11::is_x11(window.upcast_ref()) {
                x11::set_icon(window.upcast_ref(), &app_icon());
            }
        });
        // Asked as it's mapped: a window manager can ignore where an unmapped window asks to go.
        me.window.connect_map(glib::clone!(#[weak] me, move |window| {
            if let Some(at) = me.placement.get().at.filter(|_| x11::is_x11(window.upcast_ref())) {
                x11::place(window.upcast_ref(), at.x, at.y);
            }
        }));
        for property in ["default-width", "default-height", "maximized"] {
            me.window.connect_notify_local(Some(property), glib::clone!(#[weak] me, move |_, _| me.keep_soon()));
        }
        me
    }

    /// Whether the chat was in the window when last kept.
    pub fn windowed(&self) -> bool {
        self.placement.get().windowed
    }

    pub fn width(&self) -> i32 {
        self.window.width()
    }

    /// Shows [chat] in the window, at the size, place and state it was left in.
    pub fn show(&self, chat: &impl IsA<gtk::Widget>) {
        let placement = self.placement.get();
        self.window.set_child(Some(chat));
        self.window.set_default_size(placement.width, placement.height);
        self.window.set_maximized(placement.maximized);
        self.window.present();
        self.keep(true, false); // where it is, once the window manager has put it
    }

    /// Takes the chat out of the window, and puts the window away.
    pub fn hide(&self) {
        self.keep(false, true);
        self.window.set_fullscreened(false);
        self.window.set_visible(false);
        self.window.set_child(None::<&gtk::Widget>);
    }

    /// Brings the window to the front, with the keyboard.
    pub fn raise(&self) {
        self.window.present();
        if x11::is_x11(self.window.upcast_ref()) {
            x11::activate(self.window.upcast_ref()); // as present() alone, the window manager can refuse it
        }
    }

    /// Keeps where the window is now, as Saambha quits: a window that's only moved isn't kept otherwise.
    pub fn keep_now(&self) {
        if self.window.is_visible() {
            self.keep(true, true);
        }
    }

    fn keep_soon(self: &Rc<Self>) {
        if let Some(pending) = self.keeping.take() {
            pending.remove();
        }
        let me = Rc::downgrade(self);
        let pending = glib::timeout_add_local_once(KEEP_AFTER, move || {
            if let Some(me) = me.upgrade() {
                me.keeping.take();
                me.keep(me.window.is_visible(), true);
            }
        });
        self.keeping.replace(Some(pending));
    }

    /// Keeps whether the chat's in the window and, if [measured], where the window is.
    fn keep(&self, windowed: bool, measured: bool) {
        let mut placement = self.placement.get();
        placement.windowed = windowed;
        if measured && self.window.is_visible() {
            let (width, height) = self.window.default_size(); // its size when not maximized or fullscreen
            placement.width = width;
            placement.height = height;
            placement.maximized = self.window.is_maximized();
            if self.window.is_realized() && x11::is_x11(self.window.upcast_ref()) && !placement.maximized && !self.window.is_fullscreen() {
                let (x, y) = x11::origin(self.window.upcast_ref());
                placement.at = Some(Point { x, y });
            }
        }
        if self.saved.load() != Some(placement) {
            self.placement.set(placement);
            self.saved.save(&placement);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_is_each_size_then_its_pixels_as_argb() {
        let red = [0x00, 0x00, 0xff, 0x80]; // blue, green, red, alpha
        let two = [0x01, 0x02, 0x03, 0xff, 0x00, 0x00, 0x00, 0x00];

        assert_eq!(wm_icon([(1, 1, &red[..]), (2, 1, &two[..])]), vec![1, 1, 0x80ff_0000, 2, 1, 0xff03_0201, 0]);
    }

    #[test]
    fn the_apps_icon_comes_at_each_size() {
        let icon = app_icon();
        let mut sizes = Vec::new();
        let mut at = 0;
        while at < icon.len() {
            sizes.push((icon[at], icon[at + 1]));
            at += 2 + (icon[at] * icon[at + 1]) as usize;
        }
        assert_eq!(sizes, vec![(16, 16), (32, 32), (48, 48), (64, 64), (128, 128)]);
    }

    #[test]
    fn f11_toggles_fullscreen() {
        assert_eq!(fullscreen_after(gdk::Key::F11, false), Some(true));
        assert_eq!(fullscreen_after(gdk::Key::F11, true), Some(false));
    }

    #[test]
    fn escape_only_leaves_fullscreen() {
        assert_eq!(fullscreen_after(gdk::Key::Escape, true), Some(false));
        assert_eq!(fullscreen_after(gdk::Key::Escape, false), None);
        assert_eq!(fullscreen_after(gdk::Key::a, true), None);
    }

    #[test]
    fn the_conversation_is_centred_at_its_widest_in_a_wide_window() {
        assert_eq!(column_margin(theme::CONVERSATION_WIDEST + 200), 100);
    }

    #[test]
    fn the_conversation_fills_a_narrow_window() {
        assert_eq!(column_margin(theme::CONVERSATION_WIDEST), 0);
        assert_eq!(column_margin(theme::CONVERSATION_WIDTH), 0);
    }

    #[test]
    fn the_window_starts_the_cards_size_with_the_chat_in_the_card() {
        let placement = Placement::default();
        assert!(!placement.windowed && !placement.maximized && placement.at.is_none());
        assert_eq!((placement.width, placement.height), (theme::CONVERSATION_WIDTH + theme::SIDEBAR_WIDTH, theme::PANEL_TALLEST));
    }

    #[test]
    fn whats_kept_comes_back() {
        let path = std::env::temp_dir().join(format!("saambha-chat-window-{}/window.json", std::process::id()));
        let saved = Saved::new(path);
        let placement = Placement { windowed: true, width: 1200, height: 800, at: Some(Point { x: 40, y: 30 }), maximized: true };

        saved.save(&placement);

        assert_eq!(saved.load(), Some(placement));
    }
}
