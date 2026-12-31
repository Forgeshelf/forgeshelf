//! What a package built from a recipe installs, whatever its format: the
//! binary, the files taken from the archive, and the `sysusers.d`,
//! `tmpfiles.d` and systemd files the recipe describes. The package scripts
//! are generated here too, from those declarations only.

use std::borrow::Cow;

use shelf_core::recipe::{Recipe, Restart, parse_mode};

/// A file the package installs: the binary and the archive's files are
/// borrowed, so that building several formats copies none of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageFile<'a> {
    /// Absolute path.
    pub path: String,
    pub mode: u32,
    pub data: Cow<'a, [u8]>,
    /// A configuration file: upgrades keep the administrator's changes.
    pub config: bool,
}

/// Package scripts, as shell bodies: after install or upgrade, before and
/// after removal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scripts {
    pub before_install: Option<String>,
    pub after_install: Option<String>,
    pub before_remove: Option<String>,
    pub after_remove: Option<String>,
}

pub fn sysusers_path(recipe: &Recipe) -> String {
    format!("/usr/lib/sysusers.d/{}.conf", recipe.package_name)
}

pub fn tmpfiles_path(recipe: &Recipe) -> String {
    format!("/usr/lib/tmpfiles.d/{}.conf", recipe.package_name)
}

pub fn unit_name(recipe: &Recipe) -> String {
    format!("{}.service", recipe.package_name)
}

/// `sysusers.d` line creating the system user and its group.
pub fn sysusers(recipe: &Recipe) -> Option<String> {
    let user = recipe.user.as_ref()?;
    Some(format!(
        "u {} - \"{} service\" {} -\n",
        user.name,
        recipe.package_name,
        user.home.as_deref().unwrap_or("/")
    ))
}

/// `tmpfiles.d` lines creating the directories, owned by the system user.
pub fn tmpfiles(recipe: &Recipe) -> Option<String> {
    let dirs = recipe.created_directories();
    if dirs.is_empty() {
        return None;
    }
    let owner = recipe.user.as_ref().map_or("root", |u| u.name.as_str());
    Some(
        dirs.iter()
            .map(|d| {
                let mode = d.mode.as_deref().and_then(parse_mode).unwrap_or(0o750);
                // Below /etc, root keeps the directory: the service reads
                // its configuration but cannot swap it.
                if d.path.starts_with("/etc/") {
                    format!("d {} {mode:04o} root {owner} -\n", d.path)
                } else {
                    format!("d {} {mode:04o} {owner} {owner} -\n", d.path)
                }
            })
            .collect(),
    )
}

/// One `ExecStart` word: bare when it is plain, quoted otherwise. `%` and
/// `$` are escaped so systemd expands nothing.
fn exec_word(word: &str) -> String {
    let escaped = word.replace('%', "%%").replace('$', "$$");
    if !escaped.is_empty()
        && escaped
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./:=,@+-%$".contains(c))
    {
        escaped
    } else {
        format!("\"{}\"", escaped.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// The systemd unit running the binary, hardened by default.
pub fn unit(recipe: &Recipe) -> Option<String> {
    let service = recipe.service.as_ref()?;
    let summary = recipe
        .description
        .as_deref()
        .and_then(|d| d.lines().next())
        .unwrap_or(&recipe.package_name);
    // A trailing backslash would join the next line to this one.
    let summary = summary.trim_end_matches('\\');
    let mut out = format!("[Unit]\nDescription={}\n", summary.replace('%', "%%"));
    if let Some(homepage) = &recipe.homepage {
        out.push_str(&format!("Documentation={}\n", homepage.replace('%', "%%")));
    }
    out.push_str(
        "Wants=network-online.target\nAfter=network-online.target\n\n[Service]\nType=simple\n",
    );
    let exec: Vec<String> = std::iter::once(format!("/usr/bin/{}", recipe.binary_name()))
        .chain(service.arguments.iter().map(|a| exec_word(a)))
        .collect();
    out.push_str(&format!("ExecStart={}\n", exec.join(" ")));
    if let Some(user) = &recipe.user {
        // Its primary group comes with it.
        out.push_str(&format!("User={}\n", user.name));
    }
    if let Some(file) = &service.environment_file {
        out.push_str(&format!("EnvironmentFile=-{file}\n"));
    }
    if let Some(dir) = &service.working_directory {
        out.push_str(&format!("WorkingDirectory={dir}\n"));
    }
    out.push_str(&format!("Restart={}\n", service.restart.as_str()));
    out.push_str(concat!(
        "NoNewPrivileges=yes\nProtectSystem=strict\nProtectHome=yes\n",
        "PrivateTmp=yes\nPrivateDevices=yes\nProtectKernelTunables=yes\n",
        "ProtectKernelModules=yes\nProtectKernelLogs=yes\nProtectControlGroups=yes\n",
        "ProtectClock=yes\nProtectHostname=yes\nProtectProc=invisible\n",
        "CapabilityBoundingSet=\nAmbientCapabilities=\nRestrictNamespaces=yes\n",
        "RestrictRealtime=yes\nRestrictSUIDSGID=yes\nLockPersonality=yes\n",
        // Netlink: listing interfaces and addresses, as many servers do.
        "RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK\n",
        // A refused call fails rather than killing the service.
        "SystemCallFilter=@system-service\nSystemCallErrorNumber=EPERM\n",
    ));
    let writable: Vec<String> = recipe
        .created_directories()
        .into_iter()
        .map(|d| d.path)
        .filter(|p| !p.starts_with("/etc/"))
        .collect();
    if !writable.is_empty() {
        // `-`: a directory removed by hand does not stop the service.
        let paths: Vec<String> = writable.iter().map(|p| format!("-{p}")).collect();
        out.push_str(&format!("ReadWritePaths={}\n", paths.join(" ")));
    }
    out.push_str("\n[Install]\nWantedBy=multi-user.target\n");
    Some(out)
}

/// What a recipe needs besides itself to build a package.
pub struct RecipeBuild<'a> {
    pub recipe: &'a Recipe,
    /// From [`shelf_core::recipe::upstream_version`].
    pub upstream: &'a str,
    /// The recipe revision, as package revision.
    pub revision: u32,
    /// Debian architecture.
    pub architecture: &'a str,
    /// The repository the binary comes from, `owner/repo`.
    pub repository: &'a str,
    pub binary: &'a [u8],
    /// The content of each of `recipe.files`, in order.
    pub extras: &'a [Vec<u8>],
    /// Release date, as seconds since the epoch.
    pub mtime: u64,
}

/// The package description: the recipe's, or one naming the repository.
pub fn description(recipe: &Recipe, repository: &str) -> String {
    recipe.description.clone().unwrap_or_else(|| {
        format!(
            "{}, from the releases of {repository}\nBuilt by Forgeshelf from the binary published on the forge.",
            recipe.package_name
        )
    })
}

/// Every file of the package. `extras` holds the content of each of
/// `recipe.files`, in order.
pub fn files<'a>(
    recipe: &Recipe,
    repository: &str,
    binary: &'a [u8],
    extras: &'a [Vec<u8>],
) -> Vec<PackageFile<'a>> {
    let mut files = vec![PackageFile {
        path: format!("/usr/bin/{}", recipe.binary_name()),
        mode: 0o755,
        data: Cow::Borrowed(binary),
        config: false,
    }];
    for (file, data) in recipe.files.iter().zip(extras) {
        files.push(PackageFile {
            path: file.destination.clone(),
            mode: file.mode.as_deref().and_then(parse_mode).unwrap_or(0o644),
            data: Cow::Borrowed(data),
            // Below /etc, a file is the administrator's to edit.
            config: file.config || file.destination.starts_with("/etc/"),
        });
    }
    let generated = [
        (sysusers_path(recipe), sysusers(recipe)),
        (tmpfiles_path(recipe), tmpfiles(recipe)),
        (
            format!("/usr/lib/systemd/system/{}", unit_name(recipe)),
            unit(recipe),
        ),
    ];
    for (path, content) in generated {
        if let Some(content) = content {
            files.push(PackageFile {
                path,
                mode: 0o644,
                data: Cow::Owned(content.into_bytes()),
                config: false,
            });
        }
    }
    if let Some(license) = &recipe.license {
        let mut copyright = format!(
            "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/\nUpstream-Name: {repository}\n"
        );
        if let Some(homepage) = &recipe.homepage {
            copyright.push_str(&format!("Source: {homepage}\n"));
        }
        copyright.push_str(&format!(
            "\nFiles: *\nCopyright: the {repository} authors\nLicense: {license}\n"
        ));
        files.push(PackageFile {
            path: format!("/usr/share/doc/{}/copyright", recipe.package_name),
            mode: 0o644,
            data: Cow::Owned(copyright.into_bytes()),
            config: false,
        });
    }
    files
}

/// Where packages note their state between scripts: root's alone, under a
/// reserved name no recipe owns.
const STATE_DIR: &str = "/var/lib/forgeshelf-packages";

/// Where packages up to 0.5.1 noted it: the server's state directory,
/// which its account writes.
const LEGACY_STATE_DIR: &str = "/var/lib/forgeshelf";

