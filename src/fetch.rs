//! Downloads installers from Ubiquiti over HTTPS and checks them. The trust
//! roots are Mozilla's, compiled in, because the image carries no CA bundle.
//! A download resumes where an earlier attempt stopped; the finished file is
//! moved into place only once its size and SHA-256 match.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Write};
use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256};
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::catalog::{self, Build};
use crate::error::{Context, Error, Result};
use crate::log;

const ATTEMPTS: u32 = 4;
/// Hosts a Debian package may be downloaded from.
const DEBIAN_HOSTS: [&str; 2] = ["https://deb.debian.org/", "https://snapshot.debian.org/"];
const PROGRESS_STEP: u64 = 64 << 20;

pub(crate) fn agent() -> Agent {
    Agent::config_builder()
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::Rustls)
                .root_certs(RootCerts::WebPki)
                .build(),
        )
        .timeout_connect(Some(Duration::from_secs(30)))
        .user_agent("docker-unifios")
        .build()
        .into()
}

/// The SHA-256 of a file, as lowercase hex.
pub fn sha256_of(path: &Path) -> Result<String> {
    let mut file = BufReader::with_capacity(
        1 << 20,
        File::open(path).context(|| format!("open {}", path.display()))?,
    );
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file
            .read(&mut buf)
            .context(|| format!("read {}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(data_encoding::HEXLOWER.encode(&hasher.finalize()))
}

fn length_of(path: &Path) -> Result<Option<u64>> {
    match fs::metadata(path) {
        Ok(meta) => Ok(Some(meta.len())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::new(format!("{}: {error}", path.display()))),
    }
}

/// Whether the file at `path` has the expected size and hash.
fn matches(path: &Path, size: Option<u64>, sha256: &str) -> Result<bool> {
    let Some(len) = length_of(path)? else {
        return Ok(false);
    };
    if size.is_some_and(|s| s != len) {
        return Ok(false);
    }
    Ok(sha256_of(path)? == sha256)
}

/// The hash Ubiquiti publishes beside an installer, at `<url>.sha256sum`.
fn published_sha256(agent: &Agent, url: &str) -> Result<String> {
    let address = format!("{url}.sha256sum");
    catalog::check_address(&address)?;
    let mut response = agent
        .get(&address)
        .call()
        .context(|| format!("GET {address}"))?;
    let text = response
        .body_mut()
        .with_config()
        .limit(4096)
        .read_to_string()
        .context(|| format!("read {address}"))?;
    let hash = text
        .split_whitespace()
        .next()
        .map(str::to_ascii_lowercase)
        .filter(|h| catalog::is_sha256(h))
        .ok_or_else(|| Error::new(format!("{address} holds no SHA-256: {text:?}")))?;
    log(&format!("checking the installer against {address}: {hash}"));
    Ok(hash)
}

/// Makes `dest` hold the build's installer, downloading it when it is
/// missing or does not match, and returns the SHA-256 it was checked against.
pub fn installer(build: &Build, dest: &Path) -> Result<String> {
    let agent = agent();
    let sha256 = match &build.sha256 {
        Some(hash) => hash.clone(),
        None => published_sha256(&agent, &build.url)?,
    };
    if matches(dest, build.size, &sha256)? {
        log(&format!("using the cached installer {}", dest.display()));
        return Ok(sha256);
    }
    if length_of(dest)?.is_some() {
        log(&format!(
            "the cached installer {} does not match; downloading it again",
            dest.display()
        ));
        fs::remove_file(dest).context(|| format!("remove {}", dest.display()))?;
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).context(|| format!("create {}", parent.display()))?;
    }
    let partial = dest.with_extension("partial");
    let mut last_error = String::new();
    for attempt in 1..=ATTEMPTS {
        match download(&agent, build, &partial) {
            Ok(()) => {
                if matches(&partial, build.size, &sha256)? {
                    fs::rename(&partial, dest)
                        .context(|| format!("move {} into place", dest.display()))?;
                    log(&format!(
                        "installer verified: {} bytes, SHA-256 {sha256}",
                        length_of(dest)?.unwrap_or(0)
                    ));
                    return Ok(sha256);
                }
                fs::remove_file(&partial).context(|| format!("remove {}", partial.display()))?;
                last_error = format!("the download's SHA-256 is not {sha256}");
            }
            Err(error) => last_error = error.to_string(),
        }
        log(&format!(
            "download attempt {attempt} of {ATTEMPTS} failed: {last_error}"
        ));
        if attempt < ATTEMPTS {
            std::thread::sleep(Duration::from_secs(2u64.pow(attempt)));
        }
    }
    Err(Error::new(format!(
        "could not download {}: {last_error}",
        build.url
    )))
}

fn download(agent: &Agent, build: &Build, partial: &Path) -> Result<()> {
    let have = length_of(partial)?.unwrap_or(0);
    if build.size.is_some_and(|s| have >= s) && have > 0 {
        return Ok(());
    }
    let mut request = agent.get(&build.url);
    if have > 0 {
        request = request.header("Range", format!("bytes={have}-"));
    }
    let mut response = request.call().context(|| format!("GET {}", build.url))?;
    let resumed = response.status().as_u16() == 206;
    let mut out = OpenOptions::new()
        .create(true)
        .write(true)
        .append(resumed)
        .truncate(!resumed)
        .open(partial)
        .context(|| format!("open {}", partial.display()))?;
    let mut written = if resumed { have } else { 0 };
    log(&format!(
        "downloading UniFi OS Server {} for {} from {}{}",
        build.version,
        build.platform,
        build.url,
        if resumed {
            format!(", resuming at {have} bytes")
        } else {
            String::new()
        }
    ));
    let mut body = response.body_mut().as_reader();
    let mut buf = vec![0u8; 1 << 20];
    let mut next_report = written + PROGRESS_STEP;
    loop {
        let n = body
            .read(&mut buf)
            .context(|| format!("read {}", build.url))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])
            .context(|| format!("write {}", partial.display()))?;
        written += n as u64;
        if written >= next_report {
            match build.size {
                Some(total) => log(&format!(
                    "downloaded {} of {} MiB",
                    written >> 20,
                    total >> 20
                )),
                None => log(&format!("downloaded {} MiB", written >> 20)),
            }
            next_report += PROGRESS_STEP;
        }
    }
    out.sync_all()
        .context(|| format!("flush {}", partial.display()))?;
    Ok(())
}

