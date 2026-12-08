use alloc::vec::Vec;
use spin::Mutex;

use super::ethernet::{self, MacAddr};
use super::{Ipv4Addr, NetState};

const HTYPE_ETH: u16 = 1;
const PTYPE_IPV4: u16 = 0x0800;
const OPER_REQUEST: u16 = 1;
const OPER_REPLY: u16 = 2;

#[derive(Clone, Copy)]
struct ArpEntry {
    ip: Ipv4Addr,
    mac: MacAddr,
}

static CACHE: Mutex<[Option<ArpEntry>; 16]> = Mutex::new([None; 16]);

pub fn handle(payload: &[u8], our_ip: Ipv4Addr, our_mac: MacAddr) -> Option<Vec<u8>> {
    if payload.len() < 28 {
        return None;
    }
    let oper = u16::from_be_bytes([payload[6], payload[7]]);
    let mut sha = [0u8; 6];
    sha.copy_from_slice(&payload[8..14]);
    let spa = Ipv4Addr([payload[14], payload[15], payload[16], payload[17]]);
    let tpa = Ipv4Addr([payload[24], payload[25], payload[26], payload[27]]);

    cache_insert(spa, MacAddr(sha));

    if oper == OPER_REQUEST && tpa == our_ip {
        let mut reply = [0u8; 28];
        reply[0..2].copy_from_slice(&HTYPE_ETH.to_be_bytes());
        reply[2..4].copy_from_slice(&PTYPE_IPV4.to_be_bytes());
        reply[4] = 6;
        reply[5] = 4;
        reply[6..8].copy_from_slice(&OPER_REPLY.to_be_bytes());
        reply[8..14].copy_from_slice(&our_mac.0);
        reply[14..18].copy_from_slice(&our_ip.0);
        reply[18..24].copy_from_slice(&sha);
        reply[24..28].copy_from_slice(&tpa.0); // requester IP is spa; target is who asked
        // Fix: tpa in reply should be spa (requester protocol addr)
        reply[24..28].copy_from_slice(&spa.0);
        return Some(ethernet::build(
            our_mac,
            MacAddr(sha),
            ethernet::ETHERTYPE_ARP,
            &reply,
        ));
    }
    None
}

pub fn resolve(state: &mut NetState, ip: Ipv4Addr) -> Result<MacAddr, &'static str> {
    if let Some(mac) = cache_lookup(ip) {
        return Ok(mac);
    }

    // Send request
    let mut req = [0u8; 28];
    req[0..2].copy_from_slice(&HTYPE_ETH.to_be_bytes());
    req[2..4].copy_from_slice(&PTYPE_IPV4.to_be_bytes());
    req[4] = 6;
    req[5] = 4;
    req[6..8].copy_from_slice(&OPER_REQUEST.to_be_bytes());
    req[8..14].copy_from_slice(&state.nic.mac().0);
    req[14..18].copy_from_slice(&state.config.ip.0);
    // tha = 0
    req[24..28].copy_from_slice(&ip.0);
    let frame = ethernet::build(
        state.nic.mac(),
        MacAddr::BROADCAST,
        ethernet::ETHERTYPE_ARP,
        &req,
    );
    state.nic.send(&frame).map_err(|_| "arp send failed")?;
    state.tx_ok += 1;

    // Poll for reply
    let mut buf = [0u8; 2048];
    for _ in 0..2000 {
        if let Some(rx) = state.nic.recv(&mut buf) {
            state.rx_ok += 1;
            if let Some((eth, payload)) = ethernet::parse(rx) {
                if eth.ethertype == ethernet::ETHERTYPE_ARP {
                    let _ = handle(payload, state.config.ip, state.nic.mac());
                } else if eth.ethertype == ethernet::ETHERTYPE_IPV4 {
                    super::ipv4::handle(state, eth.src, payload);
                }
            }
        }
        if let Some(mac) = cache_lookup(ip) {
            return Ok(mac);
        }
        for _ in 0..500 {
            core::hint::spin_loop();
        }
    }
    Err("arp timeout")
}

fn cache_insert(ip: Ipv4Addr, mac: MacAddr) {
    let mut cache = CACHE.lock();
    for slot in cache.iter_mut() {
        if let Some(e) = slot {
            if e.ip == ip {
                e.mac = mac;
                return;
            }
        }
    }
    for slot in cache.iter_mut() {
        if slot.is_none() {
            *slot = Some(ArpEntry { ip, mac });
            return;
        }
    }
    cache[0] = Some(ArpEntry { ip, mac });
}

fn cache_lookup(ip: Ipv4Addr) -> Option<MacAddr> {
    CACHE.lock().iter().flatten().find(|e| e.ip == ip).map(|e| e.mac)
}