/// Shell functions for the markers, used only in a directory of root's
/// alone; markers left by older packages are trusted only from root.
const STATE_FUNCTIONS: &str = r#"fs_root_only() {
  [ ! -L "$1" ] && [ -d "$1" ] && [ "$(stat -c %u "$1")" = 0 ] && [ $((0$(stat -c %a "$1") & 022)) -eq 0 ]
}
fs_state() {
  if [ "$1" = create ] && [ ! -e STATE ] && [ ! -L STATE ]; then
    install -d -m 0755 -o root -g root STATE
  fi
  if { [ -e STATE ] || [ -L STATE ]; } && ! fs_root_only STATE; then
    echo "STATE is not a directory of root's alone: refusing" >&2
    exit 1
  fi
}
fs_no_link() {
  if [ -L "STATE/$1" ]; then
    echo "STATE/$1 is a symbolic link: refusing" >&2
    exit 1
  fi
}
fs_marked() {
  fs_state
  fs_no_link "$1"
  [ -e "STATE/$1" ]
}
fs_mark() {
  fs_state create
  fs_no_link "$1"
  if [ ! -e "STATE/$1" ]; then (set -C; : > "STATE/$1"); fi
}
fs_unmark() {
  fs_state
  for fs_marker; do rm -f "STATE/$fs_marker"; done
}
fs_legacy() {
  [ -f "LEGACY/$1" ] && [ ! -L "LEGACY/$1" ] && [ "$(stat -c %u "LEGACY/$1")" = 0 ] && fs_root_only LEGACY
}
fs_forget() {
  rm -f "LEGACY/$1.seen" "LEGACY/$1.was-enabled" 2>/dev/null || true
}
fs_migrate() {
  if fs_legacy "$1.seen"; then
    fs_mark "$1.seen"
  fi
  if fs_legacy "$1.was-enabled"; then
    fs_mark "$1.was-enabled"
  fi
  fs_forget "$1"
}"#;

/// The marker's name in the state directory, for the functions of
/// [`STATE_FUNCTIONS`].
fn marker(recipe: &Recipe, what: &str) -> String {
    format!("{}.{what}", recipe.package_name)
}

/// `lines`, after the functions of [`STATE_FUNCTIONS`] if they use them.
fn with_state(lines: Vec<String>) -> Vec<String> {
    let uses = lines.iter().any(|l| {
        ["fs_mark", "fs_unmark", "fs_migrate", "fs_forget"]
            .iter()
            .any(|f| l.contains(f))
    });
    if !uses {
        return lines;
    }
    STATE_FUNCTIONS
        .replace("LEGACY", LEGACY_STATE_DIR)
        .replace("STATE", STATE_DIR)
        .lines()
        .map(str::to_owned)
        .chain(lines)
        .collect()
}

/// Before the files of a recipe with a service are unpacked: the markers
/// of an older package moved, and on an upgrade (`upgrade`, a shell
/// condition) the service seen if the installed version brought
/// `service_file`, its unit or OpenRC script.
fn migrate(recipe: &Recipe, upgrade: &str, service_file: &str) -> Vec<String> {
    let mut lines = vec![format!("fs_migrate {}", recipe.package_name)];
    let installed = format!("[ -e {service_file} ] || [ -L {service_file} ]");
    let condition = match upgrade {
        "false" => return lines,
        "true" => installed,
        upgrade => format!("{upgrade} && {{ {installed}; }}"),
    };
    lines.push(format!(
        "if {condition}; then fs_mark {}; fi",
        marker(recipe, "seen")
    ));
    lines
}

fn forget(recipe: &Recipe) -> String {
    format!("fs_forget {}", recipe.package_name)
}

/// Before the files are unpacked: refuse an existing group of the user's
/// name without that user, whose rights the service would inherit.
fn user_checks(recipe: &Recipe) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(user) = &recipe.user {
        let name = &user.name;
        lines.extend([
            format!("if ! getent passwd {name} >/dev/null && getent group {name} >/dev/null; then"),
            format!("  echo \"group {name} exists without its user: not taking it\" >&2"),
            "  exit 1".to_owned(),
            "fi".to_owned(),
            // An existing user must come with its group, which owns the
            // package's directories.
            format!("if getent passwd {name} >/dev/null && ! getent group {name} >/dev/null; then"),
            format!("  echo \"user {name} exists without its group {name}\" >&2"),
            "  exit 1".to_owned(),
            "fi".to_owned(),
        ]);
    }
    lines
}

/// [`user_checks`], the markers of an older package moved, then a
/// service an earlier version had, which the recipe dropped, stopped
/// while its unit is still there.
fn check_user(recipe: &Recipe, upgrade: &str) -> Vec<String> {
    let mut lines = user_checks(recipe);
    let unit = unit_name(recipe);
    if recipe.service.is_some() {
        lines.extend(migrate(
            recipe,
            upgrade,
            &format!("/usr/lib/systemd/system/{unit}"),
        ));
    } else {
        // Never stopped on the word of a marker left there.
        lines.push(forget(recipe));
        lines.extend([
            format!("if fs_marked {}; then", marker(recipe, "seen")),
            format!("  if command -v systemctl >/dev/null; then systemctl disable {unit} >/dev/null 2>&1 || true; fi"),
            format!("  if [ -d /run/systemd/system ]; then systemctl stop {unit} || true; fi"),
            format!("  {}", unmark_all(recipe)),
            "fi".to_owned(),
        ]);
    }
    lines
}

fn unmark_all(recipe: &Recipe) -> String {
    format!(
        "fs_unmark {} {}",
        marker(recipe, "seen"),
        marker(recipe, "was-enabled")
    )
}

/// Lines run once the files are in place: user, directories, units.
fn setup(recipe: &Recipe) -> Vec<String> {
    let mut lines = Vec::new();
    if recipe.user.is_some() {
        lines.push(format!(
            "if command -v systemd-sysusers >/dev/null; then systemd-sysusers {}; fi",
            sysusers_path(recipe)
        ));
    }
    if !recipe.created_directories().is_empty() {
        // Owned by the user: without it (no sysusers), tmpfiles would fail.
        let user_exists = recipe
            .user
            .as_ref()
            .map(|u| format!(" && getent passwd {} >/dev/null", u.name))
            .unwrap_or_default();
        lines.push(format!(
            "if command -v systemd-tmpfiles >/dev/null{user_exists}; then systemd-tmpfiles --create {}; fi",
            tmpfiles_path(recipe)
        ));
    }
    if recipe.service.is_some() {
        lines.push(
            "if [ -d /run/systemd/system ]; then systemctl daemon-reload || true; fi".to_owned(),
        );
    }
    lines
}

fn enable(unit: &str) -> [String; 2] {
    [
        format!("if command -v systemctl >/dev/null; then systemctl enable {unit} || true; fi"),
        format!("if [ -d /run/systemd/system ]; then systemctl start {unit} || true; fi"),
    ]
}

/// The service part of the install script, after `setup`. The service is
/// enabled the first time this package sees it (a first install, or an
/// upgrade adding it), when the recipe says so; an upgrade restarts it.
/// Enabling works without systemd running (an image being built);
/// starting and restarting never fail the install.
fn service_install(recipe: &Recipe, upgrade: &str) -> Vec<String> {
    let Some(service) = &recipe.service else {
        return Vec::new();
    };
    let unit = unit_name(recipe);
    let seen = marker(recipe, "seen");
    let mut lines = vec![format!("if ! fs_marked {seen}; then")];
    if service.enable {
        lines.extend(enable(&unit).map(|l| format!("  {l}")));
    }
    lines.push(format!("  fs_mark {seen}"));
    lines.push("fi".to_owned());
    if service.restart_on_upgrade {
        lines.push(format!(
            "if {upgrade} && [ -d /run/systemd/system ]; then systemctl try-restart {unit} || true; fi"
        ));
    }
    lines
}

/// Disable and stop the service (enabled or not).
fn service_remove(unit: &str) -> Vec<String> {
    vec![
        format!(
            "if command -v systemctl >/dev/null; then systemctl disable {unit} >/dev/null 2>&1 || true; fi"
        ),
        format!("if [ -d /run/systemd/system ]; then systemctl stop {unit} || true; fi"),
    ]
}

fn script(lines: Vec<String>) -> Option<String> {
    (!lines.is_empty()).then(|| lines.join("\n") + "\n")
}

fn indent(lines: Vec<String>) -> Vec<String> {
    lines.into_iter().map(|l| format!("  {l}")).collect()
}

/// A Debian maintainer script: `#!`, `set -e`, then blocks run when their
/// condition on the script's arguments holds.
fn deb_script(blocks: Vec<(&str, Vec<String>)>) -> Option<String> {
    let mut lines = Vec::new();
    for (condition, body) in blocks {
        if body.is_empty() {
            continue;
        }
        lines.push(format!("if {condition}; then"));
        lines.extend(indent(body));
        lines.push("fi".to_owned());
    }
    script(with_state(lines)).map(|body| format!("#!/bin/sh\nset -e\n{body}"))
}

