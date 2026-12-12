#!/bin/sh
# Service account, created before the files so that the configuration file
# can belong to its group.
set -e

if ! getent group forgeshelf >/dev/null; then
    groupadd --system forgeshelf
fi
if ! getent passwd forgeshelf >/dev/null; then
    useradd --system --gid forgeshelf --home-dir /var/lib/forgeshelf --no-create-home \
        --shell /usr/sbin/nologin --comment "Forgeshelf" forgeshelf
fi
