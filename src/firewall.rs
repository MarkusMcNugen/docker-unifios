//! The container's inbound allow-list. Before UniFi OS starts, one nf_tables
//! table is written into the container's own network namespace: an inbound
//! packet is dropped unless it arrives on loopback, belongs to a connection
//! already allowed, is ICMP or ICMPv6, or is for a port Ubiquiti's
//! portmap.json publishes, the web interface on tcp 80 and 443, or device
//! discovery on udp 10001; tcp 8443 opens only with UNIFIOS_ALLOW_8443=true. A namespace
//! that shows the host's devices or another program's sockets is shared,
//! as host networking shares the host's, and gets no rules.
//!
//! Packets arriving on an ipvlan or macvlan interface can already have the
//! host's conntrack entry, which this namespace's conntrack then leaves in place.
//! tc's ct action on such an interface's ingress tracks them here again;
//! where the kernel has no such action, replies are told apart by rule
//! instead: tcp that is not a bare SYN, and udp to the ephemeral ports.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;

use rustables::expr::{
    Bitwise, Cmp, CmpOp, ConnTrackState, Conntrack, ConntrackKey, HighLevelPayload, Meta, MetaType,
    Payload, Register, TransportHeaderField, UDPHeaderField,
};
use rustables::sys::NFT_PAYLOAD_TRANSPORT_HEADER;
use rustables::{
    Batch, Chain, ChainPolicy, Hook, HookClass, MsgType, Protocol, ProtocolFamily, Rule, Table,
};
use serde_json::Value;

use crate::error::{Context, Error, Result};
use crate::{log, rtnetlink};

const TABLE: &str = "unifios";
const CHAIN: &str = "input";
const IPPROTO_ICMPV6: u8 = 58;
/// The web interface, open beside portmap.json's ports.
const ALWAYS_TCP: [u16; 2] = [80, 443];
/// Device discovery, and the relay that forwards it on Docker's bridge,
/// open beside portmap.json's ports.
const ALWAYS_UDP: [u16; 2] = [10001, crate::relay::PORT];

/// The inbound ports the table opens.
#[derive(Debug, Default, PartialEq)]
pub struct Allowed {
    pub tcp: BTreeSet<u16>,
    pub udp: BTreeSet<u16>,
}

fn port(text: &str, entry: &str) -> Result<u16> {
    text.parse()
        .context(|| format!("portmap.json entry {entry} names port {text:?}"))
}

/// Every container port portmap.json publishes on a host address other
/// than loopback, the ports always open, and tcp 8443 when `open_8443`.
/// An entry's value is a port or a range with an optional protocol, such as
/// `8080`, `10003/udp` or `8880-8882/tcp`, and its key is the host address
/// and port, such as `0.0.0.0:8080`.
pub fn allowed(portmap_json: &[u8], open_8443: bool) -> Result<Allowed> {
    let value: Value =
        serde_json::from_slice(portmap_json).context(|| "parse portmap.json".to_string())?;
    let groups = value
        .as_object()
        .ok_or_else(|| Error::new("portmap.json is not an object"))?;
    let mut out = Allowed::default();
    out.tcp.extend(ALWAYS_TCP);
    out.udp.extend(ALWAYS_UDP);
    if open_8443 {
        out.tcp.insert(8443);
    }
    for (group, entries) in groups {
        let entries = entries
            .as_object()
            .ok_or_else(|| Error::new(format!("portmap.json group {group} is not an object")))?;
        for (host, target) in entries {
            let entry = format!("{group}.{host}");
            let target = target
                .as_str()
                .ok_or_else(|| Error::new(format!("portmap.json entry {entry} is not a port")))?;
            let (address, _) = host.rsplit_once(':').ok_or_else(|| {
                Error::new(format!("portmap.json entry {entry} has no host port"))
            })?;
            let address: IpAddr = address
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse()
                .context(|| format!("portmap.json entry {entry} names host address {address:?}"))?;
            if address.is_loopback() {
                continue;
            }
            let (ports, protocol) = match target.split_once('/') {
                Some((ports, protocol)) => (ports, protocol),
                None => (target, "tcp"),
            };
            let (first, last) = match ports.split_once('-') {
                Some((first, last)) => (port(first, &entry)?, port(last, &entry)?),
                None => {
                    let only = port(ports, &entry)?;
                    (only, only)
                }
            };
            if first > last {
                return Err(Error::new(format!(
                    "portmap.json entry {entry} names the range {ports} backwards"
                )));
            }
            let set = match protocol {
                "tcp" => &mut out.tcp,
                "udp" => &mut out.udp,
                other => {
                    return Err(Error::new(format!(
                        "portmap.json entry {entry} names protocol {other:?}"
                    )));
                }
            };
            set.extend(first..=last);
        }
    }
    Ok(out)
}

