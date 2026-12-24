"""DOT-6: an unrelated window. Watch focus during resize, or check for stray keys after clicking the card."""
import signal
import sys
import time
from Xlib import X, display
from Xlib.ext import xtest

d = display.Display()
w = d.screen().root.create_window(10, 10, 110, 50, 0, d.screen().root_depth,
                                  event_mask=X.FocusChangeMask | X.KeyPressMask)
w.set_wm_name("Keyboard owner")
signal.alarm(10)
w.map()
while d.next_event().type != X.FocusIn:
    pass
signal.alarm(0)
print("focused", flush=True)
request = sys.stdin.read().split()
if request:
    x, y, text = request
    if d.get_input_focus().focus != w:
        sys.exit("other window lost focus before clicking the card")
    xtest.fake_input(d, X.MotionNotify, x=int(x), y=int(y))
    d.sync()
    time.sleep(.1)
    xtest.fake_input(d, X.ButtonPress, 1)
    xtest.fake_input(d, X.ButtonRelease, 1)
    d.sync()
    time.sleep(.3)
    for letter in text:
        code = d.keysym_to_keycode(ord(letter))
        xtest.fake_input(d, X.KeyPress, code)
        xtest.fake_input(d, X.KeyRelease, code)
    d.sync()
    received = []
    while d.pending_events():
        event = d.next_event()
        if event.type == X.KeyPress:
            received.append(chr(d.keycode_to_keysym(event.detail, 0)))
    if received:
        sys.exit(f"other window received {''.join(received)!r}")
    sys.exit(0)

focus = d.get_input_focus().focus
while d.pending_events():
    if d.next_event().type == X.FocusOut:
        sys.exit(f"window {w.id} lost keyboard focus; now {focus}")
