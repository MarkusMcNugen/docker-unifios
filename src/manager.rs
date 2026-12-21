//! The UOS Server Manager: the peer UniFi Core expects on its supervisor
//! WebSocket, which Ubiquiti's own launcher plays on a host. It runs inside
//! the container as a systemd service, connects to UniFi Core through nginx at
//! wss://127.0.0.1:11084/api/ws/supervisor with the per-start token UniFi
//! Core serves on 127.0.0.1:11081, and trusts only the certificate in
//! UniFi Core's own config folder. It replies to UniFi Core's requests and
//! keeps the latest state UniFi OS reports in appdata.

use std::convert::Infallible;
use std::fs;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::sleep;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned};
use serde_json::{Value, json};
use tungstenite::client::IntoClientRequest;
use tungstenite::http::HeaderValue;

use crate::autoupdate;
use crate::devices::{self, Record};
use crate::error::{Context, Error, Result};
use crate::legacy;
use crate::log;
use crate::support;
use crate::system::Mounts;
use crate::ucp4::{self, Body, Decoder, Message};

const TOKEN_URL: &str = "http://127.0.0.1:11081/api/supervisor/token";
const INTERNAL_URL: &str = "http://127.0.0.1:11081/api";
const SOCKET_URL: &str = "wss://127.0.0.1:11084/api/ws/supervisor";
const SOCKET_ADDRESS: &str = "127.0.0.1:11084";
const CERTIFICATE: &str = "/data/unifi-core/config/unifi-core.crt";
const WEB_PORT: u16 = 443;
/// UCP4's error code for a message it has no handler for.
const UNSUPPORTED: u64 = 1002;
/// The events whose latest body is kept in appdata as uos-<event>.json.
pub(crate) const KEPT_EVENTS: [&str; 2] = ["systemState", "runnableStateChanged"];

