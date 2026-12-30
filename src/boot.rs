//! The container's first process. It readies the cgroup tree and drops
//! SYS_ADMIN before anything else, makes sure the chosen UniFi OS Server
//! build is unpacked into the container's root, gives the install a machine
//! ID of its own, writes the container's inbound firewall, and passes the
//! process to Ubiquiti's own entrypoint with the environment Ubiquiti's
//! launcher gives it; that entrypoint starts systemd.

use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::ffi::OsString;
use std::fs;
use std::io::{self, IsTerminal};
use std::os::unix::fs::{PermissionsExt, chown, symlink};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::autoupdate;
use crate::catalog::{self, Build};
use crate::devices::{self, Limit, Record};
use crate::error::{Context, Error, Result};
use crate::system::{self, Mounts};
use crate::unpack::{self, Rules};
use crate::{debian, fetch, firewall, layout, live, log, manager, oci, zipread};

const OWN_DIR: &str = "/.unifios";
const OVERLAY_DIR: &str = "/.unifios/overlay";
/// The image's own state, in a folder only root can write; backups are
/// decrypted here too.
pub(crate) const STATE_DIR: &str = "/.unifios/state";

/// What is in the container's root, written once an unpack has finished.
#[derive(Debug, Serialize, Deserialize, PartialEq)]
struct Installed {
    version: String,
    url: String,
    sha256: String,
    command: Vec<String>,
}

