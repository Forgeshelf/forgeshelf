# Package header fixtures

Prefixes of real packages, cut right after the metadata the parsers read:
the end of the `control.tar.*` member for a `.deb`, the end of the main
header for an `.rpm`. The payload is not included, so each file is small
and holds no binary code.

| Fixture | Source | What it covers |
|---|---|---|
| `gh_2.63.0_linux_amd64.deb.head` | GitHub release of `cli/cli` v2.63.0 | `control.tar.gz` |
| `bat_0.25.0_amd64.deb.head` | GitHub release of `sharkdp/bat` v0.25.0 | `control.tar.xz` |
| `wezterm-20240203-110809-5046fc22.Ubuntu22.04.deb.head` | GitHub release of `wez/wezterm` 20240203-110809-5046fc22 | `control.tar.zst` (built on Ubuntu) |
| `gh_2.63.0_linux_amd64.rpm.head` | GitHub release of `cli/cli` v2.63.0 | rpm read in one request, UTF-8 summary |
| `systemd-258-1.fc43.x86_64.rpm.head` | Fedora 43 `systemd-258-1.fc43.x86_64.rpm` | 300 KiB header (several ladder steps), UTF-8 changelog authors, 1025 files |

Expected values in `real_packages.rs` were extracted with an independent
script (Python `tarfile`, `compression.zstd` and a minimal RPM header
reader), not with the parsers under test.

To add one: download the start of the package (`curl -r 0-4194303`), find
where the metadata ends (ar member sizes, or the RPM lead, signature and
header lengths) and keep the bytes up to there.
