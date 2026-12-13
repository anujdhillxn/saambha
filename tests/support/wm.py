"""A stand-in window manager for an X display that has none (xvfb), so the chat's window can be checked as an
ordinary window (WIN-*): it maps and places windows as they ask, makes them fullscreen and maximized when
they ask over _NET_WM_STATE (as GTK does), moves them as dragged when they ask over _NET_WM_MOVERESIZE,
iconifies (unmaps) them when they ask over WM_CHANGE_STATE, raises and focuses them over _NET_ACTIVE_WINDOW, and logs every
window that comes on screen, so a test can tell what showed even for a moment.

    wm.py <log>     runs until killed; prints "ready" once it manages the display; exits 3 if a window
                    manager already runs. Each line of <log> is JSON: {"id", "pid", "type", "width", "height"}.
"""
import json
import sys
import time

from Xlib import X, Xatom, display, error

d = display.Display()
screen = d.screen()
root = screen.root
W, H = screen.width_in_pixels, screen.height_in_pixels


def atom(name):
    return d.intern_atom(name)


STATE, FULL, MAXV, MAXH = (atom(n) for n in ("_NET_WM_STATE", "_NET_WM_STATE_FULLSCREEN", "_NET_WM_STATE_MAXIMIZED_VERT", "_NET_WM_STATE_MAXIMIZED_HORZ"))
ACTIVE, TYPE = atom("_NET_ACTIVE_WINDOW"), atom("_NET_WM_WINDOW_TYPE")
MOVERESIZE, CHANGE_STATE, WM_STATE = atom("_NET_WM_MOVERESIZE"), atom("WM_CHANGE_STATE"), atom("WM_STATE")
saved = {}  # window id: its geometry before it went fullscreen or maximized


def prop(window, name):
    try:
        got = window.get_full_property(name, X.AnyPropertyType)
    except error.XError:
        return []
    return list(got.value) if got else []


def geometry(window):
    g = window.get_geometry()
    return g.x, g.y, g.width, g.height


def apply_state(window, states):
    states = [s for s in states if s]
    big = FULL in states or (MAXV in states and MAXH in states)
    if big:
        if window.id not in saved:
            saved[window.id] = geometry(window)
        window.configure(x=0, y=0, width=W, height=H)
        window.configure(stack_mode=X.Above)
    elif window.id in saved:
        x, y, w, h = saved.pop(window.id)
        window.configure(x=x, y=y, width=w, height=h)
    window.change_property(STATE, Xatom.ATOM, 32, states)


def move(window, x0, y0):
    """Moves [window] with the pointer from [x0], [y0] (on screen) until its buttons are let go."""
    try:
        sx, sy, _, _ = geometry(window)
    except error.XError:
        return
    while True:
        p = root.query_pointer()
        if not p.mask & (X.Button1Mask | X.Button2Mask | X.Button3Mask):
            return  # let go: where it was let go is where it stays
        window.configure(x=sx + p.root_x - x0, y=sy + p.root_y - y0)
        d.sync()
        time.sleep(0.02)


def log(path, window):
    try:
        g = window.get_geometry()
        pid = prop(window, atom("_NET_WM_PID"))
        kinds = [d.get_atom_name(k) for k in prop(window, TYPE)]
    except error.XError:
        return
    with open(path, "a") as out:
        out.write(json.dumps({"id": window.id, "pid": pid[0] if pid else None, "type": kinds, "width": g.width, "height": g.height}) + "\n")


def main(path):
    caught = []
    d.set_error_handler(lambda err, *_: caught.append(err))
    root.change_attributes(event_mask=X.SubstructureRedirectMask | X.SubstructureNotifyMask)
    d.sync()
    if caught:
        return 3
    d.set_error_handler(lambda *_: None)  # windows come and go under it
    check = root.create_window(-1, -1, 1, 1, 0, screen.root_depth)
    for window in (root, check):
        window.change_property(atom("_NET_SUPPORTING_WM_CHECK"), Xatom.WINDOW, 32, [check.id])
    check.change_property(atom("_NET_WM_NAME"), atom("UTF8_STRING"), 8, b"tests/support/wm.py")
    root.change_property(atom("_NET_SUPPORTED"), Xatom.ATOM, 32, [STATE, FULL, MAXV, MAXH, ACTIVE, TYPE, MOVERESIZE, atom("_NET_WM_NAME"), atom("_NET_WM_STATE_SKIP_TASKBAR")])
    d.sync()
    print("ready", flush=True)
    while True:
        event = d.next_event()
        if event.type == X.MapRequest:
            window = event.window
            states = prop(window, STATE)
            if FULL in states or (MAXV in states and MAXH in states):
                apply_state(window, states)
            window.map()
            if atom("_NET_WM_WINDOW_TYPE_DOCK") not in prop(window, TYPE):
                window.set_input_focus(X.RevertToPointerRoot, X.CurrentTime)
        elif event.type == X.MapNotify:
            log(path, event.window)
        elif event.type == X.ConfigureRequest:
            changes = {}
            for bit, name in ((X.CWX, "x"), (X.CWY, "y"), (X.CWWidth, "width"), (X.CWHeight, "height"), (X.CWBorderWidth, "border_width")):
                if event.value_mask & bit:
                    changes[name] = getattr(event, name)
            if event.value_mask & X.CWStackMode:
                changes["stack_mode"] = event.stack_mode
            if event.window.id in saved and FULL in prop(event.window, STATE):
                changes = {k: v for k, v in changes.items() if k not in ("x", "y", "width", "height")}
            if changes:
                event.window.configure(**changes)
        elif event.type == X.ClientMessage and event.client_type == STATE:
            action, first, second = event.data[1][:3]
            states = prop(event.window, STATE)
            for s in (first, second):
                if not s:
                    continue
                on = s in states
                if action == 1 or (action == 2 and not on):
                    states = states + [s] if not on else states
                elif on:
                    states = [x for x in states if x != s]
            apply_state(event.window, states)
        elif event.type == X.ClientMessage and event.client_type == MOVERESIZE and event.data[1][2] in (8, 10):
            move(event.window, event.data[1][0], event.data[1][1])
        elif event.type == X.ClientMessage and event.client_type == CHANGE_STATE and event.data[1][0] == 3:
            event.window.unmap()
            event.window.change_property(WM_STATE, WM_STATE, 32, [3, 0])
        elif event.type == X.ClientMessage and event.client_type == ACTIVE:
            event.window.map()
            event.window.configure(stack_mode=X.Above)
            event.window.set_input_focus(X.RevertToPointerRoot, X.CurrentTime)
            root.change_property(ACTIVE, Xatom.WINDOW, 32, [event.window.id])
        elif event.type == X.DestroyNotify:
            saved.pop(event.window.id, None)
        d.flush()


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
