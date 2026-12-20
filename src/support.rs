//! What the UOS Server Manager adds to a support file UniFi OS builds: the
//! image's own state, the settings the start read and the journal of the
//! image's two services, in a folder named unifios inside the one UniFi
//! Core assembles the file in. Each file is named one by one: the image's
//! state folder also has a decrypted backup while a start or setup reads
//! one, and that never goes in. UniFi Core runs as a user of its own and owns
//! the folder it names, so the manager, running as root, writes through
//! descriptors that follow no symbolic link and gives what it adds to that
//! folder's owner, who removes it with the rest.

use std::fs::{self, File};
use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use rustix::fs::{Gid, Mode, OFlags, Uid};

use crate::boot::{self, STATE_DIR};
use crate::devices;
use crate::error::{Context, Error, Result};
use crate::manager::{KEPT_EVENTS, REQUESTED_BUILD, RESET_REQUESTED};
use crate::system::Mounts;

/// The folder the manager adds inside the one UniFi Core names.
const FOLDER: &str = "unifios";
/// The services whose journal goes in as journal.txt.
const UNITS: [&str; 2] = ["unifios-manager", "unifios-discovery-relay"];

/// The files that go in, each with the name it keeps there: three from the
/// image's state folder `state`, the last-run record, the adopted-device
/// record, and from `appdata` the events UniFi OS reported last and any
/// update or reset waiting for the next start.
fn sources(
    state: &Path,
    appdata: &Path,
    last_run: PathBuf,
    record: PathBuf,
) -> Vec<(PathBuf, String)> {
    let mut files: Vec<(PathBuf, String)> = ["installed.json", "portmap.json", "settings.json"]
        .into_iter()
        .map(|name| (state.join(name), name.to_string()))
        .collect();
    files.push((last_run, "last-run.json".to_string()));
    files.push((record, "adopted-devices.json".to_string()));
    let kept = KEPT_EVENTS.map(|event| format!("uos-{event}.json"));
    let waiting = [REQUESTED_BUILD, RESET_REQUESTED].map(String::from);
    for name in kept.into_iter().chain(waiting) {
        files.push((appdata.join(&name), name));
    }
    files
}

/// Adds the image's files and its services' journal to `base`, the folder
/// UniFi Core assembles a support file in.
pub fn export(appdata: &Path, base: &Path) -> Result<()> {
    let mounts = Mounts::read()?;
    let files = sources(
        Path::new(STATE_DIR),
        appdata,
        boot::last_run_path(appdata, &mounts),
        devices::record_path(appdata, &mounts),
    );
    write(base, &files, journal)
}

