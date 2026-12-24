"""DOT-5: independent accessibility client scanning the app until stdin closes."""
import select
import sys
from desktop import app, Atspi, everything
from gi.repository import GLib

root = app(int(sys.argv[1]))
root.set_cache_mask(Atspi.Cache.NONE)
count = 0
while not select.select([sys.stdin], [], [], 0)[0]:
    try:
        root.clear_cache()
        for node in everything(root):
            node.get_name()
        count += 1
        if count == 1:
            print("ready", flush=True)
    except GLib.Error:
        # A node may disappear during the traversal.
        continue
if count < 2:
    sys.exit(f"only {count} accessibility scans completed")
