//! The routing netlink requests the firewall makes: the kind of a network
//! interface, and tc's ct action on an interface's ingress, which makes this
//! namespace's conntrack track every packet arriving there, whatever another
//! namespace's conntrack attached to it on the way in.

use std::os::fd::OwnedFd;

use rustix::io::Errno;
use rustix::net::{AddressFamily, RecvFlags, SendFlags, SocketFlags, SocketType};

use crate::error::{Context, Error, Result};

const NLMSG_HEADER: usize = 16;
const NLMSG_ERROR: u16 = 2;
const NLM_F_REQUEST: u16 = 0x1;
const NLM_F_ACK: u16 = 0x4;
const NLM_F_EXCL: u16 = 0x200;
const NLM_F_CREATE: u16 = 0x400;
const NLA_F_NESTED: u16 = 0x8000;
const NLA_TYPE_MASK: u16 = 0x3fff;
const RTM_NEWLINK: u16 = 16;
const RTM_GETLINK: u16 = 18;
const RTM_NEWQDISC: u16 = 36;
const RTM_DELQDISC: u16 = 37;
const RTM_NEWTFILTER: u16 = 44;
/// The sizes of struct ifinfomsg and struct tcmsg.
const IFINFOMSG: usize = 16;
const TCMSG: usize = 20;
const IFLA_IFNAME: u16 = 3;
const IFLA_LINKINFO: u16 = 18;
const IFLA_INFO_KIND: u16 = 1;
const TCA_KIND: u16 = 1;
const TCA_OPTIONS: u16 = 2;
const TCA_MATCHALL_ACT: u16 = 2;
const TCA_ACT_KIND: u16 = 1;
const TCA_ACT_OPTIONS: u16 = 2;
const TCA_CT_PARMS: u16 = 1;
/// TC_H_CLSACT, the clsact qdisc's parent; TC_H_MAKE(TC_H_CLSACT, 0), its
/// handle; and TC_H_MAKE(TC_H_CLSACT, TC_H_MIN_INGRESS), its ingress hook.
const CLSACT_PARENT: u32 = 0xffff_fff1;
const CLSACT_HANDLE: u32 = 0xffff_0000;
const CLSACT_INGRESS: u32 = 0xffff_fff2;
/// TC_ACT_PIPE: the packet goes on past the action.
const TC_ACT_PIPE: i32 = 3;
/// ETH_P_ALL: every protocol.
const ETH_P_ALL: u16 = 0x0003;
const FILTER_PRIORITY: u32 = 1;
/// The size of struct tc_ct, whose third field is the action's verdict.
const TC_CT: usize = 20;
/// The kernel replies EAGAIN once for each tc module it has just loaded:
/// cls_matchall and act_ct.
const MODULE_LOADS: u32 = 2;

/// One message of a routing netlink exchange.
#[derive(Debug)]
struct Message {
    kind: u16,
    seq: u32,
    body: Vec<u8>,
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16> {
    bytes
        .get(at..at + 2)
        .map(|b| u16::from_ne_bytes([b[0], b[1]]))
        .ok_or_else(|| Error::new("a netlink message ends early"))
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32> {
    bytes
        .get(at..at + 4)
        .map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| Error::new("a netlink message ends early"))
}

fn i32_at(bytes: &[u8], at: usize) -> Result<i32> {
    bytes
        .get(at..at + 4)
        .map(|b| i32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| Error::new("a netlink message ends early"))
}

fn pad(bytes: &mut Vec<u8>) {
    while !bytes.len().is_multiple_of(4) {
        bytes.push(0);
    }
}

/// A request under construction: the netlink header, a fixed struct, and
/// attributes, each padded to four bytes.
struct Request {
    bytes: Vec<u8>,
}

impl Request {
    fn new(kind: u16, flags: u16, seq: u32, fixed: &[u8]) -> Self {
        let mut bytes = Vec::with_capacity(256);
        bytes.extend_from_slice(&0u32.to_ne_bytes());
        bytes.extend_from_slice(&kind.to_ne_bytes());
        bytes.extend_from_slice(&flags.to_ne_bytes());
        bytes.extend_from_slice(&seq.to_ne_bytes());
        bytes.extend_from_slice(&0u32.to_ne_bytes());
        bytes.extend_from_slice(fixed);
        pad(&mut bytes);
        Self { bytes }
    }

