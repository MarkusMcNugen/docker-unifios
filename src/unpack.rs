//! Applies image layers onto the container's root the way Docker's overlay
//! storage shows them: layer by layer, each layer's whiteouts first removing
//! what the layers below it left, then its entries replacing what is there.
//! Owners are numeric; regular files keep setuid and setgid bits only where
//! the rules name them, and every other mode is written as the layer gives
//! it. Extended attributes such as file capabilities are set after the
//! owner (which would clear them), and directory times are set once the
//! layer is complete. Paths Docker manages, our own files, and persistent
//! storage that already holds data are never written.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, BufReader, Read};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, chown, lchown, symlink};
use std::path::{Component, Path, PathBuf};

use flate2::read::GzDecoder;
use rustix::fs::{AtFlags, CWD, FileType, Mode, Timespec, Timestamps, XattrFlags};
use tar::EntryType;

use crate::error::{Context, Error, Result};
use crate::oci::Layer;

/// What may be written where, relative to the root.
#[derive(Debug, Default)]
pub struct Rules {
    /// Never written or removed: Docker's mounts and our own files.
    pub skip: Vec<PathBuf>,
    /// Ubiquiti's persistent paths, each with whether the image's content
    /// may be written into it, which it may only while it was empty.
    pub persistent: Vec<(PathBuf, bool)>,
    /// Regular files that keep their setuid and setgid bits; every other
    /// regular file is written without them.
    pub keep_setid: Vec<PathBuf>,
}

#[derive(Debug, Default)]
pub struct Counts {
    pub written: u64,
    pub whiteouts: u64,
    pub skipped: u64,
    /// Regular files written without the setuid or setgid bits the layer
    /// gave them.
    pub setid_removed: BTreeSet<PathBuf>,
}

const SETID: u32 = 0o6000;

enum Decision {
    Write,
    Skip,
    /// The persistent path itself, which is never replaced.
    PersistentRoot {
        seed: bool,
    },
}

impl Rules {
    fn decide(&self, rel: &Path) -> Decision {
        if self.skip.iter().any(|s| rel.starts_with(s)) {
            return Decision::Skip;
        }
        for (path, seed) in &self.persistent {
            if rel == path {
                return Decision::PersistentRoot { seed: *seed };
            }
            if rel.starts_with(path) {
                return if *seed {
                    Decision::Write
                } else {
                    Decision::Skip
                };
            }
        }
        Decision::Write
    }

    fn may_change(&self, rel: &Path) -> bool {
        matches!(self.decide(rel), Decision::Write)
    }
}

/// A layer entry's path made relative, refusing anything that climbs out.
fn relative(path: &Path) -> Result<PathBuf> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::RootDir | Component::ParentDir | Component::Prefix(_) => {
                return Err(Error::new(format!(
                    "layer entry {} leaves the root",
                    path.display()
                )));
            }
        }
    }
    Ok(out)
}

fn open_layer(path: &Path) -> Result<Box<dyn Read>> {
    let mut magic = [0u8; 4];
    let n = File::open(path)
        .and_then(|mut file| file.read(&mut magic))
        .context(|| format!("read layer {}", path.display()))?;
    let reader = BufReader::with_capacity(
        1 << 20,
        File::open(path).context(|| format!("open layer {}", path.display()))?,
    );
    match magic[..n] {
        [0x1f, 0x8b, ..] => Ok(Box::new(GzDecoder::new(reader))),
        [0x28, 0xb5, 0x2f, 0xfd] => Err(Error::new(format!(
            "layer {} is zstd-compressed, which this unpacker does not read",
            path.display()
        ))),
        _ => Ok(Box::new(reader)),
    }
}

/// Removes whatever is at `path`, a directory with its contents.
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

fn set_time(path: &Path, mtime: u64) -> Result<()> {
    let seconds =
        i64::try_from(mtime).context(|| format!("the time {mtime} of {}", path.display()))?;
    let at = Timespec {
        tv_sec: seconds,
        tv_nsec: 0,
    };
    rustix::fs::utimensat(
        CWD,
        path,
        &Timestamps {
            last_access: at,
            last_modification: at,
        },
        AtFlags::SYMLINK_NOFOLLOW,
    )
    .context(|| format!("set the time of {}", path.display()))
}

struct Meta {
    mode: u32,
    uid: u32,
    gid: u32,
    mtime: u64,
    xattrs: Vec<(String, Vec<u8>)>,
}