/// `preinst`, `postinst`, `prerm` and `postrm` of a Debian package. `$2` of
/// `configure` is the version configured before: set on an upgrade and on
/// a reinstall after `remove`.
pub fn deb_scripts(recipe: &Recipe) -> Scripts {
    let unit = unit_name(recipe);
    let was_enabled = marker(recipe, "was-enabled");
    let service = recipe.service.is_some();
    let mut install = setup(recipe);
    install.extend(service_install(recipe, "[ -n \"$2\" ]"));
    // Removed while enabled, then installed again (or the removal failed):
    // enabled again.
    let restore: Vec<String> = if service {
        let mut lines = vec![
            format!("if fs_marked {was_enabled}; then"),
            format!("  fs_unmark {was_enabled}"),
        ];
        lines.extend(enable(&unit).map(|l| format!("  {l}")));
        lines.push("fi".to_owned());
        lines
    } else {
        Vec::new()
    };
    install.extend(restore.clone());
    let mut remove = Vec::new();
    if service {
        remove.extend([
            format!("if command -v systemctl >/dev/null && systemctl is-enabled --quiet {unit} 2>/dev/null; then"),
            format!("  fs_mark {was_enabled}"),
            "fi".to_owned(),
        ]);
        remove.extend(service_remove(&unit));
    }
    let purge = if service {
        vec![unmark_all(recipe)]
    } else {
        Vec::new()
    };
    let reload = if service {
        vec!["if [ -d /run/systemd/system ]; then systemctl daemon-reload || true; fi".to_owned()]
    } else {
        Vec::new()
    };
    Scripts {
        before_install: deb_script(vec![(
            "[ \"$1\" = install ] || [ \"$1\" = upgrade ]",
            check_user(recipe, "[ \"$1\" = upgrade ]"),
        )]),
        after_install: deb_script(vec![
            ("[ \"$1\" = configure ]", install),
            (
                "[ \"$1\" = abort-remove ] || [ \"$1\" = abort-deconfigure ]",
                restore,
            ),
        ]),
        before_remove: deb_script(vec![("[ \"$1\" = remove ]", remove)]),
        after_remove: deb_script(vec![("[ \"$1\" = purge ]", purge), ("true", reload)]),
    }
}

/// The `.INSTALL` script of an Arch package: the functions pacman calls
/// (`pre_install`, `post_install`, `pre_upgrade`, `post_upgrade`,
/// `pre_remove`, `post_remove`). pacman's own hooks also run sysusers,
/// tmpfiles and `daemon-reload` for the files of those directories.
pub fn arch_install(recipe: &Recipe) -> Option<String> {
    let function = |name: &str, body: Vec<String>| {
        (!body.is_empty()).then(|| {
            let lines: String = indent(body).into_iter().map(|l| l + "\n").collect();
            format!("{name}() {{\n{lines}}}\n")
        })
    };
    let unit = unit_name(recipe);
    let service = recipe.service.is_some();
    let mut install = setup(recipe);
    install.extend(service_install(recipe, "false"));
    let mut upgrade = setup(recipe);
    upgrade.extend(service_install(recipe, "true"));
    let remove = if service {
        service_remove(&unit)
    } else {
        Vec::new()
    };
    let after_remove = if service {
        vec![
            unmark_all(recipe),
            "if [ -d /run/systemd/system ]; then systemctl daemon-reload || true; fi".to_owned(),
        ]
    } else {
        Vec::new()
    };
    let functions: String = [
        function("pre_install", check_user(recipe, "false")),
        function("pre_upgrade", check_user(recipe, "true")),
        function("post_install", install),
        function("post_upgrade", upgrade),
        function("pre_remove", remove),
        function("post_remove", after_remove),
    ]
    .into_iter()
    .flatten()
    .collect();
    if functions.is_empty() {
        return None;
    }
    let lines: Vec<String> = functions.lines().map(str::to_owned).collect();
    script(with_state(lines))
}

/// `%pre`, `%post`, `%preun` and `%postun` of an RPM package (`$1`: how
/// many versions remain installed).
pub fn rpm_scripts(recipe: &Recipe) -> Scripts {
    let mut install = setup(recipe);
    install.extend(service_install(recipe, "[ \"$1\" -gt 1 ]"));
    let unit = unit_name(recipe);
    let service = recipe.service.is_some();
    Scripts {
        before_install: script(with_state(check_user(recipe, "[ \"$1\" -gt 1 ]"))),
        after_install: script(with_state(install)),
        before_remove: service.then(|| {
            let mut lines = vec!["if [ \"$1\" -eq 0 ]; then".to_owned()];
            lines.extend(indent(service_remove(&unit)));
            lines.push("fi".to_owned());
            lines.join("\n") + "\n"
        }),
        after_remove: service
            .then(|| {
                with_state(vec![
                    format!("if [ \"$1\" -eq 0 ]; then {}; fi", unmark_all(recipe)),
                    "if [ -d /run/systemd/system ]; then systemctl daemon-reload || true; fi"
                        .to_owned(),
                ])
            })
            .and_then(script),
    }
}

/// The OpenRC script of the service, on Alpine.
pub fn openrc_path(recipe: &Recipe) -> String {
    format!("/etc/init.d/{}", recipe.package_name)
}

/// A word for the shell, single-quoted: nothing in it is expanded.
fn sh_quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// Each directory the package creates: path, `user:group`, mode. Below
/// /etc, root keeps it (the service reads its configuration but cannot
/// swap it).
fn directory_specs(recipe: &Recipe) -> Vec<(String, String, u32)> {
    let owner = recipe.user.as_ref().map_or("root", |u| u.name.as_str());
    recipe
        .created_directories()
        .into_iter()
        .map(|d| {
            let mode = d.mode.as_deref().and_then(parse_mode).unwrap_or(0o750);
            let user = if d.path.starts_with("/etc/") {
                "root"
            } else {
                owner
            };
            (d.path, format!("{user}:{owner}"), mode)
        })
        .collect()
}

/// Read the environment file as `KEY=value` lines, never run, into
/// `--env` options of the daemon: the service alone gets them, not the
/// root shell of openrc-run (where `command_user=` or `PATH=` would
/// change how it starts). Only a regular file, not a link.
const OPENRC_ENVIRONMENT: &str = r#"	local fs_line fs_key fs_value fs_env=
	if [ -f FILE ] && [ ! -L FILE ]; then
		while IFS= read -r fs_line || [ -n "$fs_line" ]; do
			fs_line=${fs_line#"${fs_line%%[![:space:]]*}"}
			case "$fs_line" in ''|'#'*) continue ;; *=*) ;; *) continue ;; esac
			fs_key=${fs_line%%=*}
			case "$fs_key" in ''|*[!A-Za-z0-9_]*) continue ;; esac
			fs_value=${fs_line#*=}
			case "$fs_value" in
			\"*\") fs_value=${fs_value#\"}; fs_value=${fs_value%\"} ;;
			\'*\') fs_value=${fs_value#\'}; fs_value=${fs_value%\'} ;;
			esac
			fs_value=$(printf '%s' "$fs_value" | sed "s/'/'\\\\''/g")
			fs_env="$fs_env --env '$fs_key=$fs_value'"
		done < FILE
	fi
	start_stop_daemon_args="$fs_env"
"#;

/// The OpenRC script running the binary (Alpine has no systemd): as the
/// system user, restarted by `supervise-daemon` unless the recipe says
/// not to, its environment file given to it alone. Its directories below
/// /run, a tmpfs emptied at boot, are made again before it starts. No
/// sandbox like the systemd unit's.
pub fn openrc_script(recipe: &Recipe) -> Option<String> {
    let service = recipe.service.as_ref()?;
    let summary = recipe
        .description
        .as_deref()
        .and_then(|d| d.lines().next())
        .unwrap_or(&recipe.package_name);
    let mut out = format!(
        "#!/sbin/openrc-run\n# Generated by Forgeshelf\n\ndescription={}\ncommand=/usr/bin/{}\n",
        sh_quote(summary),
        recipe.binary_name()
    );
    if !service.arguments.is_empty() {
        // openrc-run evaluates it: each argument stays one word.
        let args: Vec<String> = service.arguments.iter().map(|a| sh_quote(a)).collect();
        out.push_str(&format!("command_args={}\n", sh_quote(&args.join(" "))));
    }
    if let Some(user) = &recipe.user {
        out.push_str(&format!("command_user={0}:{0}\n", user.name));
    }
    if let Some(dir) = &service.working_directory {
        out.push_str(&format!("directory={}\n", sh_quote(dir)));
    }
    match service.restart {
        // supervise-daemon restarts it whenever it stops, an exit 0
        // included; giving up after 10 restarts within a minute.
        Restart::OnFailure | Restart::Always => {
            out.push_str("supervisor=supervise-daemon\nrespawn_delay=2\nrespawn_period=60\n");
        }
        Restart::No => {
            out.push_str("command_background=yes\npidfile=\"/run/${RC_SVCNAME}.pid\"\n");
        }
    }
    out.push_str(&format!(
        "output_logger=\"logger -t {0} -p daemon.info\"\nerror_logger=\"logger -t {0} -p daemon.err\"\n",
        recipe.package_name
    ));
    out.push_str("\ndepend() {\n\tneed localmount\n\tafter net firewall\n\tuse logger\n}\n");
    let mut start_pre = String::new();
    for (path, owner, mode) in directory_specs(recipe) {
        if path.starts_with("/run/") {
            start_pre.push_str(&format!(
                "\tcheckpath -d -o {owner} -m {mode:04o} {}\n",
                sh_quote(&path)
            ));
        }
    }
    if let Some(file) = &service.environment_file {
        start_pre.push_str(&OPENRC_ENVIRONMENT.replace("FILE", &sh_quote(file)));
    }
    if !start_pre.is_empty() {
        out.push_str(&format!("\nstart_pre() {{\n{start_pre}}}\n"));
    }
    Some(out)
}

/// Every file of an Alpine package: those of [`files`] but the systemd
/// ones (`sysusers.d`, `tmpfiles.d`, the unit), which the scripts and the
/// OpenRC script replace.
pub fn alpine_files<'a>(
    recipe: &Recipe,
    repository: &str,
    binary: &'a [u8],
    extras: &'a [Vec<u8>],
) -> Vec<PackageFile<'a>> {
    let systemd = [
        sysusers_path(recipe),
        tmpfiles_path(recipe),
        format!("/usr/lib/systemd/system/{}", unit_name(recipe)),
    ];
    let mut files: Vec<PackageFile<'a>> = files(recipe, repository, binary, extras)
        .into_iter()
        .filter(|f| !systemd.contains(&f.path))
        .collect();
    if let Some(script) = openrc_script(recipe) {
        files.push(PackageFile {
            path: openrc_path(recipe),
            mode: 0o755,
            data: Cow::Owned(script.into_bytes()),
            // Below /etc: apk keeps the administrator's changes.
            config: true,
        });
    }
    files
}

