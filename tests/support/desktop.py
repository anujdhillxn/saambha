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
"""
import json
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