/// Makes `dest` hold a Debian package of `size` bytes with SHA-256
/// `sha256`: a file already there that matches is kept, otherwise each of
/// `urls` is tried in turn until one gives a match. Every address must be
/// https on deb.debian.org or snapshot.debian.org.
pub fn debian_package(urls: &[String], size: u64, sha256: &str, dest: &Path) -> Result<()> {
    if matches(dest, Some(size), sha256)? {
        return Ok(());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).context(|| format!("create {}", parent.display()))?;
    }
    let agent = agent();
    let mut failures = Vec::new();
    for url in urls {
        if !DEBIAN_HOSTS.iter().any(|host| url.starts_with(host)) {
            failures.push(format!(
                "{url} is not on deb.debian.org or snapshot.debian.org"
            ));
            continue;
        }
        match fetch_whole(&agent, url, size) {
            Ok(bytes) => {
                let got = data_encoding::HEXLOWER.encode(&Sha256::digest(&bytes));
                if bytes.len() as u64 == size && got == sha256 {
                    let partial = dest.with_extension("partial");
                    fs::write(&partial, &bytes)
                        .context(|| format!("write {}", partial.display()))?;
                    return fs::rename(&partial, dest)
                        .context(|| format!("move {} into place", dest.display()));
                }
                failures.push(format!(
                    "{url} gave {} bytes with SHA-256 {got}",
                    bytes.len()
                ));
            }
            Err(error) => failures.push(error.to_string()),
        }
    }
    Err(Error::new(failures.join("; ")))
}

fn fetch_whole(agent: &Agent, url: &str, size: u64) -> Result<Vec<u8>> {
    let mut response = agent.get(url).call().context(|| format!("GET {url}"))?;
    response
        .body_mut()
        .with_config()
        .limit(size + 1)
        .read_to_vec()
        .context(|| format!("read {url}"))
}