/// The scripts of an Alpine package, by apk's names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApkScripts {
    pub pre_install: Option<String>,
    pub post_install: Option<String>,
    pub pre_upgrade: Option<String>,
    pub post_upgrade: Option<String>,
    pub pre_deinstall: Option<String>,
    pub post_deinstall: Option<String>,
}

impl ApkScripts {
    /// The scripts present, with their file names in the package.
    pub fn named(&self) -> Vec<(&'static str, &str)> {
        [
            (".pre-install", &self.pre_install),
            (".post-install", &self.post_install),
            (".pre-upgrade", &self.pre_upgrade),
            (".post-upgrade", &self.post_upgrade),
            (".pre-deinstall", &self.pre_deinstall),
            (".post-deinstall", &self.post_deinstall),
        ]
        .into_iter()
        .filter_map(|(name, body)| body.as_deref().map(|b| (name, b)))
        .collect()
    }
}

/// An apk script: `#!`, `set -e`, the lines. apk reports a failed
/// script but installs the package all the same.
fn apk_script(lines: Vec<String>) -> Option<String> {
    script(with_state(lines)).map(|body| format!("#!/bin/sh\nset -e\n{body}"))
}

/// Before the files: the same checks as the other formats, then the
/// system user and its group, with Alpine's tools; and a service an
/// earlier version had, which the recipe dropped, stopped.
fn apk_before(recipe: &Recipe, upgrade: bool) -> Vec<String> {
    let mut lines = user_checks(recipe);
    if let Some(user) = &recipe.user {
        let name = &user.name;
        lines.extend([
            format!("if ! getent group {name} >/dev/null; then addgroup -S {name}; fi"),
            format!(
                "if ! getent passwd {name} >/dev/null; then adduser -S -D -H -h {} -s /sbin/nologin -G {name} -g {} {name}; fi",
                sh_quote(user.home.as_deref().unwrap_or("/")),
                sh_quote(&format!("{} service", recipe.package_name))
            ),
        ]);
    }
    if recipe.service.is_some() {
        lines.extend(migrate(
            recipe,
            if upgrade { "true" } else { "false" },
            &openrc_path(recipe),
        ));
    } else {
        lines.push(forget(recipe));
        lines.push(format!("if fs_marked {}; then", marker(recipe, "seen")));
        lines.extend(indent(openrc_stop(recipe)));
        lines.extend([format!("  {}", unmark_all(recipe)), "fi".to_owned()]);
    }
    lines
}

/// Stop the service and take it out of every runlevel, if OpenRC is
/// there.
fn openrc_stop(recipe: &Recipe) -> Vec<String> {
    let name = &recipe.package_name;
    vec![
        format!(
            "if [ -d /run/openrc ] && [ -x /etc/init.d/{name} ]; then rc-service {name} stop || true; fi"
        ),
        format!(
            "if command -v rc-update >/dev/null; then rc-update -a del {name} >/dev/null 2>&1 || true; fi"
        ),
    ]
}

