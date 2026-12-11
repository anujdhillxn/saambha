#!/usr/bin/env bash
# Runs a command on a desktop that has no accessibility bus of its own (CI's xvfb): starts the bus,
# points everything at it, and starts its registry and the desktop portal. Apps only show on the bus
# if both are up when they start: GTK asks the portal first, and gives up on the bus while it starts.
#     dbus-run-session -- xvfb-run -a tests/support/accessible-session.sh cargo test
set -euo pipefail
address=$(gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus --method org.a11y.Bus.GetAddress)
address=${address#(\'}
export AT_SPI_BUS_ADDRESS=${address%\',)}
/usr/libexec/at-spi2-registryd &
python3 - <<'PY'
import time, gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi
for _ in range(100):
    if Atspi.get_desktop(0).get_child_count() >= 0:
        break
    time.sleep(0.1)
else:
    raise SystemExit("the accessibility registry never came up")
PY
gdbus call --session --timeout 30 --dest org.freedesktop.portal.Desktop --object-path /org/freedesktop/portal/desktop \
    --method org.freedesktop.portal.Settings.ReadAll "@as []" >/dev/null || true # none: GTK won't wait for one
"$@"
