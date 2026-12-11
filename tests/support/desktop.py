"""What a person sees and clicks in the app, through the accessibility tree (AT-SPI).

    desktop.py <pid> names           every name and description on screen, one per line
    desktop.py <pid> descriptions    every description on screen, one per line
    desktop.py <pid> click <name>    clicks the button named <name>; exits 1 if there's none
"""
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
    raise SystemExit(f"unknown command {command}")


if __name__ == "__main__":
    sys.exit(main(int(sys.argv[1]), *sys.argv[2:]))
