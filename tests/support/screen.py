"""What a person sees of a table in the app, from a screenshot of the X display (COMP-1).

    screen.py <pid> table <png> <column>...
    screen.py file <png> <width> <height>     the same, on a saved screenshot of a table that size

Finds the table whose header shows <column>... (its size from the accessibility tree: GTK gives no
positions), screenshots the display to <png>, finds the table's outline of that size, and the lines,
backgrounds and text inside it. Prints what it found as JSON; exits 2 if the table isn't on screen yet.
Robust to theme colours and sizes: a line is a run of one colour that differs from what's on both
sides of it; a background is the commonest colour of a region.
"""
import json
import sys
import warnings
from collections import Counter

import gi

gi.require_version("Atspi", "2.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Atspi, Gdk  # noqa: E402

warnings.simplefilter("ignore", DeprecationWarning)

NEAR = 14  # summed RGB difference under which two colours count as one
TEXT = 60  # over which a pixel differs from its background as text does


def app(pid):
    desktop = Atspi.get_desktop(0)
    for i in range(desktop.get_child_count()):
        child = desktop.get_child_at_index(i)
        if child is not None and child.get_process_id() == pid:
            return child
    return None


def nodes(node):
    if node is None:
        return
    yield node
    for i in range(node.get_child_count()):
        yield from nodes(node.get_child_at_index(i))


def table_size(root, columns):
    """The size of the node whose children's names include every column."""
    for node in nodes(root):
        names = {node.get_child_at_index(i).get_name() for i in range(node.get_child_count())}
        if all(c in names for c in columns):
            e = node.get_extents(Atspi.CoordType.SCREEN)
            return e.width, e.height
    return None


class Shot:
    def __init__(self, path, saved=False):
        if saved:
            from gi.repository import GdkPixbuf
            pixbuf = GdkPixbuf.Pixbuf.new_from_file(path)
        else:
            window = Gdk.get_default_root_window()
            pixbuf = Gdk.pixbuf_get_from_window(window, 0, 0, window.get_width(), window.get_height())
            if path:
                pixbuf.savev(path, "png", [], [])
        self.w, self.h = pixbuf.get_width(), pixbuf.get_height()
        self.data = pixbuf.get_pixels()
        self.stride = pixbuf.get_rowstride()
        self.n = pixbuf.get_n_channels()

    def px(self, x, y):
        i = y * self.stride + x * self.n
        return self.data[i], self.data[i + 1], self.data[i + 2]


def diff(a, b):
    return abs(a[0] - b[0]) + abs(a[1] - b[1]) + abs(a[2] - b[2])


def runs(shot, horizontal, least):
    """Lines: runs of at least [least] pixels of one colour, each differing from the pixels 2 away on both sides."""
    found = []
    outer, inner = (shot.h, shot.w) if horizontal else (shot.w, shot.h)
    for a in range(2, outer - 2):
        start, colour = None, None
        for b in range(inner + 1):
            on = False
            if b < inner:
                x, y = (b, a) if horizontal else (a, b)
                c = shot.px(x, y)
                s1, s2 = ((x, y - 2), (x, y + 2)) if horizontal else ((x - 2, y), (x + 2, y))
                d1, d2 = diff(c, shot.px(*s1)), diff(c, shot.px(*s2))
                # A hairline differs from both sides; an outline's edge against a filled header
                # (COMP-1) may differ only faintly from the fill, but plainly from the outside.
                on = (d1 > NEAR and d2 > NEAR) or (min(d1, d2) >= 3 and max(d1, d2) > 3 * NEAR)
                if on and start is not None and diff(c, colour) > NEAR:
                    on = None  # another colour: a new run
            if on is True and start is None:
                start, colour = b, c
            elif on is not True and start is not None:
                last = found[-1] if found else None
                if last and last["at"] == a and start - last["to"] <= 4 and diff(last["colour"], colour) <= NEAR:
                    last["to"] = b - 1  # a line broken only where another crosses it
                elif b - start >= 3:
                    found.append({"at": a, "from": start, "to": b - 1, "colour": colour})
                start, colour = (b, c) if on is None else (None, None)
    return [line for line in found if line["to"] - line["from"] + 1 >= least]


def cluster(lines):
    """Lines next to each other (a line 2 pixels thick) as one, at the first."""
    out = []
    for line in sorted(lines, key=lambda l: (l["at"], l["from"])):
        if out and line["at"] - out[-1]["at"] <= 2 and abs(line["from"] - out[-1]["from"]) <= 4:
            continue
        out.append(line)
    return out


def background(shot, x0, y0, x1, y1):
    counts = Counter(shot.px(x, y) for y in range(y0, y1 + 1) for x in range(x0, x1 + 1))
    return counts.most_common(1)[0][0] if counts else None


def text_box(shot, x0, y0, x1, y1, bg, threshold=TEXT):
    """The box around what differs from [bg] as text does, inside the region."""
    xs, ys = [], []
    for y in range(y0, y1 + 1):
        for x in range(x0, x1 + 1):
            if diff(shot.px(x, y), bg) > threshold:
                xs.append(x)
                ys.append(y)
    return (min(xs), min(ys), max(xs), max(ys)) if xs else None


def main(pid, command, png, *columns):
    if command == "cells":
        shot = Shot(png)
        samples = []
        for l, t, r, b in json.loads(columns[0]):
            pixels = Counter(shot.px(x, y) for y in range(t+3, b-3) for x in range(l+3, r-3))
            bg = pixels.most_common(1)[0][0]
            ink = max(pixels, key=lambda c: diff(c, bg))
            # Compare fully inked pixels only: blended edges vary with the background.
            core = [(x, y) for y in range(t+3, b-3) for x in range(l+3, r-3)
                    if shot.px(x, y) == ink]
            xs, ys = zip(*core)
            samples.append([bg, ink, [min(xs), min(ys), max(xs), max(ys)]])
        print(json.dumps(samples))
        return 0
    if pid == "file":
        return analyse(Shot(command, saved=True), int(png), int(columns[0]))
    if command == "slot":
        from desktop import x_window
        root = app(int(pid))
        if not root:
            return 2
        for i in range(root.get_child_count()):
            window = root.get_child_at_index(i)
            labels = {n.get_name(): n.get_extents(Atspi.CoordType.WINDOW)
                      for n in nodes(window) if n.get_name() in columns}
            if all(c in labels for c in columns):
                break
        else:
            return 2
        size = window.get_extents(Atspi.CoordType.SCREEN)
        at = x_window(int(pid), size.width, size.height)
        if not at:
            return 2
        first, last = (labels[c] for c in columns)
        left = at[0] + first.x
        top = at[1] + first.y + first.height
        shot = Shot(png)
        # Require a solid patch one line-height wide and a quarter line tall, so neither a hairline nor isolated speckles count as a skeleton.
        min_width = first.height
        min_height = max(3, first.height // 4)
        min_contrast = 8  # summed RGB difference, as for COMP-1 backgrounds
        xs = range(max(left, 0), min(left + first.width, shot.w))
        background = [shot.px(x, top) for x in xs]
        heights = [0] * len(xs)
        for y in range(top + 1, at[1] + last.y - 1):
            width = 0
            for i, x in enumerate(xs):
                visible = diff(shot.px(x, y), background[i]) > min_contrast
                heights[i] = heights[i] + 1 if visible else 0
                width = width + 1 if heights[i] >= min_height else 0
                if width >= min_width:
                    return 0
        return 2
    assert command in ("table", "aligned", "markdown")
    root = app(int(pid))
    size = table_size(root, columns) if root else None
    if size is None:
        return 2
    return analyse(Shot(png), *size, strict=command != "table", nested=command == "markdown")


def analyse(shot, w, h, strict=False, nested=False):
    report = {"size": [w, h], "screen": [shot.w, shot.h]}
    rows = cluster(runs(shot, True, 24))
    cols = cluster(runs(shot, False, 12))
    slack = 24  # rounded corners shorten the outline's sides; a border may sit just outside the node

    # The outline: lines top and bottom about [w] long, and left and right about [h], meeting.
    outline = None
    long_rows = [r for r in rows if w - 2 * slack <= r["to"] - r["from"] + 1 <= w + slack]
    # In a card, its top and a row divider can look like a second outline.
    height_tolerance = 3 if nested else slack
    for top in long_rows:
        for bottom in long_rows:
            if abs(bottom["at"] - top["at"] - h) > height_tolerance or abs(bottom["from"] - top["from"]) > 3 or abs(bottom["to"] - top["to"]) > 3:
                continue
            left = [c for c in cols if abs(c["at"] - top["from"]) <= slack and c["from"] <= top["at"] + slack and c["to"] >= bottom["at"] - slack and c["to"] - c["from"] >= h - 2 * slack]
            right = [c for c in cols if abs(c["at"] - top["to"]) <= slack and c["from"] <= top["at"] + slack and c["to"] >= bottom["at"] - slack and c["to"] - c["from"] >= h - 2 * slack]
            if left and right:
                outline = {"top": top["at"], "bottom": bottom["at"], "left": min((c["at"] for c in left), key=lambda x: abs(x - top["from"])),
                           "right": min((c["at"] for c in right), key=lambda x: abs(x - top["to"])),
                           "colour": top["colour"]}
                break
        if outline:
            break
    report["outline"] = outline
    report["lines_about_as_long_as_the_table"] = [[r["at"], r["from"], r["to"]] for r in long_rows][:12]
    if not outline:
        print(json.dumps(report))
        return 0
    top, bottom, left, right = outline["top"], outline["bottom"], outline["left"], outline["right"]

    # Lines between rows: across (nearly) all of it, inside the outline.
    between = [r["at"] for r in rows if top + 3 < r["at"] < bottom - 3 and r["from"] <= left + slack and r["to"] >= right - slack]
    report["row_lines"] = between
    edges = [top] + between + [bottom]
    bands = [(edges[i] + 3, edges[i + 1] - 3) for i in range(len(edges) - 1) if edges[i + 1] - edges[i] > 8]

    # In each row: its background, the lines between its columns, and its cells' text.
    report["rows"] = []
    for y0, y1 in bands:
        lines = sorted({c["at"] for c in cols if left + 3 < c["at"] < right - 3 and c["from"] <= y0 + 2 and c["to"] >= y1 - 2})
        xs = [left + 3] + [x for x in lines] + [right - 3]
        cells = []
        for i in range(len(xs) - 1):
            cx0, cx1 = xs[i] + (2 if i else 0), xs[i + 1] - (2 if i < len(xs) - 2 else 0)
            bg = background(shot, cx0, y0, cx1, y1)
            box = text_box(shot, cx0, y0, cx1, y1, bg, 180 if strict else TEXT)
            cells.append({"background": bg, "edges": [left if i == 0 else xs[i], y0 - 3, right if i == len(xs) - 2 else xs[i + 1], y1 + 3], "text": box})
        report["rows"].append({"top": y0 - 3, "bottom": y1 + 3, "background": background(shot, left + 3, y0, right - 3, y1),
                               "column_lines": lines, "cells": cells})
    print(json.dumps(report))
    return 0


def bubble_box(shot, rect):
    """Locate a padded bubble by its painted background. GTK reports
    the outer size but the content origin. Search backwards by up to half
    the size for the strongest inside/outside transition along each edge.
    Use the bottom edge so a tall bubble can extend above the viewport."""
    x, y, w, h = rect
    bottom = y + h
    strip = min(h, w)
    rows = range(bottom - strip, bottom - strip // 2)
    cols = range(x, x + w // 2)
    fill = Counter(shot.px(i, j) for i in cols for j in rows).most_common(1)[0][0]

    def edge(a, b):
        return int(a == fill and b != fill) - int(a != fill and b == fill)

    def lower(j):
        return sum(edge(shot.px(i, j-1), shot.px(i, j)) for i in cols)

    bottom = max(range(bottom - strip // 2, bottom + 1), key=lower)
    rows = range(bottom - strip, bottom)

    # Rounded ends need not have a sharp vertical edge. Slide the known
    # width across the strip, maximizing coverage of the fill colour.
    counts = [sum(shot.px(i, j) == fill for j in rows) for i in range(x - w//2, x+w)]
    offset = max(range(w//2 + 1), key=lambda k: sum(counts[k:k+w]))
    return [x - w//2 + offset, bottom - h, w, h]


def message_geometry(shot, kind, x, y, w, h):
    if kind == "bar":
        # The bar is transparent. Locate its icons, not an assumed
        # background or a fixed inset from the accessible bounds.
        area = (x-h//2, y, x+w-1, y+h-1)
        bg = background(shot, *area)
        # Start inside the icon row and walk out to blank scanlines,
        # excluding nearby message text and the next row's border.
        def ink(j):
            return text_box(shot, area[0], j, area[2], j, bg)
        mid = y + h//3
        top, bottom = mid, mid
        while top > y-h//2 and ink(top-1):
            top -= 1
        while bottom < y+h-1 and ink(bottom+1):
            bottom += 1
        bounds = text_box(shot, area[0], top, area[2], bottom, bg)
        if not bounds:
            return None
        l, t, r, b = bounds
        x, y = (l+r+1-w)//2, (t+b+1-h)//2
    elif kind == "label":
        # Unpadded label inside a composite reply.
        area = (x, y, x+w-1, y+h-1)
        ink = text_box(shot, *area, background(shot, *area))
        if not ink:
            return None
        x, y, r, b = ink
        w, h = r-x+1, b-y+1
    else:
        return bubble_box(shot, (x, y, w, h))
    return x, y, w, h


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:]))
