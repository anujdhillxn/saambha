"""DOT-4, DOT-7: measure and click the dot and sample the card from first paint through Close."""
import json
import subprocess
import sys
from pathlib import Path
from Xlib.error import BadDrawable, BadMatch, BadWindow
import time

from windows import X, d, describe, prop, root, tops, xtest
from screen import Gdk, diff

pid, dot = map(int, sys.argv[1:])

window = d.create_resource_object("window", dot)
at = describe(window)
centre = (at["x"] + at["width"] // 2, at["y"] + at["height"] // 2)


def size():
    # Read the display, not the window backing store. Measure the span
    # between the outermost edges along each diameter.
    w, h = at["width"], at["height"]
    pix = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), at["x"], at["y"], w, h)
    data = pix.get_pixels()
    stride, channels = pix.get_rowstride(), pix.get_n_channels()

    def span(start, step, length):
        line = [data[i:i+3] for i in range(start, start + step * length, step)]
        # Find sharp rim edges, ignoring gradual changes in the glow.
        hits = [i for i in range(1, length) if diff(line[i], line[i-1]) > 60]
        return hits[-1] - hits[0] if hits else 0

    return span(h // 2 * stride, channels, w), span(w // 2 * channels, stride, h)


def move(point):
    xtest.fake_input(d, X.MotionNotify, x=point[0], y=point[1])
    d.sync()


def check(state, action, scale):
    previous = size()
    if action:
        action()
    d.sync()
    frames = [previous]
    until = time.monotonic() + 0.4
    while time.monotonic() < until:
        yield
        current = size()
        if current != frames[-1]:
            frames.append(current)
        time.sleep(0.003)
    # Allow the old paint until the input is processed, but no intermediate paint.
    if len(frames) != 2 or any(abs(n - base * scale) > 1.5 for n, base in zip(frames[-1], rest)):
        sys.exit(f"DOT-7: {state} from {previous}, rest {rest}: expected one jump to "
                 f"{scale}× rest (±1.5 px for edge rounding); saw widths/heights {frames}")


move((0, 0))
time.sleep(0.5)
rest = size()
for state, event, factor in [
    ("hover", lambda: move(centre), 1.14),
    ("leave", lambda: move((0, 0)), 1),
    ("hover again", lambda: move(centre), 1.14),
    ("press", lambda: xtest.fake_input(d, X.ButtonPress, 1), 0.92),
]:
    for _ in check(state, event, factor):
        pass


def sample():
    for w in tops(pid):
        if w.id == dot or w.get_attributes().map_state != X.IsViewable:
            continue
        g = w.get_geometry()
        if min(g.width, g.height) < 100:
            continue
        # An unmapped backing store can be blank until the first paint.
        row = w.get_image(0, g.height // 2, g.width, 1, X.ZPixmap, 0xffffffff).data
        if not any(row):
            continue
        alpha = row[3::4] if g.depth == 32 else bytes([255]) * g.width
        if not any(alpha):
            continue
        pos = w.translate_coords(root, 0, 0)
        opacity = prop(w, "_NET_WM_WINDOW_OPACITY")
        return [-pos.x, -pos.y, g.width, g.height, max(alpha), sum(a > 0 for a in alpha),
                 opacity[0] if opacity is not None else 0xffffffff]
    return None


frames = []
until = time.monotonic() + 5
closing = None
release = check("release over dot", None, 1.14)
next(release)
pressed = True
try:
    while True:
        try:
            frame = sample()
        except (BadDrawable, BadMatch, BadWindow):
            # The window vanished or resized between geometry and readback.
            if time.monotonic() >= until:
                raise
            continue
        if pressed:
            xtest.fake_input(d, X.ButtonRelease, 1)
            d.sync()
            pressed = False
        next(release, None)
        if frame is not None and (not frames or frame != frames[-1]):
            if not frames:
                until = time.monotonic() + 0.6
            frames.append(frame)
        if closing is not None and frame is None and closing.poll() == 0:
            break
        if time.monotonic() >= until:
            if closing is not None:
                sys.exit(f"Close returned {closing.poll()}, expected no card; frames: {frames}")
            if frame is None:
                sys.exit(f"No open card to close; frames: {frames}")
            # Keep sampling while the accessibility action runs, even before it returns.
            closing = subprocess.Popen([sys.executable, Path(__file__).with_name("desktop.py"),
                                        str(pid), "click", "Close"])
            until = time.monotonic() + 5
        time.sleep(0.004)
finally:
    if closing is not None:
        if closing.poll() is None:
            closing.kill()
        closing.wait()
print(json.dumps(frames))