/// A setting from the environment; empty counts as unset.
fn setting(name: &str) -> Result<Option<String>> {
    match std::env::var(name) {
        Ok(value) => Ok(given(&value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(Error::new(format!("{name}: {error}"))),
    }
}

/// A setting's value as the start takes it: without the spaces around it,
/// and None when nothing is left.
fn given(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// Every variable the start reads. settings.json in STATE_DIR records the
/// values of those set, for a support file.
pub(crate) const VARIABLES: [&str; 15] = [
    "UOS_VERSION",
    "UOS_SYSTEM_IP",
    "UNIFIOS_ALLOW_8443",
    "UNIFIOS_FIREWALL",
    "UNIFIOS_ALLOW_DOWNGRADE",
    "UNIFIOS_ALLOW_DEVICE_LOSS",
    "UNIFIOS_IMPORT_FILE",
    "UNIFIOS_MANAGER",
    "UNIFIOS_DEBIAN_UPDATES",
    "UNIFIOS_COLOR",
    "NO_COLOR",
    "UOS_INSTALLER_URL",
    "UOS_INSTALLER_SHA256",
    "UOS_INSTALLER_SIZE",
    "UOS_UUID",
];

/// The settings a start read, as settings.json in STATE_DIR keeps them.
#[derive(Debug, Serialize, PartialEq)]
struct Settings {
    /// Each variable in VARIABLES that is set, with its value as given.
    read: BTreeMap<String, String>,
    /// The names of other UOS_ and UNIFIOS_ variables that are set; their
    /// values are left out.
    other: BTreeSet<String>,
}

/// The settings in `environment`.
fn settings(environment: impl IntoIterator<Item = (OsString, OsString)>) -> Settings {
    let mut read = BTreeMap::new();
    let mut other = BTreeSet::new();
    for (name, value) in environment {
        let name = name.to_string_lossy().into_owned();
        if VARIABLES.contains(&name.as_str()) {
            if let Some(value) = given(&value.to_string_lossy()) {
                read.insert(name, value);
            }
        } else if name.starts_with("UOS_") || name.starts_with("UNIFIOS_") {
            other.insert(name);
        }
    }
    Settings { read, other }
}

/// Writes the settings this start read to settings.json in STATE_DIR.
fn record_settings() -> Result<()> {
    let bytes = serde_json::to_vec_pretty(&settings(std::env::vars_os()))
        .context(|| "write settings.json".to_string())?;
    fs::create_dir_all(STATE_DIR).context(|| format!("create {STATE_DIR}"))?;
    fs::write(Path::new(STATE_DIR).join("settings.json"), bytes)
        .context(|| "write settings.json".to_string())
}

/// The true-or-false settings, each with its default.
const FIREWALL: (&str, bool) = ("UNIFIOS_FIREWALL", true);
const ALLOW_8443: (&str, bool) = ("UNIFIOS_ALLOW_8443", false);
const ALLOW_DOWNGRADE: (&str, bool) = ("UNIFIOS_ALLOW_DOWNGRADE", false);
const ALLOW_DEVICE_LOSS: (&str, bool) = ("UNIFIOS_ALLOW_DEVICE_LOSS", false);
const MANAGER: (&str, bool) = ("UNIFIOS_MANAGER", true);
const FLAGS: [(&str, bool); 5] = [
    FIREWALL,
    ALLOW_8443,
    ALLOW_DOWNGRADE,
    ALLOW_DEVICE_LOSS,
    MANAGER,
];

/// A true-or-false setting, its default when unset.
fn flag((name, default): (&str, bool)) -> Result<bool> {
    parse_flag(name, setting(name)?.as_deref(), default)
}

/// `value` read as true or false in any case, `default` when it is None.
fn parse_flag(name: &str, value: Option<&str>, default: bool) -> Result<bool> {
    match value {
        None => Ok(default),
        Some(value) if value.eq_ignore_ascii_case("true") => Ok(true),
        Some(value) if value.eq_ignore_ascii_case("false") => Ok(false),
        Some(value) => Err(Error::new(format!(
            "{name} is true or false, not {value:?}"
        ))),
    }
}

fn remove_any(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => {
            fs::remove_dir_all(path).context(|| format!("remove {}", path.display()))
        }
        Ok(_) => fs::remove_file(path).context(|| format!("remove {}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::new(format!("{}: {error}", path.display()))),
    }
}

fn read_marker() -> Result<Option<Installed>> {
    let path = Path::new(STATE_DIR).join("installed.json");
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .context(|| format!("parse {}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::new(format!("{}: {error}", path.display()))),
    }
}

fn is_installed(marker: &Installed, build: &Build) -> bool {
    match &build.sha256 {
        Some(hash) => &marker.sha256 == hash,
        None => marker.url == build.url,
    }
}

/// Removes everything a previous unpack left in the root, keeping our own
/// files and every mount with the folders that lead to it.
fn clean_root(mounts: &Mounts) -> Result<()> {
    let keep: Vec<PathBuf> = mounts
        .paths()
        .filter(|p| *p != Path::new("/"))
        .map(Path::to_path_buf)
        .chain([PathBuf::from(OWN_DIR)])
        .collect();
    clean_below(Path::new("/"), &keep)
}

fn clean_below(dir: &Path, keep: &[PathBuf]) -> Result<()> {
    for child in fs::read_dir(dir).context(|| format!("list {}", dir.display()))? {
        let path = child.context(|| format!("list {}", dir.display()))?.path();
        if keep.contains(&path) {
            continue;
        }
        if keep.iter().any(|k| k.starts_with(&path)) {
            if fs::symlink_metadata(&path)
                .context(|| format!("inspect {}", path.display()))?
                .is_dir()
            {
                clean_below(&path, keep)?;
            }
            continue;
        }
        remove_any(&path)?;
    }
    Ok(())
}

/// What the unpack must leave alone: our own files, Docker's files and every
/// mount except Ubiquiti's persistent paths, which have rules of their own.
fn skip_list(mounts: &Mounts, persistent: &[(String, PathBuf)]) -> Result<Vec<PathBuf>> {
    let mut skip: Vec<PathBuf> = [
        ".unifios",
        "proc",
        "sys",
        "dev",
        "etc/hosts",
        "etc/hostname",
        "etc/resolv.conf",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    for path in mounts.paths() {
        if path == Path::new("/") || persistent.iter().any(|(_, p)| p == path) {
            continue;
        }
        let rel = path
            .strip_prefix("/")
            .context(|| format!("mount point {} is not absolute", path.display()))?;
        skip.push(rel.to_path_buf());
    }
    Ok(skip)
}

/// Copies our hardening files over the unpacked root.
fn apply_overlay(from: &Path, to: &Path) -> Result<()> {
    if !from.is_dir() {
        return Ok(());
    }
    for child in fs::read_dir(from).context(|| format!("list {}", from.display()))? {
        let child = child.context(|| format!("list {}", from.display()))?;
        let source = child.path();
        let target = to.join(child.file_name());
        let meta =
            fs::symlink_metadata(&source).context(|| format!("inspect {}", source.display()))?;
        if meta.file_type().is_symlink() {
            let link = fs::read_link(&source).context(|| format!("read {}", source.display()))?;
            remove_any(&target)?;
            symlink(&link, &target).context(|| format!("link {}", target.display()))?;
        } else if meta.is_dir() {
            fs::create_dir_all(&target).context(|| format!("create {}", target.display()))?;
            apply_overlay(&source, &target)?;
        } else {
            remove_any(&target)?;
            fs::copy(&source, &target).context(|| format!("copy {}", target.display()))?;
            fs::set_permissions(
                &target,
                fs::Permissions::from_mode(meta.permissions().mode()),
            )
            .context(|| format!("chmod {}", target.display()))?;
        }
    }
    Ok(())
}

/// The version in an installer's file name, such as 6.0.21 in
/// 37c2-linux-x64-6.0.21-<id>.21-x64.
fn version_in_url(url: &str) -> Option<String> {
    let name = url.rsplit('/').next()?;
    name.split('-')
        .find(|part| {
            let pieces: Vec<&str> = part.split('.').collect();
            pieces.len() == 3
                && pieces
                    .iter()
                    .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(str::to_string)
}

/// Refuses a UOS_UUID that is not a version 5 UUID written as 32 hexadecimal
/// digits in groups of 8, 4, 4, 4 and 12.
fn check_uuid(given: &str) -> Result<()> {
    let bytes = given.as_bytes();
    let shaped = bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
        && bytes[14] == b'5';
    if shaped {
        Ok(())
    } else {
        Err(Error::new(format!(
            "UOS_UUID {given} is not a version 5 UUID"
        )))
    }
}

/// Whether the start writes in color: UNIFIOS_COLOR is always (the default),
/// auto, for when stderr is a terminal, or never. NO_COLOR, set and not
/// empty, turns color off whatever UNIFIOS_COLOR says.
fn colored() -> Result<bool> {
    if setting("NO_COLOR")?.is_some() {
        return Ok(false);
    }
    color_mode(
        setting("UNIFIOS_COLOR")?.as_deref(),
        io::stderr().is_terminal(),
    )
}

fn color_mode(value: Option<&str>, terminal: bool) -> Result<bool> {
    match value.map(str::to_ascii_lowercase).as_deref() {
        None | Some("always") => Ok(true),
        Some("auto") => Ok(terminal),
        Some("never") => Ok(false),
        Some(other) => Err(Error::new(format!(
            "UNIFIOS_COLOR is always, auto or never, not {other:?}"
        ))),
    }
}

/// Checks every setting the start reads beside the build's, so that a value
/// the image does not accept stops the container before anything changes.
fn check_settings() -> Result<()> {
    for (name, default) in FLAGS {
        parse_flag(name, setting(name)?.as_deref(), default)?;
    }
    if let Some(address) = setting("UOS_SYSTEM_IP")? {
        check_host(&address)?;
    }
    if let Some(given) = setting("UOS_UUID")? {
        check_uuid(&given)?;
    }
    Ok(())
}

/// Refuses an appdata folder that other users cannot pass through: UniFi
/// OS's services run as users of their own and open their data through it.
/// A folder that does not exist yet is left to the layout.
fn check_appdata_mode(appdata: &Path) -> Result<()> {
    let meta = match fs::metadata(appdata) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(Error::new(format!("{}: {error}", appdata.display()))),
    };
    let mode = meta.permissions().mode() & 0o7777;
    if mode & 0o001 == 0 {
        return Err(Error::new(format!(
            "{} is mode {mode:04o}, so UniFi OS's services, which run as users of their own, cannot open their data in it; run chmod 711 or chmod 755 on the host folder mapped to it",
            appdata.display()
        )));
    }
    Ok(())
}

/// Where the kernel lists the virtual network interfaces of this namespace.
const VIRTUAL_NET: &str = "/sys/devices/virtual/net";

/// Refuses a network namespace without a virtual interface named eth0 or
/// tap0: Ubiquiti's ubnt-tools gives UniFi Core the console's serial number
/// from one of them, and UniFi Core stops at every start without it.
fn check_network_interface(virtual_net: &Path) -> Result<()> {
    for name in ["eth0", "tap0"] {
        let path = virtual_net.join(name);
        match fs::symlink_metadata(&path) {
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::new(format!("{}: {error}", path.display()))),
        }
    }
    Err(Error::new(
        "this container has no virtual network interface named eth0, which UniFi OS takes its serial number from, as host networking and --network none leave it; start it on a bridge, macvlan or ipvlan network, such as Unraid's br0",
    ))
}

/// Where UniFi Network kept its data in 5.x builds, and where 6.x builds keep
/// it.
const OLD_NETWORK_DATA: &str = "/var/lib/unifi";
const NEW_NETWORK_DATA: &str = "/data/unifi/data";
/// Where a 6.x entrypoint runs Ubiquiti's updater to finish moving a 5.x
/// install to 6.x.
const TRIXIE_UPDATER: &str = "/persistent/migrate60/uof-updater";

/// Moves every entry of `old` into `new` while `new` is empty or absent, as
/// Ubiquiti's installer moves UniFi Network's data when it moves an install
/// from 5.x to 6.x; returns how many entries moved. A `new` that has files
/// is left alone and nothing moves.
fn move_network_data(old: &Path, new: &Path) -> Result<usize> {
    let entries: Vec<PathBuf> = match fs::read_dir(old) {
        Ok(dir) => dir
            .map(|entry| entry.map(|e| e.path()))
            .collect::<io::Result<_>>()
            .context(|| format!("list {}", old.display()))?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(Error::new(format!("{}: {error}", old.display()))),
    };
    if entries.is_empty() {
        return Ok(0);
    }
    match fs::read_dir(new) {
        Ok(mut dir) => {
            if dir.next().is_some() {
                log(&format!(
                    "warning: {} already has files in it, so UniFi Network's data stays in {}",
                    new.display(),
                    old.display()
                ));
                return Ok(0);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(new).context(|| format!("create {}", new.display()))?;
        }
        Err(error) => return Err(Error::new(format!("{}: {error}", new.display()))),
    }
    for entry in &entries {
        let Some(name) = entry.file_name() else {
            continue;
        };
        fs::rename(entry, new.join(name))
            .context(|| format!("move {} into {}", entry.display(), new.display()))?;
    }
    Ok(entries.len())
}

/// Writes the installer's trixie.uof.updater to `dest`, executable, where a
/// 6.x entrypoint runs it to finish moving a 5.x install; an installer
/// without one is logged.
fn place_trixie_updater(archive: &zipread::Archive, dest: &Path) -> Result<()> {
    let Some(entry) = archive
        .entries()
        .iter()
        .find(|e| e.name == "trixie.uof.updater")
    else {
        log(
            "warning: this installer has no trixie.uof.updater, so UniFi OS repeats its 5.x migration steps at each start",
        );
        return Ok(());
    };
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).context(|| format!("create {}", parent.display()))?;
    }
    let partial = dest.with_extension("partial");
    let mut out = fs::File::create(&partial).context(|| format!("create {}", partial.display()))?;
    io::copy(&mut archive.reader(entry)?, &mut out)
        .context(|| format!("write {}", partial.display()))?;
    fs::set_permissions(&partial, fs::Permissions::from_mode(0o755))
        .context(|| format!("chmod {}", partial.display()))?;
    fs::rename(&partial, dest).context(|| format!("write {}", dest.display()))?;
    log(&format!(
        "placed Ubiquiti's trixie updater at {}, which the 6.x entrypoint runs to finish the move",
        dest.display()
    ));
    Ok(())
}

/// The APP_VERSION the image's entrypoint expects: a 6.x entrypoint writes
/// `.v$APP_VERSION` into /usr/lib/version and takes the bare version, a 5.x
/// one writes `.$APP_VERSION` and takes it with its v.
fn app_version(version: &str, entrypoint: &Path) -> Result<String> {
    match fs::read_to_string(entrypoint) {
        Ok(script) if script.contains(".v$APP_VERSION") => Ok(version.to_string()),
        Ok(_) => Ok(format!("v{version}")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(format!("v{version}")),
        Err(error) => Err(Error::new(format!("{}: {error}", entrypoint.display()))),
    }
}

/// The UOS_UUID this install keeps: the one Ubiquiti's entrypoint saved in
/// /data/uos_uuid, else UOS_UUID from the settings, else a new version 5
/// UUID, the version UniFi Network requires.
fn uos_uuid() -> Result<String> {
    match fs::read_to_string("/data/uos_uuid") {
        Ok(saved) => {
            let saved = saved.trim();
            if !saved.is_empty() {
                return Ok(saved.to_string());
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(Error::new(format!("/data/uos_uuid: {error}"))),
    }
    if let Some(given) = setting("UOS_UUID")? {
        check_uuid(&given)?;
        return Ok(given.to_ascii_lowercase());
    }
    let mut name = [0u8; 32];
    getrandom::fill(&mut name).context(|| "read random bytes for UOS_UUID".to_string())?;
    Ok(crate::uuid::v5(&name))
}

fn user_ids(user: &str) -> Result<(u32, u32)> {
    let passwd = fs::read_to_string("/etc/passwd").context(|| "read /etc/passwd".to_string())?;
    for line in passwd.lines() {
        let fields: Vec<&str> = line.split(':').collect();
        if fields.first() == Some(&user) && fields.len() > 3 {
            let uid = fields[2].parse().context(|| format!("{user}'s uid"))?;
            let gid = fields[3].parse().context(|| format!("{user}'s gid"))?;
            return Ok((uid, gid));
        }
    }
    Err(Error::new(format!("/etc/passwd has no user {user}")))
}

/// Refuses a UOS_SYSTEM_IP that is not a host name or an address.
fn check_host(address: &str) -> Result<()> {
    if address
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
    {
        Ok(())
    } else {
        Err(Error::new(format!(
            "UOS_SYSTEM_IP {address:?} is not a host name or address"
        )))
    }
}

/// Tells UniFi Network the address devices connect to it at, as its
/// system_ip property.
fn set_system_ip(major: u32, address: &str) -> Result<()> {
    check_host(address)?;
    let dir = if major >= 6 {
        Path::new("/data/unifi/data")
    } else {
        Path::new("/var/lib/unifi")
    };
    let (uid, gid) = user_ids("unifi")?;
    let mut created = Vec::new();
    for ancestor in dir.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if !ancestor.exists() {
            fs::create_dir(ancestor).context(|| format!("create {}", ancestor.display()))?;
            created.push(ancestor.to_path_buf());
        }
    }
    for path in &created {
        chown(path, Some(uid), Some(gid)).context(|| format!("chown {}", path.display()))?;
    }
    let file = dir.join("system.properties");
    let existing = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(Error::new(format!("{}: {error}", file.display()))),
    };
    let mut lines: Vec<&str> = existing
        .lines()
        .filter(|l| !l.starts_with("system_ip="))
        .collect();
    let line = format!("system_ip={address}");
    lines.push(&line);
    fs::write(&file, lines.join("\n") + "\n").context(|| format!("write {}", file.display()))?;
    chown(&file, Some(uid), Some(gid)).context(|| format!("chown {}", file.display()))
}

/// Debian's daily apt timers, which would change packages behind the tested
/// Debian snapshot's back; masked as systemctl mask does, with a link to
/// /dev/null in /etc/systemd/system.
const MASKED_UNITS: [&str; 2] = ["apt-daily.timer", "apt-daily-upgrade.timer"];

fn mask_units() -> Result<()> {
    let dir = Path::new("/etc/systemd/system");
    fs::create_dir_all(dir).context(|| format!("create {}", dir.display()))?;
    for unit in MASKED_UNITS {
        let path = dir.join(unit);
        remove_any(&path)?;
        symlink("/dev/null", &path).context(|| format!("mask {unit}"))?;
    }
    log(&format!("masked {}", MASKED_UNITS.join(", ")));
    Ok(())
}

/// The programs that keep their setuid and setgid bits: sudo, which UniFi
/// OS's services run their helpers through, and D-Bus's activation helper.
/// Every other regular file is unpacked without those bits.
const SETID_KEPT: [&str; 2] = ["usr/bin/sudo", "usr/lib/dbus-1.0/dbus-daemon-launch-helper"];

/// Logs the programs unpacked without their setuid and setgid bits, and
/// warns when a program in `SETID_KEPT` is missing or has neither bit.
fn report_setid(removed: &BTreeSet<PathBuf>) -> Result<()> {
    if !removed.is_empty() {
        let names: Vec<String> = removed
            .iter()
            .map(|p| format!("/{}", p.display()))
            .collect();
        log(&format!(
            "unpacked {} programs without their setuid and setgid bits: {}",
            names.len(),
            names.join(", ")
        ));
    }
    for kept in SETID_KEPT {
        let path = Path::new("/").join(kept);
        match fs::metadata(&path) {
            Ok(meta) if meta.permissions().mode() & 0o6000 != 0 => {}
            Ok(_) => log(&format!(
                "warning: {} has neither a setuid nor a setgid bit",
                path.display()
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                log(&format!("warning: this build has no {}", path.display()));
            }
            Err(error) => return Err(Error::new(format!("{}: {error}", path.display()))),
        }
    }
    Ok(())
}

/// Clears the setuid and setgid bits dpkg gives back when it installs a
/// package, which sets each file's mode from the package: every file a
/// package lists in /var/lib/dpkg/info, except the programs in SETID_KEPT.
fn strip_setid_after_dpkg() -> Result<()> {
    let info = Path::new("/var/lib/dpkg/info");
    let mut cleared = BTreeSet::new();
    for entry in fs::read_dir(info).context(|| format!("list {}", info.display()))? {
        let list = entry.context(|| format!("list {}", info.display()))?.path();
        if list.extension().is_none_or(|ext| ext != "list") {
            continue;
        }
        let text = fs::read_to_string(&list).context(|| format!("read {}", list.display()))?;
        for line in text.lines() {
            let Some(rel) = line.strip_prefix('/') else {
                continue;
            };
            if SETID_KEPT.contains(&rel) {
                continue;
            }
            let meta = match fs::symlink_metadata(line) {
                Ok(meta) => meta,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(Error::new(format!("{line}: {error}"))),
            };
            let mode = meta.permissions().mode();
            if meta.is_file() && mode & 0o6000 != 0 {
                fs::set_permissions(line, fs::Permissions::from_mode(mode & !0o6000))
                    .context(|| format!("chmod {line}"))?;
                cleared.insert(line.to_string());
            }
        }
    }
    if !cleared.is_empty() {
        let names: Vec<String> = cleared.into_iter().collect();
        log(&format!(
            "cleared the setuid and setgid bits dpkg gave back to {}: {}",
            names.len(),
            names.join(", ")
        ));
    }
    Ok(())
}

/// Makes this install its own snakeoil key and certificate: Ubiquiti's image
/// has the pair made when it was built, the same in every install. A
/// failure is logged and the start goes on.
fn renew_snakeoil() -> Result<()> {
    let key = Path::new("/etc/ssl/private/ssl-cert-snakeoil.key");
    match fs::symlink_metadata(key) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(Error::new(format!("{}: {error}", key.display()))),
    }
    let outcome = Command::new("make-ssl-cert")
        .args(["generate-default-snakeoil", "--force-overwrite"])
        .env("PATH", debian::SYSTEM_PATH)
        .env("DEBIAN_FRONTEND", "noninteractive")
        .status();
    match outcome {
        Ok(status) if status.success() => {
            log("made this install its own snakeoil key and certificate");
        }
        Ok(status) => log(&format!(
            "warning: make-ssl-cert could not renew the snakeoil key ({status}); the image's own stays"
        )),
        Err(error) => log(&format!(
            "warning: make-ssl-cert could not run ({error}); the image's snakeoil key stays"
        )),
    }
    Ok(())
}

/// Our own paths kept under the appdata volume beside Ubiquiti's, each with
/// the name its folder takes there: the systemd journal.
const OWN_PERSISTENT: [(&str, &str); 1] = [("var_log_journal", "/var/log/journal")];

fn add_own_paths(persistent: &mut Vec<(String, PathBuf)>) -> Result<()> {
    for (key, path) in OWN_PERSISTENT {
        let path = Path::new(path);
        if persistent.iter().any(|(_, p)| p == path) {
            continue;
        }
        if persistent.iter().any(|(k, _)| k == key) {
            return Err(Error::new(format!(
                "mounts.json uses the folder name {key}, which this image keeps for {}",
                path.display()
            )));
        }
        persistent.push((key.to_string(), path.to_path_buf()));
    }
    Ok(())
}

/// This install's machine ID, made from its UOS_UUID in the shape systemd
/// gives a random one. journald names its folder after the machine ID and
/// each of Ubiquiti's builds has a different fixed one, so this keeps
/// one journal folder across updates.
fn machine_id(uos_uuid: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"docker-unifios machine-id\0");
    hasher.update(uos_uuid.as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    data_encoding::HEXLOWER.encode(&bytes)
}

/// Writes `text` to `path` unless it already contains it, following a symlink;
/// returns whether it wrote.
fn write_if_changed(path: &Path, text: &str) -> Result<bool> {
    match fs::read_to_string(path) {
        Ok(current) if current == text => return Ok(false),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(Error::new(format!("{}: {error}", path.display()))),
    }
    fs::write(path, text).context(|| format!("write {}", path.display()))?;
    Ok(true)
}

/// Puts the machine ID where systemd reads it, /etc/machine-id, and where
/// D-Bus reads it when the image has its own copy.
fn set_machine_id(id: &str) -> Result<()> {
    let line = format!("{id}\n");
    let etc = Path::new("/etc/machine-id");
    let mut changed = write_if_changed(etc, &line)?;
    fs::set_permissions(etc, fs::Permissions::from_mode(0o444))
        .context(|| format!("chmod {}", etc.display()))?;
    let dbus = Path::new("/var/lib/dbus/machine-id");
    match fs::symlink_metadata(dbus) {
        Ok(meta) if meta.file_type().is_symlink() => {}
        Ok(_) => changed |= write_if_changed(dbus, &line)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(Error::new(format!("{}: {error}", dbus.display()))),
    }
    if changed {
        log("set the machine ID made from this install's UOS_UUID");
    }
    Ok(())
}

/// Refuses an installer whose UniFi Network, as its own dpkg status records
/// it, no longer supports a device in `limit`, unless `allow_loss`. A 6.x
/// installer that records no Network version is refused the same way; a 5.x
/// one records none, and UniFi Network 11 needs UniFi OS Server 6.
fn check_bundled_network(
    archive: &zipread::Archive,
    build: &Build,
    limit: Option<&Limit>,
    allow_loss: bool,
) -> Result<()> {
    let Some(limit) = limit else {
        return Ok(());
    };
    let problem = match devices::bundled_network(archive)? {
        Some(network) => {
            if catalog::network_key(&network)? < catalog::version_key(&limit.below)? {
                return Ok(());
            }
            format!(
                "UniFi OS Server {} bundles UniFi Network {network}, which no longer supports {}, and that cannot be undone",
                build.version,
                limit.devices_text()
            )
        }
        None if major_of(&build.version)? < 6 => return Ok(()),
        None => format!(
            "the installer of UniFi OS Server {} records no UniFi Network version, so it cannot be checked against {}",
            build.version,
            limit.devices_text()
        ),
    };
    if allow_loss {
        log(&format!(
            "warning: {problem}; installing it because UNIFIOS_ALLOW_DEVICE_LOSS is true"
        ));
        return Ok(());
    }
    Err(Error::new(format!(
        "{problem}; name a build that keeps them, or set UNIFIOS_ALLOW_DEVICE_LOSS=true to install it anyway"
    )))
}

/// Unpacks `build` into the container's root. Its installer is checked
/// against the adopted devices `keep` describes before the previous unpack is
/// removed.
fn install(
    build: &Build,
    appdata: &Path,
    mounts: &Mounts,
    marker: Option<&Installed>,
    debian_mode: debian::Mode,
    from_5x: bool,
    keep: &Keep<'_>,
) -> Result<Installed> {
    let installers = appdata.join("cache").join("installers");
    let installer = installers.join(format!(
        "unifi-os-server-{}-{}",
        build.version, build.platform
    ));
    let sha256 = fetch::installer(build, &installer)?;
    let archive = zipread::Archive::open(&installer)?;
    check_bundled_network(&archive, build, keep.limit, keep.allow_loss)?;
    if marker.is_some()
        || Path::new("/usr/lib/version").exists()
        || Path::new("/sbin/init").exists()
    {
        log("removing the previous unpack from the container's root");
        clean_root(mounts)?;
    }
    let mounts_json = archive.read_small("mounts.json", 1 << 20)?;
    let portmap = archive.read_small("portmap.json", 1 << 20)?;
    let work = appdata.join("cache").join("unpack");
    remove_any(&work)?;
    log("checking and unpacking the image inside the installer");
    let image = oci::extract(archive.reader(archive.entry("image.tar")?)?, &work)?;
    let mut persistent = layout::persistent_paths(&mounts_json)?;
    add_own_paths(&mut persistent)?;
    let rules = Rules {
        skip: skip_list(mounts, &persistent)?,
        persistent: layout::prepare(appdata, mounts, &persistent)?,
        keep_setid: SETID_KEPT.iter().map(PathBuf::from).collect(),
    };
    let counts = unpack::apply(&image.layers, Path::new("/"), &rules)?;
    remove_any(&work)?;
    report_setid(&counts.setid_removed)?;
    apply_overlay(Path::new(OVERLAY_DIR), Path::new("/"))?;
    mask_units()?;
    if from_5x && major_of(&build.version)? >= 6 {
        let moved = move_network_data(Path::new(OLD_NETWORK_DATA), Path::new(NEW_NETWORK_DATA))?;
        if moved > 0 {
            log(&format!(
                "moved {moved} entries of UniFi Network's data from {OLD_NETWORK_DATA} to {NEW_NETWORK_DATA}, as Ubiquiti's installer does when it moves a 5.x install to 6.x"
            ));
        }
        place_trixie_updater(&archive, Path::new(TRIXIE_UPDATER))?;
    }
    if debian_mode == debian::Mode::Tested {
        let updates = debian::updates_for(&build.version, &build.platform)?;
        debian::install_tested(&updates, &appdata.join("cache").join("debian"))?;
        strip_setid_after_dpkg()?;
    }
    renew_snakeoil()?;
    fs::create_dir_all(STATE_DIR).context(|| format!("create {STATE_DIR}"))?;
    fs::write(Path::new(STATE_DIR).join("portmap.json"), &portmap)
        .context(|| "keep portmap.json".to_string())?;
    let installed = Installed {
        version: build.version.clone(),
        url: build.url.clone(),
        sha256,
        command: image.command,
    };
    let marker_bytes =
        serde_json::to_vec_pretty(&installed).context(|| "write the install marker".to_string())?;
    fs::write(Path::new(STATE_DIR).join("installed.json"), marker_bytes)
        .context(|| "write the install marker".to_string())?;
    log(&format!(
        "UniFi OS Server {} is unpacked: {} entries written, {} whiteouts applied, {} left alone",
        installed.version, counts.written, counts.whiteouts, counts.skipped
    ));
    Ok(installed)
}

/// The UniFi OS build that last started on the persistent data.
#[derive(Debug, Serialize, Deserialize, PartialEq)]
struct LastRun {
    version: String,
}

/// Where the build that last ran on the persistent data is recorded: the
/// appdata volume, or /data when that is a volume of its own and the
/// appdata folder is not.
pub(crate) fn last_run_path(appdata: &Path, mounts: &Mounts) -> PathBuf {
    if mounts.is_mount_point(appdata) {
        appdata.join("last-run.json")
    } else {
        PathBuf::from("/data/.unifios-last-run.json")
    }
}

/// The build that last started on the data, when one is recorded.
fn last_run_version(record: &Path) -> Result<Option<String>> {
    let bytes = match fs::read(record) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::new(format!("{}: {error}", record.display()))),
    };
    let last: LastRun =
        serde_json::from_slice(&bytes).context(|| format!("parse {}", record.display()))?;
    Ok(Some(last.version))
}

/// The major version of the build that last ran on the data, when one is
/// recorded.
fn last_run_major(record: &Path) -> Result<Option<u32>> {
    last_run_version(record)?
        .as_deref()
        .map(major_of)
        .transpose()
}

/// Refuses `version` when it is older than the build that last ran on the
/// data, unless `allowed`: an older UniFi OS may not read the databases a
/// newer one has migrated.
fn check_downgrade(record: &Path, version: &str, allowed: bool) -> Result<()> {
    let last: LastRun = match fs::read(record) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).context(|| format!("parse {}", record.display()))?
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(Error::new(format!("{}: {error}", record.display()))),
    };
    if catalog::version_key(version)? >= catalog::version_key(&last.version)? {
        return Ok(());
    }
    if allowed {
        log(&format!(
            "warning: installing UniFi OS Server {version} on data UniFi OS Server {} last ran on, because UNIFIOS_ALLOW_DOWNGRADE is true",
            last.version
        ));
        return Ok(());
    }
    Err(Error::new(format!(
        "UniFi OS Server {} last ran on this data and {version} is older, so its databases may not read what {} wrote; restore a backup made by {version} or earlier, or set UNIFIOS_ALLOW_DOWNGRADE=true to install it anyway",
        last.version, last.version
    )))
}

fn record_last_run(record: &Path, version: &str) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(&LastRun {
        version: version.to_string(),
    })
    .context(|| "record the build that runs".to_string())?;
    let partial = record.with_extension("json.partial");
    fs::write(&partial, bytes).context(|| format!("write {}", partial.display()))?;
    fs::rename(&partial, record).context(|| format!("write {}", record.display()))
}

/// Writes the container's inbound allow-list from the kept portmap.json,
/// unless UNIFIOS_FIREWALL is false or the network namespace is shared.
/// tcp 8443 opens when UNIFIOS_ALLOW_8443 is true.
fn guard_network() -> Result<()> {
    if !flag(FIREWALL)? {
        log("UNIFIOS_FIREWALL is false, so no firewall rules are written");
        return Ok(());
    }
    if let Some(reason) = firewall::shared_namespace()? {
        log(&format!(
            "no firewall rules are written: {reason}, so this network namespace is shared, as host networking shares the host's"
        ));
        return Ok(());
    }
    let path = Path::new(STATE_DIR).join("portmap.json");
    let portmap = fs::read(&path).context(|| format!("read {}", path.display()))?;
    let allowed = firewall::allowed(&portmap, flag(ALLOW_8443)?)?;
    firewall::prepare_replies(Path::new("/sys/class/net"))
        .and_then(|replies| firewall::apply(&allowed, &replies))
        .map_err(|error| {
            Error::new(format!(
                "{error}; UNIFIOS_FIREWALL=false starts UniFi OS without the firewall"
            ))
        })?;
    let list = |ports: &BTreeSet<u16>| {
        ports
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    log(&format!(
        "firewall: inbound tcp {} and udp {} are open; every other inbound connection is dropped",
        list(&allowed.tcp),
        list(&allowed.udp)
    ));
    Ok(())
}

/// `seconds` after the Unix epoch as YYYYMMDD-HHMMSS in UTC, by Howard
/// Hinnant's days-to-civil algorithm.
fn utc_stamp(seconds: u64) -> Result<String> {
    let days = i64::try_from(seconds / 86_400).context(|| "the date".to_string())?;
    let rest = seconds % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    Ok(format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    ))
}

/// Moves UniFi OS's data aside when a reset was requested in its UI: every
/// folder and file in appdata except the installer cache, the import folder
/// and earlier resets goes into appdata/reset-<UTC date and time>/, and the
/// root is unpacked afresh. Nothing is deleted.
fn apply_reset(appdata: &Path, mounts: &Mounts) -> Result<()> {
    let marker = appdata.join(manager::RESET_REQUESTED);
    match fs::symlink_metadata(&marker) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(Error::new(format!("{}: {error}", marker.display()))),
    }
    if !mounts.is_mount_point(appdata) {
        remove_any(&marker)?;
        log(
            "warning: a reset was requested in UniFi OS, but it keeps its data in volumes of their own; empty them by hand to reset",
        );
        return Ok(());
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context(|| "read the clock".to_string())?
        .as_secs();
    let folder = appdata.join(format!("reset-{}", utc_stamp(now)?));
    fs::create_dir(&folder).context(|| format!("create {}", folder.display()))?;
    let mut moved = 0;
    for entry in fs::read_dir(appdata).context(|| format!("list {}", appdata.display()))? {
        let entry = entry.context(|| format!("list {}", appdata.display()))?;
        let name = entry.file_name();
        let text = name.to_string_lossy();
        if text == "cache" || text == "import" || text.starts_with("reset-") {
            continue;
        }
        fs::rename(entry.path(), folder.join(&name))
            .context(|| format!("move {} aside", entry.path().display()))?;
        moved += 1;
    }
    remove_any(&marker)?;
    remove_any(&Path::new(STATE_DIR).join("installed.json"))?;
    log(&format!(
        "reset as requested in UniFi OS: moved {moved} folders and files to {}; UniFi OS starts fresh",
        folder.display()
    ));
    Ok(())
}

/// The build an update requested in UniFi OS's UI names, as the manager keeps it.
#[derive(Debug, Deserialize)]
struct Requested {
    version: String,
    url: String,
    sha256: String,
    size: u64,
}

/// Takes the build an update requested in UniFi OS's UI names when it is newer
/// than the channel's choice and neither UOS_VERSION nor UOS_INSTALLER_URL
/// names the build; drops the request once the channel has caught up.
/// Returns whether it took the requested build.
fn use_requested_build(appdata: &Path, build: &mut Build) -> Result<bool> {
    let path = appdata.join(manager::REQUESTED_BUILD);
    let requested: Requested = match fs::read(&path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).context(|| format!("parse {}", path.display()))?
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(Error::new(format!("{}: {error}", path.display()))),
    };
    let pinned = setting("UOS_INSTALLER_URL")?.is_some()
        || !matches!(
            setting("UOS_VERSION")?.as_deref(),
            None | Some("latest") | Some("live") | Some("stable")
        );
    if pinned {
        remove_any(&path)?;
        log(
            "UniFi OS's update request is dropped: UOS_VERSION or UOS_INSTALLER_URL names the build",
        );
        return Ok(false);
    }
    if catalog::version_key(&requested.version)? <= catalog::version_key(&build.version)? {
        remove_any(&path)?;
        log(&format!(
            "the update requested in UniFi OS named {}, and {} is as new; the request is done",
            requested.version, build.version
        ));
        return Ok(false);
    }
    let mut wanted = catalog::choose(
        None,
        Some(&requested.url),
        Some(&requested.sha256),
        Some(&requested.size.to_string()),
    )?;
    wanted.version = requested.version;
    if let Some(listed) = catalog::listed(&wanted.version)?
        && listed.sha256 == wanted.sha256
    {
        wanted.network = listed.network;
    }
    log(&format!(
        "installing UniFi OS Server {}, the build an update requested in UniFi OS names",
        wanted.version
    ));
    *build = wanted;
    Ok(true)
}

