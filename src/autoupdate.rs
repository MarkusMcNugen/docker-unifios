//! UniFi OS's Auto Update for UniFi Network, as UniFi Core stores it in its
//! config folder: firmware.yaml's autoUpdate, whose includeApplications puts
//! every application on the firmware's schedule, and apps.userPrefs.yaml's
//! updateSchedules, the schedules applications have of their own. Unless
//! UNIFIOS_ALLOW_DEVICE_LOSS is true, a drop-in runs `unifios
//! network-auto-update` before each start of UniFi Core. While the device
//! record lists a gateway that a later UniFi Network drops, it writes what
//! UniFi OS's Updates page writes to turn Network's Auto Update off:
//! applications leave the firmware's schedule, every other application in
//! runnables.yaml takes that schedule as its own, and Network has none. The
//! UOS Server Manager restarts UniFi Core when it finds Auto Update on.

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::ffi::CStr;
use std::fs;
use std::io;
use std::mem::MaybeUninit;
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};
use std::path::Path;
use std::process::Command;

use rustix::fs::inotify;
use serde_json::Value;

use crate::devices::{self, Adopted, Limit, Record};
use crate::error::{Context, Error, Result};
use crate::log;
use crate::manager;
use crate::system::Mounts;

/// UniFi Core's config folder.
pub const CONFIG: &str = "/data/unifi-core/config";
const FIRMWARE: &str = "firmware.yaml";
const PREFS: &str = "apps.userPrefs.yaml";
const RUNNABLES: &str = "runnables.yaml";
const NETWORK: &str = "network";

/// The drop-in that runs `unifios network-auto-update` before each start of
/// UniFi Core.
pub const DROP_IN: &str = "/etc/systemd/system/unifi-core.service.d/99-unifios-auto-update.conf";

/// The install states of an application while it downloads, installs,
/// updates, starts, stops or restores.
const BUSY: [&str; 13] = [
    "downloading",
    "installPending",
    "installing",
    "restoring",
    "rollbackPending",
    "startPending",
    "starting",
    "stopPending",
    "stopping",
    "uninstallPending",
    "uninstalling",
    "updatePending",
    "updating",
];

/// One entry of a block mapping in the layout js-yaml writes: `key: value`
/// on line `line`, then the more-indented lines below it, up to `end`.
struct Entry<'a> {
    key: &'a str,
    value: &'a str,
    line: usize,
    end: usize,
}

/// Whether `key` is one js-yaml writes without quotes.
fn plain(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// The entries indented by `indent` spaces in `lines[from..to]`. Blank and
/// more-indented lines belong to the entry above them; any other line is
/// refused.
fn entries<'a>(lines: &[&'a str], from: usize, to: usize, indent: usize) -> Result<Vec<Entry<'a>>> {
    let mut found: Vec<Entry<'a>> = Vec::new();
    for (at, &text) in lines.iter().enumerate().take(to).skip(from) {
        let depth = text.len() - text.trim_start_matches(' ').len();
        if text.trim().is_empty() || depth > indent {
            let last = found
                .last_mut()
                .ok_or_else(|| Error::new(format!("line {} is indented below no key", at + 1)))?;
            last.end = at + 1;
            continue;
        }
        let pair = if depth == indent {
            text[indent..].split_once(':')
        } else {
            None
        };
        match pair {
            Some((key, value)) if plain(key) && (value.is_empty() || value.starts_with(' ')) => {
                found.push(Entry {
                    key,
                    value: value.trim(),
                    line: at,
                    end: at + 1,
                });
            }
            Some(_) | None => {
                return Err(Error::new(format!(
                    "line {} is not a key indented by {indent} spaces",
                    at + 1
                )));
            }
        }
    }
    Ok(found)
}

/// What firmware.yaml's autoUpdate sets: the line of includeApplications
/// when it is true, and the lines of the firmware's schedule.
struct Firmware {
    included_at: Option<usize>,
    schedule: Vec<String>,
}

