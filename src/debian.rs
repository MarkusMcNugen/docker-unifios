//! The Debian updates the tested snapshot gives the build that runs.
//! catalog/debian.json, written by scripts/debian-snapshot.py, lists for
//! each build the Debian packages whose newer versions it takes, each with
//! its address on deb.debian.org, the snapshot.debian.org time that keeps it
//! once Debian supersedes it, its size and its SHA-256.
//! UNIFIOS_DEBIAN_UPDATES chooses: `tested` installs them after a fresh
//! unpack, `none` keeps Ubiquiti's packages as shipped, and `latest` has apt
//! install Debian's newest fixes at each start.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;

use crate::error::{Context, Error, Result};
use crate::{fetch, log};

const SNAPSHOT: &str = include_str!("../catalog/debian.json");
/// The script dpkg and apt consult before starting a service; exit status 101
/// refuses every start, since nothing may start before systemd does.
const POLICY: &str = "/usr/sbin/policy-rc.d";
/// dpkg's configuration folder. Ubiquiti's hooks there run their scripts
/// through systemd-cat, which fails until journald runs, so each file that
/// names systemd-cat is moved to HOOKS_HELD, outside it, while dpkg runs
/// before systemd.
const DPKG_CONFIG: &str = "/etc/dpkg/dpkg.cfg.d";
const HOOKS_HELD: &str = "/etc/dpkg/held-by-unifios";
/// The PATH dpkg and apt-get run with: dpkg refuses to work unless it finds
/// ldconfig and start-stop-daemon, which live in the sbin folders.
pub const SYSTEM_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
/// Debian's archives on deb.debian.org, each with its name on
/// snapshot.debian.org.
const ARCHIVES: [(&str, &str); 2] = [
    ("https://deb.debian.org/debian-security/", "debian-security"),
    ("https://deb.debian.org/debian/", "debian"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Tested,
    None,
    Latest,
}

/// UNIFIOS_DEBIAN_UPDATES's mode, `tested` when unset.
pub fn mode(value: Option<&str>) -> Result<Mode> {
    match value {
        None | Some("tested") => Ok(Mode::Tested),
        Some("none") => Ok(Mode::None),
        Some("latest") => Ok(Mode::Latest),
        Some(other) => Err(Error::new(format!(
            "UNIFIOS_DEBIAN_UPDATES is tested, none or latest, not {other:?}"
        ))),
    }
}

#[derive(Debug, Deserialize)]
struct Snapshot {
    builds: Vec<BuildUpdates>,
}

#[derive(Debug, Deserialize)]
struct BuildUpdates {
    version: String,
    platform: String,
    updates: Vec<Update>,
}

/// One package's update.
#[derive(Debug, Clone, Deserialize)]
pub struct Update {
    pub package: String,
    pub version: String,
    url: String,
    snapshot: String,
    size: u64,
    sha256: String,
}

/// The updates the snapshot gives `version` on `platform`, none for a build
/// it does not list.
pub fn updates_for(version: &str, platform: &str) -> Result<Vec<Update>> {
    let snapshot: Snapshot =
        serde_json::from_str(SNAPSHOT).context(|| "the built-in Debian snapshot".to_string())?;
    match snapshot
        .builds
        .into_iter()
        .find(|build| build.version == version && build.platform == platform)
    {
        Some(build) => Ok(build.updates),
        None => Ok(Vec::new()),
    }
}

/// The addresses an update can be fetched from: Debian's archive, then the
/// snapshot archive that keeps it once Debian supersedes it.
fn sources(update: &Update) -> Result<Vec<String>> {
    for (prefix, archive) in ARCHIVES {
        if let Some(path) = update.url.strip_prefix(prefix) {
            return Ok(vec![
                update.url.clone(),
                format!(
                    "https://snapshot.debian.org/archive/{archive}/{}/{path}",
                    update.snapshot
                ),
            ]);
        }
    }
    Err(Error::new(format!(
        "{} is not in Debian's archive on deb.debian.org",
        update.url
    )))
}

/// Moves each file in `config` that names systemd-cat into `held`, and
/// returns their names.
fn hold_journal_hooks(config: &Path, held: &Path) -> Result<Vec<OsString>> {
    let entries = match fs::read_dir(config) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(Error::new(format!("{}: {error}", config.display()))),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.context(|| format!("list {}", config.display()))?;
        let path = entry.path();
        if !entry
            .file_type()
            .context(|| format!("inspect {}", path.display()))?
            .is_file()
        {
            continue;
        }
        let text = fs::read(&path).context(|| format!("read {}", path.display()))?;
        if text
            .windows(b"systemd-cat".len())
            .any(|w| w == b"systemd-cat")
        {
            fs::create_dir_all(held).context(|| format!("create {}", held.display()))?;
            fs::rename(&path, held.join(entry.file_name()))
                .context(|| format!("move {} aside", path.display()))?;
            names.push(entry.file_name());
        }
    }
    Ok(names)
}