/// Accepts exactly one certificate: UniFi Core's own, read from its config.
#[derive(Debug)]
struct Pinned {
    certificate: CertificateDer<'static>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        if end_entity.as_ref() == self.certificate.as_ref() {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "the supervisor socket's certificate is not UniFi Core's".into(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

type Socket = tungstenite::WebSocket<StreamOwned<ClientConnection, TcpStream>>;

fn token() -> Result<String> {
    let mut answer = ureq::get(TOKEN_URL)
        .call()
        .context(|| format!("fetch {TOKEN_URL}"))?;
    let token = answer
        .body_mut()
        .read_to_string()
        .context(|| format!("read {TOKEN_URL}"))?;
    let token = token.trim().trim_matches('"').to_string();
    if token.is_empty() {
        return Err(Error::new(format!("{TOKEN_URL} gave no token")));
    }
    Ok(token)
}

/// GETs `path` from UniFi Core's internal API on 127.0.0.1:11081, which the
/// processes inside the console use without signing in.
pub(crate) fn internal(path: &str) -> Result<Value> {
    let url = format!("{INTERNAL_URL}{path}");
    let mut response = ureq::get(&url).call().context(|| format!("fetch {url}"))?;
    let text = response
        .body_mut()
        .read_to_string()
        .context(|| format!("read {url}"))?;
    serde_json::from_str(&text).context(|| format!("parse {url}"))
}

fn connect(token: &str) -> Result<Socket> {
    let pem = fs::read(CERTIFICATE).context(|| format!("read {CERTIFICATE}"))?;
    let certificate = CertificateDer::from_pem_slice(&pem)
        .context(|| format!("read the certificate in {CERTIFICATE}"))?;
    let provider = CryptoProvider::get_default()
        .ok_or_else(|| Error::new("no TLS provider is installed"))?
        .clone();
    let verifier = Arc::new(Pinned {
        certificate,
        provider,
    });
    let config = ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    let name = ServerName::try_from("127.0.0.1")
        .context(|| "name the supervisor socket's host".to_string())?;
    let connection = ClientConnection::new(Arc::new(config), name)
        .context(|| "start TLS to the supervisor socket".to_string())?;
    let tcp =
        TcpStream::connect(SOCKET_ADDRESS).context(|| format!("connect to {SOCKET_ADDRESS}"))?;
    let mut request = SOCKET_URL
        .into_client_request()
        .context(|| format!("build a request for {SOCKET_URL}"))?;
    request.headers_mut().insert(
        "Authorization",
        HeaderValue::from_str(&format!("Bearer {token}"))
            .context(|| "put the token in a header".to_string())?,
    );
    let (socket, _response) =
        tungstenite::client::client(request, StreamOwned::new(connection, tcp))
            .map_err(|error| Error::new(format!("open {SOCKET_URL}: {error}")))?;
    Ok(socket)
}

/// The time since the Unix epoch, in milliseconds.
pub(crate) fn now_ms() -> Result<u64> {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context(|| "read the clock".to_string())?;
    u64::try_from(since.as_millis()).context(|| "the time in milliseconds".to_string())
}

fn answer(id: &Value, result: std::result::Result<Value, String>) -> Result<Message> {
    let (body, error, code) = match result {
        Ok(body) => (body, Value::Null, 0),
        Err(text) => (json!({}), Value::String(text), 1),
    };
    Ok(Message {
        header: json!({"id": id, "type": "response", "timestamp": now_ms()?, "error": error, "errorCode": code}),
        body: Body::Json(body),
    })
}

/// The container's CPU count, memory and appdata space, reported as fixed:
/// Docker sets them, so UniFi OS cannot change them from inside.
fn resources(appdata: &Path) -> Result<Value> {
    let cpus = std::thread::available_parallelism()
        .context(|| "count the CPUs".to_string())?
        .get();
    let meminfo =
        fs::read_to_string("/proc/meminfo").context(|| "read /proc/meminfo".to_string())?;
    let total_kb: u64 = meminfo
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))
        .ok_or_else(|| Error::new("/proc/meminfo has no MemTotal"))?
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse()
        .context(|| "read MemTotal".to_string())?;
    let limit = match fs::read_to_string("/sys/fs/cgroup/memory.max") {
        Ok(text) if text.trim() == "max" => None,
        Ok(text) => Some(
            text.trim()
                .parse::<u64>()
                .context(|| "read memory.max".to_string())?,
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(Error::new(format!("/sys/fs/cgroup/memory.max: {error}"))),
    };
    let ram_mb = match limit {
        Some(bytes) => bytes.min(total_kb * 1024) >> 20,
        None => total_kb >> 10,
    };
    let stat = rustix::fs::statvfs(appdata).context(|| format!("measure {}", appdata.display()))?;
    let storage_gb = (stat.f_blocks * stat.f_frsize) >> 30;
    let cpus = u64::try_from(cpus).context(|| "the CPU count".to_string())?;
    let fixed = |n: u64| json!({"min": n, "max": n, "current": n});
    Ok(json!({"cpus": fixed(cpus), "ramMb": fixed(ram_mb), "storageGb": fixed(storage_gb)}))
}

/// Tells systemd to power the container off; the container's restart policy
/// sets whether it starts again. systemctl returns once the job is queued.
fn end_container() -> Result<()> {
    let status = Command::new("systemctl")
        .arg("poweroff")
        .status()
        .context(|| "run systemctl poweroff".to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(Error::new(format!(
            "systemctl poweroff ended with {status}"
        )))
    }
}

/// What a request leaves to do once its reply has gone out.
#[derive(Debug, PartialEq)]
enum Then {
    Continue,
    EndContainer,
}

/// Where a UniFi OS update requested in its UI waits for the next start.
pub const REQUESTED_BUILD: &str = "requested-build.json";
/// Where a reset requested in UniFi OS's UI waits for the next start.
pub const RESET_REQUESTED: &str = "reset-requested.json";

/// Writes `value` to `path` through a partial file renamed into place.
pub(crate) fn write_json(path: &Path, value: &Value) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value).context(|| format!("write {}", path.display()))?;
    let partial = path.with_extension("json.partial");
    fs::write(&partial, bytes).context(|| format!("write {}", partial.display()))?;
    fs::rename(&partial, path).context(|| format!("write {}", path.display()))
}

