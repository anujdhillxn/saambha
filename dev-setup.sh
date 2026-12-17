#!/usr/bin/env bash
# Sets up whatever is missing, then (re)starts Saambha in the background.
set -euo pipefail
cd "$(dirname "$0")"
scripts/install.sh
if [ -f src/desktop/.env ]; then
    # The old process can overwrite advanced settings with its last save.
    systemctl --user stop saambha
    (cd src/desktop && python3 ../../scripts/migrate-preferences.py)
fi
systemctl --user restart saambha
echo
echo "Saambha is running, and starts when you log in (status: systemctl --user status saambha)."