/// With UOS_VERSION=live, takes the newest UniFi OS Server on Ubiquiti's
/// release posts when it is newer than `build`, the catalog's newest. When
/// the posts cannot be read, `build` stays and the start logs warnings about
/// it. Returns whether it took a build from the posts.
fn look_up_live(build: &mut Build) -> Result<bool> {
    let platform = catalog::platform()?;
    let found = match live::newest(platform) {
        Ok(found) => found,
        Err(error) => {
            log(&format!(
                "warning: UOS_VERSION is live, but Ubiquiti's release posts could not be read: {error}"
            ));
            log(&format!(
                "warning: installing UniFi OS Server {}, the newest this image's catalog lists, which may be older than Ubiquiti's newest release",
                build.version
            ));
            log("warning: the next start looks the release posts up again");
            return Ok(false);
        }
    };
    if catalog::version_key(&found.version)? <= catalog::version_key(&build.version)? {
        log(&format!(
            "UOS_VERSION is live: Ubiquiti's release posts name UniFi OS Server {} as the newest, and this image's catalog lists {}",
            found.version, build.version
        ));
        return Ok(false);
    }
    log(&format!(
        "UOS_VERSION is live: Ubiquiti's release posts name UniFi OS Server {}, newer than {} in this image's catalog",
        found.version, build.version
    ));
    *build = Build {
        version: found.version,
        channel: "live".to_string(),
        platform: platform.to_string(),
        url: found.url,
        size: None,
        sha256: None,
        network: None,
    };
    Ok(true)
}