/// An address as /proc/net/{tcp,udp}{,6} prints it: the address's bytes in
/// 32-bit words, each written as a host-order integer in hex.
fn proc_address(hex: &str) -> Result<IpAddr> {
    let word = |chunk: &str| {
        u32::from_str_radix(chunk, 16)
            .map(u32::to_ne_bytes)
            .context(|| format!("the socket address {hex}"))
    };
    match hex.len() {
        8 => Ok(IpAddr::V4(Ipv4Addr::from(word(hex)?))),
        32 => {
            let mut bytes = [0u8; 16];
            for (n, out) in bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let chunk = hex
                    .get(n * 8..n * 8 + 8)
                    .ok_or_else(|| Error::new(format!("the socket address {hex}")))?;
                *out = word(chunk)?;
            }
            Ok(IpAddr::V6(Ipv6Addr::from(bytes)))
        }
        _ => Err(Error::new(format!(
            "the socket address {hex} has no known length"
        ))),
    }
}

fn is_loopback(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => {
            v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
    }
}

/// The first socket in a /proc/net socket table that is in `state` on an
/// address other than loopback, as the table writes its address and port.
fn bound_beyond_loopback(table: &str, state: &str) -> Result<Option<String>> {
    for line in table.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let (Some(local), Some(st)) = (fields.get(1), fields.get(3)) else {
            continue;
        };
        if *st != state {
            continue;
        }
        let (hex, _) = local
            .split_once(':')
            .ok_or_else(|| Error::new(format!("the socket address {local} has no port")))?;
        if !is_loopback(proc_address(hex)?) {
            return Ok(Some((*local).to_string()));
        }
    }
    Ok(None)
}

