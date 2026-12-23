"""DOT-5: paste a solid-colour picture, or look for its thumbnail on the isolated desktop."""
import sys

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, GdkPixbuf, GLib, Gtk
from windows import X, XK, d, tops, xtest

pid, action, colour = sys.argv[1:]
rgb = bytes.fromhex(colour)
if action == "visible":
    root = Gdk.get_default_root_window()
    shot = Gdk.pixbuf_get_from_window(root, 0, 0, root.get_width(), root.get_height())
    # Look for several solid horizontal runs rather than incidental individual pixels.
    count = shot.get_pixels().count(rgb * 6)
    print(f"Found {count} runs of six #{colour} pixels")
    sys.exit(0 if count >= 6 else 1)

card = next(w for w in tops(int(pid)) if w.get_attributes().map_state == X.IsViewable
            and w.get_geometry().width > 128)
card.set_input_focus(X.RevertToParent, X.CurrentTime)
d.sync()
image = GdkPixbuf.Pixbuf.new(GdkPixbuf.Colorspace.RGB, False, 8, 96, 96)
image.fill(int(colour + "ff", 16))
clipboard = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
clipboard.set_image(image)


def paste():
    for key, event in (("Control_L", X.KeyPress), ("v", X.KeyPress),
                       ("v", X.KeyRelease), ("Control_L", X.KeyRelease)):
        xtest.fake_input(d, event, d.keysym_to_keycode(XK.string_to_keysym(key)))
    d.sync()
    return False


GLib.timeout_add(200, paste)
GLib.timeout_add(1500, Gtk.main_quit)
Gtk.main()
