//! Reads the ZIP inside a UniFi Network backup (.unf) by its local file
//! headers, as UniFi Core does. UniFi Network encrypts the ZIP with AES in
//! CBC mode without padding, so its last partial block is never written and
//! the end-of-central-directory record loses up to 15 of its 22 bytes; the
//! entries before it are whole. Each entry is deflated, with its CRC-32 and
//! sizes in a data descriptor after its data.

use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;

use flate2::bufread::DeflateDecoder;

use crate::error::{Context, Error, Result};

const LOCAL: [u8; 4] = *b"PK\x03\x04";
const CENTRAL: [u8; 4] = *b"PK\x01\x02";
const END: [u8; 4] = *b"PK\x05\x06";
const DESCRIPTOR: [u8; 4] = *b"PK\x07\x08";
/// General purpose flag bit 3: the CRC-32 and sizes follow the data.
const DESCRIBED: u16 = 1 << 3;
/// The extra field that makes a data descriptor's sizes eight bytes each.
const ZIP64_EXTRA: u16 = 0x0001;

/// Counts the bytes read through it and their CRC-32.
struct Counted<R> {
    inner: R,
    hasher: crc32fast::Hasher,
    len: u64,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hasher.update(&buf[..n]);
        self.len += u64::try_from(n).map_err(io::Error::other)?;
        Ok(n)
    }
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    let mut word = [0u8; 8];
    word.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(word)
}

/// Fills `buf` from `input`; false when the input ends before its first byte.
fn read_or_end(input: &mut impl Read, buf: &mut [u8]) -> io::Result<bool> {
    let mut got = 0;
    while got < buf.len() {
        match input.read(&mut buf[got..]) {
            Ok(0) if got == 0 => return Ok(false),
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "it ends inside a header",
                ));
            }
            Ok(n) => got += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

/// Whether an entry's extra field holds a Zip64 field.
fn has_zip64(extra: &[u8]) -> bool {
    let mut at = 0;
    while at + 4 <= extra.len() {
        if u16_at(extra, at) == ZIP64_EXTRA {
            return true;
        }
        at += 4 + usize::from(u16_at(extra, at + 2));
    }
    false
}

/// The CRC-32 and uncompressed length a data descriptor gives; its
/// signature is optional.
fn descriptor(input: &mut impl Read, zip64: bool) -> io::Result<(u32, u64)> {
    let mut first = [0u8; 4];
    input.read_exact(&mut first)?;
    let crc = if first == DESCRIPTOR {
        let mut crc = [0u8; 4];
        input.read_exact(&mut crc)?;
        u32::from_le_bytes(crc)
    } else {
        u32::from_le_bytes(first)
    };
    if zip64 {
        let mut sizes = [0u8; 16];
        input.read_exact(&mut sizes)?;
        Ok((crc, u64_at(&sizes, 8)))
    } else {
        let mut sizes = [0u8; 8];
        input.read_exact(&mut sizes)?;
        Ok((crc, u64::from(u32_at(&sizes, 4))))
    }
}

/// Hands `data` to `read` when the entry is `wanted`, then reads the rest of
/// it, so that its CRC-32 and length cover all of it.
fn consume<T, F: FnOnce(&mut dyn Read) -> Result<T>>(
    data: &mut dyn Read,
    wanted: bool,
    read: &mut Option<F>,
) -> Result<Option<T>> {
    let found = if wanted {
        match read.take() {
            Some(read) => Some(read(data)?),
            None => None,
        }
    } else {
        None
    };
    io::copy(data, &mut io::sink()).context(|| "read an entry".to_string())?;
    Ok(found)
}