/// Puts the files `hold_journal_hooks` moved back into `config`.
fn restore_journal_hooks(config: &Path, held: &Path, names: &[OsString]) -> Result<()> {
    for name in names {
        fs::rename(held.join(name), config.join(name))
            .context(|| format!("put {} back", config.join(name).display()))?;
    }
    if !names.is_empty() {
        fs::remove_dir(held).context(|| format!("remove {}", held.display()))?;
    }
    Ok(())
}

/// Runs `run` as dpkg and apt need before systemd starts: a policy-rc.d that
/// refuses every service start is put in place unless the root already has
/// one, and Ubiquiti's journald hooks are moved aside; both are undone
/// afterwards.
fn before_systemd<T>(run: impl FnOnce() -> T) -> Result<T> {
    let policy = Path::new(POLICY);
    let placed = match fs::symlink_metadata(policy) {
        Ok(_) => false,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::write(policy, "#!/bin/sh\nexit 101\n").context(|| format!("write {POLICY}"))?;
            fs::set_permissions(policy, fs::Permissions::from_mode(0o755))
                .context(|| format!("chmod {POLICY}"))?;
            true
        }
        Err(error) => return Err(Error::new(format!("{POLICY}: {error}"))),
    };
    let held = hold_journal_hooks(Path::new(DPKG_CONFIG), Path::new(HOOKS_HELD))?;
    let outcome = run();
    restore_journal_hooks(Path::new(DPKG_CONFIG), Path::new(HOOKS_HELD), &held)?;
    if placed {
        fs::remove_file(policy).context(|| format!("remove {POLICY}"))?;
    }
    Ok(outcome)
}

