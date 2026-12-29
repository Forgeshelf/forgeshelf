#!/usr/bin/env bash
# Names of packages the distributions ship and people commonly install,
# and the directories those packages own below /etc, /usr/lib, /usr/share,
# /var/lib, /var/log, /var/cache and /run: a recipe may not take one as its
# package or user name (its package would replace the distribution's, or
# be replaced by it, or own the directories the distribution's programs
# read as root). And the commands of Alpine's base system (busybox applets
# and /bin, /sbin): a recipe may not install its binary as one.
#
# Packages: Debian 12 and 13, Ubuntu 22.04, 24.04 and 26.04 (priority
# required, important and standard), Debian's 5000 most installed packages
# (popcon, third-party repositories included), Fedora 45 (groups core,
# standard, server-product, workstation-product, container-management,
# gnome-desktop and cloud-server, and what they need two levels down),
# Alpine (latest, main repository) and Arch Linux (core repository, base
# and base-devel included). Directories: from the files of these packages,
# as listed by the Debian and Ubuntu Contents indexes (files only), Fedora's
# file lists and pacman's file database (directories included; Alpine
# publishes none).
#
# Names already in the lists are kept: a release dropping a package still
# leaves it installed on older systems. A regeneration therefore never
# removes a name: remove a wrong entry by hand. Every step must collect
# something, or the script stops. Needs podman and network access. Run
# with `task distro:packages`.
set -euo pipefail
out="${1:-crates/shelf-core/src/distro_packages.txt}"
dirs_out="${2:-crates/shelf-core/src/distro_dirs.txt}"
commands_out="${3:-crates/shelf-core/src/alpine_commands.txt}"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# The first directory below /etc, /usr/lib, /usr/share, /var/lib,
# /var/log, /var/cache or /run of each path read on stdin (relative or
# absolute): something lies below it, or it is listed as a directory
# (`var/log/sa/`). Below the /var and /run roots, where packages ship
# directories rather than files, a bare path counts too (Fedora lists
# `%dir` entries without a trailing slash).
first_dirs() {
  sed -nE \
    -e 's#^/?(etc|usr/lib|usr/share|var/lib|var/log|var/cache|run)/([^/[:space:]]+)/.*#\2#p' \
    -e 't' \
    -e 's#^/?(var/lib|var/log|var/cache|run)/([^/[:space:]]+)$#\2#p'
}

priorities='set -e; apt-get update -qq >/dev/null; apt-cache dumpavail | awk "/^Package:/{p=\$2} /^Priority: (required|important|standard)/{print p}" >/tmp/names; [ -s /tmp/names ]; cat /tmp/names'
for image in debian:12 debian:13 ubuntu:22.04 ubuntu:24.04 ubuntu:26.04; do
  name="${image//:/-}"
  podman run --rm "docker.io/library/$image" sh -c \
    "$priorities; . /etc/os-release; echo \"codename \$VERSION_CODENAME\"" >"$tmp/$name.raw"
  grep -v '^codename ' "$tmp/$name.raw" >"$tmp/pkg-$name"
  codename=$(sed -n 's/^codename //p' "$tmp/$name.raw")
  [ -s "$tmp/pkg-$name" ] && [ -n "$codename" ] || { echo "no packages from $image" >&2; exit 1; }
  case "$image" in
    debian:*) contents=("https://deb.debian.org/debian/dists/$codename/main/Contents-amd64.gz"
                        "https://deb.debian.org/debian/dists/$codename/main/Contents-all.gz") ;;
    ubuntu:*) contents=("http://archive.ubuntu.com/ubuntu/dists/$codename/Contents-amd64.gz") ;;
  esac
  echo "$name" >>"$tmp/debian-like"
  for url in "${contents[@]}"; do
    curl -fsSL "$url" | gzip -d >>"$tmp/contents-$name"
  done
  [ -s "$tmp/contents-$name" ] || { echo "no Contents for $image" >&2; exit 1; }
done
curl -fsSL https://popcon.debian.org/by_inst.gz | gzip -d |
  awk '!/^#/ && $1 ~ /^[0-9]+$/ && $1 <= 5000 {print $2}' >"$tmp/pkg-popcon"
[ -s "$tmp/pkg-popcon" ] || { echo "no popcon names" >&2; exit 1; }