impl Firmware {
    /// Whether every application, Network among them, updates on the
    /// firmware's schedule.
    fn includes_network(&self) -> bool {
        self.included_at.is_some() && !self.schedule.is_empty()
    }
}

fn firmware(lines: &[&str]) -> Result<Firmware> {
    let mut found = Firmware {
        included_at: None,
        schedule: Vec::new(),
    };
    let top = entries(lines, 0, lines.len(), 0)?;
    let Some(auto) = top.iter().find(|entry| entry.key == "autoUpdate") else {
        return Ok(found);
    };
    match auto.value {
        "null" => return Ok(found),
        "" => {}
        other => {
            return Err(Error::new(format!(
                "{FIRMWARE}'s autoUpdate is {other}, not a block of keys"
            )));
        }
    }
    for entry in entries(lines, auto.line + 1, auto.end, 2)? {
        match (entry.key, entry.value) {
            ("includeApplications", "true") => found.included_at = Some(entry.line),
            ("includeApplications", "false") | ("schedule", "null") => {}
            ("schedule", "") => {
                found.schedule = lines[entry.line + 1..entry.end]
                    .iter()
                    .map(|line| line.to_string())
                    .collect();
            }
            ("includeApplications" | "schedule", value) => {
                return Err(Error::new(format!(
                    "{FIRMWARE}'s autoUpdate.{} is {value}",
                    entry.key
                )));
            }
            _ => {}
        }
    }
    Ok(found)
}

/// apps.userPrefs.yaml's updateSchedules: the lines it spans, when the file
/// has it, and its entries, one per application with a schedule.
struct Schedules<'a> {
    span: Option<(usize, usize)>,
    entries: Vec<Entry<'a>>,
}

impl Schedules<'_> {
    /// Whether Network has a schedule of its own.
    fn network(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.key == NETWORK && entry.value != "null")
    }
}

fn schedules<'a>(lines: &[&'a str]) -> Result<Schedules<'a>> {
    let top = entries(lines, 0, lines.len(), 0)?;
    let Some(block) = top.iter().find(|entry| entry.key == "updateSchedules") else {
        return Ok(Schedules {
            span: None,
            entries: Vec::new(),
        });
    };
    let inner = match block.value {
        "{}" | "null" => Vec::new(),
        "" => entries(lines, block.line + 1, block.end, 2)?,
        other => {
            return Err(Error::new(format!(
                "{PREFS}'s updateSchedules is {other}, not a block of keys"
            )));
        }
    };
    Ok(Schedules {
        span: Some((block.line, block.end)),
        entries: inner,
    })
}

/// The applications runnables.yaml names a release channel for.
fn applications(lines: &[&str]) -> Result<Vec<String>> {
    let top = entries(lines, 0, lines.len(), 0)?;
    let Some(channels) = top.iter().find(|entry| entry.key == "releaseChannels") else {
        return Ok(Vec::new());
    };
    match channels.value {
        "" => Ok(entries(lines, channels.line + 1, channels.end, 2)?
            .iter()
            .map(|entry| entry.key.to_string())
            .collect()),
        "{}" | "null" => Ok(Vec::new()),
        other => Err(Error::new(format!(
            "{RUNNABLES}'s releaseChannels is {other}, not a block of keys"
        ))),
    }
}

fn lines_of(text: Option<&str>) -> Vec<&str> {
    match text {
        Some(text) => text.lines().collect(),
        None => Vec::new(),
    }
}