/// How the settings named the build to install.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Asked {
    /// UOS_VERSION is latest, live or stable, or unset.
    Channel,
    /// An update requested in UniFi OS's UI named the build.
    Update,
    /// UOS_VERSION is live, and Ubiquiti's release posts named a build newer
    /// than the catalog's.
    Live,
    /// UOS_VERSION names an exact version.
    Exact,
    /// UOS_INSTALLER_URL names the installer.
    Address,
}

/// How the settings named the build; `requested` when UniFi OS's update
/// chose it, `live` when Ubiquiti's release posts did.
fn asked(requested: bool, live: bool) -> Result<Asked> {
    if setting("UOS_INSTALLER_URL")?.is_some() {
        return Ok(Asked::Address);
    }
    if requested {
        return Ok(Asked::Update);
    }
    if live {
        return Ok(Asked::Live);
    }
    Ok(match setting("UOS_VERSION")?.as_deref() {
        None | Some("latest" | "live" | "stable") => Asked::Channel,
        Some(_) => Asked::Exact,
    })
}

/// What sets whether a build keeps the devices UniFi Network has adopted.
struct Keep<'a> {
    /// The first UniFi Network version without an adopted device, when one
    /// applies to this data.
    limit: Option<&'a Limit>,
    /// The build that last started on the data.
    last_run: Option<&'a str>,
    /// UOS_VERSION, whose channel the build installed in place of a newer one is taken from.
    channel: Option<&'a str>,
    /// UNIFIOS_ALLOW_DEVICE_LOSS.
    allow_loss: bool,
    appdata: &'a Path,
}

