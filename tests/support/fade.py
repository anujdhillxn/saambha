"""How a sidebar row's title looks at its right edge, from a screenshot of the X display (CHAT-20).

    fade.py <pid> <png> <key> [hover]

Finds the list row holding <key>, and in it the title: the smallest thing in the row (not the row itself)
whose name or text holds <key>. Finds the app's X window by its size (as desktop.py does), with "hover"
moves the pointer over the row first, screenshots the display to <png>, and prints as JSON, in screen
pixels:
  name     the title's accessible name (or its text, if it has no name)
  item     the row [x, y, w, h];  label  the title's [x, y, w, h]
  cut      the first x past the title's room: the row's drawn right edge (a hovered or selected row may be a
           card narrower than its extents), or the left edge of the next named or clickable thing in the row
           right of the title (a toggle, a state)
  bg       the background behind the title: the commonest colour inside its bounds, up to the cut
  peak     per column, from the title's left edge to the cut: the most any pixel inside the title's bounds
           differs from bg (summed RGB)
  median   per column, the same, the median over the title's rows (a tint differs in all rows, text in few)
  bands    how many lines of text show inside the title's bounds (only those: not the row's other lines)
  listed   every name and text in the sidebar list the row is in, for an ellipsis anywhere in it
Exits 2 if no such row is on screen; 3 if only the row itself holds <key>, so the title's bounds can't be
told from the rest of the row.
"""
import json
import re
import statistics
import sys
import time
import warnings
from collections import Counter

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi  # noqa: E402

from desktop import BUTTONS, app, showing, x_window  # noqa: E402
from screen import TEXT, Shot, diff  # noqa: E402

warnings.simplefilter("ignore", DeprecationWarning)

SAME = 14  # summed RGB difference under which two pixels count as one colour
MAX_DOT_GAP = 3  # blank rows between a dot and its stem
MAX_DOT_HEIGHT = 3  # taller ink bands are letter bodies, not detached dots (px)
MIN_STEM_RATIO = 3  # the stem below must be at least this many times the dot height
FIRST_OTHER_PAST = 8  # px right of the title's left edge past which another thing in the row bounds its room
HOVER_SETTLE = 0.8  # seconds for a hover to be drawn


def count_lines(rows):
    """Count text bodies, not detached dots above i and j, relative to the font on screen."""
    profile = "".join("#" if ink else "." for ink in rows)
    bands = list(re.finditer(r"#+(?:\.#+)*", profile))
    lines = len(bands)
    for upper, lower in zip(bands, bands[1:]):
        gap = lower.start() - upper.end()
        # A detached dot sits just above its own much taller stem, not across a line break.
        if gap <= MAX_DOT_GAP and len(upper.group()) <= MAX_DOT_HEIGHT and len(lower.group()) >= MIN_STEM_RATIO * len(upper.group()):
            lines -= 1
    return lines


def box(node):
    e = node.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
    return e.x, e.y, e.width, e.height


def text_of(node):
    """Its name, and its text if it has any."""
    texts = [node.get_name() or ""]
    if node.get_text_iface() is not None:
        texts.append(Atspi.Text.get_text(node, 0, Atspi.Text.get_character_count(node)) or "")
    return [t for t in texts if t]


def find(root, key):
    """(window, list, row, title or None, everything in the row) for the list row holding [key]."""
    for i in range(root.get_child_count()):
        window = root.get_child_at_index(i)
        for node in showing(window):
            if node.get_role_name() != "list":
                continue
            for j in range(node.get_child_count()):
                item = node.get_child_at_index(j)
                inside = list(showing(item))
                if not any(key in t for n in inside for t in text_of(n)):
                    continue
                titles = [n for n in inside if n != item and n.get_role_name() not in BUTTONS and any(key in t for t in text_of(n))]
                title = min(titles, key=lambda n: box(n)[2] * box(n)[3]) if titles else None
                return window, node, item, title, inside
    return None


def main(pid, png, key, *mode):
    root = app(int(pid))
    found = find(root, key) if root else None
    if found is None:
        return 2
    window, listed, item, label, inside = found
    if label is None:
        print(f"the row holding {key!r} shows its title in nothing of its own on the accessibility tree, so its "
              f"bounds can't be told from the rest of the row; the row holds {[text_of(n) for n in inside]}", file=sys.stderr)
        return 3
    size = window.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
    at = x_window(int(pid), size.width, size.height)
    if at is None:
        print(f"no X window of {pid} sized {size.width}x{size.height}", file=sys.stderr)
        return 1
    ix, iy, iw, ih = box(item)
    lx, ly, lw, lh = box(label)
    ix, iy, lx, ly = ix + at[0], iy + at[1], lx + at[0], ly + at[1]
    def room(cut, nodes):
        """[cut], brought in to the first named or clickable thing right of the title on its line."""
        for other in nodes:
            if other in (item, label):
                continue
            action = other.get_action_iface()
            named = other.get_name() or (action is not None and action.get_n_actions() > 0)
            ox, oy, ow, oh = box(other)
            ox, oy = ox + at[0], oy + at[1]
            if named and ow > 0 and lx + FIRST_OTHER_PAST < ox < cut and oy < ly + lh and oy + oh > ly:
                cut = ox
        return cut

    cut = room(ix + iw, inside)
    listed_texts = [t.replace("\n", " ") for n in showing(listed) for t in text_of(n)]

    if "hover" in mode:
        Atspi.generate_mouse_event(ix + iw // 3, iy + ih // 2, "abs")
        time.sleep(HOVER_SETTLE)
        # What shows only while hovered (a menu button, say) narrows the title's room too.
        item.clear_cache()
        cut = room(cut, list(showing(item)))
    shot = Shot(png)
    if "hover" in mode:
        Atspi.generate_mouse_event(0, 0, "abs")

    # The row's drawn right edge: across its middle, from its right end leftwards, to the first pixel of
    # the card's (commonest) colour.
    mid = iy + ih // 2
    right = min(ix + iw, shot.w)
    card = Counter(shot.px(x, mid) for x in range(lx, right)).most_common(1)[0][0]
    for x in range(right - 1, lx, -1):
        if diff(shot.px(x, mid), card) <= SAME:
            cut = min(cut, x + 1)
            break

    # Only inside the title's own bounds: not the row's other lines (a time, a state).
    x0, x1 = max(lx, ix), min(cut, shot.w)
    y0, y1 = max(ly, iy), min(ly + lh, iy + ih, shot.h)
    bg = Counter(shot.px(x, y) for y in range(y0, y1) for x in range(x0, x1)).most_common(1)[0][0]
    bands = count_lines(any(diff(shot.px(x, y), bg) > TEXT for x in range(x0, x1))
                        for y in range(y0, y1))
    peak, median = [], []
    for x in range(x0, x1):
        d = [diff(shot.px(x, y), bg) for y in range(y0, y1)]
        peak.append(max(d))
        median.append(statistics.median(d))
    name = label.get_name() or next(iter(text_of(label)), "")
    print(json.dumps({"name": name, "item": [ix, iy, iw, ih], "label": [lx, ly, lw, lh], "cut": cut,
                      "bg": bg, "peak": peak, "median": median, "bands": bands, "listed": listed_texts}))
    return 0


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:]))
