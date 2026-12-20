//! What the container was started with: its mounts, read from
//! /proc/self/mountinfo, and its cgroup mode. In Docker's private cgroup
//! namespace the cgroup tree is the container's own subtree, mounted
//! read-only; it is remounted read-write with SYS_ADMIN. In the host's
//! namespace the tree must already be mounted read-write. Either way
//! SYS_ADMIN then leaves every capability set, the bounding set included,
//! so nothing started afterwards can regain it.

use std::fs;
use std::path::{Path, PathBuf};

use caps::{CapSet, Capability};
use rustix::mount::MountFlags;

use crate::error::{Context, Error, Result};

#[derive(Debug, Clone)]
pub struct MountPoint {
    pub path: PathBuf,
    pub fs_type: String,
    pub options: Vec<String>,
}

#[derive(Debug)]
pub struct Mounts {
    points: Vec<MountPoint>,
}

/// Decodes mountinfo's byte escapes: a backslash and three octal digits, the
/// first 0 to 3, as the kernel writes for a space, tab, newline or backslash.
fn unescape(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if let [b'\\', a @ b'0'..=b'3', b @ b'0'..=b'7', c @ b'0'..=b'7', ..] = bytes[i..] {
            out.push((a - b'0') * 64 + (b - b'0') * 8 + (c - b'0'));
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Mounts {
    pub fn read() -> Result<Self> {
        let text = fs::read_to_string("/proc/self/mountinfo")
            .context(|| "read /proc/self/mountinfo".to_string())?;
        Self::parse(&text)
    }

    pub(crate) fn parse(text: &str) -> Result<Self> {
        let mut points = Vec::new();
        for line in text.lines() {
            let fields: Vec<&str> = line.split(' ').collect();
            let separator = fields.iter().position(|f| *f == "-").ok_or_else(|| {
                Error::new(format!("mountinfo line without its separator: {line}"))
            })?;
            let (Some(path), Some(options), Some(fs_type)) =
                (fields.get(4), fields.get(5), fields.get(separator + 1))
            else {
                return Err(Error::new(format!("short mountinfo line: {line}")));
            };
            points.push(MountPoint {
                path: PathBuf::from(unescape(path)),
                fs_type: (*fs_type).to_string(),
                options: options.split(',').map(str::to_string).collect(),
            });
        }
        Ok(Self { points })
    }

    /// The mount at `path`, the most recent one when several are stacked.
    pub fn at(&self, path: &Path) -> Option<&MountPoint> {
        self.points.iter().rev().find(|m| m.path == path)
    }

    pub fn is_mount_point(&self, path: &Path) -> bool {
        self.at(path).is_some()
    }

    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.points.iter().map(|m| m.path.as_path())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CgroupMode {
    /// Docker's private cgroup namespace: the container sees its own subtree.
    Private,
    /// The host's namespace with the host's tree mounted read-write.
    Host,
}

fn own_cgroup() -> Result<String> {
    let text =
        fs::read_to_string("/proc/self/cgroup").context(|| "read /proc/self/cgroup".to_string())?;
    text.lines()
        .find_map(|line| line.strip_prefix("0::"))
        .map(str::to_string)
        .ok_or_else(|| {
            Error::new("this host uses cgroup v1, which UniFi OS Server's systemd cannot run under")
        })
}

/// The per-mount restrictions to keep when remounting.
fn remount_flags(options: &[String]) -> MountFlags {
    let mut flags = MountFlags::empty();
    for option in options {
        match option.as_str() {
            "nosuid" => flags |= MountFlags::NOSUID,
            "nodev" => flags |= MountFlags::NODEV,
            "noexec" => flags |= MountFlags::NOEXEC,
            "relatime" => flags |= MountFlags::RELATIME,
            "noatime" => flags |= MountFlags::NOATIME,
            "nodiratime" => flags |= MountFlags::NODIRATIME,
            "ro" | "rw" => {}
            other => crate::log(&format!(
                "the cgroup mount's option {other} is not carried into the remount"
            )),
        }
    }
    flags
}

/// Makes the cgroup tree writable for systemd, then drops SYS_ADMIN for good.
pub fn prepare_cgroups(mounts: &Mounts) -> Result<CgroupMode> {
    let cgroup_root = Path::new("/sys/fs/cgroup");
    let mount = mounts
        .at(cgroup_root)
        .ok_or_else(|| Error::new("/sys/fs/cgroup is not mounted"))?;
    if mount.fs_type != "cgroup2" {
        return Err(Error::new(format!(
            "/sys/fs/cgroup is {}, not cgroup2; UniFi OS Server's systemd needs cgroup v2",
            mount.fs_type
        )));
    }
    let writable = mount.options.iter().any(|o| o == "rw");
    let mode = if own_cgroup()? == "/" {
        CgroupMode::Private
    } else {
        CgroupMode::Host
    };
    match (mode, writable) {
        (_, true) => {}
        (CgroupMode::Private, false) => {
            rustix::mount::mount_remount(cgroup_root, remount_flags(&mount.options), "")
                .map_err(|errno| Error::new(remount_refusal(errno)))?;
            let after = Mounts::read()?;
            if !after
                .at(cgroup_root)
                .is_some_and(|m| m.options.iter().any(|o| o == "rw"))
            {
                return Err(Error::new(
                    "/sys/fs/cgroup is still read-only after the remount",
                ));
            }
        }
        (CgroupMode::Host, false) => {
            return Err(Error::new(
                "the container shares the host's cgroup namespace but /sys/fs/cgroup is read-only; \
                 mount it with -v /sys/fs/cgroup:/sys/fs/cgroup:rw, or use the private namespace with --cap-add SYS_ADMIN",
            ));
        }
    }
    drop_sys_admin()?;
    Ok(mode)
}

fn drop_sys_admin() -> Result<()> {
    let cap = Capability::CAP_SYS_ADMIN;
    for set in [
        CapSet::Bounding,
        CapSet::Ambient,
        CapSet::Inheritable,
        CapSet::Effective,
        CapSet::Permitted,
    ] {
        if caps::has_cap(None, set, cap).context(|| format!("read the {set:?} capability set"))? {
            caps::drop(None, set, cap)
                .context(|| format!("drop SYS_ADMIN from the {set:?} set"))?;
        }
    }
    if caps::has_cap(None, CapSet::Bounding, cap).context(|| "read the bounding set".to_string())? {
        return Err(Error::new("SYS_ADMIN is still in the bounding set"));
    }
    Ok(())
}

/// What the start says when the kernel refuses to remount the cgroup tree.
/// EACCES comes from a security module, such as the AppArmor profile Docker
/// applies on hosts with AppArmor, which refuses the mount whatever the
/// container's capabilities.
fn remount_refusal(errno: rustix::io::Errno) -> String {
    if errno == rustix::io::Errno::ACCESS {
        format!(
            "remount the container's cgroup tree read-write: {errno}; a security module refused it, \
             as Docker's AppArmor profile does on a host with AppArmor, such as Ubuntu: start the \
             container with --security-opt apparmor=unconfined"
        )
    } else {
        format!(
            "remount the container's cgroup tree read-write (start the container with --cap-add SYS_ADMIN, \
             or in the host's cgroup namespace with /sys/fs/cgroup mounted read-write): {errno}"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remount_refused_with_eacces_names_apparmor() {
        let message = remount_refusal(rustix::io::Errno::ACCESS);
        assert!(
            message.contains("--security-opt apparmor=unconfined"),
            "{message}"
        );
        assert!(!message.contains("SYS_ADMIN"), "{message}");
    }

    #[test]
    fn a_remount_refused_otherwise_names_sys_admin() {
        let message = remount_refusal(rustix::io::Errno::PERM);
        assert!(message.contains("--cap-add SYS_ADMIN"), "{message}");
        assert!(!message.contains("apparmor"), "{message}");
    }

    const SAMPLE: &str = "766 765 0:36 / /sys/fs/cgroup ro,nosuid,nodev,noexec,relatime - cgroup2 cgroup rw,nsdelegate\n\
                          801 765 0:52 /appdata/unifios /unifios rw,relatime - btrfs /dev/loop2 rw\n\
                          802 765 0:53 /x /etc/hosts rw,relatime - btrfs /dev/loop2 rw\n\
                          803 765 0:54 / /with\\040space rw - tmpfs tmpfs rw\n";

    #[test]
    fn reads_mount_points_and_options() {
        let mounts = Mounts::parse(SAMPLE).unwrap();
        let cgroup = mounts.at(Path::new("/sys/fs/cgroup")).unwrap();
        assert_eq!(cgroup.fs_type, "cgroup2");
        assert!(cgroup.options.contains(&"ro".to_string()));
        assert!(mounts.is_mount_point(Path::new("/unifios")));
        assert!(mounts.is_mount_point(Path::new("/with space")));
        assert!(!mounts.is_mount_point(Path::new("/data")));
    }

    #[test]
    fn decodes_only_byte_escapes() {
        assert_eq!(unescape("a\\040b\\134c"), "a b\\c");
        assert_eq!(unescape("a\\777b"), "a\\777b");
    }

    #[test]
    fn keeps_the_mounts_restrictions_when_remounting() {
        let options: Vec<String> = ["ro", "nosuid", "nodev", "noexec", "relatime"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            remount_flags(&options),
            MountFlags::NOSUID | MountFlags::NODEV | MountFlags::NOEXEC | MountFlags::RELATIME
        );
    }
}