/// Whether the data already ran a UniFi Network at or past `limit`, which no
/// older build reads, so that no build can keep its devices any more.
fn past_limit(limit: &Limit, last_run: Option<&str>) -> Result<bool> {
    let Some(last) = last_run else {
        return Ok(false);
    };
    let Some(network) = catalog::network_of(last)? else {
        return Ok(false);
    };
    if catalog::network_key(&network)? < catalog::version_key(&limit.below)? {
        return Ok(false);
    }
    log(&format!(
        "UniFi Network {network} already ran on this data with UniFi OS Server {last}, and it no longer supports {}; no build can keep them now",
        limit.devices_text()
    ));
    Ok(true)
}

/// Removes the build UniFi OS's update request named, logging why.
fn drop_update_request(appdata: &Path, why: &str) -> Result<()> {
    remove_any(&appdata.join(manager::REQUESTED_BUILD))?;
    log(&format!("UniFi OS's update request is dropped: {why}"));
    Ok(())
}

/// The build to install with the adopted devices kept. `build` stays when
/// its UniFi Network supports them all, or when the catalog does not record
/// its Network, as for an installer address, which is checked after the
/// download. When the channel or UniFi OS's update chose a build that leaves
/// one behind, the newest build of the channel that keeps them is taken; an
/// exact build that leaves one behind is refused. A build UniFi OS's update
/// or Ubiquiti's release posts chose, whose Network the catalog does not
/// record, gives way to the channel's choice, the update's even under
/// UNIFIOS_ALLOW_DEVICE_LOSS. Otherwise UNIFIOS_ALLOW_DEVICE_LOSS installs
/// `build` anyway.
fn keep_devices(
    build: Build,
    channel_choice: &Build,
    asked: Asked,
    keep: &Keep<'_>,
) -> Result<Build> {
    let Some(limit) = keep.limit else {
        return Ok(build);
    };
    let below = catalog::version_key(&limit.below)?;
    let Some(network) = build.network.clone() else {
        let unknown = format!(
            "this image's catalog does not record which UniFi Network UniFi OS Server {} bundles, so it cannot be checked against {}",
            build.version,
            limit.devices_text()
        );
        if asked == Asked::Update {
            drop_update_request(keep.appdata, &unknown)?;
            return keep_devices(channel_choice.clone(), channel_choice, Asked::Channel, keep);
        }
        if asked == Asked::Live && !keep.allow_loss {
            log(&format!(
                "UOS_VERSION is live, but {unknown}; keeping to this image's catalog, and UNIFIOS_ALLOW_DEVICE_LOSS=true installs {} anyway",
                build.version
            ));
            return keep_devices(channel_choice.clone(), channel_choice, Asked::Channel, keep);
        }
        return Ok(build);
    };
    if catalog::network_key(&network)? < below {
        return Ok(build);
    }
    let problem = format!(
        "UniFi OS Server {} bundles UniFi Network {network}, which no longer supports {}",
        build.version,
        limit.devices_text()
    );
    if keep.allow_loss {
        log(&format!(
            "warning: {problem}; installing it because UNIFIOS_ALLOW_DEVICE_LOSS is true"
        ));
        return Ok(build);
    }
    let keeper = catalog::newest_keeping(keep.channel, &below, keep.last_run)?;
    match (asked, keeper) {
        (Asked::Channel | Asked::Update | Asked::Live, Some(keeper)) => {
            if asked == Asked::Update {
                drop_update_request(keep.appdata, &problem)?;
            }
            log(&format!(
                "staying at UniFi OS Server {}, the newest whose UniFi Network still supports them: {problem}; UNIFIOS_ALLOW_DEVICE_LOSS=true installs {} anyway",
                keeper.version, build.version
            ));
            Ok(keeper)
        }
        (_, Some(keeper)) => Err(Error::new(format!(
            "{problem}, and that cannot be undone; set UOS_VERSION to {}, the newest that keeps them, or UNIFIOS_ALLOW_DEVICE_LOSS=true to install it anyway",
            keeper.version
        ))),
        (_, None) => Err(Error::new(format!(
            "{problem}, and that cannot be undone, and no build this image knows keeps them; set UNIFIOS_ALLOW_DEVICE_LOSS=true to install it anyway"
        ))),
    }
}

/// The warning for a build whose UniFi Network no longer supports a gateway
/// the record lists as seen but not adopted, naming the newest build that
/// still supports it. Such a build is installed all the same.
fn seen_warning(build: &Build, keep: &Keep<'_>, record: Option<&Record>) -> Result<Option<String>> {
    let (Some(record), Some(network)) = (record, build.network.as_deref()) else {
        return Ok(None);
    };
    let seen = devices::Adopted::Known {
        models: record.seen.difference(&record.adopted).cloned().collect(),
        from: "the device record".to_string(),
    };
    let Some(limit) = devices::limit(&seen)? else {
        return Ok(None);
    };
    let below = catalog::version_key(&limit.below)?;
    if catalog::network_key(network)? < below {
        return Ok(None);
    }
    let keeper = match catalog::newest_keeping(keep.channel, &below, keep.last_run)? {
        Some(keeper) => format!("UOS_VERSION={} keeps it supported", keeper.version),
        None => "no build this image knows keeps it supported".to_string(),
    };
    Ok(Some(format!(
        "warning: UniFi OS Server {} bundles UniFi Network {network}, which no longer supports the {} UniFi Network sees but has not adopted; {keeper}",
        build.version,
        limit.devices.join(", ")
    )))
}

/// The appdata folder, the image's volume.
pub const APPDATA: &str = "/unifios";

const MANAGER_UNIT: &str = "/etc/systemd/system/unifios-manager.service";
const MANAGER_WANTS: &str = "/etc/systemd/system/multi-user.target.wants/unifios-manager.service";

/// Installs and enables the UOS Server Manager's systemd service, or removes
/// it when UNIFIOS_MANAGER is false. The service is ordered after UniFi
/// Network's database, so its stop, which reads Network's adopted devices once
/// more, runs while the database still does.
fn install_manager() -> Result<()> {
    if !flag(MANAGER)? {
        remove_any(Path::new(MANAGER_WANTS))?;
        remove_any(Path::new(MANAGER_UNIT))?;
        log("UNIFIOS_MANAGER is false, so the UOS Server Manager does not run");
        return Ok(());
    }
    let mut environment = String::new();
    let settings = [
        ("UOS_VERSION", setting("UOS_VERSION")?),
        ("UOS_INSTALLER_URL", setting("UOS_INSTALLER_URL")?),
        ("UNIFIOS_IMPORT_FILE", setting("UNIFIOS_IMPORT_FILE")?),
    ];
    for (name, value) in settings {
        let Some(value) = value else {
            continue;
        };
        if value.contains(['"', '\\', '\n', '%', '$']) {
            return Err(Error::new(format!(
                "{name} {value:?} has a character a systemd unit cannot store as written"
            )));
        }
        environment.push_str(&format!("Environment=\"{name}={value}\"\n"));
    }
    let unit = format!(
        "[Unit]\nDescription=UOS Server Manager for docker-unifios\nAfter=unifi-core.service nginx.service unifi-mongodb.service\n\n\
         [Service]\n{environment}ExecStart={OWN_DIR}/unifios manager\nExecStop={OWN_DIR}/unifios record-devices\n\
         Restart=always\nRestartSec=5\n\n[Install]\nWantedBy=multi-user.target\n"
    );
    fs::write(MANAGER_UNIT, unit).context(|| format!("write {MANAGER_UNIT}"))?;
    let wants = Path::new(MANAGER_WANTS);
    if let Some(parent) = wants.parent() {
        fs::create_dir_all(parent).context(|| format!("create {}", parent.display()))?;
    }
    remove_any(wants)?;
    symlink(MANAGER_UNIT, wants).context(|| format!("enable {MANAGER_UNIT}"))
}