/// Downloads each of `updates` into `cache`, checked against its size and
/// SHA-256, and installs them with dpkg, all or none: when one cannot be
/// had, the log says which and why, and none is installed. A dpkg failure
/// stops the start before the install is recorded, so the next start
/// unpacks afresh.
pub fn install_tested(updates: &[Update], cache: &Path) -> Result<()> {
    if updates.is_empty() {
        return Ok(());
    }
    let mut files: Vec<PathBuf> = Vec::new();
    let mut failed = Vec::new();
    for update in updates {
        let name = update
            .url
            .rsplit('/')
            .next()
            .ok_or_else(|| Error::new(format!("{} names no file", update.url)))?;
        let dest = cache.join(name);
        match sources(update)
            .and_then(|urls| fetch::debian_package(&urls, update.size, &update.sha256, &dest))
        {
            Ok(()) => files.push(dest),
            Err(error) => failed.push(format!("{} {}: {error}", update.package, update.version)),
        }
    }
    if !failed.is_empty() {
        log(&format!(
            "warning: none of the {} tested Debian updates is installed, because {} could not be had: {}",
            updates.len(),
            failed.len(),
            failed.join("; ")
        ));
        return Ok(());
    }
    let output = before_systemd(|| {
        Command::new("dpkg")
            .args(["--install", "--force-confold"])
            .args(&files)
            .env("DEBIAN_FRONTEND", "noninteractive")
            .env("PATH", SYSTEM_PATH)
            .output()
    })?
    .context(|| "run dpkg".to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    for line in stdout.lines().chain(stderr.lines()) {
        log(&format!("dpkg: {line}"));
    }
    if !output.status.success() {
        return Err(Error::new(format!(
            "dpkg could not install the tested Debian updates ({}), as its lines above say; UNIFIOS_DEBIAN_UPDATES=none starts UniFi OS on Ubiquiti's packages",
            output.status
        )));
    }
    let names: Vec<String> = updates
        .iter()
        .map(|update| format!("{} {}", update.package, update.version))
        .collect();
    log(&format!(
        "installed {} tested Debian updates: {}",
        names.len(),
        names.join(", ")
    ));
    Ok(())
}

/// Has apt install Debian's newest fixes from the root's own sources. A
/// failure is logged and the start goes on.
pub fn install_latest() -> Result<()> {
    let outcome = before_systemd(|| -> std::result::Result<(), String> {
        for args in [
            vec!["update"],
            vec!["--yes", "-o", "Dpkg::Options::=--force-confold", "upgrade"],
        ] {
            let status = Command::new("apt-get")
                .args(&args)
                .env("DEBIAN_FRONTEND", "noninteractive")
                .env("PATH", SYSTEM_PATH)
                .status()
                .map_err(|error| format!("run apt-get {}: {error}", args.join(" ")))?;
            if !status.success() {
                return Err(format!("apt-get {} ended with {status}", args.join(" ")));
            }
        }
        Ok(())
    })?;
    match outcome {
        Ok(()) => log("installed Debian's newest fixes, as UNIFIOS_DEBIAN_UPDATES is latest"),
        Err(reason) => log(&format!(
            "warning: Debian's newest fixes are not installed: {reason}"
        )),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_mode() {
        assert_eq!(mode(None).unwrap(), Mode::Tested);
        assert_eq!(mode(Some("tested")).unwrap(), Mode::Tested);
        assert_eq!(mode(Some("none")).unwrap(), Mode::None);
        assert_eq!(mode(Some("latest")).unwrap(), Mode::Latest);
        assert!(mode(Some("yes")).is_err());
    }

    #[test]
    fn every_update_in_the_snapshot_has_both_addresses_and_a_hash() {
        let snapshot: Snapshot = serde_json::from_str(SNAPSHOT).unwrap();
        for build in &snapshot.builds {
            for update in &build.updates {
                assert!(
                    crate::catalog::is_sha256(&update.sha256),
                    "{}",
                    update.package
                );
                let urls = sources(update).unwrap();
                assert!(urls[1].starts_with("https://snapshot.debian.org/archive/debian"));
                assert_eq!(update.snapshot.len(), 16, "{}", update.snapshot);
            }
        }
        assert!(updates_for("0.0.0", "linux-x64").unwrap().is_empty());
    }

    #[test]
    fn moves_aside_only_the_hooks_that_run_through_systemd_cat_and_puts_them_back() {
        let dir = crate::scratch::folder("dpkg-hooks");
        let config = dir.join("dpkg.cfg.d");
        let held = dir.join("held");
        fs::create_dir_all(&config).unwrap();
        fs::write(
            config.join("015-ubnt-dpkg-status"),
            "pre-invoke=/usr/bin/systemd-cat -t ubnt-dpkg-status /sbin/ubnt-dpkg-status-pre\n",
        )
        .unwrap();
        fs::write(config.join("excludes"), "path-exclude=/usr/share/doc/*\n").unwrap();
        let names = hold_journal_hooks(&config, &held).unwrap();
        assert_eq!(names, vec![OsString::from("015-ubnt-dpkg-status")]);
        assert!(!config.join("015-ubnt-dpkg-status").exists());
        assert!(config.join("excludes").exists());
        restore_journal_hooks(&config, &held, &names).unwrap();
        assert!(config.join("015-ubnt-dpkg-status").exists());
        assert!(!held.exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
