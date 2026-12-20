//! Setup's legacy import. UniFi OS setup offers to restore a classic UniFi
//! Network controller's backup when the UOS Server Manager reports one. The
//! backup is the one waiting to be imported, in appdata/import or at
//! UNIFIOS_IMPORT_FILE; it is put where UniFi Core's setup restores the backup
//! it knows as legacy-net-migration from, in the layout UniFi Core writes for
//! an uploaded UniFi Network backup.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use serde_json::{Value, json};

use crate::devices;
use crate::error::{Context, Error, Result};
use crate::log;
use crate::manager::{now_ms, write_json};

/// Where UniFi Core's setup restores the backup it knows as
/// legacy-net-migration from.
pub const STAGE: &str = "/data/unifi-core/uploads/extracted-backup-legacy-net-migration";
/// UniFi Core's account of the console. Until setup is done it names the
/// firmware version and model in reply to any request.
const SYSTEM_URL: &str = "http://127.0.0.1:11081/api/system";

/// UNIFIOS_IMPORT_FILE, unset when empty.
fn named() -> Result<Option<String>> {
    match std::env::var("UNIFIOS_IMPORT_FILE") {
        Ok(value) if value.trim().is_empty() => Ok(None),
        Ok(value) => Ok(Some(value.trim().to_string())),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(Error::new(format!("UNIFIOS_IMPORT_FILE: {error}"))),
    }
}

/// Whether a backup waits to be imported.
pub fn available(appdata: &Path) -> Result<bool> {
    Ok(devices::import_file(named()?.as_deref(), appdata)?.is_some())
}

/// The console a staged backup names as the one it was made on.
struct Console {
    firmware: String,
    shortname: String,
}

