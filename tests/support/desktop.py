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
    desktop.py <pid> hover-pane <label>  moves the pointer to the center of the scroll pane containing <label>
    desktop.py <pid> scroll <label> [<fraction>]
                                     the scroll position of the pane showing a label starting <label>,
                                     as {"at", "max", "page"} JSON (pixels); moves it to <fraction> of the way
                                     down first if given
    desktop.py <pid> pick <name> [n] clicks, with the mouse, the list item on screen holding something named <name> (the nth such, from 0;
                                    the first by default); exits 1 if there's none
    desktop.py <pid> dot             clicks the dot (the window holding what's described by its status line), with the mouse
    desktop.py <pid> text <name>     the text content of the node named <name> (exits 1 if it has none)
    desktop.py <pid> tree            every node on screen: its role, name, description, actions and extents (in its window's pixels)
    desktop.py <pid> states <name>   the states of the button named <name> (any kind of button), one per line;
                                     then its description; exits 1 if there's none
    desktop.py <pid> listed          every node on screen inside a list item (a sidebar entry, say), one per line:
                                     its role, name, description and actions, tab-separated
    desktop.py <pid> poke <line>     puts the pointer over the node in a list item that `listed` shows as <line>,
                                     prints `listed` while it hovers there, then clicks it; exits 1 if there's none
    desktop.py <pid> drag <description> <from> <to>
                                     drags, with the mouse, across the node whose description starts <description>
                                     (the context bar, say): presses at <from> of its width from its left edge,
                                     moves in steps to <to> (either may lie outside 0..1) and releases there;
                                     prints its extents {"x", "y", "width", "height"} JSON; exits 1 if there's none
    desktop.py <pid> send <text>     puts <text> in the command field and clicks Send; exits 1 if there's no field
    desktop.py <pid> hover <name> [n|selected]
                                     puts the pointer over the list item holding something named <name> (or else containing it; the nth such,
                                     from 0, or the selected one) and leaves it there; prints that item as `item` does
                                     while it hovers; exits 1 if there's none
    desktop.py <pid> rightclick <name> [n|selected]
                                     right-clicks, with the mouse, that list item; exits 1 if there's none
    desktop.py <pid> focus-field     moves keyboard focus to the command field (out of any list row); exits 1 if there's none
    desktop.py <pid> rowclick <name> [n|selected]
                                     puts the pointer over that list item, waits (up to 10 s) for its "Conversation menu"
                                     button to show and clicks it with the mouse, leaving the pointer on it; prints the
                                     item as hovered; exits 1 if the item or its button isn't there
    desktop.py <pid> clicknode <name>
                                     clicks, with the mouse, the middle of whatever on screen is named <name> (a label,
                                     say); then moves the pointer off every window; exits 1 if there's none
    desktop.py <pid> key <key>       presses and releases <key> on the keyboard: Tab, Escape, Return or space
    desktop.py <pid> focus           the node holding keyboard focus, as `listed` prints it; then, if it's inside a
                                     list item, "in row:" and every name in that item, one per line; exits 1 if none
    desktop.py <pid> clickaway       clicks the mouse at the top-left corner, where no app window sits (closing an open menu), and leaves it there
    desktop.py <pid> rowbuttons      for each list item showing a "Conversation menu" button, its first name (a row's title), one
                                     per line: buttons only, not the button's tooltip, which shows the same text elsewhere
    desktop.py <pid> switch <name> [click]
                                     the on/off switch (switch, check box or toggle button) named <name>: "on" or "off",
                                     then "disabled" if it isn't sensitive (can't be changed); with click, does its action instead and
                                     prints nothing (exits 1 if the action is refused); exits 1 if there's none
    desktop.py <pid> away            moves the pointer off to the top-left corner, where no app window sits
    desktop.py <pid> shade <name>... how strongly each named node's text stands out from its own background, from
                                     a screenshot: {"<name>": <n>} JSON, <n> the summed RGB difference from the
                                     box's commonest colour of its most different tenth of pixels (dimmed text scores
                                     lower), for the last node on screen with that name (content, past the sidebar)
"""
import collections
import contextlib
import io
import json
import re
import subprocess
import sys
import time
import warnings

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi  # noqa: E402

warnings.simplefilter("ignore", DeprecationWarning)


# "push button" before AT-SPI 2.56, "button" since; toggle buttons stay pressed
BUTTONS = ("button", "push button", "toggle button", "radio button")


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


# Each display has its own persistent worker. Space only clicks that GTK
# could interpret as a double click, even when the row under them changed.
last_click = None


def single_click(x, y):
    global last_click
    if last_click is not None:
        gi.require_version("Gtk", "3.0")  # same Gdk as shade
        from gi.repository import Gtk

        settings = Gtk.Settings.get_default()
        px = settings.get_property("gtk-double-click-distance")
        prev_x, prev_y, when = last_click
        if abs(x - prev_x) <= px and abs(y - prev_y) <= px:
            # X timestamps use integer milliseconds; wait for the first tick past the limit.
            remaining = when + (settings.get_property("gtk-double-click-time") + 1) / 1000 - time.monotonic()
            if remaining > 0:
                time.sleep(remaining)
    clicked = Atspi.generate_mouse_event(x, y, "b1c")
    if clicked:
        last_click = x, y, time.monotonic()
    return clicked


def click_at(x, y):
    """A mouse click at [x], [y] on screen; then the pointer is moved off to the top-left corner, where no app
    window sits, so it isn't left hovering over the dot or the chat for whatever runs next."""
    clicked = single_click(x, y)
    Atspi.generate_mouse_event(0, 0, "abs")
    return clicked


def is_status_line(description):
    """The dot's description (DOT-2): "Ready", or ending " · <n> running"."""
    return description == "Ready" or description.endswith(" running")


def x_window(pid, width, height):
    """Where on screen [pid]'s X window of [width]x[height] is, and its id: (x, y, id); or None."""
    tree = subprocess.run(["xwininfo", "-root", "-tree"], capture_output=True, text=True).stdout
    for line in tree.splitlines():
        found = re.match(r"\s*(0x[0-9a-f]+) .*?\s(\d+)x(\d+)\+-?\d+\+-?\d+\s+\+(-?\d+)\+(-?\d+)", line)
        if not found or (int(found[2]), int(found[3])) != (width, height):
            continue
        owner = subprocess.run(["xprop", "-id", found[1], "_NET_WM_PID"], capture_output=True, text=True).stdout
        if owner.strip().endswith(f"= {pid}"):
            return int(found[4]), int(found[5]), int(found[1], 16)
    return None


def in_list_items(root):
    """(window, node) for every node on screen inside a list's item."""
    for i in range(root.get_child_count()):
        window = root.get_child_at_index(i)
        for node in showing(window):
            if node.get_role_name() != "list":
                continue
            for j in range(node.get_child_count()):
                for inner in showing(node.get_child_at_index(j)):
                    yield window, inner


def action_names(node):
    """Its actions' names; none if they can't be named (a selectable label's, say, in GTK 4)."""
    try:
        action = node.get_action_iface()
        return [action.get_action_name(i) for i in range(action.get_n_actions())] if action else []
    except Exception:
        return []


def click_box(pid, root, name):
    """A mouse click on the box of the check box named [name] (GTK 4's have no action): left in its extents."""
    for i in range(root.get_child_count()):
        window = root.get_child_at_index(i)
        for node in showing(window):
            if node.get_role_name() != "check box":
                continue
            if name is not None and node.get_name() != name:
                # Reply checks may have their text in a sibling label.
                parent = node.get_parent()
                if node.get_name() or not any(parent.get_child_at_index(j).get_name() == name
                                              for j in range(parent.get_child_count())):
                    continue
            box = node.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
            size = window.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
            at = x_window(pid, size.width, size.height)
            if at is None:
                return 1
            side = min(box.height, box.width)
            return 0 if click_at(at[0] + box.x + side // 2, at[1] + box.y + box.height // 2) else 1
    return 1


def line_of(node):
    actions = action_names(node)
    text = [node.get_role_name(), node.get_name() or "", node.get_description() or "", ",".join(actions)]
    return "\t".join(t.replace("\n", " ").replace("\t", " ") for t in text)


def list_item(pid, root, name, which):
    """(window, item, (x, y) its centre on screen) for the list item holding something named [name] (or else, whose name contains it): the nth
    such (from 0) or, if [which] is "selected", the selected one; or None."""
    for i in range(root.get_child_count()):
        window = root.get_child_at_index(i)
        for node in showing(window):
            if node.get_role_name() != "list":
                continue
            items = [node.get_child_at_index(j) for j in range(node.get_child_count())]
            # Items holding [name] exactly, or else ones holding a name containing it.
            holding = [item for item in items if any(inner.get_name() == name for inner in showing(item))] \
                or [item for item in items if any(name in (inner.get_name() or "") for inner in showing(item))]
            if which == "selected":
                holding = [item for item in holding if item.get_state_set().contains(Atspi.StateType.SELECTED)]
                nth = 0
            else:
                nth = int(which)
            if len(holding) <= nth:
                continue
            box = holding[nth].get_component_iface().get_extents(Atspi.CoordType.WINDOW)
            size = window.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
            at = x_window(pid, size.width, size.height)
            if at is None:
                print(f"no X window of {pid} sized {size.width}x{size.height}", file=sys.stderr)
                return None
            return window, holding[nth], (at[0] + box.x + box.width // 2, at[1] + box.y + box.height // 2)
    return None


def rows_with_menu_button(root):
    """The first name (a row's title) of every list item showing a "Conversation menu" button."""
    rows = []
    for i in range(root.get_child_count()):
        for lst in showing(root.get_child_at_index(i)):
            if lst.get_role_name() != "list":
                continue
            for j in range(lst.get_child_count()):
                inside = list(showing(lst.get_child_at_index(j)))
                if any(n.get_role_name() in BUTTONS and n.get_name() == "Conversation menu" for n in inside):
                    rows.append(next((n.get_name() for n in inside if n.get_name()), "?"))
    return rows


def activate(pid, root):
    """Gives X's input focus to the app's window holding the sidebar (or else its first), as a window manager would
    to the window in front, without moving the pointer, if none of its windows is active: keys go there, and only
    an active window tells which of its nodes has keyboard focus."""
    windows = [root.get_child_at_index(i) for i in range(root.get_child_count())]
    windows = [w for w in windows if w is not None and w.get_state_set().contains(Atspi.StateType.SHOWING)]
    windows.sort(key=lambda w: not any(n.get_role_name() == "list" for n in showing(w)))
    if not windows or any(w.get_state_set().contains(Atspi.StateType.ACTIVE) for w in windows):
        return
    size = windows[0].get_component_iface().get_extents(Atspi.CoordType.SCREEN)
    found = x_window(pid, size.width, size.height)
    if found is None:
        return
    from Xlib import X, display as xdisplay
    d = xdisplay.Display()
    d.create_resource_object("window", found[2]).set_input_focus(X.RevertToParent, X.CurrentTime)
    d.sync()
    d.close()


def print_item(item):
    for state in item.get_state_set().get_states():
        print(f"state: {state.value_nick}")
    for inner in showing(item):
        for text in (inner.get_name(), inner.get_description()):
            if text:
                print(text.replace("\n", " "))


def main(pid, command, *args):
    root = app(pid)
    if root is None:
        apps = Atspi.get_desktop(0).get_child_count()
        print(f"{pid} isn't on the accessibility bus ({apps} apps are)", file=sys.stderr)
        return 1
    root.set_cache_mask(Atspi.Cache.NONE)
    root.clear_cache()
    if command == "copy-selection":
        from Xlib import X, XK, display
        from Xlib.ext import xtest
        d = display.Display()
        ctrl = d.keysym_to_keycode(XK.XK_Control_L)
        for event, key in [(X.KeyPress, ctrl), (X.KeyPress, d.keysym_to_keycode(ord("c"))),
                           (X.KeyRelease, d.keysym_to_keycode(ord("c"))), (X.KeyRelease, ctrl)]:
            xtest.fake_input(d, event, key)
        d.sync()
        d.close()
        time.sleep(.15)
        read = """import gi
gi.require_version("Gtk", "3.0")
from gi.repository import Gtk, Gdk
print(Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD).wait_for_text(), end="")"""
        print(subprocess.check_output([sys.executable, "-c", read], text=True, timeout=4), end="")
        return 0
    if command in ("fade-activity", "hover-activity", "drag-activity", "visible-activity"):
        activate(pid, root)
        for i in range(root.get_child_count()):
            window = root.get_child_at_index(i)
            for node in showing(window):
                if node.get_role_name() in BUTTONS or args[0] not in (node.get_name() or ""):
                    continue
                box = node.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
                size = window.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
                print("label", box.x, box.y, box.width, box.height)
                viewport = None
                at = x_window(pid, size.width, size.height)
                if not at:
                    continue
                x, y = at[0] + box.x, at[1] + box.y
                # GTK reports popover offsets relative to the anchor, not the X popup.
                parent = node.get_parent()
                while parent and parent != window:
                    b = parent.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
                    if viewport is None and parent.get_role_name() == "scroll pane":
                        viewport = b
                    popup = x_window(pid, b.width, b.height)
                    if popup and popup != at:
                        x, y = popup[0] + box.x - b.x, popup[1] + box.y - b.y
                        viewport = b
                        break
                    parent = parent.get_parent()
                if command == "hover-activity":
                    Atspi.generate_mouse_event(x + min(28, box.width // 2), y + 8, "abs")
                    return 0
                if command == "fade-activity":
                    from screen import Shot, diff
                    from Xlib import X, display
                    from Xlib.ext import xtest

                    # Sample the overflowing first line, excluding the Copy control.
                    right = x + box.width
                    if viewport:
                        right = min(right, x + viewport.x + viewport.width - box.x)
                    if args[1] == "row":
                        for button in showing(window):
                            if button.get_name() == "Copy" and button.get_role_name() in BUTTONS:
                                b = button.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
                                if b.y < box.y + box.height and b.y + b.height > box.y:
                                    right = min(right, at[0] + b.x)
                    height = box.height // len(args[0].splitlines())
                    Atspi.generate_mouse_event(x + 28, y + height // 2, "abs")
                    time.sleep(.4)

                    def profile():
                        shot = Shot(None)
                        if not (0 <= x < right - 60 and right <= shot.w and 0 <= y < y + height <= shot.h):
                            return []
                        cols = [[shot.px(i, j) for j in range(y, y + height)] for i in range(x, right)]
                        bg = collections.Counter(p for col in cols for p in col).most_common(1)[0][0]
                        return [max(diff(p, bg) for p in col) for col in cols]

                    peak = profile()
                    full = max(peak, default=0)
                    end = max((i + 1 for i, v in enumerate(peak) if v > full * .08), default=0)
                    print("width, ink end, full contrast, trailing contrast", len(peak), end, full, peak[-48:])
                    if full < 60 or end < max(40, len(peak) - 40):
                        return 1
                    last = max(peak[end-6:end])
                    if last >= .6 * full or last >= max(peak[end-40:end-12]):
                        return 1
                    # A horizontal wheel notch must not move the text.
                    d = display.Display()
                    xtest.fake_input(d, X.ButtonPress, 7)
                    xtest.fake_input(d, X.ButtonRelease, 7)
                    d.sync()
                    d.close()
                    time.sleep(.35)
                    after = profile()
                    print("contrast after horizontal wheel", after[-48:])
                    return 0 if peak == after else 1
                if not viewport:
                    continue
                print("panel or popup", viewport.x, viewport.y, viewport.width, viewport.height)
                if box.y < viewport.y or box.y + box.height > viewport.y + viewport.height:
                    continue
                if command == "visible-activity":
                    return 0
                # Count painted lines before selection adds a highlight. Sample the
                # leading text, clear of the right-edge fade and Copy button.
                from fade import count_lines
                from screen import Shot, TEXT, diff
                shot = Shot(None)
                right = min(x + box.width, x + viewport.x + viewport.width - box.x, shot.w)
                if not (0 <= x < right and 0 <= y < y + box.height <= shot.h):
                    continue
                rows = [[shot.px(i, j) for i in range(x, x + (right - x) // 2)]
                        for j in range(y, y + box.height)]
                bg = collections.Counter(p for row in rows for p in row).most_common(1)[0][0]
                lines = count_lines(any(diff(p, bg) > TEXT for p in row) for row in rows)
                print("painted lines", lines, "source lines", len(args[0].splitlines()))
                if lines != len(args[0].splitlines()):
                    continue
                Atspi.generate_mouse_event(x + 1, y + 7, "abs")
                time.sleep(.25)
                Atspi.generate_mouse_event(x + 1, y + 7, "b1p")
                for n in range(1, 13):
                    time.sleep(.025)
                    end = x + min(150, viewport.width - 2) * n // 12, y + (box.height - 6) * n // 12
                    Atspi.generate_mouse_event(*end, "abs")
                Atspi.generate_mouse_event(*end, "b1r")
                return 0
        return 1
    if command == "sensitive":
        for node in everything(root):
            if node.get_name() == args[0] and node.get_role_name() in BUTTONS:
                print(node.get_state_set().contains(Atspi.StateType.SENSITIVE))
                return 0
        return 1
    if command == "description-of":
        for node in everything(root):
            if node.get_name() == args[0] and node.get_description():
                print(node.get_description())
        return 0
    if command == "selected-text":
        for node in everything(root):
            if node.get_name() == args[0]:
                text = node.get_text_iface()
                if text and text.get_n_selections():
                    span = Atspi.Text.get_selection(text, 0)
                    print(Atspi.Text.get_text(text, span.start_offset, span.end_offset))
                    return 0
        return 1
    if command == "name-lines":
        # Preserve line breaks within a single multi-line label.
        for node in everything(root):
            if node.get_name():
                print(node.get_name())
        return 0
    if command == "log-text":
        for window in everything(root):
            if window.get_name() == "Saambha logs" and window.get_role_name() in ("frame", "window", "dialog"):
                for node in showing(window):
                    text = node.get_text_iface()
                    if text is not None:
                        print(Atspi.Text.get_text(text, 0, Atspi.Text.get_character_count(text)))
                return 0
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
    if command == "click-check":  # First check, card title may be outside its row.
        return click_box(pid, root, None)
    if command == "click":
        for node in everything(root):
            # "push button" before AT-SPI 2.56, "button" since
            if node.get_role_name() in BUTTONS and node.get_name() == args[0]:
                return 0 if node.get_action_iface().do_action(0) else 1
        return click_box(pid, root, args[0])
    if command == "card-bounds":
        # The smallest accessible container shared by the header and composer,
        # not the transparent window that covers the screen.
        def ancestors(name):
            for node in everything(root):
                if node.get_role_name() in BUTTONS and node.get_name() == name:
                    while node is not None and node != root:
                        yield node
                        node = node.get_parent()
                    break
        composer = list(ancestors("Send"))
        for node in ancestors("Pop out"):
            if node in composer:
                box = node.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
                print(json.dumps([box.x, box.y, box.width, box.height]))
                return 0
        return 1
    if command == "tree":
        for node in everything(root):
            actions = action_names(node)
            component = node.get_component_iface()
            box = component.get_extents(Atspi.CoordType.WINDOW) if component else None
            where = (box.x, box.y, box.width, box.height) if box else None
            print(f"{node.get_role_name()}\t{node.get_name()!r}\t{node.get_description()!r}\t{actions}\t{where}")
        return 0
    if command == "pick-many":
        # Reuse the same accessibility connection; don't wait for page contents between clicks.
        for name in args:
            if main(pid, "pick", name):
                return 1
        return 0
    if command in ("pick", "scroll-and-pick"):
        target = args[-1] if command == "scroll-and-pick" else args[0]
        for i in range(root.get_child_count()):
            window = root.get_child_at_index(i)
            for node in showing(window):
                if node.get_role_name() != "list":
                    continue
                items = [node.get_child_at_index(j) for j in range(node.get_child_count())]
                holding = [j for j, item in enumerate(items) if any(inner.get_name() == target for inner in showing(item))]
                nth = int(args[1]) if command == "pick" and len(args) > 1 else 0
                if len(holding) <= nth:
                    continue
                # AT-SPI tells where the item is in its window; find that window on X by its size.
                box = items[holding[nth]].get_component_iface().get_extents(Atspi.CoordType.WINDOW)
                if box.width <= 0 or box.height <= 0:
                    continue
                size = window.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
                at = x_window(pid, size.width, size.height)
                if at is None:
                    print(f"no X window of {pid} sized {size.width}x{size.height}", file=sys.stderr)
                    return 1
                if command == "scroll-and-pick":
                    # Resolve the row before scrolling so the click follows immediately.
                    point = (at[0] + box.x + box.width // 2, at[1] + box.y + box.height // 2)
                    return main(pid, "scroll-click", args[0], *point)
                return 0 if click_at(at[0] + box.x + box.width // 2, at[1] + box.y + box.height // 2) else 1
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
    if command == "states":
        for node in everything(root):
            if node.get_role_name() in BUTTONS and node.get_name() == args[0]:
                for state in node.get_state_set().get_states():
                    print(state.value_nick)
                print(f"description: {node.get_description() or ''}")
                return 0
        # Not a button: any other node so named (a selectable command line, say).
        for node in everything(root):
            if node.get_name() == args[0]:
                for state in node.get_state_set().get_states():
                    print(state.value_nick)
                print(f"role: {node.get_role_name()}")
                return 0
        return 1
    if command == "text":
        # The text content (AT-SPI Text) of the first node named args[0] that has some: a label's own words when its
        # accessible name says what it is.
        for node in everything(root):
            if node.get_name() != args[0]:
                continue
            text = node.get_text_iface()
            if text is not None:
                content = Atspi.Text.get_text(text, 0, Atspi.Text.get_character_count(text))
                if content:
                    print(content)
                    return 0
        return 1
    if command in ("drag", "drag-name"):
        for i in range(root.get_child_count()):
            window = root.get_child_at_index(i)
            for node in showing(window):
                if not ((node.get_description() or "").startswith(args[0]) if command == "drag" else node.get_name() == args[0]):
                    continue
                box = node.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
                size = window.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
                at = x_window(pid, size.width, size.height)
                if at is None:
                    print(f"no X window of {pid} sized {size.width}x{size.height}", file=sys.stderr)
                    return 1
                y = at[1] + box.y + box.height // 2
                start, end = (at[0] + box.x + round(box.width * float(f)) for f in args[1:3])
                Atspi.generate_mouse_event(start, y, "abs")
                time.sleep(0.2)
                Atspi.generate_mouse_event(start, y, "b1p")
                steps = 12
                for step in range(1, steps + 1):
                    time.sleep(0.05)
                    Atspi.generate_mouse_event(start + (end - start) * step // steps, y, "abs")
                time.sleep(0.2)
                Atspi.generate_mouse_event(end, y, "b1r")
                Atspi.generate_mouse_event(0, 0, "abs")
                print(json.dumps({"x": box.x, "y": box.y, "width": box.width, "height": box.height}))
                return 0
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
    if command in ("type", "field", "field-bounds"):
        for node in everything(root):
            if node.get_role_name() == "text" and node.get_editable_text_iface() is not None:
                if len(args) > 1 and Atspi.Text.get_text(node, 0, Atspi.Text.get_character_count(node)) != args[1]:
                    continue
                if command == "field-bounds":
                    box = node.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
                    print(json.dumps([box.x, box.y, box.width, box.height]))
                    return 0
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
    if command == "painted":
        from screen import Shot, message_geometry
        # Window-relative GTK hints; find the actual edges on the X display.
        window = max((root.get_child_at_index(i) for i in range(root.get_child_count())),
                     key=lambda w: w.get_extents(Atspi.CoordType.WINDOW).width)
        size = window.get_extents(Atspi.CoordType.WINDOW)
        at = x_window(pid, size.width, size.height)
        if not at:
            return 1
        shot = Shot(None)
        result = []
        for kind, (x, y, w, h) in json.loads(args[0]):
            x, y = x + at[0], y + at[1]
            box = message_geometry(shot, kind, x, y, w, h)
            if not box:
                return 1
            x, y, w, h = box
            result.append([x-at[0], y-at[1], w, h])
        print(json.dumps(result))
        return 0
    if command == "hover-pane":
        for i in range(root.get_child_count()):
            window = root.get_child_at_index(i)
            for pane in showing(window):
                if pane.get_role_name() != "scroll pane" or not any(n.get_name() == args[0] for n in showing(pane)):
                    continue
                size = window.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
                at = x_window(pid, size.width, size.height)
                if at is None:
                    return 1
                box = pane.get_extents(Atspi.CoordType.WINDOW)
                Atspi.generate_mouse_event(at[0]+box.x+box.width//2, at[1]+box.y+box.height//2, "abs")
                return 0
        return 1
    if command in ("scroll", "scroll-to-first", "scroll-click"):
        for node in everything(root):
            if node.get_role_name() == "scroll pane" and any((n.get_name() or "").startswith(args[0]) for n in showing(node)):
                for i in range(node.get_child_count()):  # its scroll bars
                    bar = node.get_child_at_index(i)
                    value = bar.get_value_iface() if bar.get_role_name() == "scroll bar" else None
                    if value is None:
                        continue
                    if command == "scroll-click":
                        if value.get_current_value() <= 0:
                            return 1
                        value.set_current_value(0.0)
                        return 0 if click_at(*args[1:]) else 2
                    if command == "scroll-to-first":
                        # Reaching the top may prepend another exchange and move the scrollbar.
                        # Keep the same bar while the history grows rather than walking it all per step.
                        for _ in range(80):
                            value.set_current_value(0.0)
                            time.sleep(0.1)
                            if len(args) > 2:
                                for label in showing(node):
                                    if (label.get_name() or "").startswith(args[2]):
                                        print("unexpected reply", label.get_name())
                                        return 2
                            if value.get_current_value() > 0:
                                continue
                            area = node.get_extents(Atspi.CoordType.WINDOW)
                            for label in showing(node):
                                if label.get_name() == args[1]:
                                    box = label.get_extents(Atspi.CoordType.WINDOW)
                                    if box.height > 0 and area.y <= box.y + box.height // 2 < area.y + area.height:
                                        return 0
                                    break
                        print("scroll position", value.get_current_value(), "max", value.get_maximum_value())
                        return 1
                    page = node.get_extents(Atspi.CoordType.WINDOW).height
                    if len(args) > 1:
                        value.set_current_value((value.get_maximum_value() - page) * float(args[1]))
                    print(json.dumps({"at": value.get_current_value(), "max": value.get_maximum_value(), "page": page}))
                    return 0
        return 1
    if command == "activate-button":
        activate(pid, root)
        for node in everything(root):
            if node.get_name() == args[0] and node.get_role_name() in BUTTONS:
                if not node.get_state_set().contains(Atspi.StateType.FOCUSABLE):
                    return 1
                # Traverse with Tab: GTK need not implement AT-SPI grab_focus.
                for _ in range(300):
                    node.clear_cache()
                    if node.get_state_set().contains(Atspi.StateType.FOCUSED):
                        return 0 if Atspi.generate_keyboard_event(0x20, None, Atspi.KeySynthType.SYM) else 1
                    if not Atspi.generate_keyboard_event(0xff09, None, Atspi.KeySynthType.SYM):
                        return 1
                    time.sleep(0.025)
                return 1
        return 1
    if command == "press":
        # Does the action of whatever's on screen named args[0] that has one, but a label (whose actions copy it): a button, a menu's or a
        # list's item, a combo box's choice.
        for node in everything(root):
            action = node.get_action_iface()
            if node.get_name() == args[0] and node.get_role_name() != "label" and action is not None and action.get_n_actions() > 0:
                return 0 if action.do_action(0) else 1
        return 1
    if command == "slider":
        # The first slider on screen: prints "<min> <max> <value>"; with args[0], sets its value first.
        for node in everything(root):
            value = node.get_value_iface() if node.get_role_name() == "slider" else None
            if value is not None:
                if args:
                    value.set_current_value(float(args[0]))
                print(f"{value.get_minimum_value():g} {value.get_maximum_value():g} {value.get_current_value():g}")
                return 0
        return 1
    if command == "click-prefix":
        # Like "click", for the button whose name starts with args[0] (a picker's button, whose name takes
        # in its open popover's text).
        for node in everything(root):
            if node.get_role_name() in BUTTONS and (node.get_name() or "").startswith(args[0]):
                return 0 if node.get_action_iface().do_action(0) else 1
        return 1
    if command == "click-after":
        # Like "click", for the first button named args[1] after the node named args[0] that isn't a button: that
        # card's or section's own button (its "Test connection", say), when several share the name.
        inside = False
        for node in everything(root):
            name = node.get_name() or ""
            if inside and node.get_role_name() in BUTTONS and name == args[1]:
                return 0 if node.get_action_iface().do_action(0) else 1
            if name == args[0] and node.get_role_name() not in BUTTONS:
                inside = True
        return 1
    if command == "under":
        # Everything on screen after the node named args[0] and before the next one named args[1] that
        # isn't a button: a section's content, between its heading and the next heading. Printed as "tree".
        inside = False
        for node in everything(root):
            name = node.get_name() or ""
            if inside and name == args[1] and node.get_role_name() not in BUTTONS:
                break
            if inside:
                print(line_of(node))
            if name == args[0] and node.get_role_name() not in BUTTONS:
                inside = True
        return 0 if inside else 1
    if command == "item":
        # For each list item on screen holding something named args[0]: "state: <nick>" for each of the
        # item's states, then every name and description inside it, then a "--" line.
        found = False
        for i in range(root.get_child_count()):
            for node in showing(root.get_child_at_index(i)):
                if node.get_role_name() != "list":
                    continue
                for j in range(node.get_child_count()):
                    item = node.get_child_at_index(j)
                    inside = list(showing(item))
                    if not any(inner.get_name() == args[0] for inner in inside):
                        continue
                    found = True
                    for state in item.get_state_set().get_states():
                        print(f"state: {state.value_nick}")
                    for inner in inside:
                        for text in (inner.get_name(), inner.get_description()):
                            if text:
                                print(text.replace("\n", " "))
                    print("--")
        return 0 if found else 1
    if command == "listed":
        for _, node in in_list_items(root):
            print(line_of(node))
        return 0
    if command == "poke":
        for window, node in in_list_items(root):
            if line_of(node) != args[0]:
                continue
            box = node.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
            size = window.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
            at = x_window(pid, size.width, size.height)
            if at is None:
                print(f"no X window of {pid} sized {size.width}x{size.height}", file=sys.stderr)
                return 1
            x, y = at[0] + box.x + box.width // 2, at[1] + box.y + box.height // 2
            Atspi.generate_mouse_event(x, y, "abs")
            time.sleep(0.7)
            for _, under in in_list_items(root):
                print(line_of(under))
            return 0 if click_at(x, y) else 1
        return 1
    if command in ("hover", "rightclick"):
        found = list_item(pid, root, args[0], args[1] if len(args) > 1 else "0")
        if found is None:
            return 1
        _, item, (x, y) = found
        if command == "rightclick":
            clicked = Atspi.generate_mouse_event(x, y, "b3c")
            time.sleep(0.5)
            Atspi.generate_mouse_event(0, 0, "abs")
            return 0 if clicked else 1
        Atspi.generate_mouse_event(x, y, "abs")
        time.sleep(0.7)
        item.clear_cache()
        print_item(item)
        return 0
    if command == "filter-option":
        # Locate the three checkboxes rather than like-named sidebar sections.
        for node in everything(root):
            if node.get_name() != "Conversations" or node.get_role_name() not in ("check box", "check menu item"):
                continue
            group = node.get_parent()
            while group and group != root:
                children = list(showing(group))
                checks = [n for n in children if n.get_role_name() in ("check box", "check menu item")]
                if sorted(n.get_name() for n in checks) == ["Artifacts", "Conversations", "Tasks"]:
                    if args[0] == "visible":
                        return 0
                    if args[0] == "checked":
                        checked = sorted(n.get_name() for n in checks
                                         if n.get_state_set().contains(Atspi.StateType.CHECKED))
                        print(checked)
                        return 0 if checked == sorted(args[1:]) else 1
                    for option in checks:
                        if option.get_name() == args[0]:
                            action = option.get_action_iface()
                            if action and action.get_n_actions():
                                return 0 if action.do_action(0) else 1
                            # GTK reports offsets from the Show button, but the popover has its own X window.
                            box = option.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
                            panel = group
                            while panel and panel != root and panel.get_role_name() == "panel":
                                area = panel.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
                                at = x_window(pid, area.width, area.height)
                                if at:
                                    return 0 if click_at(at[0] + box.x - area.x + box.width // 2,
                                                         at[1] + box.y - area.y + box.height // 2) else 1
                                panel = panel.get_parent()
                            return 1
                group = group.get_parent()
        return 1
    if command == "host-state":
        for host in everything(root):
            if host.get_role_name() in BUTTONS and host.get_name() == "Host":
                for node in showing(host):
                    if node.get_editable_text_iface():
                        print("field")
                    if node.get_name():
                        kind = "button" if node.get_role_name() in BUTTONS else "text"
                        print(kind, node.get_name())
                return 0
        return 1
    if command == "host-labels":
        # Only the inline form under Host, excluding the saved rows and chat toasts.
        for host in everything(root):
            if host.get_role_name() not in BUTTONS or host.get_name() != "Host":
                continue
            for node in showing(host):
                if node.get_role_name() not in BUTTONS or not (node.get_name() or "").startswith("Add"):
                    continue
                form = node.get_parent()
                while form and form != host:
                    children = list(showing(form))
                    if any(n.get_editable_text_iface() for n in children):
                        for child in children:
                            if child.get_role_name() in ("label", "alert", "static") and child.get_name():
                                print(child.get_name())
                        return 0
                    form = form.get_parent()
        return 1
    if command == "host-field":
        for node in everything(root):
            field = node.get_editable_text_iface()
            if not field:
                continue
            labels = [node.get_name(), node.get_description(), *node.get_attributes().values()]
            print(labels)
            if args[0] in " ".join(filter(None, labels)).lower():
                return 0 if field.set_text_contents(args[1]) else 1
        return 1
    if command == "search-text":
        activate(pid, root)
        for node in everything(root):
            field = node.get_editable_text_iface()
            if field and node.get_state_set().contains(Atspi.StateType.FOCUSED):
                return 0 if field.set_text_contents(args[0]) else 1
        return 1
    if command == "focused-value":
        activate(pid, root)
        for node in everything(root):
            if node.get_role_name() == "text" and node.get_state_set().contains(Atspi.StateType.FOCUSED):
                print(Atspi.Text.get_text(node, 0, Atspi.Text.get_character_count(node)))
                return 0
        return 1
    if command == "focus-field":
        for node in everything(root):
            if node.get_role_name() == "text" and node.get_editable_text_iface() is not None:
                if args and Atspi.Text.get_text(node, 0, Atspi.Text.get_character_count(node)) != args[0]:
                    continue
                try:
                    if node.get_component_iface().grab_focus():
                        return 0
                except gi.repository.GLib.Error:
                    pass
                # Not every toolkit takes focus over AT-SPI: click into the field instead.
                window = node
                while window.get_role_name() not in ("frame", "window"):
                    window = window.get_parent()
                box = node.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
                size = window.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
                at = x_window(pid, size.width, size.height)
                if at is None:
                    print(f"no X window of {pid} sized {size.width}x{size.height}", file=sys.stderr)
                    return 1
                return 0 if click_at(at[0] + box.x + box.width // 2, at[1] + box.y + box.height // 2) else 1
        return 1
    if command == "rowclick":
        found = list_item(pid, root, args[0], args[1] if len(args) > 1 else "0")
        if found is None:
            return 1
        window, item, (x, y) = found
        Atspi.generate_mouse_event(x, y, "abs")
        # Hovered: wait for its button to show (up to 10 s), then click it.
        size = window.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
        at = x_window(pid, size.width, size.height)
        for _ in range(100):
            item.clear_cache()
            button = next((n for n in showing(item) if n.get_role_name() in BUTTONS and (n.get_name() == "Conversation menu" or (len(args) > 2 and args[2] == "artifact"))), None)
            if button is not None or at is None:
                break
            time.sleep(0.1)
        print_item(item)
        if button is None or at is None:
            return 1
        box = button.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
        return 0 if single_click(at[0] + box.x + box.width // 2, at[1] + box.y + box.height // 2) else 1
    if command == "clicknode":
        # A mouse click on the middle of whatever's on screen named args[0] (a label, say), leaving the pointer off
        # every window after.
        for i in range(root.get_child_count()):
            window = root.get_child_at_index(i)
            for node in showing(window):
                if node.get_name() != args[0]:
                    continue
                box = node.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
                size = window.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
                at = x_window(pid, size.width, size.height)
                if at is None:
                    return 1
                return 0 if click_at(at[0] + box.x + box.width // 2, at[1] + box.y + box.height // 2) else 1
        return 1
    if command == "key":
        keys = {"Tab": 0xff09, "Escape": 0xff1b, "Return": 0xff0d, "space": 0x20}
        if args[0] not in keys:
            raise SystemExit(f"unknown key {args[0]}")
        activate(pid, root)
        return 0 if Atspi.generate_keyboard_event(keys[args[0]], None, Atspi.KeySynthType.SYM) else 1
    if command == "focus":
        activate(pid, root)
        for node in everything(root):
            if not node.get_state_set().contains(Atspi.StateType.FOCUSED):
                continue
            print(line_of(node))
            up = node
            while up is not None and up.get_role_name() not in ("list item", "frame", "window"):
                up = up.get_parent()
            if up is not None and up.get_role_name() == "list item":
                print("in row:")
                for inner in showing(up):
                    if inner.get_name():
                        print(inner.get_name().replace("\n", " "))
            return 0
        return 1
    if command == "clickaway":
        return 0 if single_click(0, 0) else 1
    if command == "rowbuttons":
        for title in rows_with_menu_button(root):
            print(title)
        return 0
    if command == "task-switch":
        for row in everything(root):
            if row.get_role_name() != "list item" or not any(n.get_name() == args[0] for n in showing(row)):
                continue
            for node in showing(row):
                if node.get_role_name() in ("switch", "check box", "toggle button"):
                    action = node.get_action_iface()
                    if action is not None and action.get_n_actions() > 0:
                        return 0 if action.do_action(0) else 1
        return 1
    if command == "switch":
        for node in everything(root):
            if node.get_role_name() not in ("switch", "check box", "toggle button") or node.get_name() != args[0]:
                continue
            states = node.get_state_set()
            if len(args) > 1 and args[1] == "click":
                action = node.get_action_iface()
                return 0 if action is not None and action.get_n_actions() > 0 and action.do_action(0) else 1
            on = states.contains(Atspi.StateType.CHECKED) or states.contains(Atspi.StateType.PRESSED)
            print("on" if on else "off")
            if not states.contains(Atspi.StateType.SENSITIVE):
                print("disabled")
            return 0
        return 1
    if command in ("shade", "background", "mouseover", "walk-to-button", "screen-boxes", "menu-hover"):
        gi.require_version("Gdk", "3.0")
        from gi.repository import Gdk
        found = {}
        for i in range(root.get_child_count()):
            window = root.get_child_at_index(i)
            for node in showing(window):
                if node.get_name() in args:
                    found[node.get_name()] = (window, node)
        if command in ("screen-boxes", "menu-hover"):
            boxes = []
            for name in args:
                if name not in found:
                    return 1
                window, node = found[name]
                box = node.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
                # GTK positions a popover relative to its opener in AT-SPI, but
                # places it in a separate X window that may be shifted to fit.
                panel = node.get_parent()
                while panel and panel != window:
                    area = panel.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
                    at = x_window(pid, area.width, area.height)
                    if at:
                        boxes.append([at[0]+box.x-area.x, at[1]+box.y-area.y, box.width, box.height])
                        break
                    panel = panel.get_parent()
                else:
                    return 1
            if command == "menu-hover":
                x, y, w, h = boxes[0]
                Atspi.generate_mouse_event(x+w//2, y+h//2, "abs")
            print(json.dumps(boxes))
            return 0
        found = {name: (window, node.get_component_iface().get_extents(Atspi.CoordType.WINDOW))
                 for name, (window, node) in found.items()}
        if command in ("mouseover", "walk-to-button"):
            if args[0] not in found:
                return 1
            window, box = found[args[0]]
            size = window.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
            at = x_window(pid, size.width, size.height)
            if at is None:
                return 1
            target = at[0] + box.x + box.width // 2, at[1] + box.y + box.height // 2
            if command == "walk-to-button":
                # Cross the gap as a pointer would, not in a single jump.
                pointer = Gdk.Display.get_default().get_default_seat().get_pointer()
                _, x, y = pointer.get_position()
                dx, dy = target[0] - x, target[1] - y
                steps = max(abs(dx), abs(dy), 1)
                for i in range(1, steps + 1):
                    Atspi.generate_mouse_event(x + dx * i // steps, y + dy * i // steps, "abs")
                    time.sleep(0.005)
                return 0
            Atspi.generate_mouse_event(*target, "abs")
            time.sleep(0.35)
        screen = Gdk.get_default_root_window()
        shot = Gdk.pixbuf_get_from_window(screen, 0, 0, screen.get_width(), screen.get_height())
        data, stride, n = shot.get_pixels(), shot.get_rowstride(), shot.get_n_channels()
        out = {}
        for name, (window, box) in found.items():
            size = window.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
            at = x_window(pid, size.width, size.height)
            if at is None or box.width <= 0:
                continue
            pixels = []
            for y in range(at[1] + box.y, min(at[1] + box.y + box.height, shot.get_height())):
                for x in range(at[0] + box.x, min(at[0] + box.x + box.width, shot.get_width())):
                    i = y * stride + x * n
                    pixels.append((data[i], data[i + 1], data[i + 2]))
            if not pixels:
                continue
            bg = collections.Counter(pixels).most_common(1)[0][0]
            diffs = sorted((sum(abs(a - b) for a, b in zip(p, bg)) for p in pixels), reverse=True)
            top = diffs[:max(1, len(diffs) // 10)]
            out[name] = sum(top) / len(top) if command == "shade" else bg
        print(json.dumps(out))
        return 0 if len(out) == len(set(args)) else 1
    if command == "away":
        Atspi.generate_mouse_event(0, 0, "abs")
        return 0
    raise SystemExit(f"unknown command {command}")


def serve():
    for _ in range(100):
        desktop = Atspi.get_desktop(0)
        if desktop.get_child_count() >= 0:
            break
        time.sleep(0.02)
    desktop.set_cache_mask(Atspi.Cache.NONE)
    real_out = sys.stdout
    real_out.write("ready\n")
    real_out.flush()
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        req = json.loads(line)
        desktop.clear_cache()
        out, err = io.StringIO(), io.StringIO()
        try:
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                code = main(int(req["pid"]), *req["args"])
        except SystemExit as exc:
            code = exc.code if isinstance(exc.code, int) else 1
            if isinstance(exc.code, str):
                err.write(exc.code + "\n")
        except Exception as exc:
            code = 1
            err.write(f"{exc}\n")
        real_out.write(json.dumps({"code": code, "stdout": out.getvalue(), "stderr": err.getvalue()}) + "\n")
        real_out.flush()
    return 0


if __name__ == "__main__":
    if len(sys.argv) == 2 and sys.argv[1] == "--serve":
        sys.exit(serve())
    sys.exit(main(int(sys.argv[1]), *sys.argv[2:]))
