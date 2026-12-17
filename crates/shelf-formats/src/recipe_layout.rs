//! What a package built from a recipe installs, whatever its format: the
//! binary, the files taken from the archive, and the `sysusers.d`,
//! `tmpfiles.d` and systemd files the recipe describes. The package scripts
//! are generated here too, from those declarations only.

use shelf_core::recipe::{Recipe, parse_mode};

/// A file the package installs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageFile {
    /// Absolute path.
    pub path: String,
    pub mode: u32,
    pub data: Vec<u8>,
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
    pub binary: Vec<u8>,
    /// The content of each of `recipe.files`, in order.
    pub extras: Vec<Vec<u8>>,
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
pub fn files(
    recipe: &Recipe,
    repository: &str,
    binary: Vec<u8>,
    extras: Vec<Vec<u8>>,
) -> Vec<PackageFile> {
    let mut files = vec![PackageFile {
        path: format!("/usr/bin/{}", recipe.binary_name()),
        mode: 0o755,
        data: binary,
        config: false,
    }];
    for (file, data) in recipe.files.iter().zip(extras) {
        files.push(PackageFile {
            path: file.destination.clone(),
            mode: file.mode.as_deref().and_then(parse_mode).unwrap_or(0o644),
            data,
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
                data: content.into_bytes(),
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
            data: copyright.into_bytes(),
            config: false,
        });
    }
    files
}

/// Where packages note their state between scripts. `forgeshelf` is a
/// reserved name: no recipe owns this directory.
const STATE_DIR: &str = "/var/lib/forgeshelf";

fn marker(recipe: &Recipe, what: &str) -> String {
    format!("{STATE_DIR}/{}.{what}", recipe.package_name)
}

/// Create a marker as root without following a link planted in its place.
fn touch(path: &str) -> String {
    format!("mkdir -p {STATE_DIR} && rm -f {path} && : > {path}")
}

/// Before the files are unpacked: refuse an existing group of the user's
/// name without that user, whose rights the service would inherit.
fn check_user(recipe: &Recipe) -> Vec<String> {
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
    if recipe.service.is_none() {
        // An earlier version had a service the recipe dropped: stop it
        // while its unit is still there.
        let unit = unit_name(recipe);
        let seen = marker(recipe, "seen");
        lines.extend([
            format!("if [ -e {seen} ]; then"),
            format!("  if command -v systemctl >/dev/null; then systemctl disable {unit} >/dev/null 2>&1 || true; fi"),
            format!("  if [ -d /run/systemd/system ]; then systemctl stop {unit} || true; fi"),
            format!("  rm -f {seen} {}", marker(recipe, "was-enabled")),
            "fi".to_owned(),
        ]);
    }
    lines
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
    let mut lines = vec![format!("if [ ! -e {seen} ]; then")];
    if service.enable {
        lines.extend(enable(&unit).map(|l| format!("  {l}")));
    }
    lines.push(format!("  {}", touch(&seen)));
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
    script(lines).map(|body| format!("#!/bin/sh\nset -e\n{body}"))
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
            format!("if [ -e {was_enabled} ]; then"),
            format!("  rm -f {was_enabled}"),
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
            format!("  {}", touch(&was_enabled)),
            "fi".to_owned(),
        ]);
        remove.extend(service_remove(&unit));
    }
    let purge = if service {
        vec![format!("rm -f {was_enabled} {}", marker(recipe, "seen"))]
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
            check_user(recipe),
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
    let check = check_user(recipe);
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
            format!(
                "rm -f {} {}",
                marker(recipe, "seen"),
                marker(recipe, "was-enabled")
            ),
            "if [ -d /run/systemd/system ]; then systemctl daemon-reload || true; fi".to_owned(),
        ]
    } else {
        Vec::new()
    };
    let functions: String = [
        function("pre_install", check.clone()),
        function("pre_upgrade", check),
        function("post_install", install),
        function("post_upgrade", upgrade),
        function("pre_remove", remove),
        function("post_remove", after_remove),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!functions.is_empty()).then_some(functions)
}

/// `%pre`, `%post`, `%preun` and `%postun` of an RPM package (`$1`: how
/// many versions remain installed).
pub fn rpm_scripts(recipe: &Recipe) -> Scripts {
    let mut install = setup(recipe);
    install.extend(service_install(recipe, "[ \"$1\" -gt 1 ]"));
    let unit = unit_name(recipe);
    let service = recipe.service.is_some();
    Scripts {
        before_install: script(check_user(recipe)),
        after_install: script(install),
        before_remove: service.then(|| {
            let mut lines = vec!["if [ \"$1\" -eq 0 ]; then".to_owned()];
            lines.extend(indent(service_remove(&unit)));
            lines.push("fi".to_owned());
            lines.join("\n") + "\n"
        }),
        after_remove: service.then(|| {
            format!(
                "if [ \"$1\" -eq 0 ]; then rm -f {}; fi\nif [ -d /run/systemd/system ]; then systemctl daemon-reload || true; fi\n",
                marker(recipe, "seen")
            )
        }),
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
        let files = files(
            &recipe(),
            "acme/tool",
            b"\x7fELF".to_vec(),
            vec![b"port = 1".to_vec()],
        );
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
        let script = script.replace(STATE_DIR, &dir.join("state").display().to_string());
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
                .contains("rm -f /var/lib/forgeshelf/tool.seen")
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
}
