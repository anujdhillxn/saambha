"""Takes keyboard focus away from a process's windows, then gives it back, on the X display in DISPLAY, so the
process sees its window lose and regain focus (as when the user switches to another window and back).

    focus.py <pid>   exits 0 once focus is back on the pid's largest mapped top-level window; 1 if it has none.
"""
import sys
import time

from Xlib import X, display, error

d = display.Display()
root = d.screen().root
PID = d.intern_atom("_NET_WM_PID")


def windows(window):
    try:
        children = window.query_tree().children
    except error.XError:
        return
    for child in children:
        yield child
        yield from windows(child)


def own(pid):
    found = []
    for w in windows(root):
        try:
            got = w.get_full_property(PID, X.AnyPropertyType)
            if got and got.value[0] == pid and w.get_attributes().map_state == X.IsViewable:
                g = w.get_geometry()
                found.append((g.width * g.height, w))
        except error.XError:
            continue
    return max(found, key=lambda f: f[0])[1] if found else None


def main(pid):
    target = own(pid)
    if target is None:
        return 1
    other = root.create_window(0, 0, 10, 10, 0, X.CopyFromParent, override_redirect=True)
    other.map()
    d.sync()
    time.sleep(0.2)
    other.set_input_focus(X.RevertToPointerRoot, X.CurrentTime)
    d.sync()
    time.sleep(0.5)
    target.set_input_focus(X.RevertToPointerRoot, X.CurrentTime)
    d.sync()
    other.destroy()
    d.sync()
    return 0


sys.exit(main(int(sys.argv[1])))
