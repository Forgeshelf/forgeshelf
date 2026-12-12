#!/bin/sh
# The data in /var/lib/forgeshelf and the service account stay: removing the
# package never deletes the database or the cache.
set -e

if [ -d /run/systemd/system ]; then
    systemctl daemon-reload || true
fi
