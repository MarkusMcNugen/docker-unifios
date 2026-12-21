//! docker-unifios: the first process of a container that runs Ubiquiti's
//! UniFi OS Server. `unifios boot`, the default, installs the chosen build
//! from Ubiquiti's own installer and starts it. `unifios manager` is the UOS
//! Server Manager UniFi Core talks to, run by systemd inside the container.
//! `unifios relay` passes device discovery arriving on udp 10002 on to UniFi
//! OS's listeners on udp 10001, also run by systemd.
//! `unifios record-devices` reads the devices UniFi Network has adopted into
//! the record a start reads, as the manager's service stops.
//! `unifios network-auto-update` turns UniFi OS's Auto Update for UniFi
//! Network off before each start of UniFi Core while the record lists a
//! gateway a later Network drops.
//! `unifios verify INSTALLER WORKDIR` checks an installer's archive, its
//! CRCs and every image blob's digest without installing anything.

mod autoupdate;
mod boot;
mod catalog;
mod debian;
mod devices;
mod error;
mod fetch;
mod firewall;
mod layout;
mod legacy;
mod live;
mod manager;
mod oci;
mod relay;
mod rtnetlink;
mod support;
mod system;
mod ucp4;
mod unfzip;
mod unpack;
mod uuid;
mod zipread;

use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use error::{Error, Result};

/// Whether log lines and the banner are written in color, as the start
/// sets from UNIFIOS_COLOR and NO_COLOR. The manager, the relay and
/// record-devices write to the journal and stay plain.
static COLORED: AtomicBool = AtomicBool::new(false);

const RESET: &str = "\x1b[0m";
const RED: &str = "\x1b[31m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const BLUE: &str = "\x1b[34m";
const CYAN: &str = "\x1b[36m";
const BRIGHT_BLUE: &str = "\x1b[94m";
const BOLD_WHITE: &str = "\x1b[1;37m";

/// Lines that report a finished step, colored as successes.
const FINISHED: [&str; 3] = [
    "installer verified",
    " is unpacked",
    "starting UniFi OS Server",
];

pub fn set_colored(colored: bool) {
    COLORED.store(colored, Ordering::Relaxed);
}

/// The color of a log line: errors red, warnings yellow, the firewall and
/// finished steps green, the rest blue.
fn color_of(message: &str) -> &'static str {
    if message.starts_with("error:") {
        RED
    } else if message.starts_with("warning:") {
        YELLOW
    } else if message.starts_with("firewall:") || FINISHED.iter().any(|step| message.contains(step))
    {
        GREEN
    } else {
        BLUE
    }
}

pub fn log(message: &str) {
    if COLORED.load(Ordering::Relaxed) {
        eprintln!("{}unifios: {message}{RESET}", color_of(message));
    } else {
        eprintln!("unifios: {message}");
    }
}

/// "UniFi OS" in figlet's standard letters.
const WORDMARK: [&str; 5] = [
    r" _   _         _  _____  _      ___   ____",
    r"| | | | _ __  (_)|  ___|(_)    / _ \ / ___|",
    r"| | | || '_ \ | || |_   | |   | | | |\___ \",
    r"| |_| || | | || ||  _|  | |   | |_| | ___) |",
    r" \___/ |_| |_||_||_|    |_|    \___/ |____/",
];

/// The image tag the release build gives, or "local build".
fn image_tag() -> &'static str {
    match option_env!("UNIFIOS_IMAGE_TAG") {
        Some(tag) if !tag.is_empty() => tag,
        Some(_) | None => "local build",
    }
}

/// The banner a start writes before its first log line: the wordmark, the
/// image, what it is, its author and where it lives.
pub fn banner() {
    let (art, name, link, reset) = if COLORED.load(Ordering::Relaxed) {
        (BRIGHT_BLUE, BOLD_WHITE, CYAN, RESET)
    } else {
        ("", "", "", "")
    };
    for row in WORDMARK {
        eprintln!("{art}{row}{reset}");
    }
    eprintln!();
    eprintln!(" {name}docker-unifios {}{reset}", image_tag());
    eprintln!(" UniFi OS Server in one container");
    eprintln!(" by Mark Newton, Variably Constant");
    eprintln!(" {link}github.com/MarkusMcNugen/docker-unifios{reset}");
    eprintln!();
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
        Some("manager") => {
            manager::run(Path::new(boot::APPDATA).to_path_buf()).map(|never| match never {})
        }
        Some("relay") => relay::run().map(|never| match never {}),
        Some("record-devices") => devices::record_once(Path::new(boot::APPDATA)),
        Some("network-auto-update") => {
            autoupdate::before_core(Path::new(boot::APPDATA));
            Ok(())
        }
        Some("verify") => verify(&args[1..]),
        Some(other) => Err(Error::new(format!(
            "unknown command {other}; commands: boot, manager, relay, record-devices, network-auto-update, verify"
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
mod tests {
    use super::*;

    #[test]
    fn colors_each_line_by_what_it_reports() {
        assert_eq!(color_of("error: UOS_VERSION is latest, stable or ..."), RED);
        assert_eq!(
            color_of("warning: UniFi Network's adopted devices ..."),
            YELLOW
        );
        assert_eq!(color_of("firewall: inbound tcp 80, 443 are open"), GREEN);
        assert_eq!(color_of("installer verified: 757100887 bytes"), GREEN);
        assert_eq!(
            color_of("UniFi OS Server 6.0.24 is unpacked: 1 entries"),
            GREEN
        );
        assert_eq!(
            color_of("starting UniFi OS Server 6.0.24 with /sbin/init"),
            GREEN
        );
        assert_eq!(color_of("cgroup tree ready in the Private namespace"), BLUE);
        assert!(WORDMARK.iter().all(|row| row.is_ascii()));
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