fn joined(lines: &[String]) -> String {
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

/// Whether the texts of firmware.yaml and apps.userPrefs.yaml have Network
/// update by itself.
fn updates_network(firmware_text: Option<&str>, prefs_text: Option<&str>) -> Result<bool> {
    Ok(firmware(&lines_of(firmware_text))?.includes_network()
        || schedules(&lines_of(prefs_text))?.network())
}

/// New texts of firmware.yaml and apps.userPrefs.yaml; None for a file that
/// stays as it is.
#[derive(Debug, PartialEq)]
struct Texts {
    firmware: Option<String>,
    prefs: Option<String>,
}

/// The texts with Network's Auto Update off, or None when it is off already.
fn turned_off(
    firmware_text: Option<&str>,
    prefs_text: Option<&str>,
    runnables_text: Option<&str>,
) -> Result<Option<Texts>> {
    let firmware_lines = lines_of(firmware_text);
    let found = firmware(&firmware_lines)?;
    let prefs_lines = lines_of(prefs_text);
    let current = schedules(&prefs_lines)?;
    let included = found.includes_network();
    if !included && !current.network() {
        return Ok(None);
    }

    let mut kept: Vec<String> = Vec::new();
    let mut named: BTreeSet<&str> = BTreeSet::new();
    for entry in current.entries.iter().filter(|entry| entry.key != NETWORK) {
        named.insert(entry.key);
        kept.extend(
            prefs_lines[entry.line..entry.end]
                .iter()
                .map(|line| line.to_string()),
        );
    }
    let mut added = false;
    if included {
        for application in applications(&lines_of(runnables_text))? {
            if application == NETWORK || named.contains(application.as_str()) {
                continue;
            }
            kept.push(format!("  {application}:"));
            kept.extend(found.schedule.iter().cloned());
            added = true;
        }
    }

    let prefs = if current.network() || added {
        let mut block = vec![if kept.is_empty() {
            "updateSchedules: {}".to_string()
        } else {
            "updateSchedules:".to_string()
        }];
        block.extend(kept);
        let owned =
            |lines: &[&str]| -> Vec<String> { lines.iter().map(|line| line.to_string()).collect() };
        let lines: Vec<String> = match current.span {
            Some((start, end)) => owned(&prefs_lines[..start])
                .into_iter()
                .chain(block)
                .chain(owned(&prefs_lines[end..]))
                .collect(),
            None if prefs_text.is_some() => owned(&prefs_lines).into_iter().chain(block).collect(),
            None => owned(&["disabled: []", "unhidden: []"])
                .into_iter()
                .chain(block)
                .collect(),
        };
        Some(joined(&lines))
    } else {
        None
    };

    let firmware = match found.included_at {
        Some(at) if included => {
            let mut lines: Vec<String> =
                firmware_lines.iter().map(|line| line.to_string()).collect();
            lines[at] = "  includeApplications: false".to_string();
            Some(joined(&lines))
        }
        Some(_) | None => None,
    };

    let firmware_after = match &firmware {
        Some(text) => Some(text.as_str()),
        None => firmware_text,
    };
    let prefs_after = match &prefs {
        Some(text) => Some(text.as_str()),
        None => prefs_text,
    };
    if updates_network(firmware_after, prefs_after)? {
        return Err(Error::new(
            "the rewritten files would still have Network update by itself",
        ));
    }
    Ok(Some(Texts { firmware, prefs }))
}

fn read(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::new(format!("{}: {error}", path.display()))),
    }
}

/// Writes `text` to `path` through a file beside it, with the owner and mode
/// of `like`.
fn replace(path: &Path, text: &str, like: &Path) -> Result<()> {
    let meta = fs::metadata(like).context(|| format!("read {}", like.display()))?;
    let partial = path.with_extension("yaml.partial");
    fs::write(&partial, text).context(|| format!("write {}", partial.display()))?;
    fs::set_permissions(&partial, fs::Permissions::from_mode(meta.mode() & 0o7777))
        .context(|| format!("set the mode of {}", partial.display()))?;
    chown(&partial, Some(meta.uid()), Some(meta.gid()))
        .context(|| format!("set the owner of {}", partial.display()))?;
    fs::rename(&partial, path).context(|| format!("write {}", path.display()))
}

/// Whether UniFi Network updates by itself under the config in `dir`.
pub fn network_updates(dir: &Path) -> Result<bool> {
    updates_network(
        read(&dir.join(FIRMWARE))?.as_deref(),
        read(&dir.join(PREFS))?.as_deref(),
    )
}

