"""Resize Xvfb’s single output, keeping the active mode within the framebuffer."""
import sys
from Xlib import display
from Xlib.ext import randr

d = display.Display()
root = d.screen().root
width, height = map(int, sys.argv[1].split("x"))
resources = root.xrandr_get_screen_resources()
output, = resources.outputs
crtc, = resources.crtcs
mode = next((m.id for m in resources.modes if (m.width, m.height) == (width, height)), None)
if mode is None:
    assert (width, height) == (1024, 768)
    mode = root.xrandr_create_mode(dict(
        id=0, width=width, height=height, dot_clock=65000000,
        h_sync_start=1048, h_sync_end=1184, h_total=1344, h_skew=0,
        v_sync_start=771, v_sync_end=777, v_total=806,
        name_length=len(sys.argv[1]), flags=0), sys.argv[1]).mode
    d.xrandr_add_output_mode(output, mode)


def configure(mode, outputs):
    stamp = root.xrandr_get_screen_resources().config_timestamp
    result = d.xrandr_set_crtc_config(crtc, stamp, 0, 0, mode, randr.Rotate_0, outputs)
    assert result.status == 0, result


shrinking = width < d.screen().width_in_pixels
if shrinking:
    configure(mode, [output])
root.xrandr_set_screen_size(width, height, round(width * .254), round(height * .254))
if not shrinking:
    configure(mode, [output])
d.sync()
