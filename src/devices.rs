//! The devices UniFi Network has adopted, so that a start keeps Network at a
//! version that still supports every one of them. The UOS Server Manager
//! reads them from Network's database while UniFi OS runs and keeps their
//! models in a record beside last-run.json. A start reads that record, the
//! devices in a backup waiting to be imported, and the newest automatic
//! backup when there is no record. The record also lists the devices UniFi
//! Core shows from Network's reports, adopted or not; those turn Network's
//! Auto Update off (autoupdate.rs), and a start warns of a build whose
//! Network drops one but still installs it.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use aws_lc_rs::cipher::{AES_128, DecryptingKey, DecryptionContext, UnboundCipherKey};
use aws_lc_rs::iv::FixedLength;
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::catalog;
use crate::error::{Context, Error, Result};
use crate::log;
use crate::manager;
use crate::system::Mounts;
use crate::unfzip;
use crate::zipread;

/// Devices UniFi Network stops supporting, each with the first Network
/// version without it: the gateways UniFi Core 6.0.24 lists as legacy,
/// which Network 11.0.0 drops.
pub const DROPPED: [(&str, &str); 4] = [
    ("UGW3", "11.0.0"),
    ("UGW4", "11.0.0"),
    ("UGW8", "11.0.0"),
    ("UGWXG", "11.0.0"),
];

/// What a start knows of the devices UniFi Network has adopted.
#[derive(Debug, PartialEq)]
pub enum Adopted {
    /// UniFi Network has no data, and no backup waits to be imported.
    Nothing,
    /// The models adopted, and where they were read.
    Known {
        models: BTreeSet<String>,
        from: String,
    },
    /// UniFi Network has data, but neither the record nor a backup could be
    /// read, for the reason given.
    Unknown { why: String },
}

/// The first UniFi Network version that leaves an adopted device behind, and
/// the devices it leaves.
#[derive(Debug, PartialEq)]
pub struct Limit {
    pub below: String,
    pub devices: Vec<String>,
    /// Why the adopted devices are not known, when they are not.
    pub unknown: Option<String>,
}

impl Limit {
    /// The devices in words: the adopted ones, or those Network may have
    /// adopted when its devices could not be read.
    pub fn devices_text(&self) -> String {
        match &self.unknown {
            Some(why) => format!(
                "any {} UniFi Network may have adopted, since its adopted devices could not be read ({why})",
                self.devices.join(", ")
            ),
            None => format!("the adopted {}", self.devices.join(", ")),
        }
    }
}

/// The lowest first version without a device, over the adopted devices in
/// DROPPED, or over all of DROPPED when the adopted devices are not known.
pub fn limit(adopted: &Adopted) -> Result<Option<Limit>> {
    let candidates: Vec<(&str, &str)> = match adopted {
        Adopted::Nothing => return Ok(None),
        Adopted::Known { models, .. } => DROPPED
            .iter()
            .copied()
            .filter(|(model, _)| models.contains(*model))
            .collect(),
        Adopted::Unknown { .. } => DROPPED.to_vec(),
    };
    let mut lowest: Option<(Vec<u64>, &str)> = None;
    for &(_, version) in &candidates {
        let key = catalog::version_key(version)?;
        if lowest.as_ref().is_none_or(|(top, _)| key < *top) {
            lowest = Some((key, version));
        }
    }
    let Some((_, below)) = lowest else {
        return Ok(None);
    };
    let devices = candidates
        .iter()
        .filter(|entry| entry.1 == below)
        .map(|entry| entry.0.to_string())
        .collect();
    let unknown = if let Adopted::Unknown { why } = adopted {
        Some(why.clone())
    } else {
        None
    };
    Ok(Some(Limit {
        below: below.to_string(),
        devices,
        unknown,
    }))
}

/// The record of the models UniFi Network has adopted, and of those UniFi
/// Core lists from Network's reports, adopted or not.
#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Record {
    pub adopted: BTreeSet<String>,
    #[serde(default)]
    pub seen: BTreeSet<String>,
}

impl Record {
    /// The models adopted or seen.
    pub fn known(&self) -> BTreeSet<String> {
        self.adopted.union(&self.seen).cloned().collect()
    }
}

/// Where the record is kept: in the appdata volume beside last-run.json, or in
/// /data when that is a volume of its own and the appdata folder is not.
pub fn record_path(appdata: &Path, mounts: &Mounts) -> PathBuf {
    if mounts.is_mount_point(appdata) {
        appdata.join("adopted-devices.json")
    } else {
        PathBuf::from("/data/.unifios-adopted-devices.json")
    }
}

/// The record, when there is one.
pub fn read_record(path: &Path) -> Result<Option<Record>> {
    match fs::read(path) {
        Ok(bytes) => {
            let record: Record =
                serde_json::from_slice(&bytes).context(|| format!("parse {}", path.display()))?;
            Ok(Some(record))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::new(format!("{}: {error}", path.display()))),
    }
}

fn write_record(path: &Path, record: &Record) -> Result<()> {
    let bytes =
        serde_json::to_vec_pretty(record).context(|| format!("write {}", path.display()))?;
    let partial = path.with_extension("json.partial");
    fs::write(&partial, bytes).context(|| format!("write {}", partial.display()))?;
    fs::rename(&partial, path).context(|| format!("write {}", path.display()))
}

