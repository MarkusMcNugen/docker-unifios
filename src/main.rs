//! docker-unifios: the first process of a container that runs Ubiquiti's
//! UniFi OS Server. `unifios boot`, the default, installs the chosen build
//! from Ubiquiti's own installer and starts it. `unifios manager` is the UOS
//! Server Manager UniFi Core talks to, run by systemd inside the container.
//! `unifios relay` passes device discovery arriving on udp 10002 on to UniFi
//! OS's listeners on udp 10001, also run by systemd.
//! `unifios record-devices` reads the devices UniFi Network has adopted into
//! the record a start reads, as the manager's service stops.
//! `unifios verify INSTALLER WORKDIR` checks an installer's archive, its
//! CRCs and every image blob's digest without installing anything.

mod boot;
mod catalog;
mod debian;
mod devices;
mod error;
mod fetch;
mod firewall;
mod layout;
mod manager;
mod oci;
mod relay;
mod rtnetlink;
mod system;
mod ucp4;
mod unfzip;
mod unpack;
mod uuid;
mod zipread;

use std::path::Path;
use std::process::ExitCode;

use error::{Error, Result};

pub fn log(message: &str) {
    eprintln!("unifios: {message}");
}

fn verify(args: &[String]) -> Result<()> {
    let [installer, work] = args else {
        return Err(Error::new("usage: unifios verify INSTALLER WORKDIR"));
    };
    let archive = zipread::Archive::open(Path::new(installer))?;
    for entry in archive.entries() {
        log(&format!(
            "archive entry {} ({} bytes)",
            entry.name, entry.size
        ));
    }
    let persistent = layout::persistent_paths(&archive.read_small("mounts.json", 1 << 20)?)?;
    archive.read_small("portmap.json", 1 << 20)?;
    let image = oci::extract(
        archive.reader(archive.entry("image.tar")?)?,
        Path::new(work),
    )?;
    for layer in &image.layers {
        log(&format!("layer {} verified", layer.digest));
    }
    let paths: Vec<String> = persistent
        .iter()
        .map(|(_, p)| p.display().to_string())
        .collect();
    log(&format!("command: {}", image.command.join(" ")));
    log(&format!("persistent paths: {}", paths.join(", ")));
    Ok(())
}

fn main() -> ExitCode {
    if let Err(existing) = rustls::crypto::aws_lc_rs::default_provider().install_default() {
        log(&format!(
            "a TLS provider was already installed: {existing:?}"
        ));
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        None | Some("boot") => boot::run().map(|never| match never {}),
        Some("manager") => boot::appdata()
            .and_then(manager::run)
            .map(|never| match never {}),
        Some("relay") => relay::run().map(|never| match never {}),
        Some("record-devices") => {
            boot::appdata().and_then(|appdata| devices::record_once(&appdata))
        }
        Some("verify") => verify(&args[1..]),
        Some(other) => Err(Error::new(format!(
            "unknown command {other}; commands: boot, manager, relay, record-devices, verify"
        ))),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log(&format!("error: {error}"));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod scratch {
    use std::path::PathBuf;

    /// An empty folder for one test under the crate's own target directory,
    /// named by `tag` and this process.
    pub fn folder(tag: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-scratch")
            .join(format!("{tag}-{}", std::process::id()));
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => panic!("clear {}: {error}", dir.display()),
        }
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