/// The journal of the image's services, as journalctl prints it.
fn journal() -> Result<Vec<u8>> {
    let mut command = Command::new("journalctl");
    command.args(["--no-pager", "-o", "short-iso"]);
    for unit in UNITS {
        command.args(["-u", unit]);
    }
    let output = command.output().context(|| "run journalctl".to_string())?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(Error::new(format!(
            "journalctl ended with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }
}

/// Writes `files` and what `journal` gives into a new folder in `base`,
/// owned by `base`'s owner. A file that does not exist is left out; any other
/// failure is reported once the rest is written.
fn write(
    base: &Path,
    files: &[(PathBuf, String)],
    journal: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<()> {
    if !base.is_absolute() || base.components().any(|part| part == Component::ParentDir) {
        return Err(Error::new(format!(
            "{} is not an absolute path without ..",
            base.display()
        )));
    }
    let directory = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let base_dir = rustix::fs::open(base, directory, Mode::empty())
        .context(|| format!("open {}", base.display()))?;
    let stat = rustix::fs::fstat(&base_dir).context(|| format!("read {}", base.display()))?;
    let (uid, gid) = (Uid::from_raw(stat.st_uid), Gid::from_raw(stat.st_gid));
    rustix::fs::mkdirat(&base_dir, FOLDER, Mode::from_raw_mode(0o755))
        .context(|| format!("create {FOLDER} in {}", base.display()))?;
    let dir = rustix::fs::openat(&base_dir, FOLDER, directory, Mode::empty())
        .context(|| format!("open {FOLDER} in {}", base.display()))?;
    rustix::fs::fchown(&dir, Some(uid), Some(gid))
        .context(|| format!("give {FOLDER} to the owner of {}", base.display()))?;
    let mut failures = Vec::new();
    for (source, name) in files {
        match fs::read(source) {
            Ok(bytes) => {
                if let Err(error) = put(&dir, name, &bytes, uid, gid) {
                    failures.push(error.to_string());
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => failures.push(format!("{}: {error}", source.display())),
        }
    }
    if let Err(error) = journal().and_then(|bytes| put(&dir, "journal.txt", &bytes, uid, gid)) {
        failures.push(error.to_string());
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(Error::new(failures.join("; ")))
    }
}

/// Creates `name` in `dir` with `bytes` in it, owned by `uid` and `gid`.
fn put(dir: &OwnedFd, name: &str, bytes: &[u8], uid: Uid, gid: Gid) -> Result<()> {
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = rustix::fs::openat(dir, name, flags, Mode::from_raw_mode(0o644))
        .context(|| format!("create {FOLDER}/{name}"))?;
    rustix::fs::fchown(&fd, Some(uid), Some(gid))
        .context(|| format!("give {FOLDER}/{name} to its folder's owner"))?;
    File::from(fd)
        .write_all(bytes)
        .context(|| format!("write {FOLDER}/{name}"))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn writes_the_files_that_exist_and_the_journal() {
        let from = crate::scratch::folder("support-from");
        let base = crate::scratch::folder("support-base");
        fs::write(from.join("installed.json"), "{\"version\":\"6.0.24\"}").unwrap();
        let files = [
            (from.join("installed.json"), "installed.json".to_string()),
            (from.join("absent.json"), "absent.json".to_string()),
        ];
        write(&base, &files, || Ok(b"a journal line\n".to_vec())).unwrap();
        let added = base.join(FOLDER);
        assert_eq!(
            fs::read_to_string(added.join("installed.json")).unwrap(),
            "{\"version\":\"6.0.24\"}"
        );
        assert!(!added.join("absent.json").exists());
        assert_eq!(
            fs::read_to_string(added.join("journal.txt")).unwrap(),
            "a journal line\n"
        );
    }

    #[test]
    fn names_each_file_and_takes_no_backup_from_the_state_folder() {
        let state = Path::new("/state");
        let files = sources(
            state,
            Path::new("/appdata"),
            PathBuf::from("/appdata/last-run.json"),
            PathBuf::from("/appdata/adopted-devices.json"),
        );
        let from_state: Vec<&str> = files
            .iter()
            .filter(|(source, _)| source.starts_with(state))
            .map(|(_, name)| name.as_str())
            .collect();
        assert_eq!(
            from_state,
            ["installed.json", "portmap.json", "settings.json"]
        );
        let names: Vec<&str> = files.iter().map(|(_, name)| name.as_str()).collect();
        assert_eq!(
            names,
            [
                "installed.json",
                "portmap.json",
                "settings.json",
                "last-run.json",
                "adopted-devices.json",
                "uos-systemState.json",
                "uos-runnableStateChanged.json",
                "requested-build.json",
                "reset-requested.json",
            ]
        );
    }

    #[test]
    fn refuses_a_folder_already_there_and_follows_no_link() {
        let base = crate::scratch::folder("support-planted");
        let elsewhere = crate::scratch::folder("support-elsewhere");
        symlink(&elsewhere, base.join(FOLDER)).unwrap();
        assert!(write(&base, &[], || Ok(Vec::new())).is_err());
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    }

    #[test]
    fn refuses_a_relative_folder_and_one_with_a_parent_step() {
        assert!(write(Path::new("support"), &[], || Ok(Vec::new())).is_err());
        assert!(write(Path::new("/tmp/../etc"), &[], || Ok(Vec::new())).is_err());
    }

    #[test]
    fn reports_a_journal_failure_after_writing_the_files() {
        let from = crate::scratch::folder("support-journal-from");
        let base = crate::scratch::folder("support-journal-base");
        fs::write(from.join("portmap.json"), "{}").unwrap();
        let files = [(from.join("portmap.json"), "portmap.json".to_string())];
        let outcome = write(&base, &files, || {
            Err(Error::new("journalctl ended with exit status: 1"))
        });
        assert!(outcome.unwrap_err().to_string().contains("journalctl"));
        assert!(base.join(FOLDER).join("portmap.json").exists());
    }
}
