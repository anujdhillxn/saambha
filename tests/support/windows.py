"""The app's windows as the window manager sees them, on the X display (WIN-*).

    windows.py <pid> list                 its top-level windows, as JSON: id, title, shown, x, y, width,
                                          height, icon (whether it has one), fullscreen, maximized,
                                          decorated (whether it asks the window manager for a title bar
                                          of its own: _MOTIF_WM_HINTS doesn't turn decorations off)
    windows.py <pid> key <id> <keysym>    focuses window <id> and presses <keysym> (F11, Escape) on it
    windows.py <pid> close <id>           asks window <id> to close, as its title bar's close button does
    windows.py <pid> move <id> <x> <y> <width> <height>   moves and resizes it, as dragging it would
    windows.py <pid> maximize <id>        maximizes it, as its title bar's maximize button does
    windows.py <pid> drag <id> <x> <y> <dx> <dy>   drags with the mouse from <x>,<y> in window <id> by <dx>,<dy>
    windows.py wm                         whether a window manager runs (exits 1 if not)

AT-SPI gives no screen positions under GTK 4 (only positions within a window), so this asks X (python-xlib).
"""
import json
import sys
import time

from Xlib import X, XK, Xatom, display, protocol
from Xlib.error import BadWindow, BadDrawable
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
        try:
            children = window.query_tree().children
        except (BadWindow, BadDrawable):
            return
        for child in children:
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
        "decorated": decorated(window),
        "maximized": {"_NET_WM_STATE_MAXIMIZED_VERT", "_NET_WM_STATE_MAXIMIZED_HORZ"} <= state,
    }


def decorated(window):
    """Whether it leaves the window manager to draw its title bar: no _MOTIF_WM_HINTS turning decorations
    (flag 2) off, and no _GTK_FRAME_EXTENTS (a toolkit drawing its own)."""
    if prop(window, "_GTK_FRAME_EXTENTS") is not None:
        return False
    hints = prop(window, "_MOTIF_WM_HINTS")
    return not (hints is not None and len(hints) >= 3 and hints[0] & 2 and hints[2] == 0)


def fixed(window):
    """Whether its size hints say it can't be resized."""
    try:
        hints = window.get_wm_normal_hints()
    except Exception:
        return False
    if not hints:
        return False
    return bool(hints.flags & 16 and hints.flags & 32) and (hints.min_width, hints.min_height) == (hints.max_width, hints.max_height)


def main(pid, command=None, *args):
    if pid == "wm":
        return 0 if prop(root, "_NET_SUPPORTING_WM_CHECK") is not None else 1
    pid = int(pid)
    if command == "list":
        visible = []
        for window in tops(pid):
            try:
                visible.append(describe(window))
            except (BadWindow, BadDrawable):
                continue  # destroyed between query_tree and the last property read
        print(json.dumps(visible))
        return 0
    if command == "close-chat":
        for candidate in tops(pid):
            info = describe(candidate)
            if info["shown"] and info["title"] == "Saambha" and "_NET_WM_WINDOW_TYPE_DOCK" not in info["type"]:
                return main(pid, "close", candidate.id)
        return 2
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
    if command == "drag":
        x, y, dx, dy = map(int, args[1:5])
        at = window.translate_coords(root, 0, 0)
        x, y = x - at.x, y - at.y
        xtest.fake_input(d, X.MotionNotify, x=x, y=y)
        d.sync()
        time.sleep(0.2)
        xtest.fake_input(d, X.ButtonPress, 1)
        d.sync()
        time.sleep(0.2)
        for step in range(1, 21):
            xtest.fake_input(d, X.MotionNotify, x=x + dx * step // 20, y=y + dy * step // 20)
            d.sync()
            time.sleep(0.03)
        time.sleep(0.3)
        xtest.fake_input(d, X.ButtonRelease, 1)
        d.sync()
        time.sleep(0.5)
        xtest.fake_input(d, X.MotionNotify, x=0, y=0)
        d.sync()
        return 0
    raise SystemExit(f"unknown command {command}")


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:]))