/// Records the build an update requested in UniFi OS's UI names, from the
/// firmware entry Ubiquiti's firmware API gave UniFi Core, unless
/// UOS_VERSION names an exact version.
fn request_update(appdata: &Path, body: &Body) -> Result<()> {
    match std::env::var("UOS_VERSION") {
        Ok(pinned) if !matches!(pinned.trim(), "" | "latest" | "live" | "stable") => {
            return Err(Error::new(format!(
                "UOS_VERSION is {pinned}; set it to latest, live or stable to update from UniFi OS"
            )));
        }
        Ok(_) | Err(std::env::VarError::NotPresent) => {}
        Err(error) => return Err(Error::new(format!("UOS_VERSION: {error}"))),
    }
    match std::env::var("UOS_INSTALLER_URL") {
        Ok(url) if !url.trim().is_empty() => {
            return Err(Error::new(
                "UOS_INSTALLER_URL names the installer; clear it to update from UniFi OS",
            ));
        }
        Ok(_) | Err(std::env::VarError::NotPresent) => {}
        Err(error) => return Err(Error::new(format!("UOS_INSTALLER_URL: {error}"))),
    }
    let Body::Json(entry) = body else {
        return Err(Error::new("the update request has no firmware entry"));
    };
    let (version, request) = update_request(entry)?;
    write_json(&appdata.join(REQUESTED_BUILD), &request)?;
    log(&format!(
        "manager: an update to UniFi OS Server {version} was requested in UniFi OS; it is installed at the next start"
    ));
    Ok(())
}

/// The build a firmware entry from Ubiquiti's firmware API names: its version,
/// and the request requested-build.json keeps for the next start.
fn update_request(entry: &Value) -> Result<(String, Value)> {
    let number = |name: &str| {
        entry
            .get(name)
            .and_then(Value::as_u64)
            .ok_or_else(|| Error::new(format!("the firmware entry has no {name}")))
    };
    let version = format!(
        "{}.{}.{}",
        number("version_major")?,
        number("version_minor")?,
        number("version_patch")?
    );
    let text = |pointer: &str| {
        entry
            .pointer(pointer)
            .and_then(Value::as_str)
            .ok_or_else(|| Error::new(format!("the firmware entry has no {pointer}")))
    };
    let request = json!({
        "version": version,
        "url": text("/_links/data/href")?,
        "sha256": text("/sha256_checksum")?,
        "size": number("file_size")?,
    });
    Ok((version, request))
}

/// The reply to `action`, and what is left to do once it has gone out.
fn request(
    appdata: &Path,
    action: &str,
    body: &Body,
) -> std::result::Result<(Value, Then), String> {
    match action {
        "firmwareUpdate" => request_update(appdata, body)
            .map(|()| (json!({}), Then::EndContainer))
            .map_err(|error| error.to_string()),
        "resetToDefaults" => write_json(&appdata.join(RESET_REQUESTED), &json!({"requested": true}))
            .map(|()| (json!({}), Then::EndContainer))
            .map_err(|error| error.to_string()),
        "exportSupportData" => support_folder(body)
            .and_then(|base| {
                support::export(appdata, &base)?;
                log(&format!(
                    "manager: added the image's state and journal to the support file in {}",
                    base.display()
                ));
                Ok(())
            })
            .map(|()| (json!({}), Then::Continue))
            .map_err(|error| error.to_string()),
        "firmwareUpdateToken" | "firmwareReleaseChannel" => Ok((json!({}), Then::Continue)),
        "getResources" => resources(appdata)
            .map(|value| (value, Then::Continue))
            .map_err(|error| error.to_string()),
        "getPorts" => Ok((json!({"webPort": WEB_PORT}), Then::Continue)),
        "setResources" | "setPorts" => Err(
            "the container's CPU, memory and ports are set in its Docker settings, not from UniFi OS"
                .to_string(),
        ),
        "restart" | "poweroff" => Ok((json!({}), Then::EndContainer)),
        "hasLegacyNet" => legacy::available(appdata)
            .map(|has| (json!({"hasLegacyNet": has}), Then::Continue))
            .map_err(|error| error.to_string()),
        "legacyNetBackup" => Ok((legacy_backup(appdata), Then::Continue)),
        other => Err(format!("{other} has no handler in this manager")),
    }
}

