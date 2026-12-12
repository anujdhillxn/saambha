"""What a person sees and clicks in the app, through the accessibility tree (AT-SPI).

    desktop.py <pid> names           every name and description on screen, one per line
    desktop.py <pid> descriptions    every description on screen, one per line
    desktop.py <pid> click <name>    clicks the button named <name>; exits 1 if there's none
    desktop.py <pid> buttons <name>  the buttons beside the button named <name>, in order, one per line
    desktop.py <pid> type <text>     puts <text> in the command field (the editable text on screen)
    desktop.py <pid> field           what the command field holds
    desktop.py <pid> column <label>  where the pane showing a label starting <label> lays its contents
                                     out across its window: {"left", "right", "window"} JSON, the
                                     leftmost and rightmost x of what it shows (its scroll bars aside)
                                     and the window's width, in the window's pixels
    desktop.py <pid> scroll <label> [<fraction>]
                                     the scroll position of the pane showing a label starting <label>,
                                     as {"at", "max", "page"} JSON (pixels); moves it to <fraction> of the way
                                     down first if given
    desktop.py <pid> pick <name>     clicks, with the mouse, the list item on screen holding something named <name>; exits 1 if there's none
    desktop.py <pid> dot             clicks the dot (the window holding what's described by its status line), with the mouse
    desktop.py <pid> tree            every node on screen: its role, name, description, actions and extents
    desktop.py <pid> send <text>     puts <text> in the command field and clicks Send; exits 1 if there's no field
"""
import json
import re
import subprocess
import sys
import warnings

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi  # noqa: E402

warnings.simplefilter("ignore", DeprecationWarning)


def app(pid):
    desktop = Atspi.get_desktop(0)
    for i in range(desktop.get_child_count()):
        child = desktop.get_child_at_index(i)
        if child is not None and child.get_process_id() == pid:
            return child
    return None


def showing(node):
    """[node] and everything under it that's on screen."""
    if node is None or not node.get_state_set().contains(Atspi.StateType.SHOWING):
        return
    yield node
    for i in range(node.get_child_count()):
        yield from showing(node.get_child_at_index(i))


def everything(root):
    for i in range(root.get_child_count()):
        yield from showing(root.get_child_at_index(i))


def click_at(x, y):
    """A mouse click at [x], [y] on screen; then the pointer is moved off to the top-left corner, where no app
    window sits, so it isn't left hovering over the dot or the chat for whatever runs next."""
    clicked = Atspi.generate_mouse_event(x, y, "b1c")
    Atspi.generate_mouse_event(0, 0, "abs")
    return clicked


def is_status_line(description):
    """The dot's description (DOT-2): "Ready", or ending " · <n> running"."""
    return description == "Ready" or description.endswith(" running")


def x_window(pid, width, height):
    """Where on screen [pid]'s X window of [width]x[height] is, or None."""
    tree = subprocess.run(["xwininfo", "-root", "-tree"], capture_output=True, text=True).stdout
    for line in tree.splitlines():
        found = re.match(r"\s*(0x[0-9a-f]+) .*?\s(\d+)x(\d+)\+-?\d+\+-?\d+\s+\+(-?\d+)\+(-?\d+)", line)
        if not found or (int(found[2]), int(found[3])) != (width, height):
            continue
        owner = subprocess.run(["xprop", "-id", found[1], "_NET_WM_PID"], capture_output=True, text=True).stdout
        if owner.strip().endswith(f"= {pid}"):
            return int(found[4]), int(found[5])
    return None