/// The first network interface in `net` (a /sys/class/net) with hardware
/// behind it. Interfaces are folders there; a file beside them, such as the
/// bonding driver's bonding_masters, is not an interface.
fn hardware_interface(net: &Path) -> Result<Option<String>> {
    for entry in fs::read_dir(net).context(|| format!("list {}", net.display()))? {
        let path = entry.context(|| format!("list {}", net.display()))?.path();
        match fs::metadata(&path) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(Error::new(format!("{}: {error}", path.display()))),
        }
        let device = path.join("device");
        match fs::symlink_metadata(&device) {
            Ok(_) => {
                return Ok(Some(
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .ok_or_else(|| {
                            Error::new(format!("{} names no interface", path.display()))
                        })?,
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::new(format!("{}: {error}", device.display()))),
        }
    }
    Ok(None)
}

/// Why this network namespace is shared, or None when it is the container's
/// own: a device with hardware behind it, or a socket listening beyond
/// loopback before UniFi OS has started anything.
pub fn shared_namespace() -> Result<Option<String>> {
    if let Some(name) = hardware_interface(Path::new("/sys/class/net"))? {
        return Ok(Some(format!(
            "network device {name} has hardware behind it"
        )));
    }
    for (file, state) in [
        ("/proc/net/tcp", "0A"),
        ("/proc/net/tcp6", "0A"),
        ("/proc/net/udp", "07"),
        ("/proc/net/udp6", "07"),
    ] {
        let table = match fs::read_to_string(file) {
            Ok(table) => table,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(Error::new(format!("{file}: {error}"))),
        };
        if let Some(local) = bound_beyond_loopback(&table, state)? {
            return Ok(Some(format!("{file} lists a socket on {local}")));
        }
    }
    Ok(None)
}

/// How replies to the container's own connections are told apart.
#[derive(Debug, PartialEq)]
pub enum Replies {
    /// This namespace's conntrack tracks every packet that arrives, so a
    /// reply belongs to an established connection.
    Tracked,
    /// Replies are accepted by rule: tcp that is not a bare SYN, and udp to
    /// ports `first` to `last`, the container's ephemeral ports.
    Stateless { first: u16, last: u16 },
}

/// The interface kinds whose packets from outside can arrive in the container
/// with the host's conntrack entry still set: Linux passes their frames on
/// without clearing it, so a host that tracks them on the way, as bridge
/// netfilter does on a bridge parent, sets their ct state here.
const TAGGED_KINDS: [&str; 2] = ["ipvlan", "macvlan"];

/// The ports the kernel picks a connection's local port from.
const PORT_RANGE: &str = "/proc/sys/net/ipv4/ip_local_port_range";

/// The first and last port of the range in ip_local_port_range.
fn port_range(text: &str) -> Result<(u16, u16)> {
    let numbers: Vec<&str> = text.split_whitespace().collect();
    let [first, last] = numbers.as_slice() else {
        return Err(Error::new(format!(
            "{PORT_RANGE} reads {text:?}, not two ports"
        )));
    };
    let first: u16 = first
        .parse()
        .context(|| format!("{PORT_RANGE} reads {text:?}"))?;
    let last: u16 = last
        .parse()
        .context(|| format!("{PORT_RANGE} reads {text:?}"))?;
    if first > last {
        return Err(Error::new(format!(
            "{PORT_RANGE} reads {text:?}, a range backwards"
        )));
    }
    Ok((first, last))
}

/// Adds tc's ct action to the ingress of every ipvlan or macvlan interface
/// in `net` (a /sys/class/net), so this namespace's conntrack tracks what
/// arrives there; returns how replies are told apart, and logs it. When an
/// interface cannot take the action, replies are told apart by rule.
pub fn prepare_replies(net: &Path) -> Result<Replies> {
    let mut retracked = Vec::new();
    let mut failed = Vec::new();
    for entry in fs::read_dir(net).context(|| format!("list {}", net.display()))? {
        let path = entry.context(|| format!("list {}", net.display()))?.path();
        match fs::metadata(&path) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(Error::new(format!("{}: {error}", path.display()))),
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| Error::new(format!("{} names no interface", path.display())))?;
        if name == "lo" {
            continue;
        }
        let (index, kind) = rtnetlink::link(name)?;
        let Some(kind) = kind else {
            continue;
        };
        if !TAGGED_KINDS.contains(&kind.as_str()) {
            continue;
        }
        match rtnetlink::retrack(index) {
            Ok(()) => retracked.push(format!("{name} ({kind})")),
            Err(error) => failed.push((format!("{name} ({kind})"), format!("{name}: {error}"))),
        }
    }
    if failed.is_empty() {
        if !retracked.is_empty() {
            log(&format!(
                "firewall: packets arriving on {} can already be tracked by the host's connection tracking, so tc's ct action tracks them again in this container",
                retracked.join(", ")
            ));
        }
        return Ok(Replies::Tracked);
    }
    let text = fs::read_to_string(PORT_RANGE).context(|| format!("read {PORT_RANGE}"))?;
    let (first, last) = port_range(&text)?;
    let names: Vec<&str> = failed.iter().map(|(name, _)| name.as_str()).collect();
    let reasons: Vec<&str> = failed.iter().map(|(_, reason)| reason.as_str()).collect();
    log(&format!(
        "firewall: packets arriving on {} can already be tracked by the host's connection tracking, and tc's ct action could not be added ({}), so replies pass by rule: tcp that is not a bare SYN, and udp to ports {first}-{last}",
        names.join(", "),
        reasons.join("; ")
    ));
    Ok(Replies::Stateless { first, last })
}