/// The folder UniFi Core names in its request for the supervisor's part of a
/// support file.
fn support_folder(body: &Body) -> Result<PathBuf> {
    let Body::Json(value) = body else {
        return Err(Error::new("the request has no JSON body"));
    };
    value
        .get("baseDir")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| Error::new(format!("the request names no baseDir: {value}")))
}

/// The reply to setup's request for the classic controller's backup:
/// whether it now waits where setup restores it from, and if not, why.
fn legacy_backup(appdata: &Path) -> Value {
    match legacy::backup_for_setup(appdata) {
        Ok(()) => json!({"backupCreated": true}),
        Err(error) => {
            log(&format!("manager: legacyNetBackup: {error}"));
            json!({"backupCreated": false, "error": error.to_string()})
        }
    }
}

/// The changes a runnableStateChanged body reports for UniFi Network. UniFi
/// Core sends every change to an application's state this way, the block it
/// puts on Network's updates while a legacy gateway is adopted among them.
fn network_changes(body: &Value) -> Option<&Value> {
    if body.get("name").and_then(Value::as_str) == Some("network") {
        body.get("updates")
    } else {
        None
    }
}

/// Whether `message` is UniFi Core's report of a change to UniFi Network.
fn reports_network(message: &Message) -> bool {
    let field = |name: &str| message.header.get(name).and_then(Value::as_str);
    field("type") == Some("event")
        && field("name") == Some("runnableStateChanged")
        && matches!(&message.body, Body::Json(body) if network_changes(body).is_some())
}

/// Keeps the latest body of each event in `KEPT_EVENTS` in appdata.
fn record_event(appdata: &Path, name: &str, body: &Body) -> Result<()> {
    if !KEPT_EVENTS.contains(&name) {
        return Ok(());
    }
    let Body::Json(value) = body else {
        return Err(Error::new(format!("{name} came without a JSON body")));
    };
    if name == "runnableStateChanged"
        && let Some(changes) = network_changes(value)
    {
        log(&format!(
            "manager: UniFi Core reports for UniFi Network: {changes}"
        ));
    }
    write_json(
        &appdata.join(format!("uos-{name}.json")),
        &json!({"at": now_ms()?, "body": value}),
    )
}

/// The reply to `message`, if it takes one, and what is left to do once the
/// reply has gone out.
fn respond(appdata: &Path, message: &Message) -> Result<Option<(Message, Then)>> {
    let field = |name: &str| message.header.get(name).and_then(Value::as_str);
    let id = message
        .header
        .get("id")
        .ok_or_else(|| Error::new(format!("a message names no id: {}", message.header)))?;
    match field("type") {
        Some("request") => {
            let action = field("action").ok_or_else(|| Error::new("a request names no action"))?;
            let (result, then) = match request(appdata, action, &message.body) {
                Ok((body, then)) => (Ok(body), then),
                Err(text) => {
                    log(&format!("manager: {action}: {text}"));
                    (Err(text), Then::Continue)
                }
            };
            Ok(Some((answer(id, result)?, then)))
        }
        Some("event") => {
            let name = field("name").ok_or_else(|| Error::new("an event names no name"))?;
            if name == "setupCompleted"
                && let Err(error) = legacy::setup_finished(appdata)
            {
                log(&format!("manager: setupCompleted: {error}"));
            }
            record_event(appdata, name, &message.body)?;
            Ok(None)
        }
        Some("error") => {
            log(&format!("manager: UniFi Core reported {}", message.header));
            Ok(None)
        }
        Some(other) => Ok(Some((
            Message {
                header: json!({"id": id, "type": "error", "timestamp": now_ms()?, "errorCode": UNSUPPORTED,
                    "error": format!("{other} is not handled by this manager")}),
                body: Body::Text(String::new()),
            },
            Then::Continue,
        ))),
        None => Err(Error::new("a message names no type")),
    }
}