const MONGO: &str = "/usr/bin/mongo";
const ADOPTED_MARK: &str = "unifios-adopted ";
/// Prints the models of the devices Network has adopted as one array after
/// ADOPTED_MARK, so that nothing else the shell prints is taken for it.
const ADOPTED_QUERY: &str = "print('unifios-adopted ' + JSON.stringify(db.device.find({adopted: true}, {_id: 0, model: 1}).toArray().map(function (d) { return String(d.model); })))";

/// The models UniFi Network's database lists as adopted, read with the mongo
/// shell Ubiquiti ships from Network's MongoDB on 127.0.0.1:27117.
pub fn read_database() -> Result<BTreeSet<String>> {
    let output = Command::new(MONGO)
        .args(["--quiet", "--port", "27117", "ace", "--eval", ADOPTED_QUERY])
        .output()
        .context(|| format!("run {MONGO}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() {
        return Err(Error::new(format!(
            "{MONGO} ended with {}: {} {}",
            output.status,
            stdout.trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    adopted_in_output(&stdout)
}

/// The models listed after ADOPTED_MARK in the mongo shell's output.
fn adopted_in_output(stdout: &str) -> Result<BTreeSet<String>> {
    let list = stdout
        .lines()
        .find_map(|line| line.strip_prefix(ADOPTED_MARK))
        .ok_or_else(|| Error::new(format!("{MONGO} printed no device list: {}", stdout.trim())))?;
    let models: Vec<String> =
        serde_json::from_str(list).context(|| format!("{MONGO}'s device list {list}"))?;
    Ok(models.into_iter().collect())
}

/// The models of the UniFi Network devices in UniFi Core's device list, an
/// object with Network's devices listed under "network".
fn seen_in(devices: &Value) -> Result<BTreeSet<String>> {
    let Some(network) = devices.get("network") else {
        return Ok(BTreeSet::new());
    };
    let list = network
        .as_array()
        .ok_or_else(|| Error::new("UniFi Core's device list for UniFi Network is not a list"))?;
    let mut models = BTreeSet::new();
    for device in list {
        if device.get("source").and_then(Value::as_str) != Some("network") {
            continue;
        }
        let model = device
            .get("shortname")
            .and_then(Value::as_str)
            .or_else(|| device.get("model").and_then(Value::as_str));
        if let Some(model) = model {
            models.insert(model.to_string());
        }
    }
    Ok(models)
}

/// The models UniFi Core lists from UniFi Network's reports, adopted or not,
/// or None until Network has reported its devices since UniFi Core started.
fn seen_by_unifi_core() -> Result<Option<BTreeSet<String>>> {
    let applications = manager::internal("/applications")?;
    let synced = applications.as_array().is_some_and(|list| {
        list.iter().any(|application| {
            application.get("name").and_then(Value::as_str) == Some("network")
                && application
                    .get("initialDeviceListSynced")
                    .and_then(Value::as_bool)
                    == Some(true)
        })
    });
    if !synced {
        return Ok(None);
    }
    seen_in(&manager::internal("/applications/devices")?).map(Some)
}

/// The record in words, naming each model a UniFi Network version drops.
fn describe(record: &Record) -> String {
    let mut line = if record.adopted.is_empty() {
        "UniFi Network has adopted no devices".to_string()
    } else {
        let models: Vec<&str> = record.adopted.iter().map(String::as_str).collect();
        format!("UniFi Network has adopted {}", models.join(", "))
    };
    let only_seen: Vec<&str> = record
        .seen
        .difference(&record.adopted)
        .map(String::as_str)
        .collect();
    if !only_seen.is_empty() {
        line.push_str(&format!(" and sees {}, not adopted", only_seen.join(", ")));
    }
    let known = record.known();
    for (model, version) in DROPPED {
        if known.contains(model) {
            line.push_str(&format!(
                "; UniFi Network {version} and later no longer support {model}"
            ));
        }
    }
    line
}

/// A read of UniFi Network's devices into the record.
pub struct Refresh {
    pub record: Record,
    /// The record in words, when it changed.
    pub change: Option<String>,
}

fn seen_before(before: Option<&Record>) -> BTreeSet<String> {
    match before {
        Some(record) => record.seen.clone(),
        None => BTreeSet::new(),
    }
}

/// Reads the adopted devices from UniFi Network's database into the record,
/// and with `read_seen` the devices UniFi Core lists from Network's reports.
/// The record keeps the seen devices it had without `read_seen`, until
/// Network has reported its devices to UniFi Core, and when UniFi Core's
/// list cannot be read.
pub fn refresh(path: &Path, read_seen: bool) -> Result<Refresh> {
    let adopted = read_database()?;
    let before = read_record(path)?;
    let listed = if read_seen {
        seen_by_unifi_core()
    } else {
        Ok(None)
    };
    let seen = match listed {
        Ok(Some(seen)) => seen,
        Ok(None) => seen_before(before.as_ref()),
        Err(error) => {
            log(&format!(
                "manager: could not read UniFi Core's device list: {error}"
            ));
            seen_before(before.as_ref())
        }
    };
    let record = Record { adopted, seen };
    if before.as_ref() == Some(&record) {
        return Ok(Refresh {
            record,
            change: None,
        });
    }
    write_record(path, &record)?;
    Ok(Refresh {
        change: Some(describe(&record)),
        record,
    })
}

/// Reads UniFi Network's adopted devices into the record once, as the UOS
/// Server Manager's service stops while Network's database still runs.
pub fn record_once(appdata: &Path) -> Result<()> {
    let record = record_path(appdata, &Mounts::read()?);
    if let Some(change) = refresh(&record, false)?.change {
        log(&format!("manager: {change}"));
    }
    Ok(())
}

/// The key and IV UniFi Network encrypts every .unf backup with, AES-128 in
/// CBC mode without padding; both are the same in every installation.
const BACKUP_KEY: &[u8; 16] = b"bcyangkmluohmars";
const BACKUP_IV: [u8; 16] = *b"ubntenterpriseap";
const AES_BLOCK: usize = 16;
/// The bytes decrypted at a time, a whole number of AES blocks.
const CHUNK: usize = 1 << 20;

/// Fills `buf` from `input` unless the input ends first; returns the bytes
/// read.
fn fill(input: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match input.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(got)
}

/// Decrypts the backup at `unf` into `zip`, made afresh and readable by its
/// owner only, since it contains what the backup's encryption protects.
fn decrypt_backup(unf: &Path, zip: &Path) -> Result<()> {
    let key = UnboundCipherKey::new(&AES_128, BACKUP_KEY)
        .and_then(DecryptingKey::cbc)
        .map_err(|error| Error::new(format!("the backup key: {error}")))?;
    let mut input = BufReader::new(File::open(unf).context(|| format!("open {}", unf.display()))?);
    match fs::remove_file(zip) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(Error::new(format!("remove {}: {error}", zip.display()))),
    }
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(zip)
        .context(|| format!("create {}", zip.display()))?;
    let mut iv = BACKUP_IV;
    let mut chunk = vec![0u8; CHUNK];
    loop {
        let len = fill(&mut input, &mut chunk).context(|| format!("read {}", unf.display()))?;
        if len == 0 {
            return Ok(());
        }
        if !len.is_multiple_of(AES_BLOCK) {
            return Err(Error::new(format!(
                "{} does not end on a whole AES block, so it is not a UniFi Network backup",
                unf.display()
            )));
        }
        let data = &mut chunk[..len];
        let mut next = [0u8; AES_BLOCK];
        next.copy_from_slice(&data[len - AES_BLOCK..]);
        key.decrypt(data, DecryptionContext::Iv128(FixedLength::from(iv)))
            .map_err(|error| Error::new(format!("decrypt {}: {error}", unf.display())))?;
        output
            .write_all(data)
            .context(|| format!("write {}", zip.display()))?;
        iv = next;
    }
}

/// What `read` finds in the archive inside a .unf backup. The backup is
/// decrypted into `scratch`, which is removed afterwards whether or not the
/// read succeeds.
fn read_archive<T>(unf: &Path, scratch: &Path, read: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
    let outcome = decrypt_backup(unf, scratch).and_then(|()| read(scratch));
    let removed = match fs::remove_file(scratch) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::new(format!("remove {}: {error}", scratch.display()))),
    };
    match (outcome, removed) {
        (Ok(found), Ok(())) => Ok(found),
        (Err(error), Ok(())) => Err(Error::new(format!(
            "read the backup {}: {error}",
            unf.display()
        ))),
        (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(also)) => Err(Error::new(format!(
            "read the backup {}: {error}; {also}",
            unf.display()
        ))),
    }
}

/// The models a .unf backup lists as adopted, decrypted through `scratch`.
pub fn read_backup(unf: &Path, scratch: &Path) -> Result<BTreeSet<String>> {
    read_archive(unf, scratch, adopted_in_archive)
}

/// The version of the UniFi Network that made a .unf backup, decrypted
/// through `scratch`: its archive's version entry, which UniFi Core takes
/// only as a version such as 10.6.109.
pub fn network_version(unf: &Path, scratch: &Path) -> Result<String> {
    read_archive(unf, scratch, version_in_archive)
}

fn version_in_archive(zip: &Path) -> Result<String> {
    let text = unfzip::find(zip, "version", |entry| {
        let mut text = String::new();
        entry
            .read_to_string(&mut text)
            .context(|| "read its version entry".to_string())?;
        Ok(text)
    })?
    .ok_or_else(|| Error::new("it has no version entry naming the UniFi Network that made it"))?;
    let written = text.trim();
    let version = match written.strip_prefix('v') {
        Some(rest) => rest,
        None => written,
    };
    let number = |part: &str| {
        !part.is_empty()
            && part.bytes().all(|byte| byte.is_ascii_digit())
            && (part.len() == 1 || !part.starts_with('0'))
    };
    let parts: Vec<&str> = version.split('.').collect();
    if parts.len() == 3 && parts.iter().copied().all(number) {
        Ok(version.to_string())
    } else {
        Err(Error::new(format!(
            "its version entry, {written:?}, is not a version such as 10.6.109"
        )))
    }
}

fn adopted_in_archive(zip: &Path) -> Result<BTreeSet<String>> {
    unfzip::find(zip, "db.gz", |entry| adopted_in_dump(GzDecoder::new(entry)))?.ok_or_else(|| {
        Error::new("it has no db.gz, the database dump every UniFi Network backup contains")
    })
}

/// MongoDB's largest document, in bytes.
const MAX_DOCUMENT: usize = 16 * 1024 * 1024;

/// The models of the adopted devices in UniFi Network's database dump: BSON
/// documents one after another, each collection's after a document
/// {"__cmd": "select", "collection": <name>}.
fn adopted_in_dump(mut dump: impl Read) -> Result<BTreeSet<String>> {
    let mut adopted = BTreeSet::new();
    let mut collection: Option<String> = None;
    let mut selects = 0usize;
    while let Some(document) = next_document(&mut dump)? {
        let fields = top_fields(&document)?;
        if text_of(&fields, "__cmd") == Some("select") {
            collection = text_of(&fields, "collection").map(str::to_string);
            selects += 1;
            continue;
        }
        if collection.as_deref() == Some("device") && bool_of(&fields, "adopted") == Some(true) {
            let model = text_of(&fields, "model")
                .ok_or_else(|| Error::new("an adopted device in the dump names no model"))?;
            adopted.insert(model.to_string());
        }
    }
    if selects == 0 {
        return Err(Error::new(
            "its database dump selects no collection, so it is not in the form UniFi Network writes",
        ));
    }
    Ok(adopted)
}

/// The next whole BSON document in `dump`, or None at its end.
fn next_document(dump: &mut impl Read) -> Result<Option<Vec<u8>>> {
    let mut head = [0u8; 4];
    let got = fill(dump, &mut head).context(|| "read the database dump".to_string())?;
    if got == 0 {
        return Ok(None);
    }
    if got < head.len() {
        return Err(Error::new(
            "the database dump ends inside a document's length",
        ));
    }
    let len = usize::try_from(i32::from_le_bytes(head))
        .context(|| "a document's length in the database dump".to_string())?;
    if !(5..=MAX_DOCUMENT).contains(&len) {
        return Err(Error::new(format!(
            "a document in the database dump claims {len} bytes"
        )));
    }
    let mut document = vec![0u8; len];
    document[..4].copy_from_slice(&head);
    dump.read_exact(&mut document[4..])
        .context(|| "read a document of the database dump".to_string())?;
    Ok(Some(document))
}

/// A top-level field's value, as far as the device check reads it.
#[derive(Debug, PartialEq)]
enum Field<'a> {
    Text(&'a str),
    Bool(bool),
    Other,
}

/// The BSON int32 length at `at`.
fn length_at(document: &[u8], at: usize) -> Result<usize> {
    let bytes = document
        .get(at..at + 4)
        .ok_or_else(|| Error::new("a BSON length runs past its document"))?;
    usize::try_from(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        .context(|| "a BSON length".to_string())
}

/// The position of the zero byte that ends the C string at `at`.
fn cstring_end(document: &[u8], at: usize) -> Result<usize> {
    document
        .get(at..)
        .and_then(|rest| rest.iter().position(|byte| *byte == 0))
        .map(|offset| at + offset)
        .ok_or_else(|| Error::new("a BSON name runs past its document"))
}

/// The top-level fields of one BSON document, in order. Strings and booleans
/// are read; every other type is stepped over by its length.
fn top_fields(document: &[u8]) -> Result<Vec<(&str, Field<'_>)>> {
    let end = document
        .len()
        .checked_sub(1)
        .ok_or_else(|| Error::new("an empty BSON document"))?;
    if document.get(end) != Some(&0) || end < 4 {
        return Err(Error::new("a BSON document does not end in a zero byte"));
    }
    let mut fields = Vec::new();
    let mut at = 4;
    while at < end {
        let kind = document[at];
        let name_end = cstring_end(document, at + 1)?;
        let name = std::str::from_utf8(&document[at + 1..name_end])
            .context(|| "a BSON field name".to_string())?;
        at = name_end + 1;
        let damaged = || Error::new(format!("BSON field {name} is damaged"));
        let (field, len) = match kind {
            0x02 => {
                let len = length_at(document, at)?;
                let bytes = document
                    .get(at + 4..at + 4 + len)
                    .and_then(<[u8]>::split_last)
                    .filter(|(last, _)| **last == 0)
                    .map(|(_, text)| text)
                    .ok_or_else(damaged)?;
                let text = std::str::from_utf8(bytes).context(|| format!("BSON string {name}"))?;
                (Field::Text(text), 4 + len)
            }
            0x08 => {
                let byte = document.get(at).ok_or_else(damaged)?;
                (Field::Bool(*byte != 0), 1)
            }
            0x01 | 0x09 | 0x11 | 0x12 => (Field::Other, 8),
            0x10 => (Field::Other, 4),
            0x07 => (Field::Other, 12),
            0x13 => (Field::Other, 16),
            0x06 | 0x0a | 0x7f | 0xff => (Field::Other, 0),
            0x03 | 0x04 | 0x0f => (Field::Other, length_at(document, at)?),
            0x05 => (Field::Other, 5 + length_at(document, at)?),
            0x0d | 0x0e => (Field::Other, 4 + length_at(document, at)?),
            0x0c => (Field::Other, 16 + length_at(document, at)?),
            0x0b => {
                let pattern_end = cstring_end(document, at)?;
                let options_end = cstring_end(document, pattern_end + 1)?;
                (Field::Other, options_end + 1 - at)
            }
            other => {
                return Err(Error::new(format!(
                    "BSON field {name} has type {other:#04x}, which BSON does not define"
                )));
            }
        };
        if at + len > end {
            return Err(damaged());
        }
        fields.push((name, field));
        at += len;
    }
    Ok(fields)
}

fn text_of<'a>(fields: &[(&'a str, Field<'a>)], name: &str) -> Option<&'a str> {
    fields.iter().find_map(|(field_name, field)| match field {
        Field::Text(text) if *field_name == name => Some(*text),
        Field::Text(_) | Field::Bool(_) | Field::Other => None,
    })
}

fn bool_of(fields: &[(&str, Field<'_>)], name: &str) -> Option<bool> {
    fields.iter().find_map(|(field_name, field)| match field {
        Field::Bool(value) if *field_name == name => Some(*value),
        Field::Text(_) | Field::Bool(_) | Field::Other => None,
    })
}

/// The version of the unifi package in the *.dpkg.status entry of an
/// installer's archive; None when it has no such entry, as 5.x installers
/// have not.
pub fn bundled_network(archive: &zipread::Archive) -> Result<Option<String>> {
    let Some(entry) = archive
        .entries()
        .iter()
        .find(|entry| entry.name.ends_with(".dpkg.status"))
    else {
        return Ok(None);
    };
    let mut text = String::new();
    archive
        .reader(entry)?
        .read_to_string(&mut text)
        .context(|| format!("read {}", entry.name))?;
    for block in text.split("\n\n") {
        if block.lines().any(|line| line == "Package: unifi")
            && let Some(version) = block
                .lines()
                .find_map(|line| line.strip_prefix("Version: "))
        {
            return Ok(Some(version.trim().to_string()));
        }
    }
    Err(Error::new(format!("{} lists no unifi package", entry.name)))
}

/// Where `path`'s data lies before UniFi OS runs: its own volume, or its
/// folder `key` under appdata.
fn store(appdata: &Path, mounts: &Mounts, key: &str, path: &str) -> PathBuf {
    if mounts.is_mount_point(Path::new(path)) {
        PathBuf::from(path)
    } else {
        appdata.join(key)
    }
}

/// The folders UniFi Network keeps its data in, before UniFi OS runs: 6.x
/// builds' /data/unifi/data and 5.x builds' /var/lib/unifi.
fn network_data_dirs(appdata: &Path, mounts: &Mounts) -> [PathBuf; 2] {
    [
        store(appdata, mounts, "data", "/data")
            .join("unifi")
            .join("data"),
        store(appdata, mounts, "var_lib_unifi", "/var/lib/unifi"),
    ]
}

/// The folders UniFi Network's MongoDB may keep its database in: the db
/// folder of each data folder, and /var/lib/mongodb, which the installers'
/// mounts.json lists.
fn database_dirs(appdata: &Path, mounts: &Mounts) -> [PathBuf; 3] {
    let [new, old] = network_data_dirs(appdata, mounts);
    [
        new.join("db"),
        old.join("db"),
        store(appdata, mounts, "var_lib_mongodb", "/var/lib/mongodb"),
    ]
}

/// Whether MongoDB has opened a database in `dir`: it makes mongod.lock in
/// every database folder it opens.
fn holds_database(dir: &Path) -> Result<bool> {
    let lock = dir.join("mongod.lock");
    match fs::symlink_metadata(&lock) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Error::new(format!("{}: {error}", lock.display()))),
    }
}

/// The newest .unf in the backup/autobackup folders of UniFi Network's data
/// folders, by when it was last written.
fn newest_autobackup(data_dirs: &[PathBuf]) -> Result<Option<PathBuf>> {
    let mut newest: Option<(SystemTime, PathBuf)> = None;
    for data in data_dirs {
        let dir = data.join("backup").join("autobackup");
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(Error::new(format!("{}: {error}", dir.display()))),
        };
        for entry in entries {
            let path = entry.context(|| format!("list {}", dir.display()))?.path();
            if path.extension().is_none_or(|ext| ext != "unf") {
                continue;
            }
            let written = fs::metadata(&path)
                .and_then(|meta| meta.modified())
                .context(|| format!("read when {} was written", path.display()))?;
            if newest.as_ref().is_none_or(|(top, _)| written > *top) {
                newest = Some((written, path));
            }
        }
    }
    Ok(newest.map(|(_, path)| path))
}

/// The backup waiting to be imported: the file UNIFIOS_IMPORT_FILE names, or
/// the one .unf in appdata/import.
pub fn import_file(named: Option<&str>, appdata: &Path) -> Result<Option<PathBuf>> {
    if let Some(named) = named {
        return match fs::metadata(named) {
            Ok(meta) if meta.is_file() => Ok(Some(PathBuf::from(named))),
            Ok(_) => Err(Error::new(format!(
                "UNIFIOS_IMPORT_FILE names {named}, which is not a file"
            ))),
            Err(error) => Err(Error::new(format!(
                "UNIFIOS_IMPORT_FILE names {named}: {error}"
            ))),
        };
    }
    let dir = appdata.join("import");
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::new(format!("{}: {error}", dir.display()))),
    };
    let mut found = Vec::new();
    for entry in entries {
        let path = entry.context(|| format!("list {}", dir.display()))?.path();
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("unf"))
        {
            found.push(path);
        }
    }
    found.sort();
    if found.len() > 1 {
        let names: Vec<String> = found.iter().map(|p| p.display().to_string()).collect();
        return Err(Error::new(format!(
            "{} has {} backups in it ({}); keep only the one to import",
            dir.display(),
            found.len(),
            names.join(", ")
        )));
    }
    Ok(found.pop())
}

