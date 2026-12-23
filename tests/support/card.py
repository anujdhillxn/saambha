"""DOT-4: click the dot and sample the card from first paint through Close."""
import json
import subprocess
import sys
from pathlib import Path
from Xlib.error import BadDrawable, BadMatch, BadWindow
import time

from windows import X, d, describe, prop, root, tops, xtest

pid, dot = map(int, sys.argv[1:])
at = describe(d.create_resource_object("window", dot))
xtest.fake_input(d, X.MotionNotify, x=at["x"] + at["width"] // 2, y=at["y"] + at["height"] // 2)
xtest.fake_input(d, X.ButtonPress, 1)
xtest.fake_input(d, X.ButtonRelease, 1)
d.sync()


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
try:
    while True:
        try:
            frame = sample()
        except (BadDrawable, BadMatch, BadWindow):
            # The window vanished or resized between geometry and readback.
            if time.monotonic() >= until:
                raise
            continue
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
