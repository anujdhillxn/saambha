"""The app's windows as the window manager sees them, on the X display (WIN-*).

    windows.py <pid> list                 its top-level windows, as JSON: id, title, shown, x, y, width,
                                          height, icon (whether it has one), fullscreen, maximized
    windows.py <pid> key <id> <keysym>    focuses window <id> and presses <keysym> (F11, Escape) on it
    windows.py <pid> close <id>           asks window <id> to close, as its title bar's close button does
    windows.py <pid> move <id> <x> <y> <width> <height>   moves and resizes it, as dragging it would
    windows.py <pid> maximize <id>        maximizes it, as its title bar's maximize button does
    windows.py <pid> ink <id> <from> <to> [<png>] the leftmost and rightmost columns of window <id>, between
                                          <from> and <to> (fractions of its height), that differ from its
                                          own background (as at its left side), as JSON {"left", "right"} (x within the window)
    windows.py wm                         whether a window manager runs (exits 1 if not)

AT-SPI gives no positions under GTK 4, so this asks X (python-xlib) instead.
"""
import json
from collections import Counter
import sys
import time

from Xlib import X, XK, Xatom, display, protocol
from Xlib.ext import xtest

d = display.Display()
root = d.screen().root


def atom(name):
    return d.intern_atom(name)


def prop(window, name, kind=X.AnyPropertyType):
    try:
        got = window.get_full_property(atom(name), kind)
    except Exception:
        return None
    return got.value if got else None


def tops(pid):
    """The app's top-level windows: those whose _NET_WM_PID is [pid], or their frames' children."""
    found = []

    def walk(window, depth):
        for child in window.query_tree().children:
            owner = prop(child, "_NET_WM_PID")
            if owner is not None and len(owner) and owner[0] == pid:
                found.append(child)
            elif depth < 2:  # under a window manager's frame
                walk(child, depth + 1)

    walk(root, 0)
    return found


def describe(window):
    attrs = window.get_attributes()
    geometry = window.get_geometry()
    at = window.translate_coords(root, 0, 0)
    title = prop(window, "_NET_WM_NAME") or prop(window, "WM_NAME") or b""
    title = title.decode() if isinstance(title, bytes) else str(title)
    states = prop(window, "_NET_WM_STATE") or []
    names = {atom(n): n for n in ("_NET_WM_STATE_FULLSCREEN", "_NET_WM_STATE_MAXIMIZED_VERT", "_NET_WM_STATE_MAXIMIZED_HORZ")}
    state = {names[s] for s in states if s in names}
    kinds = prop(window, "_NET_WM_WINDOW_TYPE") or []
    return {
        "id": window.id,
        "title": title,
        "shown": attrs.map_state == X.IsViewable,
        "x": -at.x, "y": -at.y, "width": geometry.width, "height": geometry.height,
        "icon": bool(prop(window, "_NET_WM_ICON")),
        "type": [d.get_atom_name(k) for k in kinds],
        "skip_taskbar": atom("_NET_WM_STATE_SKIP_TASKBAR") in states,
        "fullscreen": "_NET_WM_STATE_FULLSCREEN" in state,
        "fixed": fixed(window),
        "maximized": {"_NET_WM_STATE_MAXIMIZED_VERT", "_NET_WM_STATE_MAXIMIZED_HORZ"} <= state,
    }


def fixed(window):
    """Whether its size hints say it can't be resized."""
    try:
        hints = window.get_wm_normal_hints()
    except Exception:
        return False
    if not hints:
        return False
    return bool(hints.flags & 16 and hints.flags & 32) and (hints.min_width, hints.min_height) == (hints.max_width, hints.max_height)


def ink(window, top, bottom):
    g = window.get_geometry()
    y0, y1 = int(g.height * top), int(g.height * bottom)
    image = window.get_image(0, y0, g.width, y1 - y0, X.ZPixmap, 0xFFFFFFFF)
    data, stride = image.data, len(image.data) // (y1 - y0)
    px = lambda x, y: tuple(data[y * stride + x * 4: y * stride + x * 4 + 3])
    edge = 24  # a scroll bar, the window's border
    # The window's own background: what's at its left side, outside anything laid in it.
    bg = Counter(px(x, y) for y in range(0, y1 - y0, 2) for x in range(edge, edge + 4)).most_common(1)[0][0]
    cols = [x for x in range(edge, g.width - edge) if any(sum(abs(a - b) for a, b in zip(px(x, y), bg)) > 24 for y in range(0, y1 - y0, 2))]
    if len(sys.argv) > 6:  # keep what was measured, to look at
        import gi
        gi.require_version("GdkPixbuf", "2.0")
        from gi.repository import GdkPixbuf, GLib
        rgb = GLib.Bytes.new(bytes(b for y in range(y1 - y0) for x in range(g.width) for b in px(x, y)[::-1]))  # X gives BGR
        GdkPixbuf.Pixbuf.new_from_bytes(rgb, GdkPixbuf.Colorspace.RGB, False, 8, g.width, y1 - y0, g.width * 3).savev(sys.argv[6], "png", [], [])
    return {"left": min(cols) if cols else None, "right": max(cols) if cols else None, "width": g.width}


def main(pid, command=None, *args):
    if pid == "wm":
        return 0 if prop(root, "_NET_SUPPORTING_WM_CHECK") is not None else 1
    pid = int(pid)
    if command == "list":
        print(json.dumps([describe(w) for w in tops(pid)]))
        return 0
    window = d.create_resource_object("window", int(args[0]))
    if command == "key":
        window.set_input_focus(X.RevertToParent, X.CurrentTime)
        d.sync()
        time.sleep(0.2)
        code = d.keysym_to_keycode(XK.string_to_keysym(args[1]))
        xtest.fake_input(d, X.KeyPress, code)
        xtest.fake_input(d, X.KeyRelease, code)
        d.sync()
        return 0
    if command == "ink":
        print(json.dumps(ink(window, float(args[1]), float(args[2]))))
        return 0
    if command == "maximize":
        event = protocol.event.ClientMessage(window=window, client_type=atom("_NET_WM_STATE"),
                                             data=(32, [1, atom("_NET_WM_STATE_MAXIMIZED_VERT"), atom("_NET_WM_STATE_MAXIMIZED_HORZ"), 1, 0]))
        root.send_event(event, event_mask=X.SubstructureRedirectMask | X.SubstructureNotifyMask)
        d.sync()
        return 0
    if command == "close":
        event = protocol.event.ClientMessage(window=window, client_type=atom("WM_PROTOCOLS"),
                                             data=(32, [atom("WM_DELETE_WINDOW"), X.CurrentTime, 0, 0, 0]))
        window.send_event(event)
        d.sync()
        return 0
    if command == "move":
        x, y, w, h = map(int, args[1:5])
        window.configure(x=x, y=y, width=w, height=h)
        d.sync()
        return 0
    raise SystemExit(f"unknown command {command}")


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:]))
