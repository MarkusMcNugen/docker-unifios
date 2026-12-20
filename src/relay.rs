//! Device discovery on Docker's bridge network. Docker passes each datagram
//! of a published udp port to one socket, while UniFi OS listens for device
//! discovery with two on udp 10001, UniFi Core's and uos-discovery-client's.
//! Published on udp 10002 instead, this relay sends each datagram on to the
//! loopback broadcast address on port 10001, which both receive. On a
//! network where the container has its own LAN address, discovery arrives
//! on 10001 directly and the relay receives nothing.

use std::convert::Infallible;
use std::net::UdpSocket;

use crate::error::{Context, Result};
use crate::log;

/// The port the relay listens on.
pub const PORT: u16 = 10002;
const DISCOVERY: &str = "127.255.255.255:10001";

pub fn run() -> Result<Infallible> {
    let inbound = UdpSocket::bind(("0.0.0.0", PORT)).context(|| format!("listen on udp {PORT}"))?;
    let outbound =
        UdpSocket::bind("127.0.0.1:0").context(|| "open the relay's sending socket".to_string())?;
    outbound
        .set_broadcast(true)
        .context(|| "allow the relay to broadcast".to_string())?;
    log(&format!(
        "relay: device discovery arriving on udp {PORT} goes on to {DISCOVERY}"
    ));
    let mut buffer = vec![0u8; 65_536];
    loop {
        let (length, _) = inbound
            .recv_from(&mut buffer)
            .context(|| format!("receive on udp {PORT}"))?;
        outbound
            .send_to(&buffer[..length], DISCOVERY)
            .context(|| format!("send to {DISCOVERY}"))?;
    }
}
