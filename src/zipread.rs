//! Reads a ZIP archive: the one appended to Ubiquiti's installer, or a whole
//! one such as a decrypted UniFi Network backup. The installer's archive
//! follows the installer's own program, so every offset it records is short
//! by that program's length; the shift is found from where the central
//! directory actually lies. Entries are stored or deflated, ZIP64 fields are
//! honored, and each entry's length and CRC-32 are checked when its last
//! byte is read.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use flate2::read::DeflateDecoder;

use crate::error::{Context, Error, Result};

const EOCD: u32 = 0x0605_4b50;
const ZIP64_EOCD: u32 = 0x0606_4b50;
const ZIP64_LOCATOR: u32 = 0x0706_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const LOCAL: u32 = 0x0403_4b50;
const EOCD_LEN: u64 = 22;
const MAX_COMMENT: u64 = 0xffff;

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub size: u64,
    method: u16,
    crc32: u32,
    compressed: u64,
    local_offset: u64,
}

#[derive(Debug)]
pub struct Archive {
    path: PathBuf,
    prefix: u64,
    entries: Vec<Entry>,
}

fn u16_at(b: &[u8], at: usize) -> Result<u16> {
    b.get(at..at + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| Error::new(format!("ZIP record ends before byte {}", at + 2)))
}

fn u32_at(b: &[u8], at: usize) -> Result<u32> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| Error::new(format!("ZIP record ends before byte {}", at + 4)))
}

fn u64_at(b: &[u8], at: usize) -> Result<u64> {
    let s = b
        .get(at..at + 8)
        .ok_or_else(|| Error::new(format!("ZIP record ends before byte {}", at + 8)))?;
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(s);
    Ok(u64::from_le_bytes(bytes))
}

fn read_at(file: &mut File, offset: u64, len: usize) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; len];
    file.seek(SeekFrom::Start(offset))
        .context(|| format!("seek to {offset}"))?;
    file.read_exact(&mut buf)
        .context(|| format!("read {len} bytes at {offset}"))?;
    Ok(buf)
}

/// The position of the last end-of-central-directory signature in `tail`.
fn last_eocd(tail: &[u8]) -> Option<usize> {
    let signature = EOCD.to_le_bytes();
    let last_start = tail.len().checked_sub(EOCD_LEN as usize)?;
    (0..=last_start)
        .rev()
        .find(|&i| tail[i..i + 4] == signature)
}