/// Make a directory owned by `$2` with mode `$3`, only when every parent
/// is a directory of root's that no one else may write: the service user
/// can then neither swap it for a link nor plant one on the way, and
/// `chown -h` never follows one. Otherwise left as is, with a warning.
const APK_DIRECTORY: &str = r#"fs_directory() {
  fs_parent=${1%/*}
  while [ -n "$fs_parent" ]; do
    if [ -L "$fs_parent" ] || { [ -e "$fs_parent" ] && { [ "$(stat -c %u "$fs_parent")" != 0 ] || [ -n "$(find "$fs_parent" -maxdepth 0 \( -perm -020 -o -perm -002 \))" ]; }; }; then
      echo "$1: $fs_parent is not root's alone: left as is" >&2
      return 0
    fi
    fs_parent=${fs_parent%/*}
  done
  if [ -L "$1" ]; then
    echo "$1 is a symbolic link: left as is" >&2
    return 0
  fi
  mkdir -p "$1"
  chown -h "$2" "$1"
  chmod "$3" "$1"
}"#;

/// The directories, with their owner and mode, once the files are in
/// place.
fn apk_directories(recipe: &Recipe) -> Vec<String> {
    // Parents first: a directory below one the user owns is then always
    // left out, on install as on upgrade.
    let mut specs = directory_specs(recipe);
    specs.sort_by(|a, b| a.0.cmp(&b.0));
    if specs.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<String> = APK_DIRECTORY.lines().map(str::to_owned).collect();
    lines.extend(
        specs.iter().map(|(path, owner, mode)| {
            format!("fs_directory {} {owner} {mode:04o}", sh_quote(path))
        }),
    );
    lines
}

/// After the files: directories, then the service, enabled the first
/// time this package sees it when the recipe says so, and otherwise
/// restarted on an upgrade if it runs.
fn apk_after(recipe: &Recipe, upgrade: bool) -> Vec<String> {
    // apk installs the package even when `.pre-install` refused the user:
    // then nothing is set up, neither directories nor service.
    let mut lines = match &recipe.user {
        Some(user) => vec![
            format!(
                "if ! getent passwd {0} >/dev/null || ! getent group {0} >/dev/null; then",
                user.name
            ),
            format!(
                "  echo \"{}: no user {} with its group: nothing set up\" >&2",
                recipe.package_name, user.name
            ),
            "  exit 1".to_owned(),
            "fi".to_owned(),
        ],
        None => Vec::new(),
    };
    lines.extend(apk_directories(recipe));
    let Some(service) = &recipe.service else {
        return lines;
    };
    let name = &recipe.package_name;
    let seen = marker(recipe, "seen");
    lines.push(format!("if ! fs_marked {seen}; then"));
    if service.enable {
        lines.extend([
            format!("  if command -v rc-update >/dev/null; then rc-update add {name} default; fi"),
            format!("  if [ -d /run/openrc ]; then rc-service {name} start || true; fi"),
        ]);
    }
    lines.push(format!("  fs_mark {seen}"));
    if upgrade && service.restart_on_upgrade {
        // Just started: no restart.
        lines.extend([
            "elif [ -d /run/openrc ] && rc-service ".to_owned()
                + name
                + " status >/dev/null 2>&1; then",
            format!("  rc-service {name} restart || true"),
        ]);
    }
    lines.push("fi".to_owned());
    lines
}

/// The scripts of an Alpine package (apk runs `.pre-upgrade` and
/// `.post-upgrade` on an upgrade, the install ones otherwise). The user
/// stays on removal, like with the other formats.
pub fn apk_scripts(recipe: &Recipe) -> ApkScripts {
    let service = recipe.service.is_some();
    ApkScripts {
        pre_install: apk_script(apk_before(recipe, false)),
        post_install: apk_script(apk_after(recipe, false)),
        pre_upgrade: apk_script(apk_before(recipe, true)),
        post_upgrade: apk_script(apk_after(recipe, true)),
        pre_deinstall: service.then(|| openrc_stop(recipe)).and_then(apk_script),
        post_deinstall: service
            .then(|| vec![unmark_all(recipe)])
            .and_then(apk_script),
    }
}

#[cfg(test)]
mod tests {
    use shelf_core::recipe::{
        RecipeAsset, RecipeDirectory, RecipeFile, Restart, Service, SystemUser,
    };

    use super::*;

    fn recipe() -> Recipe {
        Recipe {
            package_name: "tool".into(),
            description: Some("A tool, 100% useful\n\nMore.".into()),
            license: None,
            homepage: Some("https://example.org".into()),
            maintainer: None,
            binary_name: None,
            binary_path: None,
            assets: vec![RecipeAsset {
                pattern: "x".into(),
                architecture: "amd64".into(),
                formats: vec![],
            }],
            depends: vec![],
            conflicts: vec![],
            rpm_requires: vec![],
            rpm_conflicts: vec![],
            arch_depends: vec![],
            arch_conflicts: vec![],
            alpine_depends: vec![],
            alpine_conflicts: vec![],
            verify: None,
            user: Some(SystemUser {
                name: "tool".into(),
                home: Some("/var/lib/tool".into()),
            }),
            service: Some(Service {
                arguments: vec![
                    "--config".into(),
                    "/etc/tool/config.toml".into(),
                    "--greeting=hello world".into(),
                    "$HOME%h".into(),
                ],
                environment_file: Some("/etc/default/tool".into()),
                working_directory: Some("/var/lib/tool".into()),
                restart: Restart::Always,
                enable: true,
                restart_on_upgrade: true,
            }),
            directories: vec![
                RecipeDirectory {
                    path: "/var/log/tool".into(),
                    mode: Some("0700".into()),
                },
                RecipeDirectory {
                    path: "/etc/tool".into(),
                    mode: Some("755".into()),
                },
            ],
            files: vec![RecipeFile {
                source: "config.toml".into(),
                destination: "/etc/tool/config.toml".into(),
                mode: Some("0640".into()),
                config: true,
            }],
        }
    }

    #[test]
    fn users_and_directories_are_declared() {
        let r = recipe();
        assert_eq!(
            sysusers(&r).unwrap(),
            "u tool - \"tool service\" /var/lib/tool -\n"
        );
        assert_eq!(
            tmpfiles(&r).unwrap(),
            "d /var/log/tool 0700 tool tool -\nd /etc/tool 0755 root tool -\nd /var/lib/tool 0750 tool tool -\n"
        );
    }

    #[test]
    fn the_unit_is_hardened_and_quotes_its_arguments() {
        let unit = unit(&recipe()).unwrap();
        assert!(
            unit.contains("Description=A tool, 100%% useful\n"),
            "{unit}"
        );
        assert!(
            unit.contains(
                "ExecStart=/usr/bin/tool --config /etc/tool/config.toml \"--greeting=hello world\" $$HOME%%h\n"
            ),
            "{unit}"
        );
        assert!(unit.contains("User=tool\nEnvironmentFile"), "{unit}");
        assert!(unit.contains("AF_NETLINK\n"), "{unit}");
        assert!(unit.contains("SystemCallErrorNumber=EPERM\n"), "{unit}");
        assert!(
            unit.contains("EnvironmentFile=-/etc/default/tool\n"),
            "{unit}"
        );
        assert!(unit.contains("Restart=always\n"), "{unit}");
        assert!(unit.contains("ProtectSystem=strict\n"), "{unit}");
        assert!(
            unit.contains("ReadWritePaths=-/var/log/tool -/var/lib/tool\n"),
            "{unit}"
        );
        assert!(
            unit.ends_with("[Install]\nWantedBy=multi-user.target\n"),
            "{unit}"
        );
    }

    #[test]
    fn files_hold_the_binary_the_extras_and_the_generated_ones() {
        let extras = [b"port = 1".to_vec()];
        let files = files(&recipe(), "acme/tool", b"\x7fELF", &extras);
        let paths: Vec<(&str, u32, bool)> = files
            .iter()
            .map(|f| (f.path.as_str(), f.mode, f.config))
            .collect();
        assert_eq!(
            paths,
            [
                ("/usr/bin/tool", 0o755, false),
                ("/etc/tool/config.toml", 0o640, true),
                ("/usr/lib/sysusers.d/tool.conf", 0o644, false),
                ("/usr/lib/tmpfiles.d/tool.conf", 0o644, false),
                ("/usr/lib/systemd/system/tool.service", 0o644, false),
            ]
        );
    }

    /// Runs a generated script with fake `systemctl`, `getent`, sysusers
    /// and tmpfiles, its state directory moved to `dir`. Returns the calls.
    fn run(dir: &std::path::Path, script: &str, args: &[&str]) -> String {
        run_with(dir, script, args, "true", true)
    }

    /// `run`, with `getent` answering `getent_body`; `ok`: whether the
    /// script must succeed.
    fn run_with(
        dir: &std::path::Path,
        script: &str,
        args: &[&str],
        getent_body: &str,
        ok: bool,
    ) -> String {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let fake = |name: &str, body: &str| {
            let path = bin.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let log = dir.join("log");
        let enabled = dir.join("enabled");
        fake(
            "systemctl",
            &format!(
                "echo \"systemctl $*\" >> {log}\ncase \"$1\" in\n  enable) : > {en} ;;\n  disable) rm -f {en} ;;\n  is-enabled) [ -e {en} ] ;;\nesac",
                log = log.display(),
                en = enabled.display()
            ),
        );
        fake(
            "systemd-sysusers",
            &format!("echo \"sysusers $*\" >> {}", log.display()),
        );
        fake(
            "systemd-tmpfiles",
            &format!("echo \"tmpfiles $*\" >> {}", log.display()),
        );
        fake("getent", getent_body);
        for openrc in ["rc-service", "rc-update"] {
            fake(
                openrc,
                &format!("echo \"{openrc} $*\" >> {}", log.display()),
            );
        }
        // Root's directories are the test user's here.
        let uid = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(dir).unwrap());
        let script = script
            .replace(STATE_DIR, &dir.join("state").display().to_string())
            .replace(LEGACY_STATE_DIR, &dir.join("legacy").display().to_string())
            .replace(
                "/usr/lib/systemd/system/",
                &format!("{}/", dir.join("units").display()),
            )
            .replace(
                "/etc/init.d/",
                &format!("{}/", dir.join("init.d").display()),
            )
            .replace("/run/openrc", &dir.join("openrc").display().to_string())
            .replace(" -o root -g root", "")
            .replace("\" = 0 ]", &format!("\" = {uid} ]"));
        let _ = std::fs::remove_file(&log);
        let status = std::process::Command::new("sh")
            .arg("-c")
            .arg(&script)
            .arg("script")
            .args(args)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .status()
            .unwrap();
        assert_eq!(status.success(), ok, "{script} {args:?}");
        std::fs::read_to_string(&log).unwrap_or_default()
    }

    #[test]
    fn debian_scripts_follow_the_package_lifecycle() {
        let dir = std::env::temp_dir().join(format!("fs-scripts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let deb = deb_scripts(&recipe());
        let (preinst, postinst, prerm, postrm) = (
            deb.before_install.unwrap(),
            deb.after_install.unwrap(),
            deb.before_remove.unwrap(),
            deb.after_remove.unwrap(),
        );
        for script in [&preinst, &postinst, &prerm, &postrm] {
            assert!(
                std::process::Command::new("sh")
                    .args(["-n", "-c", script])
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let enabled = || dir.join("enabled").exists();

        run(&dir, &preinst, &["install"]);
        let calls = run(&dir, &postinst, &["configure", ""]);
        assert!(
            calls.contains("sysusers /usr/lib/sysusers.d/tool.conf"),
            "{calls}"
        );
        assert!(
            calls.contains("tmpfiles --create /usr/lib/tmpfiles.d/tool.conf"),
            "{calls}"
        );
        assert!(enabled(), "enabled on first install: {calls}");

        // An upgrade restarts, and does not enable a service turned off.
        run(&dir, "systemctl disable tool.service", &[]);
        let calls = run(&dir, &postinst, &["configure", "1.0-1"]);
        assert!(calls.contains("try-restart tool.service"), "{calls}");
        assert!(!enabled(), "the administrator's choice stays: {calls}");

        // Removed while enabled, installed again: enabled again.
        run(&dir, "systemctl enable tool.service", &[]);
        run(&dir, &prerm, &["remove"]);
        assert!(!enabled());
        run(&dir, &postinst, &["configure", "1.0-1"]);
        assert!(enabled(), "enabled again after remove and install");

        // A failed removal puts it back too.
        run(&dir, &prerm, &["remove"]);
        run(&dir, &postinst, &["abort-remove"]);
        assert!(enabled(), "enabled again after abort-remove");

        // Purged, then installed again: a first install.
        run(&dir, &prerm, &["remove"]);
        run(&dir, &postrm, &["purge"]);
        assert!(!dir.join("state/tool.seen").exists());
        run(&dir, &postinst, &["configure", ""]);
        assert!(enabled());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_service_added_by_an_upgrade_is_enabled() {
        let dir = std::env::temp_dir().join(format!("fs-scripts-up-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Installed without a service: no marker. The upgrade brings one.
        let postinst = deb_scripts(&recipe()).after_install.unwrap();
        run(&dir, &postinst, &["configure", "1.0-1"]);
        assert!(dir.join("enabled").exists());
        let post = rpm_scripts(&recipe()).after_install.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        run(&dir, &post, &["2"]);
        assert!(dir.join("enabled").exists(), "rpm too");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rpm_scripts_check_the_group_and_clean_up_on_erase() {
        let rpm = rpm_scripts(&recipe());
        let pre = rpm.before_install.unwrap();
        assert!(pre.contains("getent group tool"), "{pre}");
        assert!(
            rpm.before_remove
                .unwrap()
                .starts_with("if [ \"$1\" -eq 0 ]; then\n")
        );
        assert!(
            rpm.after_remove
                .unwrap()
                .contains("then fs_unmark tool.seen tool.was-enabled; fi")
        );

        // Nothing to set up: only the check stopping a service an earlier
        // version had.
        let mut plain = recipe();
        plain.user = None;
        plain.service = None;
        plain.directories.clear();
        for scripts in [deb_scripts(&plain), rpm_scripts(&plain)] {
            assert!(scripts.before_install.unwrap().contains("tool.seen"));
            assert_eq!(
                (
                    scripts.after_install,
                    scripts.before_remove,
                    scripts.after_remove
                ),
                (None, None, None)
            );
        }
    }

    #[test]
    fn stray_groups_or_users_stop_the_install() {
        let dir = std::env::temp_dir().join(format!("fs-scripts-pre-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let preinst = deb_scripts(&recipe()).before_install.unwrap();
        // A group without its user, then a user without its group.
        run_with(&dir, &preinst, &["install"], "[ \"$1\" = group ]", false);
        run_with(&dir, &preinst, &["install"], "[ \"$1\" = passwd ]", false);
        run_with(&dir, &preinst, &["install"], "false", true);
        let pre = rpm_scripts(&recipe()).before_install.unwrap();
        run_with(&dir, &pre, &["1"], "[ \"$1\" = group ]", false);

        // A recipe dropping its service stops the one installed before.
        let mut dropped = recipe();
        dropped.service = None;
        let state = dir.join("state");
        std::fs::create_dir_all(&state).unwrap();
        set_mode(&state, 0o755);
        std::fs::write(state.join("tool.seen"), "").unwrap();
        let calls = run(
            &dir,
            &deb_scripts(&dropped).before_install.unwrap(),
            &["upgrade", "1.0-1"],
        );
        assert!(calls.contains("systemctl disable tool.service"), "{calls}");
        assert!(!state.join("tool.seen").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn fresh(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn set_mode(path: &std::path::Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn markers_are_kept_in_a_directory_of_roots_alone() {
        for script in [
            deb_scripts(&recipe()).before_install.unwrap(),
            rpm_scripts(&recipe()).after_install.unwrap(),
            arch_install(&recipe()).unwrap(),
        ] {
            assert!(
                script
                    .contains("install -d -m 0755 -o root -g root /var/lib/forgeshelf-packages\n"),
                "{script}"
            );
            assert!(script.contains("(set -C; : > \"/var/lib/forgeshelf-packages/$1\")"));
            assert!(!script.contains(": > /var/lib/forgeshelf/"), "{script}");
        }
    }

    #[test]
    fn scripts_refuse_a_state_directory_others_control() {
        let dir = fresh("fs-scripts-state");
        let victim = dir.join("victim");
        std::fs::create_dir(&victim).unwrap();
        let mut alpine = alpine_recipe(Restart::OnFailure, false);
        alpine.directories.clear();
        alpine.user.as_mut().unwrap().home = None;
        let first_installs = [
            (
                deb_scripts(&recipe()).after_install.unwrap(),
                vec!["configure", ""],
            ),
            (rpm_scripts(&recipe()).after_install.unwrap(), vec!["1"]),
            (
                arch_install(&recipe()).unwrap() + "post_install 1.0-1\n",
                vec![],
            ),
            (apk_scripts(&alpine).post_install.unwrap(), vec![]),
        ];
        for (script, args) in &first_installs {
            // A link: nothing is written through it.
            std::os::unix::fs::symlink(&victim, dir.join("state")).unwrap();
            run_with(&dir, script, args, "true", false);
            std::fs::remove_file(dir.join("state")).unwrap();
            // A directory others may write, or a file.
            std::fs::create_dir(dir.join("state")).unwrap();
            set_mode(&dir.join("state"), 0o777);
            run_with(&dir, script, args, "true", false);
            std::fs::remove_dir(dir.join("state")).unwrap();
            std::fs::write(dir.join("state"), "").unwrap();
            run_with(&dir, script, args, "true", false);
            std::fs::remove_file(dir.join("state")).unwrap();
            assert!(!dir.join("enabled").exists(), "{script}");
            assert_eq!(std::fs::read_dir(&victim).unwrap().count(), 0);
            // Then made by the script, root's alone.
            run(&dir, script, args);
            let state = dir.join("state");
            let meta = std::fs::symlink_metadata(&state).unwrap();
            assert!(meta.is_dir());
            assert_eq!(
                std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o777,
                0o755
            );
            assert!(
                std::fs::symlink_metadata(state.join("tool.seen"))
                    .unwrap()
                    .is_file()
            );
            std::fs::remove_dir_all(&state).unwrap();
            let _ = std::fs::remove_file(dir.join("enabled"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_marker_is_never_made_through_a_link() {
        let dir = fresh("fs-scripts-mark");
        let state = dir.join("state");
        std::fs::create_dir(&state).unwrap();
        set_mode(&state, 0o755);
        let target = dir.join("target");
        std::os::unix::fs::symlink(&target, state.join("tool.was-enabled")).unwrap();
        run(&dir, "systemctl enable tool.service", &[]);
        let prerm = deb_scripts(&recipe()).before_remove.unwrap();
        run_with(&dir, &prerm, &["remove"], "true", false);
        assert!(!target.exists());
        // Nor taken for one, even to something `set -C` would open.
        std::fs::remove_file(state.join("tool.was-enabled")).unwrap();
        std::os::unix::fs::symlink("/dev/null", state.join("tool.was-enabled")).unwrap();
        run(&dir, "systemctl enable tool.service", &[]);
        run_with(&dir, &prerm, &["remove"], "true", false);
        // Nor read as one.
        std::fs::remove_file(state.join("tool.was-enabled")).unwrap();
        std::os::unix::fs::symlink("/dev/null", state.join("tool.seen")).unwrap();
        let _ = std::fs::remove_file(dir.join("enabled"));
        let postinst = deb_scripts(&recipe()).after_install.unwrap();
        run_with(&dir, &postinst, &["configure", ""], "true", false);
        assert!(!dir.join("enabled").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn markers_are_never_removed_through_a_link() {
        let dir = fresh("fs-scripts-unmark");
        let victim = dir.join("victim");
        std::fs::create_dir(&victim).unwrap();
        std::fs::write(victim.join("tool.seen"), "").unwrap();
        std::os::unix::fs::symlink(&victim, dir.join("state")).unwrap();
        let alpine = apk_scripts(&alpine_recipe(Restart::OnFailure, false));
        for (script, args) in [
            (deb_scripts(&recipe()).after_remove.unwrap(), vec!["purge"]),
            (rpm_scripts(&recipe()).after_remove.unwrap(), vec!["0"]),
            (
                arch_install(&recipe()).unwrap() + "post_remove 1.0-1\n",
                vec![],
            ),
            (alpine.post_deinstall.unwrap(), vec![]),
        ] {
            run_with(&dir, &script, &args, "true", false);
            assert!(victim.join("tool.seen").exists(), "{script}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn markers_of_older_packages_move_without_being_trusted() {
        let dir = fresh("fs-scripts-legacy");
        let legacy = dir.join("legacy");
        std::fs::create_dir(&legacy).unwrap();
        set_mode(&legacy, 0o755);
        let deb = deb_scripts(&recipe());
        let (preinst, postinst) = (deb.before_install.unwrap(), deb.after_install.unwrap());
        let enabled = || dir.join("enabled").exists();
        let reset = || {
            let _ = std::fs::remove_dir_all(dir.join("state"));
            let _ = std::fs::remove_file(dir.join("enabled"));
        };

        // The installed version brought the service: seen, whatever the
        // server's account left or removed.
        std::fs::create_dir(dir.join("units")).unwrap();
        std::fs::write(dir.join("units/tool.service"), "").unwrap();
        run(&dir, &preinst, &["upgrade", "1.0-1"]);
        run(&dir, &postinst, &["configure", "1.0-1"]);
        assert!(!enabled());
        std::fs::remove_dir_all(dir.join("units")).unwrap();

        // Seen before: the upgrade keeps the administrator's choice.
        reset();
        std::fs::write(legacy.join("tool.seen"), "").unwrap();
        run(&dir, &preinst, &["upgrade", "1.0-1"]);
        assert!(!legacy.join("tool.seen").exists());
        assert!(dir.join("state/tool.seen").is_file());
        run(&dir, &postinst, &["configure", "1.0-1"]);
        assert!(!enabled());

        // A link in place of a marker is neither followed nor taken for one.
        reset();
        let target = dir.join("target");
        std::fs::write(&target, "keep").unwrap();
        std::os::unix::fs::symlink(&target, legacy.join("tool.seen")).unwrap();
        run(&dir, &preinst, &["upgrade", "1.0-1"]);
        assert!(std::fs::symlink_metadata(legacy.join("tool.seen")).is_err());
        assert!(!dir.join("state/tool.seen").exists());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");

        // Trusted only from a directory of root's alone, not one the
        // server's account writes.
        let mut manual = recipe();
        manual.service.as_mut().unwrap().enable = false;
        let manual = deb_scripts(&manual);
        let (preinst, postinst) = (
            manual.before_install.unwrap(),
            manual.after_install.unwrap(),
        );
        for (mode, trusted) in [(0o775, false), (0o755, true)] {
            reset();
            set_mode(&legacy, mode);
            std::fs::write(legacy.join("tool.seen"), "").unwrap();
            std::fs::write(legacy.join("tool.was-enabled"), "").unwrap();
            run(&dir, &preinst, &["install", "1.0-1"]);
            assert!(!legacy.join("tool.seen").exists());
            assert!(!legacy.join("tool.was-enabled").exists());
            assert_eq!(dir.join("state/tool.seen").exists(), trusted);
            assert_eq!(dir.join("state/tool.was-enabled").exists(), trusted);
            run(&dir, &postinst, &["configure", "1.0-1"]);
            assert_eq!(enabled(), trusted, "{mode:o}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_format_moves_only_roots_markers() {
        let dir = fresh("fs-scripts-formats");
        let legacy = dir.join("legacy");
        std::fs::create_dir(&legacy).unwrap();
        let mut alpine = alpine_recipe(Restart::OnFailure, false);
        alpine.directories.clear();
        let alpine = apk_scripts(&alpine);
        let arch = arch_install(&recipe()).unwrap();
        for (script, args) in [
            (rpm_scripts(&recipe()).before_install.unwrap(), vec!["2"]),
            (arch.clone() + "pre_install 1.0-1\n", vec![]),
            (arch + "pre_upgrade 1.1-1 1.0-1\n", vec![]),
            (alpine.pre_install.unwrap(), vec![]),
            (alpine.pre_upgrade.unwrap(), vec![]),
        ] {
            for (mode, trusted) in [(0o775, false), (0o755, true)] {
                let _ = std::fs::remove_dir_all(dir.join("state"));
                set_mode(&legacy, mode);
                std::fs::write(legacy.join("tool.seen"), "").unwrap();
                std::fs::write(legacy.join("tool.was-enabled"), "").unwrap();
                run(&dir, &script, &args);
                assert!(!legacy.join("tool.seen").exists(), "{script}");
                assert!(!legacy.join("tool.was-enabled").exists(), "{script}");
                assert_eq!(
                    dir.join("state/tool.seen").exists(),
                    trusted,
                    "{script} {mode:o}"
                );
                assert_eq!(dir.join("state/tool.was-enabled").exists(), trusted);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_old_marker_never_stops_a_service_the_recipe_has_not() {
        let dir = fresh("fs-scripts-dropped");
        let legacy = dir.join("legacy");
        std::fs::create_dir(&legacy).unwrap();
        set_mode(&legacy, 0o755);
        // OpenRC running and an init script of that name: a stop would show.
        std::fs::create_dir(dir.join("openrc")).unwrap();
        std::fs::create_dir(dir.join("init.d")).unwrap();
        std::fs::write(dir.join("init.d/tool"), "").unwrap();
        set_mode(&dir.join("init.d/tool"), 0o755);
        for (script, args) in no_service_upgrades() {
            std::fs::write(legacy.join("tool.seen"), "").unwrap();
            let calls = run(&dir, &script, &args);
            assert!(!calls.contains("systemctl"), "{calls}");
            assert!(!calls.contains("rc-"), "{calls}");
            assert!(!legacy.join("tool.seen").exists());
            assert!(!dir.join("state/tool.seen").exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_an_upgrade_of_a_service_takes_the_installed_unit_for_seen() {
        let dir = fresh("fs-scripts-unit");
        std::fs::create_dir(dir.join("units")).unwrap();
        std::fs::write(dir.join("units/tool.service"), "").unwrap();
        std::fs::create_dir(dir.join("init.d")).unwrap();
        std::fs::write(dir.join("init.d/tool"), "").unwrap();
        let mut alpine = alpine_recipe(Restart::OnFailure, false);
        alpine.directories.clear();
        let alpine = apk_scripts(&alpine);
        let deb = deb_scripts(&recipe()).before_install.unwrap();
        let rpm = rpm_scripts(&recipe()).before_install.unwrap();
        let arch = arch_install(&recipe()).unwrap();
        for (script, args, seen) in [
            (deb.clone(), vec!["install"], false),
            (deb, vec!["upgrade", "1.0-1"], true),
            (rpm.clone(), vec!["1"], false),
            (rpm, vec!["2"], true),
            (arch.clone() + "pre_install 1.0-1\n", vec![], false),
            (arch + "pre_upgrade 1.1-1 1.0-1\n", vec![], true),
            (alpine.pre_install.unwrap(), vec![], false),
            (alpine.pre_upgrade.unwrap(), vec![], true),
        ] {
            let _ = std::fs::remove_dir_all(dir.join("state"));
            run(&dir, &script, &args);
            assert_eq!(
                dir.join("state/tool.seen").exists(),
                seen,
                "{script} {args:?}"
            );
        }
        // Without a service, a unit of that name is left alone.
        std::fs::create_dir(dir.join("openrc")).unwrap();
        set_mode(&dir.join("init.d/tool"), 0o755);
        for (script, args) in no_service_upgrades() {
            let _ = std::fs::remove_dir_all(dir.join("state"));
            let calls = run(&dir, &script, &args);
            assert!(!calls.contains("systemctl"), "{calls}");
            assert!(!calls.contains("rc-"), "{calls}");
            assert!(!dir.join("state/tool.seen").exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The scripts run before unpacking an upgrade of a package without a
    /// service, with their arguments.
    fn no_service_upgrades() -> Vec<(String, Vec<&'static str>)> {
        let mut plain = recipe();
        plain.service = None;
        let mut alpine = alpine_recipe(Restart::OnFailure, false);
        alpine.service = None;
        alpine.directories.clear();
        vec![
            (
                deb_scripts(&plain).before_install.unwrap(),
                vec!["upgrade", "1.0-1"],
            ),
            (rpm_scripts(&plain).before_install.unwrap(), vec!["2"]),
            (
                arch_install(&plain).unwrap() + "pre_upgrade 1.1-1 1.0-1\n",
                vec![],
            ),
            (apk_scripts(&alpine).pre_upgrade.unwrap(), vec![]),
        ]
    }

    /// Variables whose value is no command line.
    const NOT_COMMANDS: &[&str] = &[
        "command_args",
        "command_background",
        "command_user",
        "description",
        "directory",
        "pidfile",
        "respawn_delay",
        "respawn_period",
    ];

    /// The commands a simple shell command line runs: its first word, past
    /// `NAME=value` assignments, then the word each prefix (`exec`, `env`,
    /// `nice`, `nohup`, `timeout`, `xargs`, `command`) runs, past its
    /// options and their arguments, `timeout`'s duration and, for `env`, its
    /// assignments and the command line `-S` splits. Assignments alone run
    /// the value's first word (`supervisor=supervise-daemon`,
    /// `output_logger="logger -t tool"`).
    fn script_commands(part: &str) -> Vec<&str> {
        let mut words: std::collections::VecDeque<&str> = part
            .split_whitespace()
            .filter(|w| {
                !matches!(
                    *w,
                    "if" | "then" | "do" | "else" | "elif" | "while" | "until"
                )
            })
            .collect();
        let mut assigned = None;
        while let Some((name, value)) = take_assignment(&mut words) {
            if !NOT_COMMANDS.contains(&name) && !value.is_empty() {
                assigned = Some(value);
            }
        }
        let Some(mut word) = words.pop_front().map(unquote).or(assigned) else {
            return Vec::new();
        };
        let mut commands = Vec::new();
        loop {
            commands.push(word);
            let prefix = matches!(
                word,
                "exec" | "xargs" | "nice" | "env" | "nohup" | "timeout"
            ) || (word == "command"
                && !matches!(words.front(), Some(&"-v") | Some(&"-V")));
            if !prefix {
                break;
            }
            let mut duration = word == "timeout";
            let next = loop {
                let Some(w) = words.pop_front() else {
                    break None;
                };
                if w == "--" {
                    if duration {
                        words.pop_front();
                    }
                    break words.pop_front().map(unquote);
                }
                if word == "env"
                    && let Some(line) = split_string(w, &mut words)
                {
                    let line = line.strip_prefix(['"', '\'']).unwrap_or(line);
                    if !line.is_empty() {
                        words.push_front(line);
                    }
                } else if w.starts_with('-') {
                    if option_takes_argument(word, w) {
                        words.pop_front();
                    }
                } else if word == "env" && assignment(w).is_some() {
                    words.push_front(w);
                    take_assignment(&mut words);
                } else if duration {
                    duration = false;
                } else {
                    break Some(unquote(w));
                }
            };
            match next {
                Some(next) => word = next,
                None => break,
            }
        }
        commands
    }

    /// The command line `env -S` splits, attached to the option or in the
    /// word after it.
    fn split_string<'a>(
        option: &'a str,
        words: &mut std::collections::VecDeque<&'a str>,
    ) -> Option<&'a str> {
        match option {
            "-S" | "--split-string" => words.pop_front(),
            _ => option
                .strip_prefix("--split-string=")
                .or_else(|| option.strip_prefix("-S")),
        }
    }

    fn unquote(word: &str) -> &str {
        word.trim_matches(|c| c == '"' || c == '\'')
    }

    /// `NAME=value`, as a raw word: its name and value.
    fn assignment(word: &str) -> Option<(&str, &str)> {
        word.split_once('=').filter(|(name, _)| {
            name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    }

    /// The assignment at the head of `words`, taken with the words its
    /// quoted value spans: its name and its value's first word.
    fn take_assignment<'a>(
        words: &mut std::collections::VecDeque<&'a str>,
    ) -> Option<(&'a str, &'a str)> {
        let (name, value) = words.front().copied().and_then(assignment)?;
        words.pop_front();
        if let Some(quote) = value.chars().next().filter(|c| *c == '"' || *c == '\'')
            && !closes_quote(&value[1..], quote)
        {
            while let Some(word) = words.pop_front() {
                if closes_quote(word, quote) {
                    break;
                }
            }
        }
        Some((name, unquote(value)))
    }

    /// Whether `word` ends a value quoted with `quote`: a backslash escapes
    /// a double quote, not a single one.
    fn closes_quote(word: &str, quote: char) -> bool {
        word.strip_suffix(quote).is_some_and(|body| {
            quote == '\'' || body.chars().rev().take_while(|c| *c == '\\').count() % 2 == 0
        })
    }

    fn option_takes_argument(prefix: &str, option: &str) -> bool {
        match prefix {
            "env" => matches!(
                option,
                "-u" | "-C" | "-a" | "--unset" | "--chdir" | "--argv0"
            ),
            "nice" => matches!(option, "-n" | "--adjustment"),
            "timeout" => matches!(option, "-k" | "-s" | "--kill-after" | "--signal"),
            "xargs" => matches!(
                option,
                "-a" | "-n"
                    | "-I"
                    | "-L"
                    | "-P"
                    | "-d"
                    | "-s"
                    | "-E"
                    | "--arg-file"
                    | "--max-args"
                    | "--max-lines"
                    | "--max-procs"
                    | "--delimiter"
                    | "--max-chars"
                    | "--eof"
                    | "--process-slot-var"
            ),
            _ => false,
        }
    }

    /// Whether a word taken as the command a prefix runs looks like one.
    fn command_name(word: &str) -> bool {
        word.starts_with(|c: char| c.is_ascii_lowercase())
            && word
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    }

    #[test]
    fn script_commands_skip_assignments_and_prefixes() {
        for (line, expected) in [
            ("getent passwd tool", vec!["getent"]),
            ("FOO=bar install -d /x", vec!["install"]),
            ("A=1 B='2' stat -c %U /x", vec!["stat"]),
            ("X=\"a b\" Y='c d' grep -q x", vec!["grep"]),
            ("X=\"a \\\"b c\\\" d\" Y='e\\' grep x", vec!["grep"]),
            ("X=\"a\\\" b\" grep", vec!["grep"]),
            ("X=\"a\\\\\" grep", vec!["grep"]),
            ("env LANG=C sed -n p", vec!["env", "sed"]),
            ("env -i PATH=/bin FOO=x find /", vec!["env", "find"]),
            ("env -u X sed", vec!["env", "sed"]),
            ("env -C /dir --unset X sed", vec!["env", "sed"]),
            ("env FOO=\"a b\" sed p", vec!["env", "sed"]),
            ("env -- sed p", vec!["env", "sed"]),
            ("FOO=bar env BAR=baz logger hi", vec!["env", "logger"]),
            ("exec nice chown a b", vec!["exec", "nice", "chown"]),
            ("nice -n 10 chown a b", vec!["nice", "chown"]),
            ("xargs -n 1 -I {} rm {}", vec!["xargs", "rm"]),
            ("xargs -a list -r rm", vec!["xargs", "rm"]),
            ("xargs --arg-file list -0 -P 2 rm", vec!["xargs", "rm"]),
            ("env -S 'sed -n p'", vec!["env", "sed"]),
            ("env -S\"-i FOO=x sed\"", vec!["env", "sed"]),
            (
                "env --split-string='LANG=C grep -q x' f",
                vec!["env", "grep"],
            ),
            ("env --split-string \"logger -t x\"", vec!["env", "logger"]),
            ("env -S", vec!["env"]),
            ("nohup logger hi", vec!["nohup", "logger"]),
            ("timeout 5 sed p", vec!["timeout", "sed"]),
            (
                "timeout -k 2 -s TERM --preserve-status 10s systemctl stop x",
                vec!["timeout", "systemctl"],
            ),
            (
                "exec nohup timeout -- 5 nice -n 1 chown a b",
                vec!["exec", "nohup", "timeout", "nice", "chown"],
            ),
            ("command -v systemctl", vec!["command"]),
            (
                "if command systemd-sysusers",
                vec!["command", "systemd-sysusers"],
            ),
            ("supervisor=supervise-daemon", vec!["supervise-daemon"]),
            (
                "output_logger=\"logger -t tool -p daemon.info\"",
                vec!["logger"],
            ),
            (
                "supervisor=supervise-daemon command_args=\"--x\"",
                vec!["supervise-daemon"],
            ),
            ("command_args=\"--flag\"", vec![]),
            ("1X=y cat", vec!["1X=y"]),
            ("x=", vec![]),
            ("", vec![]),
        ] {
            assert_eq!(script_commands(line), expected, "{line}");
        }
    }

    /// Every command the generated scripts run is one a recipe's binary
    /// may not be installed as.
    #[test]
    fn the_scripts_run_only_commands_a_binary_cannot_take() {
        const SHELL: &[&str] = &[
            "break", "case", "command", "continue", "do", "done", "elif", "else", "esac", "exec",
            "exit", "export", "fi", "for", "if", "in", "local", "read", "return", "set", "shift",
            "then", "trap", "unset", "until", "wait", "while",
        ];
        // OpenRC's script functions and keywords, pacman's install
        // functions and dpkg's arguments.
        const OTHERS: &[&str] = &[
            "post_install",
            "post_remove",
            "post_upgrade",
            "pre_install",
            "pre_remove",
            "pre_upgrade",
            "abort-deconfigure",
            "abort-remove",
            "abort-upgrade",
            "after",
            "before",
            "checkpath",
            "configure",
            "depend",
            "description",
            "disappear",
            "ebegin",
            "eend",
            "eerror",
            "einfo",
            "ewarn",
            "failed-upgrade",
            "need",
            "provide",
            "purge",
            "remove",
            "start_pre",
            "stop_post",
            "upgrade",
            "use",
        ];
        let mut recipes = vec![
            recipe(),
            alpine_recipe(Restart::Always, true),
            alpine_recipe(Restart::OnFailure, false),
            alpine_recipe(Restart::No, false),
        ];
        let mut bare = alpine_recipe(Restart::No, true);
        bare.user = None;
        bare.service = None;
        recipes.push(bare);
        let mut no_user = recipe();
        no_user.user = None;
        no_user.service = None;
        recipes.push(no_user);
        let mut scripts: Vec<String> = Vec::new();
        for r in &recipes {
            for s in [deb_scripts(r), rpm_scripts(r)] {
                scripts.extend(
                    [
                        s.before_install,
                        s.after_install,
                        s.before_remove,
                        s.after_remove,
                    ]
                    .into_iter()
                    .flatten(),
                );
            }
            scripts.extend(arch_install(r));
            scripts.extend(
                apk_scripts(r)
                    .named()
                    .into_iter()
                    .map(|(_, s)| s.to_owned()),
            );
            scripts.extend(openrc_script(r));
        }
        assert!(scripts.len() > 20, "{}", scripts.len());
        let mut seen = std::collections::BTreeSet::new();
        let mut missing = std::collections::BTreeSet::new();
        let mut check = |word: &str| {
            if !word.starts_with(|c: char| c.is_ascii_lowercase())
                || !word
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
                || word.starts_with("fs_")
                || SHELL.contains(&word)
                || OTHERS.contains(&word)
            {
                return;
            }
            seen.insert(word.to_owned());
            if !shelf_core::recipe::ESSENTIAL_COMMANDS.contains(&word) {
                missing.insert(word.to_owned());
            }
        };
        for script in &scripts {
            for line in script.lines().map(str::trim) {
                if line.starts_with('#') {
                    continue;
                }
                let mut line = line.to_owned();
                for sep in ["||", "&&", "$(", ";", "|", "`", "(", ")", "{", "}", "!"] {
                    line = line.replace(sep, "\n");
                }
                for part in line.lines() {
                    for (n, word) in script_commands(part).into_iter().enumerate() {
                        assert!(n == 0 || command_name(word), "{word:?} in {part:?}");
                        check(word);
                    }
                }
            }
        }
        assert!(missing.is_empty(), "{missing:?} (seen {seen:?})");
        for command in [
            "getent",
            "install",
            "systemd-sysusers",
            "addgroup",
            "rc-update",
        ] {
            assert!(seen.contains(command), "{command} not found in {seen:?}");
        }
    }

    fn alpine_recipe(restart: Restart, environment: bool) -> Recipe {
        let mut r = recipe();
        r.user = Some(SystemUser {
            name: "tool".into(),
            home: Some("/var/lib/tool".into()),
        });
        r.directories = vec![
            RecipeDirectory {
                path: "/run/tool".into(),
                mode: Some("0750".into()),
            },
            RecipeDirectory {
                path: "/etc/tool".into(),
                mode: None,
            },
        ];
        r.service = Some(Service {
            arguments: vec![],
            environment_file: environment.then(|| "/etc/tool/env".to_owned()),
            working_directory: None,
            restart,
            enable: true,
            restart_on_upgrade: true,
        });
        r
    }

    /// `sh -n`: the script parses.
    fn parses(script: &str) {
        let mut child = std::process::Command::new("sh")
            .arg("-n")
            .stdin(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(script.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{}\n{script}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn alpine_scripts_and_openrc_scripts_parse() {
        for restart in [Restart::No, Restart::OnFailure] {
            for environment in [false, true] {
                let r = alpine_recipe(restart, environment);
                for (_, body) in apk_scripts(&r).named() {
                    parses(body);
                }
                parses(&openrc_script(&r).unwrap());
            }
        }
    }

    #[test]
    fn the_openrc_script_keeps_the_environment_from_openrc_run() {
        let script = openrc_script(&alpine_recipe(Restart::OnFailure, true)).unwrap();
        // Given to the daemon alone, never exported in openrc-run's shell.
        assert!(!script.contains("export"), "{script}");
        assert!(
            script.contains("start_stop_daemon_args=\"$fs_env\""),
            "{script}"
        );
        assert!(script.contains("[ ! -L '/etc/tool/env' ]"), "{script}");
        // /run is emptied at boot: made again before starting.
        assert!(
            script.contains("checkpath -d -o tool:tool -m 0750 '/run/tool'"),
            "{script}"
        );
        assert!(script.contains("respawn_period=60\n"), "{script}");
        let no = openrc_script(&alpine_recipe(Restart::No, false)).unwrap();
        assert!(no.contains("command_background=yes\n"), "{no}");
        assert!(!no.contains("supervisor="), "{no}");
        assert!(!no.contains("command_args="), "{no}");
    }

    #[test]
    fn alpine_scripts_set_up_users_directories_and_the_service() {
        let r = alpine_recipe(Restart::OnFailure, false);
        let s = apk_scripts(&r);
        let pre = s.pre_install.unwrap();
        assert!(pre.contains("addgroup -S tool"), "{pre}");
        let post = s.post_install.unwrap();
        assert!(
            post.contains("fs_directory '/etc/tool' root:tool 0750"),
            "{post}"
        );
        assert!(post.contains("chown -h"), "{post}");
        assert!(post.contains("rc-update add tool default"), "{post}");
        assert!(!post.contains("restart"), "{post}");
        let upgrade = s.post_upgrade.unwrap();
        assert!(
            upgrade.contains("elif [ -d /run/openrc ] && rc-service tool status"),
            "{upgrade}"
        );
        assert!(s.pre_deinstall.unwrap().contains("rc-update -a del tool"));
        assert!(
            s.post_deinstall
                .unwrap()
                .contains("fs_unmark tool.seen tool.was-enabled")
        );
        // A dropped service is stopped on upgrade.
        let mut dropped = r.clone();
        dropped.service = None;
        let before = apk_scripts(&dropped).pre_upgrade.unwrap();
        assert!(before.contains("rc-service tool stop"), "{before}");
        assert!(apk_scripts(&dropped).pre_deinstall.is_none());
    }
}