    fn attr(&mut self, kind: u16, value: &[u8]) -> Result<()> {
        let len = u16::try_from(4 + value.len())
            .context(|| format!("netlink attribute {kind}'s length"))?;
        self.bytes.extend_from_slice(&len.to_ne_bytes());
        self.bytes.extend_from_slice(&kind.to_ne_bytes());
        self.bytes.extend_from_slice(value);
        pad(&mut self.bytes);
        Ok(())
    }

    /// Opens a nested attribute; returns where its length is written when it
    /// closes.
    fn open(&mut self, kind: u16) -> usize {
        let at = self.bytes.len();
        self.bytes.extend_from_slice(&0u16.to_ne_bytes());
        self.bytes
            .extend_from_slice(&(kind | NLA_F_NESTED).to_ne_bytes());
        at
    }

    fn close(&mut self, at: usize) -> Result<()> {
        let len = u16::try_from(self.bytes.len() - at)
            .context(|| "a nested netlink attribute's length".to_string())?;
        self.bytes[at..at + 2].copy_from_slice(&len.to_ne_bytes());
        Ok(())
    }

    fn finish(mut self) -> Result<Vec<u8>> {
        let len =
            u32::try_from(self.bytes.len()).context(|| "a netlink message's length".to_string())?;
        self.bytes[..4].copy_from_slice(&len.to_ne_bytes());
        Ok(self.bytes)
    }
}

/// The messages in one buffer the kernel sent.
fn parse(bytes: &[u8]) -> Result<Vec<Message>> {
    let mut messages = Vec::new();
    let mut at = 0;
    while at + NLMSG_HEADER <= bytes.len() {
        let len = usize::try_from(u32_at(bytes, at)?)
            .context(|| "a netlink message's length".to_string())?;
        if len < NLMSG_HEADER || at + len > bytes.len() {
            return Err(Error::new(format!("a netlink message claims {len} bytes")));
        }
        messages.push(Message {
            kind: u16_at(bytes, at + 4)?,
            seq: u32_at(bytes, at + 8)?,
            body: bytes[at + NLMSG_HEADER..at + len].to_vec(),
        });
        at += len.next_multiple_of(4);
    }
    Ok(messages)
}

/// The attributes in `bytes`, each with its type as sent, flags included.
fn parse_attrs(bytes: &[u8]) -> Result<Vec<(u16, &[u8])>> {
    let mut attrs = Vec::new();
    let mut at = 0;
    while at + 4 <= bytes.len() {
        let len = usize::from(u16_at(bytes, at)?);
        if len < 4 || at + len > bytes.len() {
            return Err(Error::new(format!(
                "a netlink attribute claims {len} bytes"
            )));
        }
        attrs.push((u16_at(bytes, at + 2)?, &bytes[at + 4..at + len]));
        at += len.next_multiple_of(4);
    }
    Ok(attrs)
}

fn with_nul(text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

/// A netlink string, without the zero byte that ends it.
fn text(value: &[u8]) -> Result<String> {
    let trimmed = match value.strip_suffix(&[0]) {
        Some(trimmed) => trimmed,
        None => value,
    };
    String::from_utf8(trimmed.to_vec()).context(|| "a netlink string".to_string())
}

fn open_socket() -> Result<OwnedFd> {
    rustix::net::socket_with(
        AddressFamily::NETLINK,
        SocketType::RAW,
        SocketFlags::CLOEXEC,
        None,
    )
    .context(|| "open a routing netlink socket".to_string())
}

/// Sends `request` and returns the message that ends the kernel's reply to
/// it: its error or acknowledgement, or its reply when no acknowledgement was
/// requested.
fn exchange(socket: &OwnedFd, request: &[u8], seq: u32) -> Result<Message> {
    rustix::net::send(socket, request, SendFlags::empty())
        .context(|| "send a routing netlink request".to_string())?;
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let (len, _) = rustix::net::recv(socket, &mut buf[..], RecvFlags::empty())
            .context(|| "read the kernel's routing netlink reply".to_string())?;
        if let Some(message) = parse(&buf[..len])?.into_iter().find(|m| m.seq == seq) {
            return Ok(message);
        }
    }
}

/// The kernel's error for a request sent with NLM_F_ACK, or None when it
/// acknowledged the request.
fn error_of(message: &Message) -> Result<Option<Errno>> {
    if message.kind != NLMSG_ERROR {
        return Err(Error::new(format!(
            "the kernel replied with netlink message type {}",
            message.kind
        )));
    }
    let code = i32_at(&message.body, 0)?;
    if code == 0 {
        Ok(None)
    } else {
        Ok(Some(Errno::from_raw_os_error(code.saturating_neg())))
    }
}

/// The index and kind of an RTM_NEWLINK message's interface.
fn link_of(message: &Message) -> Result<(i32, Option<String>)> {
    if message.kind != RTM_NEWLINK {
        return Err(Error::new(format!(
            "the kernel replied with netlink message type {}",
            message.kind
        )));
    }
    let index = i32_at(&message.body, 4)?;
    let attrs = parse_attrs(
        message
            .body
            .get(IFINFOMSG..)
            .ok_or_else(|| Error::new("a netlink link message ends early"))?,
    )?;
    let Some((_, info)) = attrs
        .iter()
        .find(|(kind, _)| kind & NLA_TYPE_MASK == IFLA_LINKINFO)
    else {
        return Ok((index, None));
    };
    let kind = parse_attrs(info)?
        .into_iter()
        .find(|(kind, _)| kind & NLA_TYPE_MASK == IFLA_INFO_KIND)
        .map(|(_, value)| text(value))
        .transpose()?;
    Ok((index, kind))
}

/// The index and kind of the interface `name`: the kind is the driver's name
/// for a virtual device, such as veth, ipvlan or macvlan, and None for a
/// device that reports none.
pub fn link(name: &str) -> Result<(i32, Option<String>)> {
    let socket = open_socket()?;
    let mut request = Request::new(RTM_GETLINK, NLM_F_REQUEST, 1, &[0; IFINFOMSG]);
    request.attr(IFLA_IFNAME, &with_nul(name))?;
    let answer = exchange(&socket, &request.finish()?, 1)?;
    if answer.kind == NLMSG_ERROR {
        return match error_of(&answer)? {
            Some(errno) => Err(Error::new(format!("read interface {name}: {errno}"))),
            None => Err(Error::new(format!(
                "read interface {name}: the kernel acknowledged without a reply"
            ))),
        };
    }
    link_of(&answer).context(|| format!("read interface {name}"))
}

fn tcmsg(index: i32, handle: u32, parent: u32, info: u32) -> [u8; TCMSG] {
    let mut tcmsg = [0u8; TCMSG];
    tcmsg[4..8].copy_from_slice(&index.to_ne_bytes());
    tcmsg[8..12].copy_from_slice(&handle.to_ne_bytes());
    tcmsg[12..16].copy_from_slice(&parent.to_ne_bytes());
    tcmsg[16..20].copy_from_slice(&info.to_ne_bytes());
    tcmsg
}

/// A request that adds (RTM_NEWQDISC) or removes (RTM_DELQDISC) the clsact
/// qdisc on interface `index`.
fn clsact_request(index: i32, kind: u16, flags: u16, seq: u32) -> Result<Vec<u8>> {
    let mut request = Request::new(
        kind,
        NLM_F_REQUEST | NLM_F_ACK | flags,
        seq,
        &tcmsg(index, CLSACT_HANDLE, CLSACT_PARENT, 0),
    );
    request.attr(TCA_KIND, b"clsact\0")?;
    request.finish()
}

/// A request that adds a matchall filter to the clsact ingress hook of
/// interface `index`, for every protocol, whose one action is ct.
fn ct_filter_request(index: i32, seq: u32) -> Result<Vec<u8>> {
    let info = (FILTER_PRIORITY << 16) | u32::from(ETH_P_ALL.to_be());
    let mut request = Request::new(
        RTM_NEWTFILTER,
        NLM_F_REQUEST | NLM_F_ACK | NLM_F_CREATE | NLM_F_EXCL,
        seq,
        &tcmsg(index, 0, CLSACT_INGRESS, info),
    );
    request.attr(TCA_KIND, b"matchall\0")?;
    let options = request.open(TCA_OPTIONS);
    let actions = request.open(TCA_MATCHALL_ACT);
    let first = request.open(1);
    request.attr(TCA_ACT_KIND, b"ct\0")?;
    let ct = request.open(TCA_ACT_OPTIONS);
    let mut parms = [0u8; TC_CT];
    parms[8..12].copy_from_slice(&TC_ACT_PIPE.to_ne_bytes());
    request.attr(TCA_CT_PARMS, &parms)?;
    request.close(ct)?;
    request.close(first)?;
    request.close(actions)?;
    request.close(options)?;
    request.finish()
}

/// Adds tc's ct action to the ingress of interface `index`: a clsact qdisc,
/// and a matchall filter whose one action is ct. A qdisc added here is
/// removed again when the filter cannot be added.
pub fn retrack(index: i32) -> Result<()> {
    let socket = open_socket()?;
    let mut seq = 1;
    let request = clsact_request(index, RTM_NEWQDISC, NLM_F_CREATE | NLM_F_EXCL, seq)?;
    let added = match error_of(&exchange(&socket, &request, seq)?)? {
        None => true,
        Some(errno) if errno == Errno::EXIST => false,
        Some(errno) => return Err(Error::new(format!("add a clsact qdisc: {errno}"))),
    };
    let mut loads = 0;
    let outcome = loop {
        seq += 1;
        let request = ct_filter_request(index, seq)?;
        match error_of(&exchange(&socket, &request, seq)?)? {
            None => break Ok(()),
            Some(errno) if errno == Errno::AGAIN && loads < MODULE_LOADS => loads += 1,
            Some(errno) => {
                break Err(Error::new(format!(
                    "add a matchall filter with the ct action: {errno}"
                )));
            }
        }
    };
    let Err(error) = outcome else {
        return Ok(());
    };
    if !added {
        return Err(error);
    }
    seq += 1;
    let removal = clsact_request(index, RTM_DELQDISC, 0, seq)
        .and_then(|request| exchange(&socket, &request, seq))
        .and_then(|answer| error_of(&answer));
    match removal {
        Ok(None) => Err(error),
        Ok(Some(errno)) => Err(Error::new(format!(
            "{error}; and remove the clsact qdisc again: {errno}"
        ))),
        Err(also) => Err(Error::new(format!(
            "{error}; and remove the clsact qdisc again: {also}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only(request: &[u8]) -> Message {
        let mut messages = parse(request).unwrap();
        assert_eq!(messages.len(), 1);
        messages.remove(0)
    }

    fn nested(value: (u16, &[u8]), kind: u16) -> Vec<(u16, &[u8])> {
        assert_eq!(value.0, kind | NLA_F_NESTED);
        parse_attrs(value.1).unwrap()
    }

    #[test]
    fn writes_a_matchall_filter_whose_one_action_is_ct() {
        let request = ct_filter_request(7, 3).unwrap();
        let message = only(&request);
        assert_eq!(message.kind, RTM_NEWTFILTER);
        assert_eq!(
            u16_at(&request, 6).unwrap(),
            NLM_F_REQUEST | NLM_F_ACK | NLM_F_CREATE | NLM_F_EXCL
        );
        assert_eq!(message.seq, 3);
        assert_eq!(i32_at(&message.body, 4).unwrap(), 7);
        assert_eq!(u32_at(&message.body, 12).unwrap(), CLSACT_INGRESS);
        let info = u32_at(&message.body, 16).unwrap();
        assert_eq!(info >> 16, FILTER_PRIORITY);
        assert_eq!((info & 0xffff) as u16, ETH_P_ALL.to_be());

        let top = parse_attrs(&message.body[TCMSG..]).unwrap();
        assert_eq!(top.len(), 2);
        assert_eq!(top[0], (TCA_KIND, &b"matchall\0"[..]));
        let options = nested(top[1], TCA_OPTIONS);
        let actions = nested(options[0], TCA_MATCHALL_ACT);
        let action = nested(actions[0], 1);
        assert_eq!(action[0], (TCA_ACT_KIND, &b"ct\0"[..]));
        let ct = nested(action[1], TCA_ACT_OPTIONS);
        assert_eq!(ct[0].0, TCA_CT_PARMS);
        assert_eq!(ct[0].1.len(), TC_CT);
        assert_eq!(i32_at(ct[0].1, 8).unwrap(), TC_ACT_PIPE);
    }

    #[test]
    fn writes_the_clsact_qdisc_requests() {
        let add = only(&clsact_request(4, RTM_NEWQDISC, NLM_F_CREATE | NLM_F_EXCL, 1).unwrap());
        assert_eq!(add.kind, RTM_NEWQDISC);
        assert_eq!(u32_at(&add.body, 8).unwrap(), CLSACT_HANDLE);
        assert_eq!(u32_at(&add.body, 12).unwrap(), CLSACT_PARENT);
        let attrs = parse_attrs(&add.body[TCMSG..]).unwrap();
        assert_eq!(attrs, [(TCA_KIND, &b"clsact\0"[..])]);
        let removal = clsact_request(4, RTM_DELQDISC, 0, 2).unwrap();
        assert_eq!(only(&removal).kind, RTM_DELQDISC);
        assert_eq!(u16_at(&removal, 6).unwrap(), NLM_F_REQUEST | NLM_F_ACK);
    }

    fn reply(kind: u16, index: i32, link_kind: Option<&str>) -> Message {
        let mut fixed = [0u8; IFINFOMSG];
        fixed[4..8].copy_from_slice(&index.to_ne_bytes());
        let mut request = Request::new(kind, 0, 9, &fixed);
        request.attr(IFLA_IFNAME, b"eth0\0").unwrap();
        if let Some(link_kind) = link_kind {
            let info = request.open(IFLA_LINKINFO);
            request.attr(IFLA_INFO_KIND, &with_nul(link_kind)).unwrap();
            request.close(info).unwrap();
        }
        only(&request.finish().unwrap())
    }

    #[test]
    fn reads_an_interfaces_index_and_kind() {
        assert_eq!(
            link_of(&reply(RTM_NEWLINK, 709, Some("ipvlan"))).unwrap(),
            (709, Some("ipvlan".to_string()))
        );
        assert_eq!(link_of(&reply(RTM_NEWLINK, 2, None)).unwrap(), (2, None));
        assert!(link_of(&reply(RTM_GETLINK, 2, None)).is_err());
    }

    #[test]
    fn reads_the_kernels_verdict() {
        let verdict = |code: i32| {
            let mut body = code.to_ne_bytes().to_vec();
            body.extend_from_slice(&[0u8; NLMSG_HEADER]);
            Message {
                kind: NLMSG_ERROR,
                seq: 1,
                body,
            }
        };
        assert_eq!(error_of(&verdict(0)).unwrap(), None);
        assert_eq!(error_of(&verdict(-2)).unwrap(), Some(Errno::NOENT));
        assert!(error_of(&reply(RTM_NEWLINK, 1, None)).is_err());
    }

    #[test]
    fn refuses_messages_that_claim_more_than_they_have() {
        let mut bytes = Request::new(RTM_NEWLINK, 0, 1, &[0; IFINFOMSG])
            .finish()
            .unwrap();
        bytes[0] = 200;
        assert!(parse(&bytes).is_err());
        assert!(parse_attrs(&[8, 0, 1, 0]).is_err());
    }
}
