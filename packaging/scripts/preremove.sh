#!/bin/sh
# Stops the service when the package is removed, not when it is upgraded.
# Arguments: Debian "remove" or "upgrade", RPM "0" on removal.
set -e

case "$1" in
    remove | 0)
        if [ -d /run/systemd/system ]; then
            systemctl disable --now forgeshelf.service || true
        fi
        ;;
esac
