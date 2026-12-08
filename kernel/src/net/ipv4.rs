use alloc::vec::Vec;

use super::ethernet::{self, MacAddr};
use super::icmp;
use super::udp;
use super::{Ipv4Addr, NetState};

pub const PROTO_ICMP: u8 = 1;
pub const PROTO_UDP: u8 = 17;

pub fn handle(state: &mut NetState, src_mac: MacAddr, packet: &[u8]) {
    if packet.len() < 20 {
        return;
    }
    let ihl = (packet[0] & 0x0F) as usize * 4;
    if ihl < 20 || packet.len() < ihl {
        return;
    }
    let proto = packet[9];
    let src = Ipv4Addr([packet[12], packet[13], packet[14], packet[15]]);
    let dst = Ipv4Addr([packet[16], packet[17], packet[18], packet[19]]);
    if dst != state.config.ip && dst.0 != [255, 255, 255, 255] {
        return;
    }
    let payload = &packet[ihl..];
    match proto {
        PROTO_ICMP => icmp::handle(state, src_mac, src, payload),
        PROTO_UDP => udp::handle(payload),
        _ => {}
    }
}

pub fn build(
    src: Ipv4Addr,
    dst: Ipv4Addr,
    proto: u8,
    payload: &[u8],
) -> Vec<u8> {
    let total = 20 + payload.len();
    let mut pkt = Vec::with_capacity(total);
    pkt.push(0x45); // v4, ihl=5
    pkt.push(0); // DSCP
    pkt.extend_from_slice(&(total as u16).to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes()); // id
    pkt.extend_from_slice(&0u16.to_be_bytes()); // flags/frag
    pkt.push(64); // TTL
    pkt.push(proto);
    pkt.extend_from_slice(&0u16.to_be_bytes()); // checksum placeholder
    pkt.extend_from_slice(&src.0);
    pkt.extend_from_slice(&dst.0);
    pkt.extend_from_slice(payload);

    let sum = checksum(&pkt[0..20]);
    pkt[10..12].copy_from_slice(&sum.to_be_bytes());
    pkt
}

pub fn send(
    state: &mut NetState,
    dst_mac: MacAddr,
    dst_ip: Ipv4Addr,
    proto: u8,
    payload: &[u8],
) -> Result<(), &'static str> {
    let pkt = build(state.config.ip, dst_ip, proto, payload);
    let frame = ethernet::build(state.nic.mac(), dst_mac, ethernet::ETHERTYPE_IPV4, &pkt);
    state.nic.send(&frame)?;
    state.tx_ok += 1;
    Ok(())
}

pub fn checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let mut i = 0;
    while i + 1 < data.len() {
        sum += u16::from_be_bytes([data[i], data[i + 1]]) as u32;
        i += 2;
    }
    if i < data.len() {
        sum += (data[i] as u32) << 8;
    }
    while (sum >> 16) != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}