/// TCP's flags byte, at offset 13 of its header, and the two flags the
/// stateless reply rule reads.
const TCP_FLAGS_OFFSET: u32 = 13;
const TCP_SYN: u8 = 0x02;
const TCP_ACK: u8 = 0x10;

fn tcp_flags() -> Payload {
    Payload::default()
        .with_base(NFT_PAYLOAD_TRANSPORT_HEADER)
        .with_offset(TCP_FLAGS_OFFSET)
        .with_len(1u32)
        .with_dreg(Register::Reg1)
}

fn rule(chain: &Chain) -> Result<Rule> {
    Rule::new(chain).context(|| "build a firewall rule".to_string())
}

fn ct_state(chain: &Chain, states: ConnTrackState) -> Result<Rule> {
    let mask = Bitwise::new(states.bits().to_ne_bytes(), 0u32.to_ne_bytes())
        .context(|| "build a firewall rule".to_string())?;
    Ok(rule(chain)?
        .with_expr(Conntrack::new(ConntrackKey::State))
        .with_expr(mask)
        .with_expr(Cmp::new(CmpOp::Neq, 0u32.to_ne_bytes())))
}

/// Replaces the table with one that opens `allowed` and lets in the replies
/// `replies` describes, in one atomic batch.
pub fn apply(allowed: &Allowed, replies: &Replies) -> Result<()> {
    let mut batch = Batch::new();
    let table = Table::new(ProtocolFamily::Inet).with_name(TABLE);
    batch.add(&table, MsgType::Add);
    batch.add(&table, MsgType::Del);
    batch.add(&table, MsgType::Add);
    let chain = Chain::new(&table)
        .with_name(CHAIN)
        .with_hook(Hook::new(HookClass::In, 0))
        .with_policy(ChainPolicy::Drop)
        .add_to_batch(&mut batch);
    rule(&chain)?
        .iiface("lo")
        .context(|| "build the loopback rule".to_string())?
        .accept()
        .add_to_batch(&mut batch);
    ct_state(&chain, ConnTrackState::INVALID)?
        .drop()
        .add_to_batch(&mut batch);
    ct_state(
        &chain,
        ConnTrackState::ESTABLISHED | ConnTrackState::RELATED,
    )?
    .accept()
    .add_to_batch(&mut batch);
    if let Replies::Stateless { first, last } = replies {
        let syn_and_ack = Bitwise::new([TCP_SYN | TCP_ACK], [0u8])
            .context(|| "build a firewall rule".to_string())?;
        rule(&chain)?
            .protocol(Protocol::TCP)
            .with_expr(tcp_flags())
            .with_expr(syn_and_ack)
            .with_expr(Cmp::new(CmpOp::Neq, [TCP_SYN]))
            .accept()
            .add_to_batch(&mut batch);
        rule(&chain)?
            .protocol(Protocol::UDP)
            .with_expr(
                HighLevelPayload::Transport(TransportHeaderField::Udp(UDPHeaderField::Dport))
                    .build(),
            )
            .with_expr(Cmp::new(CmpOp::Gte, first.to_be_bytes()))
            .with_expr(Cmp::new(CmpOp::Lte, last.to_be_bytes()))
            .accept()
            .add_to_batch(&mut batch);
    }
    rule(&chain)?.icmp().accept().add_to_batch(&mut batch);
    rule(&chain)?
        .with_expr(Meta::new(MetaType::L4Proto))
        .with_expr(Cmp::new(CmpOp::Eq, [IPPROTO_ICMPV6]))
        .accept()
        .add_to_batch(&mut batch);
    for port in &allowed.tcp {
        rule(&chain)?
            .dport(*port, Protocol::TCP)
            .accept()
            .add_to_batch(&mut batch);
    }
    for port in &allowed.udp {
        rule(&chain)?
            .dport(*port, Protocol::UDP)
            .accept()
            .add_to_batch(&mut batch);
    }
    batch
        .send()
        .context(|| format!("write the nf_tables table inet {TABLE}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORTMAP: &[u8] = br#"{"uos": {"0.0.0.0:10003": "10003/udp"}, "network": {"0.0.0.0:3478": "3478/udp", "0.0.0.0:8080": "8080", "0.0.0.0:8880": "8880-8882"}, "ucore": {"127.0.0.1:11084": "11084"}}"#;

    #[test]
    fn opens_published_ports_and_leaves_loopback_ones_closed() {
        let open = allowed(PORTMAP, false).unwrap();
        assert_eq!(
            open.tcp.into_iter().collect::<Vec<_>>(),
            [80, 443, 8080, 8880, 8881, 8882]
        );
        assert_eq!(
            open.udp.into_iter().collect::<Vec<_>>(),
            [3478, 10001, 10002, 10003]
        );
        assert!(allowed(PORTMAP, true).unwrap().tcp.contains(&8443));
    }

    #[test]
    fn reads_the_ephemeral_port_range() {
        assert_eq!(port_range("32768\t60999\n").unwrap(), (32768, 60999));
        assert!(port_range("32768").is_err());
        assert!(port_range("60999 32768").is_err());
        assert!(port_range("1 2 3").is_err());
        assert!(port_range("low high").is_err());
    }

    #[test]
    fn refuses_entries_it_cannot_read() {
        assert!(allowed(br#"{"n": {"0.0.0.0:1": "1/sctp"}}"#, false).is_err());
        assert!(allowed(br#"{"n": {"0.0.0.0:1": "9-2"}}"#, false).is_err());
        assert!(allowed(br#"{"n": {"nowhere": "1"}}"#, false).is_err());
        assert!(allowed(br#"{"n": {"0.0.0.0:1": "port"}}"#, false).is_err());
    }

    #[test]
    fn reads_proc_net_addresses() {
        let v4 = Ipv4Addr::new(127, 0, 0, 11);
        let hex = format!("{:08X}", u32::from_ne_bytes(v4.octets()));
        assert_eq!(proc_address(&hex).unwrap(), IpAddr::V4(v4));
        let words: String = Ipv6Addr::LOCALHOST
            .octets()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| format!("{:08X}", u32::from_ne_bytes(*c)))
            .collect();
        assert!(is_loopback(proc_address(&words).unwrap()));
        assert!(proc_address("123").is_err());
    }

    #[test]
    fn finds_hardware_interfaces_and_skips_files() {
        use std::os::unix::fs::symlink;

        let net = crate::scratch::folder("net");
        fs::create_dir(net.join("lo")).unwrap();
        fs::create_dir(net.join("eth0")).unwrap();
        fs::write(net.join("bonding_masters"), "bond0\n").unwrap();
        assert_eq!(hardware_interface(&net).unwrap(), None);
        fs::create_dir(net.join("eno1")).unwrap();
        symlink("../../devices/pci0000:00", net.join("eno1").join("device")).unwrap();
        assert_eq!(hardware_interface(&net).unwrap().as_deref(), Some("eno1"));
        fs::remove_dir_all(&net).unwrap();
    }

    #[test]
    fn finds_sockets_beyond_loopback() {
        let loopback = format!(
            "{:08X}",
            u32::from_ne_bytes(Ipv4Addr::new(127, 0, 0, 11).octets())
        );
        let header = "  sl  local_address rem_address   st";
        let private = format!("{header}\n   0: {loopback}:A1B2 00000000:0000 0A\n");
        assert_eq!(bound_beyond_loopback(&private, "0A").unwrap(), None);
        let shared = format!("{private}   1: 00000000:0016 00000000:0000 0A\n");
        assert_eq!(
            bound_beyond_loopback(&shared, "0A").unwrap().as_deref(),
            Some("00000000:0016")
        );
        let connected = format!("{header}\n   0: 00000000:0016 0100000A:1234 01\n");
        assert_eq!(bound_beyond_loopback(&connected, "0A").unwrap(), None);
    }
}