/// The console UniFi Core describes in its reply to SYSTEM_URL.
fn console_of(system: &Value) -> Result<Console> {
    let field = |name: &str| {
        system
            .pointer(&format!("/hardware/{name}"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| Error::new(format!("{SYSTEM_URL} names no hardware.{name}")))
    };
    Ok(Console {
        firmware: field("firmwareVersion")?,
        shortname: field("shortname")?,
    })
}

fn console() -> Result<Console> {
    let mut answer = ureq::get(SYSTEM_URL)
        .call()
        .context(|| format!("fetch {SYSTEM_URL}"))?;
    let text = answer
        .body_mut()
        .read_to_string()
        .context(|| format!("read {SYSTEM_URL}"))?;
    let system: Value = serde_json::from_str(&text).context(|| format!("read {SYSTEM_URL}"))?;
    console_of(&system)
}

/// Puts `backup` into `stage` as setup's legacy import restores it: the
/// backup as backup/network/network_backup.unf, readable by UniFi Network,
/// beside the package-versions.json and metadata.json UniFi Core writes for an
/// uploaded UniFi Network backup. Returns the version of the UniFi Network
/// that made the backup, read through `scratch`.
fn put(
    backup: &Path,
    stage: &Path,
    console: &Console,
    created_at: u64,
    scratch: &Path,
) -> Result<String> {
    let network = devices::network_version(backup, scratch)?;
    let dir = stage.join("backup");
    let network_dir = dir.join("network");
    fs::create_dir_all(&network_dir).context(|| format!("create {}", network_dir.display()))?;
    let copy = network_dir.join("network_backup.unf");
    fs::copy(backup, &copy)
        .context(|| format!("copy {} to {}", backup.display(), copy.display()))?;
    fs::set_permissions(&copy, fs::Permissions::from_mode(0o644))
        .context(|| format!("let UniFi Network read {}", copy.display()))?;
    write_json(
        &dir.join("package-versions.json"),
        &json!({
            "controllers": {"network": network},
            "services": {},
            "isInAppBackupFormat": true,
            "backupTarget": ["network"],
        }),
    )?;
    write_json(
        &dir.join("metadata.json"),
        &json!({
            "firmware_version": console.firmware,
            "created_at": created_at,
            "hardware_shortname": console.shortname,
        }),
    )?;
    Ok(network)
}

/// Removes `backup` once UniFi OS has its own copy, unless UNIFIOS_IMPORT_FILE
/// names it.
fn hand_over(backup: &Path, named: bool) -> Result<()> {
    if named {
        log(&format!(
            "manager: {} stays, since UNIFIOS_IMPORT_FILE names it",
            backup.display()
        ));
        return Ok(());
    }
    fs::remove_file(backup).context(|| format!("remove {}", backup.display()))?;
    log(&format!(
        "manager: {} is removed, since UniFi OS has its own copy",
        backup.display()
    ));
    Ok(())
}

/// Replies to setup's request for the classic controller's backup: puts the
/// backup waiting to be imported where setup restores it from, then removes
/// it from appdata/import.
pub fn backup_for_setup(appdata: &Path) -> Result<()> {
    let given = named()?;
    let backup = devices::import_file(given.as_deref(), appdata)?.ok_or_else(|| {
        Error::new(
            "no backup waits to be imported: put a .unf in the appdata volume's import folder, or name one with UNIFIOS_IMPORT_FILE",
        )
    })?;
    let network = put(
        &backup,
        Path::new(STAGE),
        &console()?,
        now_ms()?,
        &Path::new(crate::boot::STATE_DIR).join("legacy-import.zip"),
    )?;
    log(&format!(
        "manager: setup's legacy import has the UniFi Network {network} backup {}",
        backup.display()
    ));
    hand_over(&backup, given.is_some())
}

/// Removes the backup waiting in appdata/import once setup has finished
/// without it; one UNIFIOS_IMPORT_FILE names stays.
fn finish(appdata: &Path, given: Option<&str>) -> Result<()> {
    if given.is_some() {
        return Ok(());
    }
    let Some(backup) = devices::import_file(None, appdata)? else {
        return Ok(());
    };
    fs::remove_file(&backup).context(|| format!("remove {}", backup.display()))?;
    log(&format!(
        "manager: setup finished without importing {}, so it is removed",
        backup.display()
    ));
    Ok(())
}

/// Runs when UniFi Core reports that setup has finished.
pub fn setup_finished(appdata: &Path) -> Result<()> {
    finish(appdata, named()?.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn backup(dir: &Path) -> PathBuf {
        let zip = crate::zipread::tests::stored_zip(b"", "version", b"10.6.109");
        let unf = dir.join("controller.unf");
        fs::write(&unf, crate::devices::tests::encrypted_backup(&zip)).unwrap();
        unf
    }

    #[test]
    fn puts_the_backup_where_setup_restores_it_from() {
        let dir = crate::scratch::folder("legacy-put");
        let unf = backup(&dir);
        let stage = dir.join("stage");
        let console = Console {
            firmware: "6.0.24".to_string(),
            shortname: "UOSSERVER".to_string(),
        };
        let scratch = dir.join("decrypted.zip");
        let network = put(&unf, &stage, &console, 1_700_000_000_000, &scratch).unwrap();
        assert_eq!(network, "10.6.109");
        assert!(!scratch.exists());
        let copy = stage
            .join("backup")
            .join("network")
            .join("network_backup.unf");
        assert_eq!(fs::read(&copy).unwrap(), fs::read(&unf).unwrap());
        assert_eq!(
            fs::metadata(&copy).unwrap().permissions().mode() & 0o777,
            0o644
        );
        let read = |name: &str| -> Value {
            serde_json::from_slice(&fs::read(stage.join("backup").join(name)).unwrap()).unwrap()
        };
        assert_eq!(
            read("package-versions.json"),
            json!({"controllers": {"network": "10.6.109"}, "services": {},
                "isInAppBackupFormat": true, "backupTarget": ["network"]})
        );
        assert_eq!(
            read("metadata.json"),
            json!({"firmware_version": "6.0.24", "created_at": 1_700_000_000_000u64,
                "hardware_shortname": "UOSSERVER"})
        );
    }

    #[test]
    fn reads_the_console_from_unifi_cores_reply() {
        let system = json!({"hardware": {"firmwareVersion": "6.0.24", "shortname": "UOSSERVER"}});
        let console = console_of(&system).unwrap();
        assert_eq!(console.firmware, "6.0.24");
        assert_eq!(console.shortname, "UOSSERVER");
        assert!(console_of(&json!({"hardware": {"shortname": "UOSSERVER"}, "name": "x"})).is_err());
    }

    #[test]
    fn removes_the_backup_from_import_but_never_a_named_file() {
        let appdata = crate::scratch::folder("legacy-remove");
        let import = appdata.join("import");
        fs::create_dir_all(&import).unwrap();
        let waiting = import.join("controller.unf");
        fs::write(&waiting, b"backup").unwrap();
        hand_over(&waiting, true).unwrap();
        assert!(waiting.exists());
        hand_over(&waiting, false).unwrap();
        assert!(!waiting.exists());
        fs::write(&waiting, b"backup").unwrap();
        finish(&appdata, Some("/elsewhere/controller.unf")).unwrap();
        assert!(waiting.exists());
        finish(&appdata, None).unwrap();
        assert!(!waiting.exists());
        finish(&appdata, None).unwrap();
    }
}
