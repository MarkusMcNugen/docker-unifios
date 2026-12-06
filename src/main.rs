//! docker-unifios: the first process of a container that runs Ubiquiti's
//! UniFi OS Server. `unifios boot`, the default, installs the chosen build
//! from Ubiquiti's own installer and starts it. `unifios verify INSTALLER
//! WORKDIR` checks an installer's archive, its CRCs and every image blob's
//! digest without installing anything.

mod boot;
mod catalog;
mod error;
mod fetch;
mod firewall;
mod layout;
mod oci;
mod system;
mod unpack;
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
        Some("verify") => verify(&args[1..]),
        Some(other) => Err(Error::new(format!(
            "unknown command {other}; commands: boot, verify"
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