def drawn_origin(pid, at, size):
    """The top left of what [pid]'s window at [at] of [size] draws: its content can sit anywhere in a larger,
    see-through window. From a screenshot, the first pixel that isn't the window's corner colour, leaving out
    the app's other windows (the dot) on top of it."""
    gi.require_version("Gdk", "3.0")
    from gi.repository import Gdk
    shot = Gdk.pixbuf_get_from_window(Gdk.get_default_root_window(), at[0], at[1], size.width, size.height)
    pixels, stride, channels = shot.get_pixels(), shot.get_rowstride(), shot.get_n_channels()
    others = [box for box in app_windows(pid) if box[2:] != (size.width, size.height)]
    colour = lambda x, y: pixels[y * stride + x * channels:y * stride + x * channels + 3]
    background = colour(0, 0)
    found = None
    for y in range(0, size.height, 2):
        for x in range(0, size.width, 2):
            gx, gy = at[0] + x, at[1] + y
            if any(bx <= gx < bx + bw and by <= gy < by + bh for bx, by, bw, bh in others):
                continue
            if sum(abs(a - b) for a, b in zip(colour(x, y), background)) > 30:
                found = (min(found[0], gx), found[1]) if found else (gx, gy)
                break
    return found


def app_windows(pid):
    """[pid]'s X windows on screen: (x, y, width, height)."""
    tree = subprocess.run(["xwininfo", "-root", "-tree"], capture_output=True, text=True).stdout
    boxes = []
    for line in tree.splitlines():
        found = re.match(r"\s*(0x[0-9a-f]+) .*?\s(\d+)x(\d+)\+-?\d+\+-?\d+\s+\+(-?\d+)\+(-?\d+)", line)
        if not found or int(found[2]) < 8:
            continue
        owner = subprocess.run(["xprop", "-id", found[1], "_NET_WM_PID"], capture_output=True, text=True).stdout
        if owner.strip().endswith(f"= {pid}"):
            boxes.append((int(found[4]), int(found[5]), int(found[2]), int(found[3])))
    return boxes


