"""Whether the app's main loop keeps going while conversations are opened from its sidebar (CHAT-3).

    stall.py <pid> <idle-seconds> <after-seconds> <word>...

Measures how fast the app's main loop answers, first left alone for <idle-seconds>, then while it clicks,
one after another, the sidebar button whose name holds each <word> (a conversation), watching
<after-seconds> after each click. Two probes, both answered only by the app's main loop (GTK 4):
  - X: _NET_WM_PING to each of its top-level windows that takes it, as a window manager checks an app is
    alive; the reply comes from its event loop.
  - AT-SPI: reading what its command field holds, as a screen reader would; GTK 4 answers on its main loop.
Prints JSON: {"idle": {"ping", "atspi"}, "opening": {"ping", "atspi"}} (the worst wait, in seconds, or
null if that probe got no answer at all), "clicks" (each click's word and how long its click took to be
taken), "missing" (words with no button on screen) and "pinged" (how many windows took pings).
"""
import json
import sys
import threading
import time
import warnings

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi  # noqa: E402
from Xlib import X, display, protocol
from Xlib.ext import xtest  # noqa: E402

warnings.simplefilter("ignore", DeprecationWarning)

TIMEOUT = 3.0  # a ping unanswered this long counts as a wait this long


def app(pid):
    desktop = Atspi.get_desktop(0)
    for i in range(desktop.get_child_count()):
        child = desktop.get_child_at_index(i)
        if child is not None and child.get_process_id() == pid:
            return child
    return None


def showing(node):
    if node is None or not node.get_state_set().contains(Atspi.StateType.SHOWING):
        return
    yield node
    for i in range(node.get_child_count()):
        yield from showing(node.get_child_at_index(i))


def everything(root):
    for i in range(root.get_child_count()):
        yield from showing(root.get_child_at_index(i))


class Pinger(threading.Thread):
    """Pings the app's windows one at a time, as fast as they answer, keeping the worst wait per phase."""

    def __init__(self, pid):
        super().__init__(daemon=True)
        self.d = display.Display()
        self.root = self.d.screen().root
        self.root.change_attributes(event_mask=X.SubstructureNotifyMask)  # replies come to the root
        self.protocols = self.d.intern_atom("WM_PROTOCOLS")
        self.ping = self.d.intern_atom("_NET_WM_PING")
        self.all = self.tops(pid)
        self.windows = [w for w in self.all if self.ping in (w.get_wm_protocols() or [])]
        self.worst = {}
        self.phase = "idle"
        self.stop = False

    def tops(self, pid):
        found = []
        pid_atom = self.d.intern_atom("_NET_WM_PID")

        def walk(window, depth):
            for child in window.query_tree().children:
                try:
                    owner = child.get_full_property(pid_atom, X.AnyPropertyType)
                except Exception:
                    owner = None
                if owner is not None and len(owner.value) and owner.value[0] == pid:
                    found.append(child)
                elif depth < 2:
                    walk(child, depth + 1)

        walk(self.root, 0)
        return found

    def run(self):
        stamp = 1
        while not self.stop and self.windows:
            for window in self.windows:
                stamp += 1
                phase = self.phase
                event = protocol.event.ClientMessage(window=window, client_type=self.protocols,
                                                     data=(32, [self.ping, stamp, window.id, 0, 0]))
                sent = time.monotonic()
                window.send_event(event)
                self.d.flush()
                waited = TIMEOUT
                while time.monotonic() - sent < TIMEOUT:
                    if self.d.pending_events():
                        reply = self.d.next_event()
                        if (reply.type == X.ClientMessage and reply.client_type == self.protocols
                                and reply.data[1][0] == self.ping and reply.data[1][1] == stamp):
                            waited = time.monotonic() - sent
                            break
                    else:
                        time.sleep(0.0005)
                self.worst[phase] = max(self.worst.get(phase, 0.0), waited)
            time.sleep(0.003)