/// Replies to UniFi Core until it closes the socket, and queues a check on
/// `checks` after each report on UniFi Network and at the end of setup.
fn serve(appdata: &Path, socket: &mut Socket, checks: &Sender<Check>) -> Result<()> {
    let mut decoder = Decoder::default();
    loop {
        let frame = socket
            .read()
            .map_err(|error| Error::new(format!("read the supervisor socket: {error}")))?;
        let bytes = match frame {
            tungstenite::Message::Binary(bytes) => bytes.to_vec(),
            tungstenite::Message::Text(text) => text.as_bytes().to_vec(),
            tungstenite::Message::Close(_) => return Ok(()),
            tungstenite::Message::Ping(_)
            | tungstenite::Message::Pong(_)
            | tungstenite::Message::Frame(_) => continue,
        };
        for message in decoder.feed(&bytes)? {
            if starts_check(&message) {
                queue_check(checks, Check::Devices)?;
            }
            if let Some((reply, then)) = respond(appdata, &message)? {
                socket
                    .send(tungstenite::Message::Binary(
                        ucp4::encode(&reply, false)?.into(),
                    ))
                    .map_err(|error| {
                        Error::new(format!("reply on the supervisor socket: {error}"))
                    })?;
                if then == Then::EndContainer {
                    end_container()?;
                }
            }
        }
    }
}

/// What a check reads before it checks Network's Auto Update.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Check {
    /// Network's devices, read into the record: UniFi Core reported on
    /// Network, finished setup or connected.
    Devices,
    /// The record as it is: UniFi Core wrote its Auto Update settings.
    Settings,
}

fn queue_check(checks: &Sender<Check>, check: Check) -> Result<()> {
    checks
        .send(check)
        .map_err(|error| Error::new(format!("queue a check of {check:?}: {error}")))
}

/// Whether `message` reports a change to UniFi Network or the end of setup.
fn starts_check(message: &Message) -> bool {
    let field = |name: &str| message.header.get(name).and_then(Value::as_str);
    reports_network(message)
        || (field("type") == Some("event") && field("name") == Some("setupCompleted"))
}

fn read_or_log(record: &Path) -> Option<Record> {
    match devices::read_record(record) {
        Ok(found) => found,
        Err(error) => {
            log(&format!("manager: {error}"));
            None
        }
    }
}

/// Runs the checks queued on `checks`, once for any number that arrived while
/// one ran, until every sender is dropped: reads Network's devices into the
/// record when one of them asks for it, then checks Network's Auto Update.
fn run_checks(record: &Path, checks: &Receiver<Check>) {
    let mut watch = autoupdate::Watch::default();
    loop {
        let mut read_devices = match checks.recv() {
            Ok(check) => check == Check::Devices,
            Err(error) => {
                log(&format!("manager: checks of Auto Update end: {error}"));
                return;
            }
        };
        for next in checks.try_iter() {
            read_devices |= next == Check::Devices;
        }
        let current = if read_devices {
            match devices::refresh(record, true) {
                Ok(refresh) => {
                    if let Some(change) = refresh.change {
                        log(&format!("manager: {change}"));
                    }
                    Some(refresh.record)
                }
                Err(error) => {
                    log(&format!(
                        "manager: could not read UniFi Network's adopted devices: {error}"
                    ));
                    read_or_log(record)
                }
            }
        } else {
            read_or_log(record)
        };
        let Some(current) = current else {
            continue;
        };
        match watch.check(&current) {
            Ok(Some(line)) => log(&format!("manager: {line}")),
            Ok(None) => {}
            Err(error) => log(&format!("manager: Auto Update for UniFi Network: {error}")),
        }
    }
}

/// Queues a settings check each time UniFi Core writes its Auto Update
/// settings, watching again 5 s after a watch fails.
fn watch_settings(checks: &Sender<Check>) {
    loop {
        match autoupdate::watch_config(|| queue_check(checks, Check::Settings)) {
            Ok(never) => match never {},
            Err(error) => log(&format!("manager: {error}")),
        }
        sleep(Duration::from_secs(5));
    }
}