/// Calls `read` with the bytes of the entry named `name` in the ZIP at
/// `zip`, then checks them against the entry's CRC-32 and length. Ok(None)
/// when no entry has that name.
pub fn find<T>(
    zip: &Path,
    name: &str,
    read: impl FnOnce(&mut dyn Read) -> Result<T>,
) -> Result<Option<T>> {
    let file = File::open(zip).context(|| format!("open {}", zip.display()))?;
    let mut input = BufReader::with_capacity(1 << 20, file);
    let mut read = Some(read);
    loop {
        let mut signature = [0u8; 4];
        if !read_or_end(&mut input, &mut signature).context(|| format!("read {}", zip.display()))?
            || signature == CENTRAL
            || signature == END
        {
            return Ok(None);
        }
        if signature != LOCAL {
            return Err(Error::new(format!(
                "{} holds a damaged entry header",
                zip.display()
            )));
        }
        let mut header = [0u8; 26];
        input
            .read_exact(&mut header)
            .context(|| format!("read {}", zip.display()))?;
        let flags = u16_at(&header, 2);
        let method = u16_at(&header, 4);
        let mut entry = vec![0u8; usize::from(u16_at(&header, 22))];
        let mut extra = vec![0u8; usize::from(u16_at(&header, 24))];
        input
            .read_exact(&mut entry)
            .and_then(|()| input.read_exact(&mut extra))
            .context(|| format!("read {}", zip.display()))?;
        let shown = String::from_utf8_lossy(&entry).into_owned();
        let described = flags & DESCRIBED != 0;
        let wanted = entry == name.as_bytes();
        let (found, crc, len) = match (method, described) {
            (8, _) => {
                let mut data = Counted {
                    inner: DeflateDecoder::new(&mut input),
                    hasher: crc32fast::Hasher::new(),
                    len: 0,
                };
                let found = consume(&mut data, wanted, &mut read)
                    .context(|| format!("{}'s entry {shown}", zip.display()))?;
                (found, data.hasher.finalize(), data.len)
            }
            (0, false) => {
                let mut data = Counted {
                    inner: (&mut input).take(u64::from(u32_at(&header, 14))),
                    hasher: crc32fast::Hasher::new(),
                    len: 0,
                };
                let found = consume(&mut data, wanted, &mut read)
                    .context(|| format!("{}'s entry {shown}", zip.display()))?;
                (found, data.hasher.finalize(), data.len)
            }
            (other, _) => {
                return Err(Error::new(format!(
                    "{}'s entry {shown} is stored with method {other}{}",
                    zip.display(),
                    if described {
                        " and its sizes after its data"
                    } else {
                        ""
                    }
                )));
            }
        };
        let (want_crc, want_len) = if described {
            descriptor(&mut input, has_zip64(&extra))
                .context(|| format!("read {}'s entry {shown}", zip.display()))?
        } else {
            (u32_at(&header, 10), u64::from(u32_at(&header, 18)))
        };
        if (crc, len) != (want_crc, want_len) {
            return Err(Error::new(format!(
                "{}'s entry {shown} does not match its CRC-32 and length",
                zip.display()
            )));
        }
        if found.is_some() {
            return Ok(found);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::DeflateEncoder;
    use std::fs;
    use std::io::Write;

    /// A ZIP as UniFi Network writes one into a backup: each entry deflated
    /// with a data descriptor, then the central directory and its end record,
    /// cut to a whole number of AES blocks.
    pub(crate) fn network_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = Vec::new();
        let mut central = Vec::new();
        for (name, data) in entries {
            let offset = zip.len() as u32;
            let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(data).unwrap();
            let deflated = encoder.finish().unwrap();
            let crc = crc32fast::hash(data);
            zip.extend_from_slice(&LOCAL);
            zip.extend_from_slice(&20u16.to_le_bytes());
            zip.extend_from_slice(&0x0808u16.to_le_bytes());
            zip.extend_from_slice(&8u16.to_le_bytes());
            zip.extend_from_slice(&[0; 16]);
            zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
            zip.extend_from_slice(&0u16.to_le_bytes());
            zip.extend_from_slice(name.as_bytes());
            zip.extend_from_slice(&deflated);
            zip.extend_from_slice(&DESCRIPTOR);
            zip.extend_from_slice(&crc.to_le_bytes());
            zip.extend_from_slice(&(deflated.len() as u32).to_le_bytes());
            zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&CENTRAL);
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0x0808u16.to_le_bytes());
            central.extend_from_slice(&8u16.to_le_bytes());
            central.extend_from_slice(&[0; 4]);
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(deflated.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]);
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let start = zip.len() as u32;
        let count = entries.len() as u16;
        zip.extend_from_slice(&central);
        zip.extend_from_slice(&END);
        zip.extend_from_slice(&[0; 4]);
        zip.extend_from_slice(&count.to_le_bytes());
        zip.extend_from_slice(&count.to_le_bytes());
        zip.extend_from_slice(&(central.len() as u32).to_le_bytes());
        zip.extend_from_slice(&start.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        let whole = zip.len() - zip.len() % 16;
        zip.truncate(whole);
        zip
    }

    fn text(entry: &mut dyn Read) -> Result<String> {
        let mut text = String::new();
        entry
            .read_to_string(&mut text)
            .context(|| "read the entry".to_string())?;
        Ok(text)
    }

    #[test]
    fn reads_entries_by_their_local_headers_without_the_end_record() {
        let dir = crate::scratch::folder("unfzip-find");
        let zip = dir.join("network.zip");
        let entries: [(&str, &[u8]); 3] = [
            ("version", b"10.6.109"),
            ("sites/", b""),
            ("db.gz", b"dump"),
        ];
        fs::write(&zip, network_zip(&entries)).unwrap();
        assert_eq!(
            find(&zip, "version", text).unwrap().as_deref(),
            Some("10.6.109")
        );
        assert_eq!(find(&zip, "db.gz", text).unwrap().as_deref(), Some("dump"));
        assert_eq!(find(&zip, "missing", text).unwrap(), None);
    }

    #[test]
    fn refuses_an_entry_that_does_not_match_its_crc() {
        let dir = crate::scratch::folder("unfzip-crc");
        let zip = dir.join("network.zip");
        let entries: [(&str, &[u8]); 1] = [("version", b"10.6.109")];
        let mut bytes = network_zip(&entries);
        let at = bytes
            .windows(4)
            .position(|window| window == DESCRIPTOR)
            .unwrap();
        bytes[at + 4] ^= 0xff;
        fs::write(&zip, &bytes).unwrap();
        assert!(find(&zip, "version", text).is_err());
    }

    #[test]
    fn reads_a_stored_entry_whose_sizes_are_in_its_header() {
        let dir = crate::scratch::folder("unfzip-stored");
        let zip = dir.join("stored.zip");
        fs::write(
            &zip,
            crate::zipread::tests::stored_zip(b"", "version", b"10.6.109"),
        )
        .unwrap();
        assert_eq!(
            find(&zip, "version", text).unwrap().as_deref(),
            Some("10.6.109")
        );
    }
}
