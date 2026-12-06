//! Takes apart the OCI image archive inside the installer. Every blob is
//! written to a work directory under its SHA-256 name and refused unless its
//! content hashes to that name; every descriptor's size is checked against
//! the blob it names. The index, manifest and config are read only from
//! those verified blobs.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

use crate::error::{Context, Error, Result};

const NESTED_INDEX: [&str; 2] = [
    "application/vnd.oci.image.index.v1+json",
    "application/vnd.docker.distribution.manifest.list.v2+json",
];
const MAX_JSON: u64 = 4 << 20;

#[derive(Debug, Deserialize)]
struct Descriptor {
    #[serde(rename = "mediaType", default)]
    media_type: String,
    digest: String,
    size: u64,
    #[serde(default)]
    platform: Option<Platform>,
}

#[derive(Debug, Deserialize)]
struct Platform {
    architecture: String,
    os: String,
}

#[derive(Debug, Deserialize)]
struct Index {
    manifests: Vec<Descriptor>,
}

#[derive(Debug, Deserialize)]
struct Manifest {
    config: Descriptor,
    layers: Vec<Descriptor>,
}

#[derive(Debug, Deserialize)]
struct ConfigFile {
    architecture: String,
    os: String,
    #[serde(default)]
    config: RunConfig,
}

#[derive(Debug, Default, Deserialize)]
struct RunConfig {
    #[serde(rename = "Entrypoint", default)]
    entrypoint: Option<Vec<String>>,
    #[serde(rename = "Cmd", default)]
    cmd: Option<Vec<String>>,
}

#[derive(Debug)]
pub struct Layer {
    pub digest: String,
    pub path: PathBuf,
}

#[derive(Debug)]
pub struct Image {
    /// The image's Entrypoint followed by its Cmd.
    pub command: Vec<String>,
    pub layers: Vec<Layer>,
}

/// Docker's name for the architecture this binary runs on.
fn docker_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    }
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

struct Blobs<'a> {
    dir: &'a Path,
    sizes: HashMap<String, u64>,
}

impl Blobs<'_> {
    /// The verified blob a descriptor names, checked against its size.
    fn path(&self, d: &Descriptor) -> Result<PathBuf> {
        let hex = d
            .digest
            .strip_prefix("sha256:")
            .filter(|h| is_hex64(h))
            .ok_or_else(|| Error::new(format!("unsupported digest {}", d.digest)))?;
        let size = self
            .sizes
            .get(hex)
            .ok_or_else(|| Error::new(format!("the image has no blob {}", d.digest)))?;
        if *size != d.size {
            return Err(Error::new(format!(
                "blob {} is {size} bytes, its descriptor says {}",
                d.digest, d.size
            )));
        }
        Ok(self.dir.join(hex))
    }

    fn json<T: DeserializeOwned>(&self, d: &Descriptor) -> Result<T> {
        if d.size > MAX_JSON {
            return Err(Error::new(format!(
                "{} is {} bytes, more than {MAX_JSON} for JSON",
                d.digest, d.size
            )));
        }
        let bytes = fs::read(self.path(d)?).context(|| format!("read {}", d.digest))?;
        serde_json::from_slice(&bytes).context(|| format!("parse {}", d.digest))
    }

    fn manifest(&self, list: &[Descriptor], depth: u8) -> Result<Manifest> {
        for d in list {
            if let Some(p) = &d.platform
                && (p.architecture != docker_arch() || p.os != "linux")
            {
                continue;
            }
            if NESTED_INDEX.contains(&d.media_type.as_str()) {
                if depth > 2 {
                    return Err(Error::new("the image index nests more than two levels"));
                }
                let nested: Index = self.json(d)?;
                return self.manifest(&nested.manifests, depth + 1);
            }
            return self.json(d);
        }
        Err(Error::new(format!(
            "the image has no manifest for linux/{}",
            docker_arch()
        )))
    }
}

/// Writes every blob of the image archive read from `reader` into `work`,
/// verified, and returns the image's command and its layers in order.
pub fn extract(reader: impl Read, work: &Path) -> Result<Image> {
    fs::create_dir_all(work).context(|| format!("create {}", work.display()))?;
    let mut index_bytes: Option<Vec<u8>> = None;
    let mut sizes = HashMap::new();
    let mut archive = tar::Archive::new(reader);
    for entry in archive
        .entries()
        .context(|| "read the image archive".to_string())?
    {
        let mut entry = entry.context(|| "read the image archive".to_string())?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let name = entry
            .path()
            .context(|| "an image archive entry's name".to_string())?
            .to_string_lossy()
            .trim_start_matches("./")
            .to_string();
        if name == "index.json" {
            let mut bytes = Vec::new();
            (&mut entry)
                .take(MAX_JSON + 1)
                .read_to_end(&mut bytes)
                .context(|| "read index.json".to_string())?;
            if bytes.len() as u64 > MAX_JSON {
                return Err(Error::new("index.json is larger than 4 MiB"));
            }
            index_bytes = Some(bytes);
        } else if let Some(hex) = name.strip_prefix("blobs/sha256/") {
            if !is_hex64(hex) {
                return Err(Error::new(format!(
                    "the image archive holds a blob named {name}"
                )));
            }
            let dest = work.join(hex);
            let mut out = File::create(&dest).context(|| format!("create {}", dest.display()))?;
            let mut hasher = Sha256::new();
            let mut buf = vec![0u8; 1 << 20];
            let mut size = 0u64;
            loop {
                let n = entry
                    .read(&mut buf)
                    .context(|| format!("read blob {hex}"))?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                out.write_all(&buf[..n])
                    .context(|| format!("write {}", dest.display()))?;
                size += n as u64;
            }
            let got = data_encoding::HEXLOWER.encode(&hasher.finalize());
            if got != hex {
                return Err(Error::new(format!(
                    "blob {hex} hashes to {got}; the installer is damaged"
                )));
            }
            sizes.insert(hex.to_string(), size);
        }
    }
    let index_bytes =
        index_bytes.ok_or_else(|| Error::new("the image archive has no index.json"))?;
    let index: Index =
        serde_json::from_slice(&index_bytes).context(|| "parse index.json".to_string())?;
    let blobs = Blobs { dir: work, sizes };
    let manifest = blobs.manifest(&index.manifests, 0)?;
    let config: ConfigFile = blobs.json(&manifest.config)?;
    if config.architecture != docker_arch() || config.os != "linux" {
        return Err(Error::new(format!(
            "the image is for {}/{}, this container is linux/{}",
            config.os,
            config.architecture,
            docker_arch()
        )));
    }
    let mut layers = Vec::new();
    for d in &manifest.layers {
        layers.push(Layer {
            digest: d.digest.clone(),
            path: blobs.path(d)?,
        });
    }
    let mut command: Vec<String> = config.config.entrypoint.into_iter().flatten().collect();
    command.extend(config.config.cmd.into_iter().flatten());
    if command.is_empty() {
        return Err(Error::new("the image names no command to start"));
    }
    Ok(Image { command, layers })
}
