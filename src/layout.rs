//! Where Ubiquiti's persistent paths keep their data. A path with a volume
//! of its own uses it; every other one is a symlink into a folder of its own
//! under the appdata volume, made at the first start. Either is seeded with
//! the image's files only while it is empty, as podman seeds a new volume.

use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::error::{Context, Error, Result};
use crate::system::Mounts;

/// Ubiquiti's persistent paths: /data and /persistent, which its launcher
/// always mounts, and those the installer's mounts.json lists, each with
/// the name its folder takes under the appdata volume.
pub fn persistent_paths(mounts_json: &[u8]) -> Result<Vec<(String, PathBuf)>> {
    let mut out = vec![
        ("data".to_string(), PathBuf::from("/data")),
        ("persistent".to_string(), PathBuf::from("/persistent")),
    ];
    let value: Value =
        serde_json::from_slice(mounts_json).context(|| "parse mounts.json".to_string())?;
    let groups = value
        .as_object()
        .ok_or_else(|| Error::new("mounts.json is not an object"))?;
    for (group, entries) in groups {
        let entries = entries
            .as_object()
            .ok_or_else(|| Error::new(format!("mounts.json group {group} is not an object")))?;
        for (key, path) in entries {
            let path = path
                .as_str()
                .ok_or_else(|| Error::new(format!("mounts.json {group}.{key} is not a path")))?;
            if !path.starts_with('/') || path.split('/').any(|part| part == "..") {
                return Err(Error::new(format!(
                    "mounts.json {group}.{key} names {path}"
                )));
            }
            if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return Err(Error::new(format!(
                    "mounts.json key {key:?} cannot name a folder"
                )));
            }
            out.push((key.clone(), PathBuf::from(path)));
        }
    }
    Ok(out)
}

fn is_empty(dir: &Path) -> Result<bool> {
    match fs::read_dir(dir)
        .context(|| format!("list {}", dir.display()))?
        .next()
    {
        None => Ok(true),
        Some(Ok(_)) => Ok(false),
        Some(Err(error)) => Err(Error::new(format!("list {}: {error}", dir.display()))),
    }
}

fn link(store: &Path, path: &Path) -> Result<()> {
    symlink(store, path).context(|| format!("link {} to {}", path.display(), store.display()))
}

/// Prepares each persistent path and returns it relative to the root with
/// whether the image's files may be written into it.
pub fn prepare(
    appdata: &Path,
    mounts: &Mounts,
    paths: &[(String, PathBuf)],
) -> Result<Vec<(PathBuf, bool)>> {
    let appdata_mounted = mounts.is_mount_point(appdata);
    let mut rules = Vec::new();
    for (key, path) in paths {
        let rel = path
            .strip_prefix("/")
            .context(|| format!("{} is not absolute", path.display()))?
            .to_path_buf();
        if let Some(mount) = mounts.at(path) {
            if mount.fs_type == "tmpfs" {
                crate::log(&format!(
                    "warning: {} is a tmpfs the container runtime mounted, so what is kept there is lost at every restart; map a folder to {} to keep it",
                    path.display(),
                    path.display()
                ));
            }
            let seed = is_empty(path)?;
            crate::log(&format!(
                "{} is a volume of its own{}",
                path.display(),
                if seed {
                    " and empty, so it takes the image's files"
                } else {
                    ""
                }
            ));
            rules.push((rel, seed));
            continue;
        }
        if !appdata_mounted {
            return Err(Error::new(format!(
                "neither {} nor {} is a volume; map a host folder to {} so UniFi OS keeps its data",
                path.display(),
                appdata.display(),
                appdata.display()
            )));
        }
        let store = appdata.join(key);
        fs::create_dir_all(&store).context(|| format!("create {}", store.display()))?;
        let seed = is_empty(&store)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).context(|| format!("create {}", parent.display()))?;
        }
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                if fs::read_link(path).context(|| format!("read {}", path.display()))? != store {
                    fs::remove_file(path).context(|| format!("remove {}", path.display()))?;
                    link(&store, path)?;
                }
            }
            Ok(meta) if meta.is_dir() => {
                if !is_empty(path)? {
                    return Err(Error::new(format!(
                        "{} already has files in it and is neither a volume nor linked to {}",
                        path.display(),
                        store.display()
                    )));
                }
                fs::remove_dir(path).context(|| format!("remove {}", path.display()))?;
                link(&store, path)?;
            }
            Ok(_) => {
                return Err(Error::new(format!(
                    "{} is a file, not a folder",
                    path.display()
                )));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => link(&store, path)?,
            Err(error) => return Err(Error::new(format!("{}: {error}", path.display()))),
        }
        rules.push((rel, seed));
    }
    Ok(rules)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_ubiquitis_persistent_paths() {
        let json = br#"{"NETWORK":{"var_lib_unifi":"/var/lib/unifi","etc_rabbitmq_ssl":"/etc/rabbitmq/ssl"}}"#;
        let paths = persistent_paths(json).unwrap();
        let keys: Vec<&str> = paths.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            ["data", "persistent", "etc_rabbitmq_ssl", "var_lib_unifi"]
        );
    }

    #[test]
    fn refuses_paths_that_climb_or_keys_that_cannot_name_a_folder() {
        assert!(persistent_paths(br#"{"N":{"k":"/var/../etc"}}"#).is_err());
        assert!(persistent_paths(br#"{"N":{"k":"relative"}}"#).is_err());
        assert!(persistent_paths(br#"{"N":{"a/b":"/x"}}"#).is_err());
    }
}