# Debian and Ubuntu: the directories of the packages collected above.
cat "$tmp"/pkg-debian-* "$tmp"/pkg-ubuntu-* "$tmp"/pkg-popcon | sort -u >"$tmp/debian-names"
for name in $(cat "$tmp/debian-like"); do
  # `path  section/package,section/package`
  awk 'NR == FNR { want[$1]; next }
       {
         n = split($NF, pkgs, ",")
         for (i = 1; i <= n; i++) {
           sub(/.*\//, "", pkgs[i])
           if (pkgs[i] in want) { print $1; break }
         }
       }' "$tmp/debian-names" "$tmp/contents-$name" | first_dirs >>"$tmp/dirs"
done

fedora_groups='core standard server-product workstation-product container-management gnome-desktop cloud-server'
# dnf5 prints `Mandatory packages   : audit`, then `   : bash` lines.
podman run --rm registry.fedoraproject.org/fedora:45 sh -c "
  set -e
  dnf -q group info $fedora_groups |
    awk '/^[A-Za-z][A-Za-z ]* packages *:/ { listing = 1 }
         /^[A-Za-z]/ && !/ packages *:/ { listing = 0 }
         listing { sub(/^[^:]*: */, \"\"); split(\$0, w, \" \"); if (w[1] != \"\") print w[1] }' |
    sort -u >/tmp/groups
  [ -s /tmp/groups ]
  # And what they need, two levels down (podman needs containers-common).
  dnf -q repoquery --queryformat '%{name}\\n' --providers-of=requires \$(cat /tmp/groups) >/tmp/needed
  [ -s /tmp/needed ]
  dnf -q repoquery --queryformat '%{name}\\n' --providers-of=requires \$(cat /tmp/needed) >>/tmp/needed
  sort -u /tmp/groups /tmp/needed >/tmp/names
  cat /tmp/names
  echo '--- files'
  dnf -q repoquery --setopt=optional_metadata_types=filelists -l \$(cat /tmp/names) >/tmp/files
  [ -s /tmp/files ]
  cat /tmp/files
" >"$tmp/fedora.raw"
sed '/^--- files$/,$d' "$tmp/fedora.raw" >"$tmp/pkg-fedora"
sed '1,/^--- files$/d' "$tmp/fedora.raw" | first_dirs >>"$tmp/dirs"

podman run --rm docker.io/library/alpine:latest sh -c \
  'set -e; sed -i "/community/d" /etc/apk/repositories && apk update -q >/dev/null &&
   for index in /var/cache/apk/APKINDEX.*.tar.gz; do
     tar -xzOf "$index" APKINDEX | sed -n "s/^P://p"
   done
   echo "--- commands"
   { busybox --list-full; ls /bin /sbin; } | sed "s#.*/##"' >"$tmp/alpine.raw"
sed '/^--- commands$/,$d' "$tmp/alpine.raw" >"$tmp/pkg-alpine"
sed '1,/^--- commands$/d' "$tmp/alpine.raw" >"$tmp/commands"
[ -s "$tmp/commands" ] || { echo "no Alpine commands" >&2; exit 1; }

podman run --rm docker.io/library/archlinux:latest sh -c \
  'set -e; pacman -Sy >/dev/null && pacman -Fy >/dev/null &&
   pacman -Slq core
   echo "--- files"
   pacman -Fl $(pacman -Slq core) | cut -d" " -f2-' >"$tmp/arch.raw"
sed '/^--- files$/,$d' "$tmp/arch.raw" >"$tmp/pkg-arch"
sed '1,/^--- files$/d' "$tmp/arch.raw" >"$tmp/arch-files"
[ -s "$tmp/arch-files" ] || { echo "no Arch file list" >&2; exit 1; }
first_dirs <"$tmp/arch-files" >>"$tmp/dirs"
for list in fedora alpine arch; do
  [ -s "$tmp/pkg-$list" ] || { echo "no packages from $list" >&2; exit 1; }
done

keep() {
  [ -f "$1" ] && grep -v '^#' "$1" || true
}
{
  echo "# Generated by scripts/distro-packages.sh: package names distributions ship."
  { cat "$tmp"/pkg-*; keep "$out"; } |
    tr -d '\r' | tr 'A-Z' 'a-z' | grep -E '^[a-z0-9][a-z0-9+.-]+$' | sort -u
} >"$tmp/out"
{
  echo "# Generated by scripts/distro-packages.sh: directories distribution packages own below /etc, /usr/lib, /usr/share, /var/lib, /var/log, /var/cache and /run."
  { cat "$tmp/dirs"; keep "$dirs_out"; } |
    tr -d '\r' | tr 'A-Z' 'a-z' | grep -E '^[a-z0-9_][a-z0-9_+.-]+$' | sort -u
} >"$tmp/dirs_out"
{
  echo "# Generated by scripts/distro-packages.sh: commands of Alpine's base system (busybox applets, /bin, /sbin)."
  { cat "$tmp/commands"; keep "$commands_out"; } |
    tr -d '\r' | grep -E '^[a-zA-Z0-9_][a-zA-Z0-9_+.\[-]*$' | sort -u
} >"$tmp/commands_out"
mv "$tmp/out" "$out"
mv "$tmp/dirs_out" "$dirs_out"
mv "$tmp/commands_out" "$commands_out"
echo "$(($(wc -l <"$out") - 1)) names in $out"
echo "$(($(wc -l <"$dirs_out") - 1)) directories in $dirs_out"
echo "$(($(wc -l <"$commands_out") - 1)) commands in $commands_out"