def field(root):
    for node in everything(root):
        if node.get_role_name() == "text" and node.get_editable_text_iface() is not None:
            return node
    return None


def lineage(node):
    out = []
    while node is not None and node.get_role_name() != "frame":
        out.append(node)
        node = node.get_parent()
    return out


def actionable(node):
    action = node.get_action_iface()
    return action is not None and action.get_n_actions() > 0


CLICKABLE = ("button", "push button", "list item", "row", "toggle button")


def button(root, word):
    """What a person clicks to open the sidebar's conversation showing [word]: the row or button holding the
    first thing on screen (the sidebar comes before the conversation) whose name holds it."""
    for node in everything(root):
        if word in (node.get_name() or ""):
            return next((n for n in lineage(node) if n.get_role_name() in CLICKABLE), None)
    return None


def click(node, mouse):
    """Clicks [node] with the mouse, as a person does: at its middle, in the app's window its frame is."""
    e = node.get_extents(Atspi.CoordType.WINDOW)
    frame = node
    while frame.get_role_name() != "frame":
        frame = frame.get_parent()
    size = frame.get_extents(Atspi.CoordType.WINDOW)
    return mouse.click(size.width, size.height, e.x + e.width // 2, e.y + e.height // 2)


class Mouse:
    def __init__(self, pinger):
        self.d = display.Display()
        self.root = self.d.screen().root
        self.windows = [self.d.create_resource_object("window", w.id) for w in pinger.all]

    def click(self, width, height, x, y):
        """Clicks at ([x], [y]) in the shown window [width] x [height] (the closest in size)."""
        shown = [w for w in self.windows if w.get_attributes().map_state == X.IsViewable]
        if not shown:
            return False
        window = min(shown, key=lambda w: abs(w.get_geometry().width - width) + abs(w.get_geometry().height - height))
        at = window.translate_coords(self.root, 0, 0)
        xtest.fake_input(self.d, X.MotionNotify, x=-at.x + x, y=-at.y + y)
        self.d.sync()
        time.sleep(0.05)
        xtest.fake_input(self.d, X.ButtonPress, 1)
        xtest.fake_input(self.d, X.ButtonRelease, 1)
        self.d.sync()
        return True


def main(pid, idle, after, *words):
    pid, idle, after = int(pid), float(idle), float(after)
    root = app(pid)
    if root is None:
        print(f"{pid} isn't on the accessibility bus", file=sys.stderr)
        return 1
    pinger = Pinger(pid)
    pinger.start()
    atspi = {}
    node = field(root)

    def probe(seconds, phase):
        until = time.monotonic() + seconds
        while time.monotonic() < until:
            if node is not None:
                sent = time.monotonic()
                try:
                    Atspi.Text.get_character_count(node)
                except Exception:
                    pass
                atspi[phase] = max(atspi.get(phase, 0.0), time.monotonic() - sent)
            time.sleep(0.005)

    probe(idle, "idle")
    pinger.phase = "opening"
    mouse = Mouse(pinger)
    clicks, missing = [], []
    for word in words:
        target = button(root, word)
        if target is None:
            missing.append(word)
            continue
        sent = time.monotonic()
        taken = click(target, mouse)
        clicks.append({"word": word, "took": time.monotonic() - sent, "clicked": target.get_role_name(),
                       "taken": taken,
                       "path": [f"{n.get_role_name()}:{n.get_name()!r}" for n in lineage(target)]})
        probe(after, "opening")
    pinger.stop = True
    pinger.join(TIMEOUT + 1)
    print(json.dumps({
        "idle": {"ping": pinger.worst.get("idle"), "atspi": atspi.get("idle")},
        "opening": {"ping": pinger.worst.get("opening"), "atspi": atspi.get("opening")},
        "clicks": clicks, "missing": missing, "pinged": len(pinger.windows),
    }))
    return 0


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:]))