fn meta_of<R: Read>(entry: &mut tar::Entry<'_, R>, rel: &Path) -> Result<Meta> {
    let what = || format!("layer entry {}", rel.display());
    let header = entry.header();
    let mode = header.mode().context(what)?;
    let uid = u32::try_from(header.uid().context(what)?).context(what)?;
    let gid = u32::try_from(header.gid().context(what)?).context(what)?;
    let mtime = header.mtime().context(what)?;
    let mut xattrs = Vec::new();
    if let Some(extensions) = entry.pax_extensions().context(what)? {
        for extension in extensions {
            let extension = extension.context(what)?;
            let key = extension.key().context(what)?;
            if let Some(name) = key.strip_prefix("SCHILY.xattr.") {
                xattrs.push((name.to_string(), extension.value_bytes().to_vec()));
            }
        }
    }
    Ok(Meta {
        mode,
        uid,
        gid,
        mtime,
        xattrs,
    })
}

fn set_xattrs(path: &Path, meta: &Meta) -> Result<()> {
    for (name, value) in &meta.xattrs {
        rustix::fs::lsetxattr(path, name.as_str(), value, XattrFlags::empty())
            .context(|| format!("set {name} on {}", path.display()))?;
    }
    Ok(())
}

fn finish(path: &Path, meta: &Meta) -> Result<()> {
    lchown(path, Some(meta.uid), Some(meta.gid)).context(|| format!("chown {}", path.display()))?;
    fs::set_permissions(path, Permissions::from_mode(meta.mode))
        .context(|| format!("chmod {}", path.display()))?;
    set_xattrs(path, meta)?;
    set_time(path, meta.mtime)
}

/// Applies `layers` in order onto `root`.
pub fn apply(layers: &[Layer], root: &Path, rules: &Rules) -> Result<Counts> {
    let mut counts = Counts::default();
    for (n, layer) in layers.iter().enumerate() {
        if n > 0 {
            whiteouts(layer, root, rules, &mut counts)?;
        }
        entries(layer, root, rules, &mut counts)?;
        crate::log(&format!(
            "applied layer {} of {} ({}): {} entries written, {} whiteouts, {} left alone",
            n + 1,
            layers.len(),
            layer.digest,
            counts.written,
            counts.whiteouts,
            counts.skipped
        ));
    }
    Ok(counts)
}

fn whiteouts(layer: &Layer, root: &Path, rules: &Rules, counts: &mut Counts) -> Result<()> {
    let mut archive = tar::Archive::new(open_layer(&layer.path)?);
    for entry in archive
        .entries()
        .context(|| format!("read layer {}", layer.digest))?
    {
        let entry = entry.context(|| format!("read layer {}", layer.digest))?;
        let rel = relative(
            &entry
                .path()
                .context(|| format!("an entry of layer {}", layer.digest))?,
        )?;
        let Some(name) = rel.file_name().and_then(OsStr::to_str) else {
            continue;
        };
        if name == ".wh..wh..opq" {
            let Some(parent) = rel.parent() else {
                return Err(Error::new(format!(
                    "opaque whiteout {} names no directory",
                    rel.display()
                )));
            };
            let dir = parent.to_path_buf();
            let full = root.join(&dir);
            if full.is_dir() {
                for child in fs::read_dir(&full).context(|| format!("list {}", full.display()))? {
                    let child = child.context(|| format!("list {}", full.display()))?;
                    if rules.may_change(&dir.join(child.file_name())) {
                        remove_any(&child.path())?;
                    } else {
                        counts.skipped += 1;
                    }
                }
            }
            counts.whiteouts += 1;
        } else if let Some(hidden) = name.strip_prefix(".wh.") {
            let target = rel.with_file_name(hidden);
            if rules.may_change(&target) {
                remove_any(&root.join(&target))?;
                counts.whiteouts += 1;
            } else {
                counts.skipped += 1;
            }
        }
    }
    Ok(())
}

fn make_dir(target: &Path) -> Result<()> {
    match fs::symlink_metadata(target) {
        Ok(existing) if existing.is_dir() => Ok(()),
        Ok(_) => {
            fs::remove_file(target).context(|| format!("remove {}", target.display()))?;
            fs::create_dir(target).context(|| format!("create {}", target.display()))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(target).context(|| format!("create {}", target.display()))
        }
        Err(error) => Err(Error::new(format!("{}: {error}", target.display()))),
    }
}