impl Archive {
    pub fn open(path: &Path) -> Result<Self> {
        let what = || format!("open {}", path.display());
        let mut file = File::open(path).context(what)?;
        let len = file.metadata().context(what)?.len();
        let tail_len = len.min(EOCD_LEN + MAX_COMMENT);
        let tail_start = len - tail_len;
        let tail = read_at(&mut file, tail_start, tail_len as usize)?;
        let eocd_in_tail = last_eocd(&tail)
            .ok_or_else(|| Error::new(format!("{} has no ZIP archive in it", path.display())))?;
        let eocd_pos = tail_start + eocd_in_tail as u64;
        let eocd = &tail[eocd_in_tail..];
        let mut count = u64::from(u16_at(eocd, 10)?);
        let mut cd_size = u64::from(u32_at(eocd, 12)?);
        let mut cd_offset = u64::from(u32_at(eocd, 16)?);
        let mut cd_end = eocd_pos;

        if count == 0xffff || cd_size == 0xffff_ffff || cd_offset == 0xffff_ffff {
            let locator_pos = eocd_pos
                .checked_sub(20)
                .ok_or_else(|| Error::new("ZIP64 locator missing"))?;
            let locator = read_at(&mut file, locator_pos, 20)?;
            if u32_at(&locator, 0)? != ZIP64_LOCATOR {
                return Err(Error::new("ZIP64 locator missing"));
            }
            let recorded = u64_at(&locator, 8)?;
            let record_pos = locator_pos
                .checked_sub(56)
                .ok_or_else(|| Error::new("ZIP64 end record missing"))?;
            let record = read_at(&mut file, record_pos, 56)?;
            if u32_at(&record, 0)? != ZIP64_EOCD {
                return Err(Error::new(format!(
                    "ZIP64 end record not found before its locator (recorded at {recorded})"
                )));
            }
            count = u64_at(&record, 32)?;
            cd_size = u64_at(&record, 40)?;
            cd_offset = u64_at(&record, 48)?;
            cd_end = record_pos;
        }

        let cd_start = cd_end
            .checked_sub(cd_size)
            .ok_or_else(|| Error::new("ZIP central directory is larger than the file"))?;
        let prefix = cd_start
            .checked_sub(cd_offset)
            .ok_or_else(|| Error::new("ZIP central directory lies before its recorded offset"))?;
        let cd_len =
            usize::try_from(cd_size).context(|| "ZIP central directory size".to_string())?;
        let cd = read_at(&mut file, cd_start, cd_len)?;

        let mut entries = Vec::new();
        let mut at = 0usize;
        for _ in 0..count {
            if u32_at(&cd, at)? != CENTRAL {
                return Err(Error::new(format!(
                    "ZIP central directory entry {} is damaged",
                    entries.len()
                )));
            }
            let flags = u16_at(&cd, at + 8)?;
            let method = u16_at(&cd, at + 10)?;
            let crc32 = u32_at(&cd, at + 16)?;
            let mut compressed = u64::from(u32_at(&cd, at + 20)?);
            let mut size = u64::from(u32_at(&cd, at + 24)?);
            let name_len = usize::from(u16_at(&cd, at + 28)?);
            let extra_len = usize::from(u16_at(&cd, at + 30)?);
            let comment_len = usize::from(u16_at(&cd, at + 32)?);
            let mut local_offset = u64::from(u32_at(&cd, at + 42)?);
            let name_bytes = cd
                .get(at + 46..at + 46 + name_len)
                .ok_or_else(|| Error::new("ZIP entry name ends early"))?;
            let name = String::from_utf8(name_bytes.to_vec())
                .context(|| format!("ZIP central directory entry {}'s name", entries.len()))?;
            if flags & 1 != 0 {
                return Err(Error::new(format!("ZIP entry {name} is encrypted")));
            }
            let extra = cd
                .get(at + 46 + name_len..at + 46 + name_len + extra_len)
                .ok_or_else(|| Error::new(format!("ZIP entry {name}'s extra field ends early")))?;
            if size == 0xffff_ffff || compressed == 0xffff_ffff || local_offset == 0xffff_ffff {
                let mut e = 0usize;
                while e + 4 <= extra.len() {
                    let id = u16_at(extra, e)?;
                    let field_len = usize::from(u16_at(extra, e + 2)?);
                    if id == 0x0001 {
                        let mut f = e + 4;
                        if size == 0xffff_ffff {
                            size = u64_at(extra, f)?;
                            f += 8;
                        }
                        if compressed == 0xffff_ffff {
                            compressed = u64_at(extra, f)?;
                            f += 8;
                        }
                        if local_offset == 0xffff_ffff {
                            local_offset = u64_at(extra, f)?;
                        }
                    }
                    e += 4 + field_len;
                }
            }
            entries.push(Entry {
                name,
                size,
                method,
                crc32,
                compressed,
                local_offset,
            });
            at += 46 + name_len + extra_len + comment_len;
        }
        Ok(Self {
            path: path.to_path_buf(),
            prefix,
            entries,
        })
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn entry(&self, name: &str) -> Result<&Entry> {
        self.entries
            .iter()
            .find(|e| e.name == name)
            .ok_or_else(|| Error::new(format!("the installer's archive has no {name}")))
    }

    /// A reader of one entry's uncompressed bytes. Reading to its end fails
    /// unless the length and CRC-32 match the central directory.
    pub fn reader(&self, entry: &Entry) -> Result<Box<dyn Read + Send>> {
        let mut file =
            File::open(&self.path).context(|| format!("open {}", self.path.display()))?;
        let header_pos = self.prefix + entry.local_offset;
        let header = read_at(&mut file, header_pos, 30)?;
        if u32_at(&header, 0)? != LOCAL {
            return Err(Error::new(format!(
                "ZIP local header of {} is damaged",
                entry.name
            )));
        }
        let data_pos =
            header_pos + 30 + u64::from(u16_at(&header, 26)?) + u64::from(u16_at(&header, 28)?);
        file.seek(SeekFrom::Start(data_pos))
            .context(|| format!("seek to {} data", entry.name))?;
        let raw = BufReader::with_capacity(1 << 20, file).take(entry.compressed);
        let inner: Box<dyn Read + Send> = match entry.method {
            0 => Box::new(raw),
            8 => Box::new(DeflateDecoder::new(raw)),
            other => {
                return Err(Error::new(format!(
                    "ZIP entry {} uses compression method {other}",
                    entry.name
                )));
            }
        };
        Ok(Box::new(Checked {
            inner,
            name: entry.name.clone(),
            expected_crc: entry.crc32,
            expected_len: entry.size,
            hasher: crc32fast::Hasher::new(),
            len: 0,
        }))
    }

    /// Reads a small entry whole; an entry larger than `limit` is refused.
    pub fn read_small(&self, name: &str, limit: u64) -> Result<Vec<u8>> {
        let entry = self.entry(name)?;
        if entry.size > limit {
            return Err(Error::new(format!(
                "{name} is {} bytes, more than {limit}",
                entry.size
            )));
        }
        let mut out = Vec::new();
        self.reader(entry)?
            .read_to_end(&mut out)
            .context(|| format!("read {name}"))?;
        Ok(out)
    }
}

struct Checked {
    inner: Box<dyn Read + Send>,
    name: String,
    expected_crc: u32,
    expected_len: u64,
    hasher: crc32fast::Hasher,
    len: u64,
}

impl Read for Checked {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n == 0 {
            let crc = self.hasher.clone().finalize();
            if self.len != self.expected_len || crc != self.expected_crc {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "{}: {} bytes with CRC-32 {crc:08x}, expected {} bytes with {:08x}",
                        self.name, self.len, self.expected_len, self.expected_crc
                    ),
                ));
            }
            return Ok(0);
        }
        self.hasher.update(&buf[..n]);
        self.len += n as u64;
        Ok(n)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    /// A ZIP archive with `data` stored as `name`, after `prefix`.
    pub(crate) fn stored_zip(prefix: &[u8], name: &str, data: &[u8]) -> Vec<u8> {
        let crc = crc32fast::hash(data);
        let mut archive = Vec::new();
        archive.extend_from_slice(&LOCAL.to_le_bytes());
        archive.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        archive.extend_from_slice(&crc.to_le_bytes());
        archive.extend_from_slice(&(data.len() as u32).to_le_bytes());
        archive.extend_from_slice(&(data.len() as u32).to_le_bytes());
        archive.extend_from_slice(&(name.len() as u16).to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(name.as_bytes());
        archive.extend_from_slice(data);
        let cd_offset = archive.len() as u32;
        let mut cd = Vec::new();
        cd.extend_from_slice(&CENTRAL.to_le_bytes());
        cd.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
        cd.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(name.as_bytes());
        archive.extend_from_slice(&cd);
        archive.extend_from_slice(&EOCD.to_le_bytes());
        archive.extend_from_slice(&[0, 0, 0, 0, 1, 0, 1, 0]);
        archive.extend_from_slice(&(cd.len() as u32).to_le_bytes());
        archive.extend_from_slice(&cd_offset.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        let mut out = prefix.to_vec();
        out.extend_from_slice(&archive);
        out
    }

    fn write_temp(bytes: &[u8], tag: &str) -> PathBuf {
        let path = crate::scratch::folder(&format!("zip-{tag}")).join("archive.zip");
        let mut f = File::create(&path).unwrap();
        f.write_all(bytes).unwrap();
        path
    }

    #[test]
    fn reads_an_entry_behind_a_program_prefix() {
        let path = write_temp(
            &stored_zip(b"\x7fELF program bytes", "portmap.json", b"{\"UOS\":{}}"),
            "prefix",
        );
        let archive = Archive::open(&path).unwrap();
        assert_eq!(archive.prefix, 18);
        assert_eq!(
            archive.read_small("portmap.json", 64).unwrap(),
            b"{\"UOS\":{}}"
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn refuses_an_entry_whose_bytes_do_not_match_its_crc() {
        let mut bytes = stored_zip(b"", "mounts.json", b"{\"NETWORK\":{}}");
        let at = bytes.windows(4).position(|w| w == b"{\"NE").unwrap();
        bytes[at + 2] = b'X';
        let path = write_temp(&bytes, "crc");
        let archive = Archive::open(&path).unwrap();
        assert!(archive.read_small("mounts.json", 64).is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn finds_no_archive_in_a_short_file() {
        assert_eq!(last_eocd(b"short"), None);
    }
}