/// Turns Network's Auto Update off in the config in `dir`; returns whether a
/// file changed. A file is replaced whole, with the owner and mode of the
/// file it replaces, or of firmware.yaml for a new apps.userPrefs.yaml.
pub fn turn_off(dir: &Path) -> Result<bool> {
    let firmware_path = dir.join(FIRMWARE);
    let prefs_path = dir.join(PREFS);
    let firmware_text = read(&firmware_path)?;
    let prefs_text = read(&prefs_path)?;
    let runnables_text = read(&dir.join(RUNNABLES))?;
    let Some(texts) = turned_off(
        firmware_text.as_deref(),
        prefs_text.as_deref(),
        runnables_text.as_deref(),
    )?
    else {
        return Ok(false);
    };
    if let Some(prefs) = &texts.prefs {
        let like = if prefs_text.is_some() {
            &prefs_path
        } else {
            &firmware_path
        };
        replace(&prefs_path, prefs, like)?;
    }
    if let Some(firmware) = &texts.firmware {
        replace(&firmware_path, firmware, &firmware_path)?;
    }
    Ok(true)
}

/// The first UniFi Network version without a gateway the record lists, seen
/// or adopted, and those gateways.
fn dropped(record: &Record) -> Result<Option<Limit>> {
    devices::limit(&Adopted::Known {
        models: record.known(),
        from: "the device record".to_string(),
    })
}

/// `unifios network-auto-update`, run before each start of UniFi Core: turns
/// Network's Auto Update off when the device record lists a gateway a later
/// UniFi Network drops. It logs what it could not do instead of failing.
pub fn before_core(appdata: &Path) {
    match turn_off_for_record(appdata) {
        Ok(Some(line)) => log(&line),
        Ok(None) => {}
        Err(error) => log(&format!(
            "warning: Auto Update for UniFi Network is left as it is: {error}"
        )),
    }
}

fn turn_off_for_record(appdata: &Path) -> Result<Option<String>> {
    let path = devices::record_path(appdata, &Mounts::read()?);
    let Some(record) = devices::read_record(&path)? else {
        return Ok(None);
    };
    let Some(limit) = dropped(&record)? else {
        return Ok(None);
    };
    if !turn_off(Path::new(CONFIG))? {
        return Ok(None);
    }
    Ok(Some(format!(
        "Auto Update for UniFi Network is turned off, since UniFi Network {} and later no longer support the {} it sees or has adopted",
        limit.below,
        limit.devices.join(", ")
    )))
}

/// Whether the drop-in is installed, as it is unless UNIFIOS_ALLOW_DEVICE_LOSS
/// is true.
fn guarded() -> Result<bool> {
    match fs::metadata(DROP_IN) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Error::new(format!("{DROP_IN}: {error}"))),
    }
}

/// Whether UniFi OS is set up and no application is busy, so that UniFi Core
/// can restart.
fn idle() -> Result<bool> {
    let system = manager::internal("/system")?;
    if system.get("isSetup").and_then(Value::as_bool) != Some(true) {
        return Ok(false);
    }
    let applications = manager::internal("/applications")?;
    let list = applications
        .as_array()
        .ok_or_else(|| Error::new("UniFi Core's list of applications is not a list"))?;
    Ok(!list.iter().any(|application| {
        application
            .get("installState")
            .and_then(Value::as_str)
            .is_some_and(|state| BUSY.contains(&state))
    }))
}

fn restart_core() -> Result<()> {
    let status = Command::new("systemctl")
        .args(["restart", "unifi-core.service"])
        .status()
        .context(|| "run systemctl restart unifi-core.service".to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(Error::new(format!(
            "systemctl restart unifi-core.service ended with {status}"
        )))
    }
}

/// The UOS Server Manager's check of Network's Auto Update.
#[derive(Debug, Default)]
pub struct Watch {
    /// A restart failed or left Auto Update on, so the manager no longer
    /// restarts UniFi Core for it.
    stopped: bool,
}

