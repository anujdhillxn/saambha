"""What a person sees of an image in a reply (COMP-3), from a screenshot of the X display.

    picture.py <pid> <name> <png> <r> <g> <b>
    picture.py <pid> <name> --click           moves the pointer onto it, clicks it, and moves away (COMP-4)

Finds the node named <name> on screen (its box from the accessibility tree), screenshots the display to
<png>, and finds, inside that box, the bounding box of the pixels of colour <r> <g> <b> (the test images are
one colour): what of the image is drawn. Prints {"box": [w, h], "drawn": [w, h]}; exits 2 if not on screen.
"""
import json
import os
import sys
import time
import warnings

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi  # noqa: E402

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from desktop import app, x_window  # noqa: E402
from screen import Shot  # noqa: E402

warnings.simplefilter("ignore", DeprecationWarning)
NEAR = 30


def main(pid, name, png, r, g, b):
    root = app(pid)
    if root is None:
        return 2
    for i in range(root.get_child_count()):
        window = root.get_child_at_index(i)
        for node in everything_in(window):
            if node.get_name() != name or node.get_role_name() not in ("image", "icon", "picture"):
                continue
            box = node.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
            size = window.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
            at = x_window(pid, size.width, size.height)
            if at is None:
                return 2
            if png == "--click":
                x, y = at[0] + box.x + box.width // 2, at[1] + box.y + box.height // 2
                Atspi.generate_mouse_event(x, y, "abs")
                time.sleep(0.5)
                Atspi.generate_mouse_event(x, y, "b1p")
                time.sleep(0.1)
                Atspi.generate_mouse_event(x, y, "b1r")
                time.sleep(0.5)
                Atspi.generate_mouse_event(0, 0, "abs")
                return 0
            shot = Shot(png)
            x0, y0 = at[0] + box.x, at[1] + box.y
            hits = [(x, y) for y in range(max(y0, 0), min(y0 + box.height, shot.h))
                    for x in range(max(x0, 0), min(x0 + box.width, shot.w))
                    if sum(abs(a - c) for a, c in zip(shot.px(x, y), (r, g, b))) < NEAR]
            if not hits:
                print(json.dumps({"box": [box.width, box.height], "drawn": [0, 0]}))
                return 0
            xs, ys = [x for x, _ in hits], [y for _, y in hits]
            print(json.dumps({"box": [box.width, box.height], "drawn": [max(xs) - min(xs) + 1, max(ys) - min(ys) + 1]}))
            return 0
    return 2


def everything_in(window):
    from desktop import showing
    yield from showing(window)


if __name__ == "__main__":
    sys.exit(main(int(sys.argv[1]), sys.argv[2], sys.argv[3], *map(int, sys.argv[4:7] or [0, 0, 0])))
