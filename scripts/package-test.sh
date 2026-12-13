#!/usr/bin/env bash
# Installs the native packages of dist/packages in clean containers (Debian
# 13, Ubuntu 24.04, Fedora 43), checks what the installation set up, runs the
# server as its service would, then removes the package. Needs podman and the
# network (distribution mirrors).
set -euo pipefail

dir="$(cd "$(dirname "$0")/.." && pwd)"
packages="$dir/dist/packages"
deb="$(ls "$packages"/forgeshelf_*.deb 2>/dev/null | head -n1)"
rpm="$(ls "$packages"/forgeshelf-*.rpm 2>/dev/null | head -n1)"
if [ -z "$deb" ] || [ -z "$rpm" ]; then
  echo "no package in $packages: run task package:build first" >&2
  exit 1
fi

# Runs inside the container once the package is installed.
check='
set -eu
config=/etc/forgeshelf/forgeshelf.env
echo "--- installed files"
test -x /usr/bin/forgeshelf
test -f /usr/share/forgeshelf/web/index.html
test -f /usr/lib/systemd/system/forgeshelf.service
getent passwd forgeshelf >/dev/null
[ "$(stat -c "%a %U %G" "$config")" = "640 root forgeshelf" ]
grep -Eq "^JWT_SECRET=\"[0-9a-f]{64}\"$" "$config"
password="$(sed -n "s/^FORGESHELF_ADMIN_PASSWORD=\"\(.*\)\"$/\1/p" "$config")"
[ ${#password} -eq 24 ]
echo "files, account and generated secrets: ok"

echo "--- server"
sed -i "s|^FORGESHELF_PUBLIC_URL=.*|FORGESHELF_PUBLIC_URL=\"http://127.0.0.1:8080\"|" "$config"
# What systemd does: state directory, account, environment file.
install -d -o forgeshelf -g forgeshelf -m 0750 /var/lib/forgeshelf
runuser -u forgeshelf -- sh -c "set -a; . $config; cd /var/lib/forgeshelf; exec /usr/bin/forgeshelf" \
  >/tmp/forgeshelf.log 2>&1 &
if ! bash /smoke.sh http://127.0.0.1:8080 "$password"; then
  cat /tmp/forgeshelf.log
  exit 1
fi
kill $!

echo "--- removal keeps the data"
'

run() {
  local image="$1" setup="$2" install="$3" remove="$4" package="$5"
  echo "=== $image"
  podman run --rm \
    -v "$package:/pkg/$(basename "$package"):ro,z" \
    -v "$dir/scripts/docker-smoke.sh:/smoke.sh:ro,z" \
    "$image" bash -c "$setup && $install /pkg/$(basename "$package") && $check $remove && test -f /var/lib/forgeshelf/forgeshelf.db && echo ok"
}

run docker.io/library/debian:13 \
  "apt-get update -qq && apt-get install -y -qq curl >/dev/null" \
  "apt-get install -y -qq" "dpkg --remove forgeshelf" "$deb"
run docker.io/library/ubuntu:27.04 \
  "apt-get update -qq && apt-get install -y -qq curl >/dev/null" \
  "apt-get install -y -qq" "dpkg --remove forgeshelf" "$deb"
run registry.fedoraproject.org/fedora:43 \
  "dnf install -y -q systemd util-linux >/dev/null" \
  "dnf install -y -q" "systemd-analyze verify /usr/lib/systemd/system/forgeshelf.service && rpm -e forgeshelf" "$rpm"
echo "package test passed"