impl Watch {
    /// Restarts UniFi Core, whose drop-in turns Network's Auto Update off,
    /// when `record` lists a gateway a later UniFi Network drops, Auto Update
    /// is on, UniFi OS is set up and no application is busy. Returns the line
    /// to log.
    pub fn check(&mut self, record: &Record) -> Result<Option<String>> {
        if self.stopped || !guarded()? {
            return Ok(None);
        }
        let Some(limit) = dropped(record)? else {
            return Ok(None);
        };
        let config = Path::new(CONFIG);
        if !network_updates(config)? || !idle()? {
            return Ok(None);
        }
        match restart_core().and_then(|()| network_updates(config)) {
            Ok(false) => Ok(Some(format!(
                "restarted UniFi Core to turn Auto Update for UniFi Network off, since UniFi Network {} and later no longer support the {} it sees or has adopted",
                limit.below,
                limit.devices.join(", ")
            ))),
            Ok(true) => {
                self.stopped = true;
                Err(Error::new(
                    "UniFi Core restarted, and Auto Update for UniFi Network is still on; journalctl -u unifi-core has the reason, and it can be turned off in UniFi OS under Control Plane > Updates",
                ))
            }
            Err(error) => {
                self.stopped = true;
                Err(error)
            }
        }
    }
}

