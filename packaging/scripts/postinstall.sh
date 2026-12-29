#!/bin/sh
# Fills in the secrets left empty in the configuration, then (re)starts the
# service. Arguments: Debian "configure <previous version>", RPM "1" on a
# first installation and "2" or more on an upgrade.
set -e

CONFIG=/etc/forgeshelf/forgeshelf.env

random() {
    head -c "$1" /dev/urandom | od -An -tx1 | tr -d ' \n'
}

# Replace `NAME=""` (or `NAME=`) by a random value; never touches a value
# the administrator set.
generate() {
    if grep -Eq "^$1=(\"\")?\$" "$CONFIG"; then
        value="$(random "$2")"
        sed -i -E "s|^$1=(\"\")?\$|$1=\"$value\"|" "$CONFIG"
        echo "$value"
    fi
    return 0
}

upgrade=false
case "$1" in
    configure) [ -n "$2" ] && upgrade=true ;;
    [2-9]*) upgrade=true ;;
esac

if [ -f "$CONFIG" ]; then
    chown root:forgeshelf "$CONFIG"
    chmod 0640 "$CONFIG"
    generate JWT_SECRET 32 >/dev/null
    if [ -n "$(generate FORGESHELF_ADMIN_PASSWORD 12)" ]; then
        echo "Forgeshelf: first administrator \"admin\", password generated in $CONFIG"
        echo "  (FORGESHELF_ADMIN_PASSWORD; change it from the interface after signing in)"
    fi
fi

if [ -d /run/systemd/system ]; then
    systemctl daemon-reload
    if [ "$upgrade" = true ]; then
        systemctl try-restart forgeshelf.service
    else
        systemctl enable --now forgeshelf.service
        echo "Forgeshelf listens on 127.0.0.1:8080; set FORGESHELF_PUBLIC_URL in $CONFIG"
        echo "  and put a TLS reverse proxy in front of it."
    fi
fi