def main(pid, command, *args):
    root = app(pid)
    if root is None:
        apps = Atspi.get_desktop(0).get_child_count()
        print(f"{pid} isn't on the accessibility bus ({apps} apps are)", file=sys.stderr)
        return 1
    if command == "names":
        for node in everything(root):
            for text in (node.get_name(), node.get_description()):
                if text:
                    print(text.replace("\n", " "))
        return 0
    if command == "descriptions":
        for node in everything(root):
            if node.get_description():
                print(node.get_description().replace("\n", " "))
        return 0
    if command == "click":
        for node in everything(root):
            # "push button" before AT-SPI 2.56, "button" since
            if node.get_role_name() in ("button", "push button") and node.get_name() == args[0]:
                return 0 if node.get_action_iface().do_action(0) else 1
        return 1
    if command == "tree":
        for node in everything(root):
            action = node.get_action_iface()
            actions = [action.get_action_name(i) for i in range(action.get_n_actions())] if action else []
            component = node.get_component_iface()
            box = component.get_extents(Atspi.CoordType.SCREEN) if component else None
            where = (box.x, box.y, box.width, box.height) if box else None
            print(f"{node.get_role_name()}\t{node.get_name()!r}\t{node.get_description()!r}\t{actions}\t{where}")
        return 0
    if command == "pick":
        for i in range(root.get_child_count()):
            window = root.get_child_at_index(i)
            for node in showing(window):
                if node.get_role_name() != "list":
                    continue
                items = [node.get_child_at_index(j) for j in range(node.get_child_count())]
                holding = [j for j, item in enumerate(items) if any(inner.get_name() == args[0] for inner in showing(item))]
                if not holding:
                    continue
                # The toolkit doesn't tell AT-SPI where things are on X, only their sizes: the list sits, scrolled
                # to its top, under the header before its scroll pane, at the left of what the window draws.
                scroll = node
                while scroll.get_role_name() != "scroll pane":
                    scroll = scroll.get_parent()
                column = scroll.get_parent()
                header = next(column.get_child_at_index(k) for k in range(column.get_child_count()) if column.get_child_at_index(k) != scroll)
                height = lambda n: n.get_component_iface().get_extents(Atspi.CoordType.SCREEN).height
                item = items[holding[0]]
                y = height(header) + sum(height(above) for above in items[:holding[0]]) + height(item) // 2
                x = item.get_component_iface().get_extents(Atspi.CoordType.SCREEN).width // 2
                size = window.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
                at = x_window(pid, size.width, size.height)
                if at is None:
                    print(f"no X window of {pid} sized {size.width}x{size.height}", file=sys.stderr)
                    return 1
                drawn = drawn_origin(pid, at, size)
                if drawn is None:
                    print(f"nothing drawn in {pid}'s window at {at}", file=sys.stderr)
                    return 1
                return 0 if click_at(drawn[0] + x, drawn[1] + y) else 1
        return 1
    if command == "dot":
        for i in range(root.get_child_count()):
            window = root.get_child_at_index(i)
            if not any(is_status_line(node.get_description() or "") for node in showing(window)):
                continue
            # The toolkit doesn't tell AT-SPI where windows are on X, so find the app's X window of its size.
            size = window.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
            at = x_window(pid, size.width, size.height)
            if at is None:
                print(f"no X window of {pid} sized {size.width}x{size.height}", file=sys.stderr)
                return 1
            return 0 if click_at(at[0] + size.width // 2, at[1] + size.height // 2) else 1
        return 1
    if command == "send":
        return main(pid, "type", args[0]) or main(pid, "click", "Send")
    if command == "buttons":
        for node in everything(root):
            if node.get_role_name() in ("button", "push button") and node.get_name() == args[0]:
                parent = node.get_parent()
                for i in range(parent.get_child_count()):
                    child = parent.get_child_at_index(i)
                    if child.get_role_name() in ("button", "push button"):
                        print(child.get_name())
                return 0
        return 1
    if command in ("type", "field"):
        for node in everything(root):
            if node.get_role_name() == "text" and node.get_editable_text_iface() is not None:
                if command == "type":
                    return 0 if node.get_editable_text_iface().set_text_contents(args[0]) else 1
                print(Atspi.Text.get_text(node, 0, Atspi.Text.get_character_count(node)))
                return 0
        return 1
    if command == "column":
        for node in everything(root):
            if node.get_role_name() == "scroll pane" and any((n.get_name() or "").startswith(args[0]) for n in showing(node)):
                spans = []
                for i in range(node.get_child_count()):
                    child = node.get_child_at_index(i)
                    if child.get_role_name() == "scroll bar":
                        continue
                    for n in showing(child):
                        e = n.get_extents(Atspi.CoordType.WINDOW)
                        if e.width > 0 and n.get_role_name() not in ("panel", "filler", "viewport"):
                            spans.append((e.x, e.x + e.width))
                frame = node
                while frame.get_role_name() != "frame":
                    frame = frame.get_parent()
                width = frame.get_extents(Atspi.CoordType.WINDOW).width
                print(json.dumps({"left": min(a for a, _ in spans), "right": max(b for _, b in spans), "window": width}))
                return 0
        return 1
    if command == "scroll":
        for node in everything(root):
            if node.get_role_name() == "scroll pane" and any((n.get_name() or "").startswith(args[0]) for n in showing(node)):
                for i in range(node.get_child_count()):  # its scroll bars
                    bar = node.get_child_at_index(i)
                    value = bar.get_value_iface() if bar.get_role_name() == "scroll bar" else None
                    if value is None:
                        continue
                    page = node.get_extents(Atspi.CoordType.WINDOW).height
                    if len(args) > 1:
                        value.set_current_value((value.get_maximum_value() - page) * float(args[1]))
                    print(json.dumps({"at": value.get_current_value(), "max": value.get_maximum_value(), "page": page}))
                    return 0
        return 1
    raise SystemExit(f"unknown command {command}")


if __name__ == "__main__":
    sys.exit(main(int(sys.argv[1]), *sys.argv[2:]))
