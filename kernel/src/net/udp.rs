use alloc::vec::Vec;

use super::ethernet::MacAddr;
use super::ipv4::{self, PROTO_UDP};
use super::{Ipv4Addr, NetState};
use crate::println;

pub fn handle(payload: &[u8]) {
    if payload.len() < 8 {
        return;
    }
    let src_port = u16::from_be_bytes([payload[0], payload[1]]);
    let dst_port = u16::from_be_bytes([payload[2], payload[3]]);
    let data = &payload[8..];
    println!(
        "udp rx sport={} dport={} len={}",
        src_port,
        dst_port,
        data.len()
    );
}

pub fn send(
    state: &mut NetState,
    dst_mac: MacAddr,
    dst_ip: Ipv4Addr,
    dst_port: u16,
    src_port: u16,
    data: &[u8],
) -> Result<(), &'static str> {
    let len = 8 + data.len();
    let mut udp = Vec::with_capacity(len);
    udp.extend_from_slice(&src_port.to_be_bytes());
    udp.extend_from_slice(&dst_port.to_be_bytes());
    udp.extend_from_slice(&(len as u16).to_be_bytes());
    udp.extend_from_slice(&0u16.to_be_bytes()); // checksum optional for IPv4
    udp.extend_from_slice(data);
    ipv4::send(state, dst_mac, dst_ip, PROTO_UDP, &udp)
}