/// Installs the drop-in that runs `unifios network-auto-update` as root,
/// its failure ignored, before each start of UniFi Core; removes it when
/// UNIFIOS_ALLOW_DEVICE_LOSS is true.
fn install_auto_update_check() -> Result<()> {
    let drop_in = Path::new(autoupdate::DROP_IN);
    if flag(ALLOW_DEVICE_LOSS)? {
        return remove_any(drop_in);
    }
    if let Some(parent) = drop_in.parent() {
        fs::create_dir_all(parent).context(|| format!("create {}", parent.display()))?;
    }
    fs::write(drop_in, auto_update_drop_in()).context(|| format!("write {}", autoupdate::DROP_IN))
}

fn auto_update_drop_in() -> String {
    format!("[Service]\nExecStartPre=-+{OWN_DIR}/unifios network-auto-update\n")
}

const RELAY_UNIT: &str = "/etc/systemd/system/unifios-discovery-relay.service";
const RELAY_WANTS: &str =
    "/etc/systemd/system/multi-user.target.wants/unifios-discovery-relay.service";

/// Installs and enables the device discovery relay's systemd service.
fn install_relay() -> Result<()> {
    let unit = format!(
        "[Unit]\nDescription=Device discovery relay for docker-unifios\n\n\
         [Service]\nExecStart={OWN_DIR}/unifios relay\nRestart=always\nRestartSec=5\n\n\
         [Install]\nWantedBy=multi-user.target\n"
    );
    fs::write(RELAY_UNIT, unit).context(|| format!("write {RELAY_UNIT}"))?;
    let wants = Path::new(RELAY_WANTS);
    if let Some(parent) = wants.parent() {
        fs::create_dir_all(parent).context(|| format!("create {}", parent.display()))?;
    }
    remove_any(wants)?;
    symlink(RELAY_UNIT, wants).context(|| format!("enable {RELAY_UNIT}"))
}

const TASKS_DROP_IN: &str = "/etc/systemd/system.conf.d/99-unifios-tasks.conf";
const CORE_DROP_IN: &str = "/etc/systemd/system.conf.d/99-unifios-core.conf";

/// Lifts systemd's default task limit for every service, leaving the
/// container's pids limit as the only one. systemd's default is 15% of that
/// limit, 307 under podman's 2048, where UniFi Core already runs 264 threads
/// and its support-file worker cannot start its thread pool of 256.
fn install_task_limit() -> Result<()> {
    let drop_in = Path::new(TASKS_DROP_IN);
    if let Some(parent) = drop_in.parent() {
        fs::create_dir_all(parent).context(|| format!("create {}", parent.display()))?;
    }
    fs::write(drop_in, "[Manager]\nDefaultTasksMax=infinity\n")
        .context(|| format!("write {TASKS_DROP_IN}"))
}

/// Keeps every service's core limit at 0, so no service writes a core dump.
/// systemd as PID 1 sets RLIMIT_CORE to infinity at start, which `--ulimit
/// core=-1` lets it do in a container, and its services inherit that limit
/// unless DefaultLimitCORE says otherwise.
fn install_core_limit() -> Result<()> {
    let drop_in = Path::new(CORE_DROP_IN);
    if let Some(parent) = drop_in.parent() {
        fs::create_dir_all(parent).context(|| format!("create {}", parent.display()))?;
    }
    fs::write(drop_in, "[Manager]\nDefaultLimitCORE=0\n")
        .context(|| format!("write {CORE_DROP_IN}"))
}

fn major_of(version: &str) -> Result<u32> {
    let major = version
        .split('.')
        .next()
        .ok_or_else(|| Error::new(format!("version {version} has no major number")))?;
    major
        .parse()
        .context(|| format!("the major number of version {version}"))
}