/// Calls `changed` each time firmware.yaml or apps.userPrefs.yaml is written
/// in UniFi Core's config folder.
pub fn watch_config(mut changed: impl FnMut() -> Result<()>) -> Result<Infallible> {
    let watcher =
        inotify::init(inotify::CreateFlags::CLOEXEC).context(|| format!("watch {CONFIG}"))?;
    inotify::add_watch(
        &watcher,
        CONFIG,
        inotify::WatchFlags::CLOSE_WRITE | inotify::WatchFlags::MOVED_TO,
    )
    .context(|| format!("watch {CONFIG}"))?;
    let mut buffer = [MaybeUninit::<u8>::uninit(); 4096];
    let mut events = inotify::Reader::new(&watcher, &mut buffer);
    loop {
        let event = events.next().context(|| format!("watch {CONFIG}"))?;
        let name = event.file_name().map(CStr::to_bytes);
        if name == Some(FIRMWARE.as_bytes()) || name == Some(PREFS.as_bytes()) {
            changed()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// firmware.yaml as UniFi Core 6.0.24 writes it after setup, without the
    /// firmware's download details and token.
    const FIRMWARE_ON: &str = "latest:\n  channel: release\n  version: v6.0.24\nprogress: null\nreleaseChannel: release\nupdate:\n  state: NOT_STARTED\n  failedReason: NONE\nupdatedFrom: null\nautoUpdate:\n  schedule:\n    frequency: weekly\n    hour: 0\n    day: 0\n  includeApplications: true\n  preferencesPrompt: null\nunvrFlashStorageMigrationState: null\nlastUpdateContext: null\nschedule: null\nupdateBlockedReason: null\n";
    const PREFS_BEFORE: &str = "disabled: []\nunhidden: []\nupdateSchedules: {}\n";
    /// apps.userPrefs.yaml as UniFi OS's Updates page wrote it, byte for
    /// byte, when Network's Auto Update was turned off there.
    const PREFS_AFTER: &str = "disabled: []\nunhidden: []\nupdateSchedules:\n  innerspace:\n    frequency: weekly\n    hour: 0\n    day: 0\n";
    const RUNNABLES_TEXT: &str = "releaseChannels:\n  network: release\n  innerspace: release\nupdates:\n  innerspace: {}\n  network:\n    release:\n      version: 11.1.61-38169-1\n      url: >-\n        https://fw-download.ubnt.com/data/unifi/x.deb\n";

    fn firmware_off() -> String {
        FIRMWARE_ON.replace("includeApplications: true", "includeApplications: false")
    }

    #[test]
    fn turns_network_off_as_unifi_oss_updates_page_does() {
        let texts = turned_off(Some(FIRMWARE_ON), Some(PREFS_BEFORE), Some(RUNNABLES_TEXT))
            .unwrap()
            .unwrap();
        assert_eq!(texts.prefs.as_deref(), Some(PREFS_AFTER));
        assert_eq!(texts.firmware, Some(firmware_off()));
        assert_eq!(
            turned_off(
                Some(&firmware_off()),
                Some(PREFS_AFTER),
                Some(RUNNABLES_TEXT)
            )
            .unwrap(),
            None
        );
    }

    #[test]
    fn takes_networks_own_schedule_away() {
        let prefs = format!("{PREFS_AFTER}  network:\n    frequency: daily\n    hour: 3\n");
        let texts = turned_off(Some(&firmware_off()), Some(&prefs), Some(RUNNABLES_TEXT))
            .unwrap()
            .unwrap();
        assert_eq!(texts.firmware, None);
        assert_eq!(texts.prefs.as_deref(), Some(PREFS_AFTER));
        let only = "disabled: []\nunhidden: []\nupdateSchedules:\n  network:\n    frequency: daily\n    hour: 3\n";
        let texts = turned_off(Some(&firmware_off()), Some(only), None)
            .unwrap()
            .unwrap();
        assert_eq!(texts.prefs.as_deref(), Some(PREFS_BEFORE));
    }

    #[test]
    fn leaves_auto_update_that_does_not_update_network() {
        let unscheduled = FIRMWARE_ON.replace(
            "  schedule:\n    frequency: weekly\n    hour: 0\n    day: 0\n",
            "  schedule: null\n",
        );
        assert_eq!(
            turned_off(Some(&unscheduled), Some(PREFS_BEFORE), Some(RUNNABLES_TEXT)).unwrap(),
            None
        );
        assert_eq!(
            turned_off(Some("progress: null\n"), None, None).unwrap(),
            None
        );
        assert_eq!(turned_off(None, None, None).unwrap(), None);
    }

    #[test]
    fn writes_the_preferences_unifi_core_has_not_written_yet() {
        let texts = turned_off(Some(FIRMWARE_ON), None, Some(RUNNABLES_TEXT))
            .unwrap()
            .unwrap();
        assert_eq!(texts.prefs.as_deref(), Some(PREFS_AFTER));
        let alone = turned_off(
            Some(FIRMWARE_ON),
            None,
            Some("releaseChannels:\n  network: release\n"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(alone.prefs, None);
        assert_eq!(alone.firmware, Some(firmware_off()));
    }

    #[test]
    fn refuses_a_layout_it_does_not_know() {
        assert!(
            turned_off(
                Some("autoUpdate: {includeApplications: true}\n"),
                None,
                None
            )
            .is_err()
        );
        let unsure = FIRMWARE_ON.replace("includeApplications: true", "includeApplications: yes");
        assert!(turned_off(Some(&unsure), None, None).is_err());
        assert!(
            turned_off(
                Some(FIRMWARE_ON),
                Some("updateSchedules: [network]\n"),
                None
            )
            .is_err()
        );
        assert!(turned_off(Some("\"quoted\": 1\n"), None, None).is_err());
        assert!(turned_off(Some("  indented: 1\n"), None, None).is_err());
    }

    #[test]
    fn replaces_the_files_with_their_owner_and_mode() {
        let dir = crate::scratch::folder("auto-update");
        fs::write(dir.join(FIRMWARE), FIRMWARE_ON).unwrap();
        fs::set_permissions(dir.join(FIRMWARE), fs::Permissions::from_mode(0o640)).unwrap();
        fs::write(dir.join(RUNNABLES), RUNNABLES_TEXT).unwrap();
        assert!(network_updates(&dir).unwrap());
        assert!(turn_off(&dir).unwrap());
        assert!(!network_updates(&dir).unwrap());
        assert!(!turn_off(&dir).unwrap());
        assert_eq!(
            fs::read_to_string(dir.join(FIRMWARE)).unwrap(),
            firmware_off()
        );
        assert_eq!(fs::read_to_string(dir.join(PREFS)).unwrap(), PREFS_AFTER);
        for name in [FIRMWARE, PREFS] {
            let mode = fs::metadata(dir.join(name)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o640);
        }
        assert!(!dir.join("firmware.yaml.partial").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