fn entries(layer: &Layer, root: &Path, rules: &Rules, counts: &mut Counts) -> Result<()> {
    let mut dirs: Vec<(PathBuf, u64)> = Vec::new();
    let mut archive = tar::Archive::new(open_layer(&layer.path)?);
    for entry in archive
        .entries()
        .context(|| format!("read layer {}", layer.digest))?
    {
        let mut entry = entry.context(|| format!("read layer {}", layer.digest))?;
        let rel = relative(
            &entry
                .path()
                .context(|| format!("an entry of layer {}", layer.digest))?,
        )?;
        let Some(name) = rel.file_name().and_then(OsStr::to_str) else {
            continue;
        };
        if name.starts_with(".wh.") {
            continue;
        }
        let kind = entry.header().entry_type();
        if matches!(
            kind,
            EntryType::XGlobalHeader
                | EntryType::XHeader
                | EntryType::GNULongName
                | EntryType::GNULongLink
        ) {
            continue;
        }
        let target = root.join(&rel);
        match rules.decide(&rel) {
            Decision::Skip => {
                counts.skipped += 1;
                continue;
            }
            Decision::PersistentRoot { seed } => {
                if seed && kind.is_dir() {
                    let meta = meta_of(&mut entry, &rel)?;
                    chown(&target, Some(meta.uid), Some(meta.gid))
                        .context(|| format!("chown {}", target.display()))?;
                    fs::set_permissions(&target, Permissions::from_mode(meta.mode))
                        .context(|| format!("chmod {}", target.display()))?;
                }
                counts.skipped += 1;
                continue;
            }
            Decision::Write => {}
        }
        let mut meta = meta_of(&mut entry, &rel)?;
        match kind {
            EntryType::Directory => {
                make_dir(&target)?;
                lchown(&target, Some(meta.uid), Some(meta.gid))
                    .context(|| format!("chown {}", target.display()))?;
                fs::set_permissions(&target, Permissions::from_mode(meta.mode))
                    .context(|| format!("chmod {}", target.display()))?;
                set_xattrs(&target, &meta)?;
                dirs.push((target, meta.mtime));
            }
            EntryType::Regular | EntryType::Continuous => {
                remove_any(&target)?;
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&target)
                    .context(|| format!("create {}", target.display()))?;
                io::copy(&mut entry, &mut file)
                    .context(|| format!("write {}", target.display()))?;
                drop(file);
                if meta.mode & SETID != 0 && !rules.keep_setid.contains(&rel) {
                    meta.mode &= !SETID;
                    counts.setid_removed.insert(rel.clone());
                }
                finish(&target, &meta)?;
            }
            EntryType::Symlink => {
                let link = entry
                    .link_name()
                    .context(|| format!("the target of {}", rel.display()))?
                    .ok_or_else(|| Error::new(format!("symlink {} has no target", rel.display())))?
                    .into_owned();
                remove_any(&target)?;
                symlink(&link, &target)
                    .context(|| format!("link {} to {}", target.display(), link.display()))?;
                lchown(&target, Some(meta.uid), Some(meta.gid))
                    .context(|| format!("chown {}", target.display()))?;
                set_time(&target, meta.mtime)?;
            }
            EntryType::Link => {
                let link = entry
                    .link_name()
                    .context(|| format!("the target of {}", rel.display()))?
                    .ok_or_else(|| {
                        Error::new(format!("hard link {} has no target", rel.display()))
                    })?;
                let source = root.join(relative(&link)?);
                remove_any(&target)?;
                fs::hard_link(&source, &target)
                    .context(|| format!("link {} to {}", target.display(), source.display()))?;
            }
            EntryType::Fifo => {
                remove_any(&target)?;
                rustix::fs::mknodat(
                    CWD,
                    &target,
                    FileType::Fifo,
                    Mode::from_raw_mode(meta.mode & 0o7777),
                    0,
                )
                .context(|| format!("create {}", target.display()))?;
                finish(&target, &meta)?;
            }
            EntryType::Char | EntryType::Block => {
                let header = entry.header();
                let number = |n: io::Result<Option<u32>>| -> Result<u32> {
                    n.context(|| format!("the device number of {}", rel.display()))?
                        .ok_or_else(|| {
                            Error::new(format!("device {} has no device number", rel.display()))
                        })
                };
                let device = rustix::fs::makedev(
                    number(header.device_major())?,
                    number(header.device_minor())?,
                );
                let file_type = if matches!(kind, EntryType::Char) {
                    FileType::CharacterDevice
                } else {
                    FileType::BlockDevice
                };
                remove_any(&target)?;
                rustix::fs::mknodat(
                    CWD,
                    &target,
                    file_type,
                    Mode::from_raw_mode(meta.mode & 0o7777),
                    device,
                )
                .context(|| format!("create {}", target.display()))?;
                finish(&target, &meta)?;
            }
            other => {
                return Err(Error::new(format!(
                    "layer entry {} has type {other:?}, which is not unpacked",
                    rel.display()
                )));
            }
        }
        counts.written += 1;
    }
    for (dir, mtime) in dirs.iter().rev() {
        set_time(dir, *mtime)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_paths_that_climb_out() {
        assert!(relative(Path::new("../etc/passwd")).is_err());
        assert!(relative(Path::new("/etc/passwd")).is_err());
        assert_eq!(
            relative(Path::new("./usr/bin")).unwrap(),
            PathBuf::from("usr/bin")
        );
    }

    #[test]
    fn leaves_docker_mounts_and_filled_storage_alone() {
        let rules = Rules {
            skip: vec![PathBuf::from("etc/hosts"), PathBuf::from("proc")],
            persistent: vec![
                (PathBuf::from("data"), false),
                (PathBuf::from("persistent"), true),
            ],
            keep_setid: Vec::new(),
        };
        assert!(!rules.may_change(Path::new("etc/hosts")));
        assert!(!rules.may_change(Path::new("proc/1")));
        assert!(rules.may_change(Path::new("etc/hostname.d")));
        assert!(!rules.may_change(Path::new("data/uos_uuid")));
        assert!(rules.may_change(Path::new("persistent/.config")));
        assert!(matches!(
            rules.decide(Path::new("data")),
            Decision::PersistentRoot { seed: false }
        ));
    }

    #[test]
    fn keeps_setuid_and_setgid_only_on_the_files_the_rules_name() {
        use std::os::unix::fs::MetadataExt;

        let base = std::env::temp_dir().join(format!("unifios-unpack-{}", std::process::id()));
        remove_any(&base).unwrap();
        let root = base.join("root");
        fs::create_dir_all(&root).unwrap();
        let owner = fs::metadata(&base).unwrap();
        let layer_path = base.join("layer.tar");
        let mut builder = tar::Builder::new(File::create(&layer_path).unwrap());
        for (path, kind, mode) in [
            ("usr/bin", EntryType::Directory, 0o755),
            ("var/log/journal", EntryType::Directory, 0o2755),
            ("usr/bin/sudo", EntryType::Regular, 0o4755),
            ("usr/bin/passwd", EntryType::Regular, 0o4755),
            ("usr/bin/crontab", EntryType::Regular, 0o2755),
            ("usr/bin/plain", EntryType::Regular, 0o755),
        ] {
            let data: &[u8] = if kind.is_dir() { b"" } else { b"x\n" };
            let mut header = tar::Header::new_gnu();
            header.set_path(path).unwrap();
            header.set_entry_type(kind);
            header.set_mode(mode);
            header.set_uid(u64::from(owner.uid()));
            header.set_gid(u64::from(owner.gid()));
            header.set_mtime(0);
            header.set_size(data.len() as u64);
            header.set_cksum();
            builder.append(&header, data).unwrap();
        }
        builder.into_inner().unwrap();
        let rules = Rules {
            keep_setid: vec![PathBuf::from("usr/bin/sudo")],
            ..Rules::default()
        };
        let layer = Layer {
            digest: "sha256:test".into(),
            path: layer_path,
        };
        let counts = apply(&[layer], &root, &rules).unwrap();
        let mode = |p: &str| fs::metadata(root.join(p)).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode("usr/bin/sudo"), 0o4755);
        assert_eq!(mode("usr/bin/passwd"), 0o755);
        assert_eq!(mode("usr/bin/crontab"), 0o755);
        assert_eq!(mode("usr/bin/plain"), 0o755);
        assert_eq!(mode("var/log/journal"), 0o2755);
        assert_eq!(
            counts.setid_removed.into_iter().collect::<Vec<_>>(),
            [
                PathBuf::from("usr/bin/crontab"),
                PathBuf::from("usr/bin/passwd")
            ]
        );
        remove_any(&base).unwrap();
    }
}