pub fn run() -> Result<Infallible> {
    crate::set_colored(colored()?);
    crate::banner();
    check_settings()?;
    let debian_mode = debian::mode(setting("UNIFIOS_DEBIAN_UPDATES")?.as_deref())?;
    let mut build = catalog::choose(
        setting("UOS_VERSION")?.as_deref(),
        setting("UOS_INSTALLER_URL")?.as_deref(),
        setting("UOS_INSTALLER_SHA256")?.as_deref(),
        setting("UOS_INSTALLER_SIZE")?.as_deref(),
    )?;
    if build.version == "given by address" {
        build.version = version_in_url(&build.url).ok_or_else(|| {
            Error::new("the installer's file name has no version in it; give an exact UOS_VERSION beside UOS_INSTALLER_URL")
        })?;
    }
    if build.channel == "given by address"
        && let Some(reason) = catalog::below_floor(&build.version)?
    {
        log(&format!(
            "warning: {reason}; installing it because UOS_INSTALLER_URL names it"
        ));
    }

    let appdata = PathBuf::from(APPDATA);
    check_appdata_mode(&appdata)?;
    check_network_interface(Path::new(VIRTUAL_NET))?;

    let mounts = Mounts::read()?;
    let mode = system::prepare_cgroups(&mounts)?;
    log(&format!(
        "cgroup tree ready in the {mode:?} namespace; SYS_ADMIN is dropped"
    ));

    apply_reset(&appdata, &mounts)?;
    let channel_choice = build.clone();
    let live = setting("UOS_VERSION")?.as_deref() == Some("live") && look_up_live(&mut build)?;
    let requested = use_requested_build(&appdata, &mut build)?;

    let last_run = last_run_path(&appdata, &mounts);
    let last_version = last_run_version(&last_run)?;
    let import = devices::import_file(setting("UNIFIOS_IMPORT_FILE")?.as_deref(), &appdata)?;
    let adopted = devices::adopted_at_start(
        &appdata,
        &mounts,
        import.as_deref(),
        &Path::new(STATE_DIR).join("backup.zip"),
    )?;
    let limit = devices::limit(&adopted)?;
    match (&adopted, &limit) {
        (devices::Adopted::Unknown { why }, _) => {
            let models: Vec<&str> = devices::DROPPED.iter().map(|(model, _)| *model).collect();
            log(&format!(
                "warning: UniFi Network's adopted devices are not known: {why}; until the UOS Server Manager has read them, a build whose UniFi Network drops {} is skipped or refused",
                models.join(", ")
            ));
        }
        (devices::Adopted::Known { from, .. }, Some(found)) => log(&format!(
            "{from} lists {}, which UniFi Network {} and later no longer support",
            found.devices_text(),
            found.below
        )),
        (devices::Adopted::Known { .. } | devices::Adopted::Nothing, _) => {}
    }
    let past = match &limit {
        Some(found) => past_limit(found, last_version.as_deref())?,
        None => false,
    };
    let channel = setting("UOS_VERSION")?;
    let keep = Keep {
        limit: if past { None } else { limit.as_ref() },
        last_run: last_version.as_deref(),
        channel: channel.as_deref(),
        allow_loss: flag(ALLOW_DEVICE_LOSS)?,
        appdata: &appdata,
    };
    let build = keep_devices(build, &channel_choice, asked(requested, live)?, &keep)?;
    let record = devices::read_record(&devices::record_path(&appdata, &mounts))?;
    if let Some(warning) = seen_warning(&build, &keep, record.as_ref())? {
        log(&warning);
    }
    check_downgrade(&last_run, &build.version, flag(ALLOW_DOWNGRADE)?)?;
    let from_5x = last_run_major(&last_run)?.is_some_and(|major| major < 6);

    let marker = read_marker()?;
    let installed = match marker {
        Some(m) if is_installed(&m, &build) => {
            log(&format!(
                "UniFi OS Server {} is already unpacked",
                m.version
            ));
            m
        }
        other => install(
            &build,
            &appdata,
            &mounts,
            other.as_ref(),
            debian_mode,
            from_5x,
            &keep,
        )?,
    };
    if debian_mode == debian::Mode::Latest {
        debian::install_latest()?;
        strip_setid_after_dpkg()?;
    }

    if let Some(address) = setting("UOS_SYSTEM_IP")? {
        set_system_ip(major_of(&installed.version)?, &address)?;
        log(&format!(
            "UniFi Network will tell devices to inform at {address}"
        ));
    }

    let uuid = uos_uuid()?;
    set_machine_id(&machine_id(&uuid))?;
    guard_network()?;
    record_settings()?;
    install_manager()?;
    install_auto_update_check()?;
    install_relay()?;
    install_task_limit()?;
    install_core_limit()?;
    record_last_run(&last_run, &installed.version)?;

    let platform = catalog::platform()?;
    let (program, args) = installed
        .command
        .split_first()
        .ok_or_else(|| Error::new("the install marker names no command"))?;
    let mut env: BTreeMap<OsString, OsString> = std::env::vars_os().collect();
    for (name, value) in [
        ("container", "podman".to_string()),
        ("APP_MODEL", "UOSSERVER".to_string()),
        ("PRODUCT_NAME", "UniFi OS Server".to_string()),
        ("FIRMWARE_PLATFORM", platform.to_string()),
        (
            "APP_VERSION",
            app_version(&installed.version, Path::new(program))?,
        ),
        ("UOS_UUID", uuid),
    ] {
        env.insert(name.into(), value.into());
    }
    log(&format!(
        "starting UniFi OS Server {} with {}",
        installed.version,
        installed.command.join(" ")
    ));
    let error = Command::new(program)
        .args(args)
        .env_clear()
        .envs(&env)
        .exec();
    Err(Error::new(format!("start {program}: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_the_settings_read_and_only_the_names_of_other_variables() {
        let environment = [
            ("UOS_VERSION", " 6.0.24 "),
            ("UNIFIOS_FIREWALL", "  "),
            ("NO_COLOR", "1"),
            ("UNIFIOS_FIREWAL", "false"),
            ("UOS_SOMETHING_ELSE", "not recorded"),
            ("PATH", "/usr/bin"),
        ]
        .map(|(name, value)| (OsString::from(name), OsString::from(value)));
        assert_eq!(
            settings(environment),
            Settings {
                read: BTreeMap::from([
                    ("NO_COLOR".to_string(), "1".to_string()),
                    ("UOS_VERSION".to_string(), "6.0.24".to_string()),
                ]),
                other: BTreeSet::from([
                    "UNIFIOS_FIREWAL".to_string(),
                    "UOS_SOMETHING_ELSE".to_string(),
                ]),
            }
        );
    }

    #[test]
    fn the_environment_variables_page_lists_every_variable_the_start_reads() {
        let page = include_str!("../wiki/content/docs/reference/environment-variables.md");
        let listed: BTreeSet<&str> = page
            .lines()
            .filter_map(|line| line.strip_prefix("| `"))
            .filter_map(|rest| rest.split_once('`'))
            .map(|(name, _)| name)
            .collect();
        let read: BTreeSet<&str> = VARIABLES.into_iter().collect();
        assert_eq!(listed, read);
    }

    #[test]
    fn reads_the_version_in_an_installer_name() {
        let url = "https://fw-download.ubnt.com/data/unifi-os-server/37c2-linux-x64-6.0.21-f1a1e11d-30fa-4687-94b1-07229690ad6a.21-x64";
        assert_eq!(version_in_url(url).as_deref(), Some("6.0.21"));
        assert_eq!(version_in_url("https://fw-download.ubnt.com/data/x"), None);
    }

    #[test]
    fn makes_a_stable_machine_id_shaped_like_systemds() {
        let uuid = "0f5b0c4e-3a4b-5c6d-8e9f-0123456789ab";
        let id = machine_id(uuid);
        assert_eq!(id.len(), 32);
        assert!(
            id.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        assert_eq!(id.as_bytes()[12], b'4');
        assert!(matches!(id.as_bytes()[16], b'8' | b'9' | b'a' | b'b'));
        assert_eq!(machine_id(uuid), id);
        assert_ne!(machine_id("1f5b0c4e-3a4b-5c6d-8e9f-0123456789ab"), id);
    }

    #[test]
    fn adds_the_journal_beside_ubiquitis_paths_once() {
        let mut paths = vec![("data".to_string(), PathBuf::from("/data"))];
        add_own_paths(&mut paths).unwrap();
        assert_eq!(
            paths.last(),
            Some(&(
                "var_log_journal".to_string(),
                PathBuf::from("/var/log/journal")
            ))
        );
        add_own_paths(&mut paths).unwrap();
        assert_eq!(paths.len(), 2);
        let mut taken = vec![("var_log_journal".to_string(), PathBuf::from("/elsewhere"))];
        assert!(add_own_paths(&mut taken).is_err());
    }

    #[test]
    fn refuses_an_older_build_on_newer_data_unless_allowed() {
        let dir = crate::scratch::folder("last-run");
        let record = dir.join("last-run.json");
        check_downgrade(&record, "5.1.42", false).unwrap();
        record_last_run(&record, "6.0.24").unwrap();
        assert!(check_downgrade(&record, "5.1.42", false).is_err());
        check_downgrade(&record, "5.1.42", true).unwrap();
        check_downgrade(&record, "6.0.24", false).unwrap();
        check_downgrade(&record, "6.1.3", false).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refuses_an_appdata_folder_other_users_cannot_pass_through() {
        let dir = crate::scratch::folder("appdata-mode");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let refused = check_appdata_mode(&dir).unwrap_err().to_string();
        assert!(refused.contains("is mode 0700"), "{refused}");
        assert!(refused.contains("chmod 711"), "{refused}");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o711)).unwrap();
        check_appdata_mode(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        check_appdata_mode(&dir).unwrap();
        check_appdata_mode(&dir.join("missing")).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refuses_a_namespace_without_a_virtual_eth0_or_tap0() {
        let net = crate::scratch::folder("virtual-net");
        fs::create_dir(net.join("lo")).unwrap();
        let refused = check_network_interface(&net).unwrap_err().to_string();
        assert!(
            refused.contains("no virtual network interface named eth0"),
            "{refused}"
        );
        fs::create_dir(net.join("tap0")).unwrap();
        check_network_interface(&net).unwrap();
        fs::remove_dir(net.join("tap0")).unwrap();
        fs::create_dir(net.join("eth0")).unwrap();
        check_network_interface(&net).unwrap();
        assert!(check_network_interface(&net.join("missing")).is_err());
        fs::remove_dir_all(&net).unwrap();
    }

    #[test]
    fn moves_network_data_only_into_an_empty_folder() {
        let dir = crate::scratch::folder("network-data");
        let (old, new) = (dir.join("var_lib_unifi"), dir.join("data/unifi/data"));
        assert_eq!(move_network_data(&old, &new).unwrap(), 0);
        fs::create_dir_all(old.join("db")).unwrap();
        fs::write(old.join("system.properties"), "a=b\n").unwrap();
        assert_eq!(move_network_data(&old, &new).unwrap(), 2);
        assert!(new.join("db").is_dir());
        assert_eq!(
            fs::read_to_string(new.join("system.properties")).unwrap(),
            "a=b\n"
        );
        assert_eq!(fs::read_dir(&old).unwrap().count(), 0);
        fs::write(old.join("late"), "x").unwrap();
        assert_eq!(move_network_data(&old, &new).unwrap(), 0);
        assert!(old.join("late").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn gives_app_version_in_the_form_each_entrypoint_expects() {
        let dir = crate::scratch::folder("entrypoints");
        let six = dir.join("six.sh");
        fs::write(&six, "echo \"$APP_MODEL.0000000.v$APP_VERSION.0000000\"\n").unwrap();
        let five = dir.join("five.sh");
        fs::write(&five, "echo \"$APP_MODEL.0000000.$APP_VERSION.0000000\"\n").unwrap();
        assert_eq!(app_version("6.0.24", &six).unwrap(), "6.0.24");
        assert_eq!(app_version("5.1.42", &five).unwrap(), "v5.1.42");
        assert_eq!(
            app_version("5.1.42", &dir.join("none.sh")).unwrap(),
            "v5.1.42"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_the_last_builds_major_version() {
        let dir = crate::scratch::folder("last-major");
        let record = dir.join("last-run.json");
        assert_eq!(last_run_major(&record).unwrap(), None);
        record_last_run(&record, "5.1.42").unwrap();
        assert_eq!(last_run_major(&record).unwrap(), Some(5));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writes_utc_stamps() {
        assert_eq!(utc_stamp(0).unwrap(), "19700101-000000");
        assert_eq!(utc_stamp(1_733_469_600).unwrap(), "20241206-072000");
        assert_eq!(utc_stamp(951_782_400).unwrap(), "20000229-000000");
    }

    #[test]
    fn reads_true_or_false_in_any_case() {
        assert!(parse_flag("X", Some("True"), false).unwrap());
        assert!(!parse_flag("X", Some("FALSE"), true).unwrap());
        assert!(parse_flag("X", None, true).unwrap());
        assert!(!parse_flag("X", None, false).unwrap());
        assert!(parse_flag("X", Some("yes"), false).is_err());
    }

    #[test]
    fn takes_a_host_name_or_an_address_as_the_system_ip() {
        check_host("192.168.1.10").unwrap();
        check_host("unifi.example.lan").unwrap();
        check_host("fd00::10").unwrap();
        assert!(check_host("10.0.0.1;reboot").is_err());
        assert!(check_host("10.0.0.1 10.0.0.2").is_err());
    }

    #[test]
    fn takes_only_a_version_5_uuid() {
        check_uuid("0f5b0c4e-3a4b-5c6d-8e9f-0123456789ab").unwrap();
        check_uuid("0F5B0C4E-3A4B-5C6D-8E9F-0123456789AB").unwrap();
        assert!(check_uuid("0f5b0c4e-3a4b-4c6d-8e9f-0123456789ab").is_err());
        assert!(check_uuid("0f5b0c4e-3a4b-5c6d-8e9f-0123456789a").is_err());
        assert!(check_uuid("0f5b0c4e+3a4b-5c6d-8e9f-0123456789ab").is_err());
        assert!(check_uuid("0f5b0c4e-3a4b-5c6d-8e9f-0123456789ag").is_err());
    }

    #[test]
    fn reads_major_versions() {
        assert_eq!(major_of("6.0.21").unwrap(), 6);
        assert!(major_of("v6.0.21").is_err());
    }

    #[test]
    fn matches_a_build_by_hash_or_by_address() {
        let marker = Installed {
            version: "6.0.21".into(),
            url: "u".into(),
            sha256: "h".into(),
            command: vec![],
        };
        let mut build = Build {
            version: "6.0.21".into(),
            channel: "release".into(),
            platform: "linux-x64".into(),
            url: "u".into(),
            size: None,
            sha256: Some("h".into()),
            network: None,
        };
        assert!(is_installed(&marker, &build));
        build.sha256 = Some("other".into());
        assert!(!is_installed(&marker, &build));
        build.sha256 = None;
        assert!(is_installed(&marker, &build));
    }

    fn usg_limit() -> Limit {
        let adopted = devices::Adopted::Known {
            models: ["UGW3".to_string(), "US8P60".to_string()].into(),
            from: "test".to_string(),
        };
        devices::limit(&adopted).unwrap().unwrap()
    }

    /// A build like 6.0.27 whose UniFi Network drops the USG.
    fn network_11_build() -> Build {
        let mut build = catalog::choose(Some("6.0.27"), None, None, None).unwrap();
        build.version = "9.9.9".to_string();
        build.network = Some("11.0.5-1-1".to_string());
        build
    }

    #[test]
    fn skips_a_channel_build_that_would_drop_an_adopted_device() {
        let appdata = crate::scratch::folder("keep-devices");
        let limit = usg_limit();
        let keep = Keep {
            limit: Some(&limit),
            last_run: None,
            channel: None,
            allow_loss: false,
            appdata: &appdata,
        };
        let newer = network_11_build();
        let held = keep_devices(newer.clone(), &newer, Asked::Channel, &keep).unwrap();
        assert_ne!(held.version, "9.9.9");
        let held_network = catalog::network_key(held.network.as_deref().unwrap()).unwrap();
        assert!(held_network < catalog::version_key(&limit.below).unwrap());

        let refused = keep_devices(newer.clone(), &newer, Asked::Exact, &keep).unwrap_err();
        assert!(refused.to_string().contains("UGW3"));
        assert!(
            refused
                .to_string()
                .contains("UNIFIOS_ALLOW_DEVICE_LOSS=true")
        );

        let kept = catalog::choose(Some("6.0.27"), None, None, None).unwrap();
        let same = keep_devices(kept.clone(), &kept, Asked::Exact, &keep).unwrap();
        assert_eq!(same.version, "6.0.27");

        let allowed = Keep {
            allow_loss: true,
            ..keep
        };
        let installed = keep_devices(newer.clone(), &newer, Asked::Exact, &allowed).unwrap();
        assert_eq!(installed.version, "9.9.9");

        let nothing = Keep {
            limit: None,
            allow_loss: false,
            ..allowed
        };
        let free = keep_devices(newer.clone(), &newer, Asked::Channel, &nothing).unwrap();
        assert_eq!(free.version, "9.9.9");
        fs::remove_dir_all(&appdata).unwrap();
    }

    #[test]
    fn warns_of_a_build_that_drops_a_gateway_network_only_sees() {
        let keep = Keep {
            limit: None,
            last_run: None,
            channel: None,
            allow_loss: false,
            appdata: Path::new("/nonexistent"),
        };
        let seen = Record {
            adopted: ["US8P60".to_string()].into(),
            seen: ["UGW3".to_string(), "US8P60".to_string()].into(),
        };
        let newer = network_11_build();
        let warning = seen_warning(&newer, &keep, Some(&seen)).unwrap().unwrap();
        let below = catalog::version_key("11.0.0").unwrap();
        let keeper = catalog::newest_keeping(None, &below, None)
            .unwrap()
            .unwrap();
        assert!(warning.contains("the UGW3 UniFi Network sees but has not adopted"));
        assert!(warning.ends_with(&format!(
            "UOS_VERSION={} keeps it supported",
            keeper.version
        )));
        let adopted = Record {
            adopted: ["UGW3".to_string()].into(),
            seen: ["UGW3".to_string()].into(),
        };
        assert_eq!(seen_warning(&newer, &keep, Some(&adopted)).unwrap(), None);
        let kept = catalog::choose(Some("6.0.27"), None, None, None).unwrap();
        assert_eq!(seen_warning(&kept, &keep, Some(&seen)).unwrap(), None);
        assert_eq!(seen_warning(&newer, &keep, None).unwrap(), None);
    }

    #[test]
    fn runs_the_auto_update_check_as_root_before_unifi_core() {
        assert_eq!(
            auto_update_drop_in(),
            "[Service]\nExecStartPre=-+/.unifios/unifios network-auto-update\n"
        );
    }

    #[test]
    fn drops_an_update_request_that_would_drop_an_adopted_device() {
        let appdata = crate::scratch::folder("keep-update");
        let request = appdata.join(manager::REQUESTED_BUILD);
        fs::write(&request, "{}").unwrap();
        let limit = usg_limit();
        let keep = Keep {
            limit: Some(&limit),
            last_run: None,
            channel: None,
            allow_loss: false,
            appdata: &appdata,
        };
        let channel_choice = catalog::choose(Some("6.0.27"), None, None, None).unwrap();
        let held = keep_devices(network_11_build(), &channel_choice, Asked::Update, &keep).unwrap();
        assert_ne!(held.version, "9.9.9");
        assert!(!request.exists());

        fs::write(&request, "{}").unwrap();
        let mut unlisted = network_11_build();
        unlisted.network = None;
        let fallback = keep_devices(unlisted, &channel_choice, Asked::Update, &keep).unwrap();
        assert_eq!(fallback.version, "6.0.27");
        assert!(!request.exists());
        fs::remove_dir_all(&appdata).unwrap();
    }

    #[test]
    fn keeps_to_the_catalog_when_a_live_build_cannot_be_checked_against_an_adopted_device() {
        let appdata = crate::scratch::folder("keep-live");
        let limit = usg_limit();
        let keep = Keep {
            limit: Some(&limit),
            last_run: None,
            channel: Some("live"),
            allow_loss: false,
            appdata: &appdata,
        };
        let channel_choice = catalog::choose(Some("live"), None, None, None).unwrap();
        let mut live = network_11_build();
        live.network = None;
        let kept = keep_devices(live.clone(), &channel_choice, Asked::Live, &keep).unwrap();
        assert_eq!(kept.version, channel_choice.version);
        let allowed = Keep {
            allow_loss: true,
            ..keep
        };
        let taken = keep_devices(live.clone(), &channel_choice, Asked::Live, &allowed).unwrap();
        assert_eq!(taken.version, live.version);
        let free = Keep {
            limit: None,
            ..keep
        };
        let taken = keep_devices(live.clone(), &channel_choice, Asked::Live, &free).unwrap();
        assert_eq!(taken.version, live.version);
    }

    #[test]
    fn refuses_an_installer_whose_network_drops_an_adopted_device() {
        let dir = crate::scratch::folder("bundled-network");
        let path = dir.join("installer");
        let status = b"Package: unifi\nVersion: 11.0.5-1-1\n";
        fs::write(
            &path,
            crate::zipread::tests::stored_zip(b"program", "x.dpkg.status", status),
        )
        .unwrap();
        let archive = zipread::Archive::open(&path).unwrap();
        let limit = usg_limit();
        let build = network_11_build();
        assert!(check_bundled_network(&archive, &build, Some(&limit), false).is_err());
        assert!(check_bundled_network(&archive, &build, Some(&limit), true).is_ok());
        assert!(check_bundled_network(&archive, &build, None, false).is_ok());

        let silent = dir.join("silent-installer");
        fs::write(
            &silent,
            crate::zipread::tests::stored_zip(b"", "mounts.json", b"{}"),
        )
        .unwrap();
        let silent = zipread::Archive::open(&silent).unwrap();
        assert!(check_bundled_network(&silent, &build, Some(&limit), false).is_err());
        let mut old = build.clone();
        old.version = "5.1.42".to_string();
        assert!(check_bundled_network(&silent, &old, Some(&limit), false).is_ok());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn moves_the_data_aside_for_a_reset_and_keeps_the_cache_imports_and_earlier_resets() {
        let appdata = crate::scratch::folder("reset");
        let mountinfo = format!("1 0 0:1 / {} rw - ext4 /dev/sda1 rw\n", appdata.display());
        let mounts = Mounts::parse(&mountinfo).unwrap();
        for folder in [
            "data",
            "persistent",
            "cache",
            "import",
            "reset-19700101-000000",
        ] {
            fs::create_dir_all(appdata.join(folder)).unwrap();
        }
        fs::write(appdata.join("last-run.json"), "{}").unwrap();
        let names = |dir: &Path| {
            let mut names: Vec<String> = fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        apply_reset(&appdata, &mounts).unwrap();
        assert_eq!(names(&appdata).len(), 6);

        fs::write(
            appdata.join(manager::RESET_REQUESTED),
            "{\"requested\":true}",
        )
        .unwrap();
        apply_reset(&appdata, &mounts).unwrap();
        let left = names(&appdata);
        assert_eq!(left.len(), 4);
        assert_eq!(left[..3], ["cache", "import", "reset-19700101-000000"]);
        assert_eq!(
            names(&appdata.join(&left[3])),
            ["data", "last-run.json", "persistent"]
        );
    }

    #[test]
    fn takes_an_update_request_newer_than_the_channel_and_drops_one_it_has_caught_up_with() {
        let appdata = crate::scratch::folder("take-update");
        let request = appdata.join(manager::REQUESTED_BUILD);
        let ask = |build: &Build| {
            serde_json::to_vec(&serde_json::json!({
                "version": build.version,
                "url": build.url,
                "sha256": build.sha256,
                "size": build.size,
            }))
            .unwrap()
        };
        let newer = catalog::listed("6.0.27").unwrap().unwrap();
        let mut older = newer.clone();
        older.version = "6.0.1".to_string();

        fs::write(&request, ask(&newer)).unwrap();
        let mut build = older.clone();
        assert!(use_requested_build(&appdata, &mut build).unwrap());
        assert_eq!(build.version, "6.0.27");
        assert_eq!(build.sha256, newer.sha256);
        assert_eq!(build.network, newer.network);
        assert!(request.exists());

        fs::write(&request, ask(&older)).unwrap();
        let mut build = newer.clone();
        assert!(!use_requested_build(&appdata, &mut build).unwrap());
        assert_eq!(build.version, "6.0.27");
        assert!(!request.exists());
    }

    #[test]
    fn colors_always_unless_told_otherwise() {
        assert!(color_mode(None, false).unwrap());
        assert!(color_mode(Some("ALWAYS"), false).unwrap());
        assert!(color_mode(Some("auto"), true).unwrap());
        assert!(!color_mode(Some("auto"), false).unwrap());
        assert!(!color_mode(Some("never"), true).unwrap());
        assert!(color_mode(Some("sometimes"), true).is_err());
    }

    #[test]
    fn reads_the_build_that_last_ran() {
        let dir = crate::scratch::folder("last-version");
        let record = dir.join("last-run.json");
        assert_eq!(last_run_version(&record).unwrap(), None);
        record_last_run(&record, "6.0.24").unwrap();
        assert_eq!(
            last_run_version(&record).unwrap().as_deref(),
            Some("6.0.24")
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