/// Connects to UniFi Core and serves it, connecting again whenever the
/// socket closes or UniFi Core restarts with a new token. A thread of its own
/// runs the checks, and another queues one each time UniFi Core writes its
/// Auto Update settings.
pub fn run(appdata: PathBuf) -> Result<Infallible> {
    let record = devices::record_path(&appdata, &Mounts::read()?);
    let (checks, queued) = mpsc::channel();
    let _checker = std::thread::spawn(move || run_checks(&record, &queued));
    let settings = checks.clone();
    let _watcher = std::thread::spawn(move || watch_settings(&settings));
    loop {
        let outcome = token()
            .and_then(|token| connect(&token))
            .and_then(|mut socket| {
                log("manager: connected to UniFi Core's supervisor socket");
                queue_check(&checks, Check::Devices)?;
                serve(&appdata, &mut socket, &checks)
            });
        match outcome {
            Ok(()) => log("manager: UniFi Core closed the supervisor socket"),
            Err(error) => log(&format!("manager: {error}")),
        }
        sleep(Duration::from_secs(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_to_get_ports_with_the_request_id() {
        let request = Message {
            header: json!({"id": "a1", "type": "request", "action": "getPorts", "timestamp": 1}),
            body: Body::Json(json!({})),
        };
        let (answer, then) = respond(Path::new("/nonexistent"), &request)
            .unwrap()
            .unwrap();
        assert_eq!(answer.header["id"], "a1");
        assert_eq!(answer.header["type"], "response");
        assert_eq!(answer.header["errorCode"], 0);
        assert_eq!(answer.body, Body::Json(json!({"webPort": 443})));
        assert_eq!(then, Then::Continue);
    }

    #[test]
    fn refuses_message_types_it_does_not_handle() {
        let message = Message {
            header: json!({"id": "b2", "type": "cmd", "timestamp": 1}),
            body: Body::Text(String::new()),
        };
        let (answer, then) = respond(Path::new("/nonexistent"), &message)
            .unwrap()
            .unwrap();
        assert_eq!(answer.header["type"], "error");
        assert_eq!(answer.header["errorCode"], UNSUPPORTED);
        assert_eq!(then, Then::Continue);
    }

    #[test]
    fn ends_the_container_only_after_replying_to_a_restart() {
        let request = Message {
            header: json!({"id": "c3", "type": "request", "action": "restart", "timestamp": 1}),
            body: Body::Json(json!({})),
        };
        let (answer, then) = respond(Path::new("/nonexistent"), &request)
            .unwrap()
            .unwrap();
        assert_eq!(answer.header["id"], "c3");
        assert_eq!(answer.header["errorCode"], 0);
        assert_eq!(then, Then::EndContainer);
    }

    #[test]
    fn requests_a_device_read_on_each_report_for_unifi_network() {
        let event = |body: Value| Message {
            header: json!({"id": "e1", "type": "event", "name": "runnableStateChanged", "timestamp": 1}),
            body: Body::Json(body),
        };
        assert!(reports_network(&event(
            json!({"name": "network", "updates": {"state": "READY"}})
        )));
        assert!(!reports_network(&event(
            json!({"name": "protect", "updates": {}})
        )));
        let request = Message {
            header: json!({"id": "r1", "type": "request", "action": "getPorts", "timestamp": 1}),
            body: Body::Json(json!({"name": "network", "updates": {}})),
        };
        assert!(!reports_network(&request));
        assert!(!starts_check(&request));
        let named = |name: &str| Message {
            header: json!({"id": "e2", "type": "event", "name": name, "timestamp": 1}),
            body: Body::Json(json!({})),
        };
        assert!(starts_check(&named("setupCompleted")));
        assert!(!starts_check(&named("systemState")));
        assert!(starts_check(&event(
            json!({"name": "network", "updates": {"initialDeviceListSynced": true}})
        )));
    }

    #[test]
    fn offers_the_backup_in_import_to_setup_until_setup_finishes() {
        let appdata = crate::scratch::folder("has-legacy-net");
        let ask = || {
            let request = Message {
                header: json!({"id": "l1", "type": "request", "action": "hasLegacyNet", "timestamp": 1}),
                body: Body::Json(json!({})),
            };
            respond(&appdata, &request).unwrap().unwrap().0.body
        };
        assert_eq!(ask(), Body::Json(json!({"hasLegacyNet": false})));
        fs::create_dir_all(appdata.join("import")).unwrap();
        fs::write(appdata.join("import").join("controller.unf"), b"backup").unwrap();
        assert_eq!(ask(), Body::Json(json!({"hasLegacyNet": true})));
        let finished = Message {
            header: json!({"id": "l2", "type": "event", "name": "setupCompleted", "timestamp": 1}),
            body: Body::Json(json!({"owner": {}, "ubicAuth": "token"})),
        };
        assert!(respond(&appdata, &finished).unwrap().is_none());
        assert_eq!(ask(), Body::Json(json!({"hasLegacyNet": false})));
        assert!(!appdata.join("uos-setupCompleted.json").exists());
    }

    #[test]
    fn records_a_reset_and_ends_the_container_after_replying() {
        let appdata = crate::scratch::folder("reset-request");
        let request = Message {
            header: json!({"id": "t1", "type": "request", "action": "resetToDefaults", "timestamp": 1}),
            body: Body::Json(json!({"formatStorage": false})),
        };
        let (answer, then) = respond(&appdata, &request).unwrap().unwrap();
        assert_eq!(answer.header["errorCode"], 0);
        assert_eq!(then, Then::EndContainer);
        let recorded: Value =
            serde_json::from_slice(&fs::read(appdata.join(RESET_REQUESTED)).unwrap()).unwrap();
        assert_eq!(recorded, json!({"requested": true}));
    }

    #[test]
    fn keeps_the_build_a_firmware_entry_names() {
        let url = "https://fw-download.ubnt.com/data/unifi-os-server/0000-linux-x64-6.0.25-00000000-0000-0000-0000-000000000000.25-x64";
        let sha256 = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let entry = json!({
            "version_major": 6,
            "version_minor": 0,
            "version_patch": 25,
            "_links": {"data": {"href": url}},
            "sha256_checksum": sha256,
            "file_size": 912_345_678,
        });
        let (version, request) = update_request(&entry).unwrap();
        assert_eq!(version, "6.0.25");
        assert_eq!(
            request,
            json!({"version": "6.0.25", "url": url, "sha256": sha256, "size": 912_345_678})
        );
        assert!(update_request(&json!({"version_major": 6})).is_err());
    }

    #[test]
    fn refuses_a_support_data_request_that_names_no_folder() {
        let request = Message {
            header: json!({"id": "s1", "type": "request", "action": "exportSupportData", "timestamp": 1}),
            body: Body::Json(json!({})),
        };
        let (answer, then) = respond(Path::new("/nonexistent"), &request)
            .unwrap()
            .unwrap();
        assert_eq!(answer.header["id"], "s1");
        assert_ne!(answer.header["errorCode"], 0);
        assert_eq!(then, Then::Continue);
        assert_eq!(
            support_folder(&Body::Json(json!({"baseDir": "/srv/support-1"}))).unwrap(),
            PathBuf::from("/srv/support-1")
        );
    }

    #[test]
    fn picks_out_the_changes_reported_for_unifi_network() {
        let updates = json!({"updateBlockedReason": "legacy_device"});
        let blocked = json!({"name": "network", "updates": updates.clone()});
        assert_eq!(network_changes(&blocked), Some(&updates));
        let unblocked = json!({"name": "network", "updates": {}});
        assert_eq!(network_changes(&unblocked), Some(&json!({})));
        let other = json!({"name": "protect", "updates": {}});
        assert_eq!(network_changes(&other), None);
        assert_eq!(network_changes(&json!({"updates": {}})), None);
    }
}
