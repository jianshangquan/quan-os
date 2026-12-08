use super::ethernet::MacAddr;
use super::ipv4::{self, PROTO_ICMP};
use super::{Ipv4Addr, NetState};
use crate::arch::interrupts;

pub fn handle(state: &mut NetState, src_mac: MacAddr, src_ip: Ipv4Addr, payload: &[u8]) {
    if payload.len() < 8 {
        return;
    }
    let ty = payload[0];
    let code = payload[1];
    if ty == 8 && code == 0 {
        // Echo request -> reply
        let mut reply = payload.to_vec();
        reply[0] = 0; // echo reply
        reply[2] = 0;
        reply[3] = 0;
        let csum = ipv4::checksum(&reply);
        reply[2..4].copy_from_slice(&csum.to_be_bytes());
        let _ = ipv4::send(state, src_mac, src_ip, PROTO_ICMP, &reply);
    } else if ty == 0 && code == 0 {
        super::note_ping_reply(interrupts::uptime_ticks());
    }
}

pub fn send_echo_request(
    state: &mut NetState,
    dst_mac: MacAddr,
    dst_ip: Ipv4Addr,
    ident: u16,
    seq: u16,
) -> Result<(), &'static str> {
    let mut payload = [0u8; 16];
    payload[0] = 8; // echo request
    payload[1] = 0;
    payload[4..6].copy_from_slice(&ident.to_be_bytes());
    payload[6..8].copy_from_slice(&seq.to_be_bytes());
    for (i, b) in payload[8..].iter_mut().enumerate() {
        *b = i as u8;
    }
    let csum = ipv4::checksum(&payload);
    payload[2..4].copy_from_slice(&csum.to_be_bytes());
    ipv4::send(state, dst_mac, dst_ip, PROTO_ICMP, &payload)
}