/// The models in words, or "no adopted devices".
fn list(models: &BTreeSet<String>) -> String {
    if models.is_empty() {
        "no adopted devices".to_string()
    } else {
        let names: Vec<&str> = models.iter().map(String::as_str).collect();
        format!("adopted {}", names.join(", "))
    }
}

/// What the start knows of UniFi Network's adopted devices: those in the
/// backup waiting to be imported, with those in the record, or else those in
/// the newest automatic backup when Network has data. Backups are decrypted
/// into `scratch` and it is removed after each.
pub fn adopted_at_start(
    appdata: &Path,
    mounts: &Mounts,
    import: Option<&Path>,
    scratch: &Path,
) -> Result<Adopted> {
    let mut models = BTreeSet::new();
    let mut from = Vec::new();
    if let Some(import) = import {
        let found = read_backup(import, scratch)
            .context(|| "the backup waiting to be imported".to_string())?;
        log(&format!(
            "the backup waiting to be imported, {}, lists {}",
            import.display(),
            list(&found)
        ));
        models.extend(found);
        from.push(import.display().to_string());
    }
    let record = record_path(appdata, mounts);
    if let Some(recorded) = read_record(&record)? {
        models.extend(recorded.adopted);
        from.push(record.display().to_string());
        return Ok(Adopted::Known {
            models,
            from: from.join(" and "),
        });
    }
    let mut holds_data = false;
    for dir in database_dirs(appdata, mounts) {
        if holds_database(&dir)? {
            holds_data = true;
            break;
        }
    }
    if holds_data {
        let data_dirs = network_data_dirs(appdata, mounts);
        let why = match newest_autobackup(&data_dirs)? {
            Some(backup) => match read_backup(&backup, scratch) {
                Ok(found) => {
                    log(&format!(
                        "no device record yet; the newest automatic backup, {}, lists {}",
                        backup.display(),
                        list(&found)
                    ));
                    models.extend(found);
                    from.push(backup.display().to_string());
                    return Ok(Adopted::Known {
                        models,
                        from: from.join(" and "),
                    });
                }
                Err(error) => error.to_string(),
            },
            None => {
                let folders: Vec<String> = data_dirs
                    .iter()
                    .map(|data| data.join("backup").join("autobackup").display().to_string())
                    .collect();
                format!("no automatic backup is in {}", folders.join(" or "))
            }
        };
        return Ok(Adopted::Unknown {
            why: format!("there is no record at {}, and {why}", record.display()),
        });
    }
    if from.is_empty() {
        Ok(Adopted::Nothing)
    } else {
        Ok(Adopted::Known {
            models,
            from: from.join(" and "),
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use aws_lc_rs::cipher::{EncryptingKey, EncryptionContext};
    use flate2::Compression;
    use flate2::write::GzEncoder;

    enum Bson<'a> {
        Text(&'a str),
        Bool(bool),
        Int64(i64),
        Doc(Vec<u8>),
        Array(Vec<u8>),
    }

    fn bson(fields: &[(&str, Bson)]) -> Vec<u8> {
        let mut body = Vec::new();
        for (name, value) in fields {
            let (kind, bytes) = match value {
                Bson::Text(text) => {
                    let mut bytes = ((text.len() + 1) as i32).to_le_bytes().to_vec();
                    bytes.extend_from_slice(text.as_bytes());
                    bytes.push(0);
                    (0x02, bytes)
                }
                Bson::Bool(value) => (0x08, vec![u8::from(*value)]),
                Bson::Int64(value) => (0x12, value.to_le_bytes().to_vec()),
                Bson::Doc(doc) => (0x03, doc.clone()),
                Bson::Array(doc) => (0x04, doc.clone()),
            };
            body.push(kind);
            body.extend_from_slice(name.as_bytes());
            body.push(0);
            body.extend_from_slice(&bytes);
        }
        let mut document = ((body.len() + 5) as i32).to_le_bytes().to_vec();
        document.extend_from_slice(&body);
        document.push(0);
        document
    }

    fn select(collection: &str) -> Vec<u8> {
        bson(&[
            ("__cmd", Bson::Text("select")),
            ("collection", Bson::Text(collection)),
        ])
    }

    fn device(model: &str, adopted: bool) -> Vec<u8> {
        let config = bson(&[("x_ssh_password", Bson::Text("secret"))]);
        let ports = bson(&[("0", Bson::Int64(1))]);
        bson(&[
            ("mac", Bson::Text("00:00:00:00:00:01")),
            ("config", Bson::Doc(config)),
            ("adopted", Bson::Bool(adopted)),
            ("port_table", Bson::Array(ports)),
            ("model", Bson::Text(model)),
        ])
    }

    fn dump() -> Vec<u8> {
        [
            select("site"),
            bson(&[("name", Bson::Text("default"))]),
            select("device"),
            device("UGW3", true),
            device("US8P60", true),
            device("U7PG2", false),
            select("user"),
            bson(&[
                ("model", Bson::Text("UGWXG")),
                ("adopted", Bson::Bool(true)),
            ]),
        ]
        .concat()
    }

    #[test]
    fn reads_the_adopted_models_from_a_database_dump() {
        let found = adopted_in_dump(dump().as_slice()).unwrap();
        let expected: BTreeSet<String> = ["UGW3", "US8P60"].map(String::from).into();
        assert_eq!(found, expected);
    }

    #[test]
    fn refuses_a_dump_that_selects_no_collection() {
        let stray = device("UGW3", true);
        assert!(adopted_in_dump(stray.as_slice()).is_err());
        assert!(adopted_in_dump(&b""[..]).is_err());
    }

    #[test]
    fn refuses_a_damaged_document() {
        let mut document = device("UGW3", true);
        let last = document.len() - 1;
        document[last] = 7;
        assert!(top_fields(&document).is_err());
        let mut short = select("device");
        short.truncate(short.len() - 3);
        assert!(adopted_in_dump(short.as_slice()).is_err());
    }

    /// `zip` encrypted as UniFi Network encrypts a .unf backup.
    pub(crate) fn encrypted_backup(zip: &[u8]) -> Vec<u8> {
        let mut data = zip.to_vec();
        data.resize(zip.len().div_ceil(AES_BLOCK) * AES_BLOCK, 0);
        let key = EncryptingKey::cbc(UnboundCipherKey::new(&AES_128, BACKUP_KEY).unwrap()).unwrap();
        key.less_safe_encrypt(
            &mut data,
            EncryptionContext::Iv128(FixedLength::from(BACKUP_IV)),
        )
        .unwrap();
        data
    }

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn reads_the_network_version_a_backup_was_made_by() {
        let dir = crate::scratch::folder("backup-version");
        let unf = dir.join("network.unf");
        let scratch = dir.join("decrypted.zip");
        let zip = crate::zipread::tests::stored_zip(b"", "version", b"10.6.109\n");
        fs::write(&unf, encrypted_backup(&zip)).unwrap();
        assert_eq!(network_version(&unf, &scratch).unwrap(), "10.6.109");
        assert!(!scratch.exists());
        let entries: [(&str, &[u8]); 2] = [("version", b"7.2.92"), ("db.gz", b"")];
        fs::write(
            &unf,
            encrypted_backup(&crate::unfzip::tests::network_zip(&entries)),
        )
        .unwrap();
        assert_eq!(network_version(&unf, &scratch).unwrap(), "7.2.92");
        let refused: [&[u8]; 4] = [b"10.6", b"10.06.1", b"ten", b"10.6.109.1"];
        for written in refused {
            let zip = crate::zipread::tests::stored_zip(b"", "version", written);
            fs::write(&unf, encrypted_backup(&zip)).unwrap();
            assert!(network_version(&unf, &scratch).is_err());
            assert!(!scratch.exists());
        }
        let zip = crate::zipread::tests::stored_zip(b"", "db.gz", b"");
        fs::write(&unf, encrypted_backup(&zip)).unwrap();
        assert!(network_version(&unf, &scratch).is_err());
    }

    #[test]
    fn reads_a_backup_and_removes_the_decrypted_copy() {
        let dir = crate::scratch::folder("backup");
        let zip = crate::zipread::tests::stored_zip(b"", "db.gz", &gzip(&dump()));
        let unf = dir.join("network.unf");
        fs::write(&unf, encrypted_backup(&zip)).unwrap();
        let scratch = dir.join("decrypted.zip");
        let found = read_backup(&unf, &scratch).unwrap();
        assert!(found.contains("UGW3"));
        assert!(!scratch.exists());
        fs::write(&unf, &encrypted_backup(&zip)[..40]).unwrap();
        assert!(read_backup(&unf, &scratch).is_err());
        assert!(!scratch.exists());
    }

    #[test]
    fn reads_what_a_start_can_know_of_the_adopted_devices() {
        let appdata = crate::scratch::folder("adopted-at-start");
        let mountinfo = format!("1 0 0:1 / {} rw - ext4 /dev/sda1 rw\n", appdata.display());
        let mounts = Mounts::parse(&mountinfo).unwrap();
        let scratch = appdata.join("decrypted.zip");
        let read = || adopted_at_start(&appdata, &mounts, None, &scratch).unwrap();
        assert_eq!(read(), Adopted::Nothing);

        let db = appdata.join("data").join("unifi").join("data").join("db");
        fs::create_dir_all(&db).unwrap();
        fs::write(db.join("mongod.lock"), "").unwrap();
        assert!(matches!(read(), Adopted::Unknown { .. }));

        let autobackup = appdata
            .join("data")
            .join("unifi")
            .join("data")
            .join("backup")
            .join("autobackup");
        fs::create_dir_all(&autobackup).unwrap();
        let zip = crate::zipread::tests::stored_zip(b"", "db.gz", &gzip(&dump()));
        fs::write(
            autobackup.join("autobackup_10.6.109.unf"),
            encrypted_backup(&zip),
        )
        .unwrap();
        let Adopted::Known { models, .. } = read() else {
            panic!("the automatic backup was not read");
        };
        assert!(models.contains("UGW3"));
        assert!(!scratch.exists());

        let seen_only = Record {
            adopted: BTreeSet::new(),
            seen: ["UGW3".to_string()].into(),
        };
        write_record(&record_path(&appdata, &mounts), &seen_only).unwrap();
        let Adopted::Known { models, from } = read() else {
            panic!("the record was not read");
        };
        assert!(models.is_empty());
        assert!(from.ends_with("adopted-devices.json"));
    }

    #[test]
    fn limits_network_below_the_first_version_without_an_adopted_device() {
        let known = |models: &[&str]| Adopted::Known {
            models: models.iter().map(|m| m.to_string()).collect(),
            from: "test".to_string(),
        };
        let limit_ugw3 = limit(&known(&["US8P60", "UGW3"])).unwrap().unwrap();
        assert_eq!(limit_ugw3.below, "11.0.0");
        assert_eq!(limit_ugw3.devices, ["UGW3"]);
        assert_eq!(limit_ugw3.devices_text(), "the adopted UGW3");
        assert_eq!(limit(&known(&["US8P60"])).unwrap(), None);
        assert_eq!(limit(&Adopted::Nothing).unwrap(), None);
        let unknown = limit(&Adopted::Unknown {
            why: "no record".to_string(),
        })
        .unwrap()
        .unwrap();
        assert_eq!(unknown.below, "11.0.0");
        assert_eq!(unknown.devices.len(), DROPPED.len());
        assert!(unknown.devices_text().contains("no record"));
    }

    #[test]
    fn reads_the_device_list_after_its_mark() {
        assert!(ADOPTED_QUERY.contains(ADOPTED_MARK));
        let output = "WARNING: some notice\nunifios-adopted [\"UGW3\",\"US8P60\"]\n";
        let found = adopted_in_output(output).unwrap();
        assert_eq!(found.len(), 2);
        assert!(adopted_in_output("unifios-adopted []").unwrap().is_empty());
        assert!(adopted_in_output("connection refused").is_err());
    }

    #[test]
    fn keeps_and_compares_the_record() {
        let dir = crate::scratch::folder("device-record");
        let path = dir.join("adopted-devices.json");
        assert_eq!(read_record(&path).unwrap(), None);
        let record = Record {
            adopted: ["US8P60"].map(String::from).into(),
            seen: ["UGW3", "US8P60"].map(String::from).into(),
        };
        write_record(&path, &record).unwrap();
        assert_eq!(read_record(&path).unwrap(), Some(record));
        fs::write(&path, "{\n  \"adopted\": [\n    \"UGW3\"\n  ]\n}").unwrap();
        let earlier = read_record(&path).unwrap().unwrap();
        assert!(earlier.seen.is_empty());
        assert!(earlier.known().contains("UGW3"));
        assert_eq!(
            describe(&Record {
                adopted: ["US8P60"].map(String::from).into(),
                seen: ["UGW3"].map(String::from).into(),
            }),
            "UniFi Network has adopted US8P60 and sees UGW3, not adopted; UniFi Network 11.0.0 and later no longer support UGW3"
        );
        assert_eq!(
            describe(&Record::default()),
            "UniFi Network has adopted no devices"
        );
    }

    #[test]
    fn reads_the_network_devices_unifi_core_lists() {
        let list = serde_json::json!({
            "unifiOS": [{"shortname": "UOSSERVER", "source": "unifiOS"}],
            "network": [
                {"model": "USG 3P", "shortname": "UGW3", "isManaged": false, "source": "network"},
                {"model": "US8P60", "isManaged": true, "source": "network"},
                {"model": "U6LR", "shortname": "UALR6", "source": "protect"}
            ]
        });
        let seen = seen_in(&list).unwrap();
        assert_eq!(seen, ["UGW3", "US8P60"].map(String::from).into());
        assert!(
            seen_in(&serde_json::json!({"unifiOS": []}))
                .unwrap()
                .is_empty()
        );
        assert!(seen_in(&serde_json::json!({"network": {}})).is_err());
    }

    #[test]
    fn finds_the_one_backup_waiting_to_be_imported() {
        let appdata = crate::scratch::folder("import");
        assert_eq!(import_file(None, &appdata).unwrap(), None);
        let folder = appdata.join("import");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("notes.txt"), "x").unwrap();
        assert_eq!(import_file(None, &appdata).unwrap(), None);
        fs::write(folder.join("a.unf"), "x").unwrap();
        assert_eq!(
            import_file(None, &appdata).unwrap(),
            Some(folder.join("a.unf"))
        );
        fs::write(folder.join("b.UNF"), "x").unwrap();
        assert!(import_file(None, &appdata).is_err());
        let named = folder.join("a.unf");
        let named = named.to_str().unwrap();
        assert_eq!(
            import_file(Some(named), &appdata).unwrap(),
            Some(PathBuf::from(named))
        );
        assert!(import_file(Some(folder.to_str().unwrap()), &appdata).is_err());
    }

    #[test]
    fn reads_the_unifi_package_version_from_an_installers_status() {
        let dir = crate::scratch::folder("dpkg-status");
        let status = "Package: base-files\nVersion: 13.8\n\nPackage: unifi\nStatus: install ok installed\nVersion: 10.6.109-36013-1\n";
        let zip = crate::zipread::tests::stored_zip(b"program", "x.dpkg.status", status.as_bytes());
        let path = dir.join("installer");
        fs::write(&path, zip).unwrap();
        let archive = zipread::Archive::open(&path).unwrap();
        assert_eq!(
            bundled_network(&archive).unwrap().as_deref(),
            Some("10.6.109-36013-1")
        );
        let none = dir.join("old-installer");
        fs::write(
            &none,
            crate::zipread::tests::stored_zip(b"", "mounts.json", b"{}"),
        )
        .unwrap();
        assert_eq!(
            bundled_network(&zipread::Archive::open(&none).unwrap()).unwrap(),
            None
        );
    }

    #[test]
    fn decrypts_into_a_file_only_its_owner_can_read() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::scratch::folder("decrypt-mode");
        let zip = crate::zipread::tests::stored_zip(b"", "version", b"10.6.109");
        let unf = dir.join("network.unf");
        fs::write(&unf, encrypted_backup(&zip)).unwrap();
        let scratch = dir.join("decrypted.zip");
        fs::write(&scratch, b"left from before").unwrap();
        decrypt_backup(&unf, &scratch).unwrap();
        assert_eq!(
            fs::metadata(&scratch).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(fs::read(&scratch).unwrap().starts_with(&zip));
    }

    #[test]
    fn reads_a_backup_as_unifi_network_writes_one() {
        let dir = crate::scratch::folder("network-backup");
        let db = gzip(&dump());
        let entries: [(&str, &[u8]); 4] = [
            ("version", b"10.6.109"),
            ("format", b"bson"),
            ("sites/", b""),
            ("db.gz", &db),
        ];
        let unf = dir.join("network.unf");
        fs::write(
            &unf,
            encrypted_backup(&crate::unfzip::tests::network_zip(&entries)),
        )
        .unwrap();
        let found = read_backup(&unf, &dir.join("decrypted.zip")).unwrap();
        assert!(found.contains("UGW3"));
    }
}
