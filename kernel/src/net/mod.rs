//! Minimal Ethernet + IPv4 stack (ARP, ICMP, UDP) over virtio-net / e1000.

mod arp;
mod e1000;
mod ethernet;
mod icmp;
mod ipv4;
mod udp;
mod virtio_net;

use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use spin::Mutex;

use crate::println;

pub use ethernet::MacAddr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ipv4Addr(pub [u8; 4]);

impl Ipv4Addr {
    pub const fn new(a: u8, b: u8, c: u8, d: u8) -> Self {
        Self([a, b, c, d])
    }

    pub fn octets(&self) -> [u8; 4] {
        self.0
    }

    pub fn parse(s: &str) -> Option<Self> {
        let mut parts = [0u8; 4];
        let mut idx = 0;
        for part in s.split('.') {
            if idx >= 4 {
                return None;
            }
            parts[idx] = part.parse().ok()?;
            idx += 1;
        }
        if idx != 4 {
            return None;
        }
        Some(Self(parts))
    }
}

impl core::fmt::Display for Ipv4Addr {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}.{}.{}.{}", self.0[0], self.0[1], self.0[2], self.0[3])
    }
}

#[derive(Clone, Copy, Debug)]
pub struct NetConfig {
    pub ip: Ipv4Addr,
    pub netmask: Ipv4Addr,
    pub gateway: Ipv4Addr,
}

impl Default for NetConfig {
    fn default() -> Self {
        // QEMU user-networking defaults
        Self {
            ip: Ipv4Addr::new(10, 0, 2, 15),
            netmask: Ipv4Addr::new(255, 255, 255, 0),
            gateway: Ipv4Addr::new(10, 0, 2, 2),
        }
    }
}

enum NicKind {
    Virtio(virtio_net::VirtioNet),
    E1000(e1000::E1000),
}

impl NicKind {
    pub fn mac(&self) -> MacAddr {
        match self {
            NicKind::Virtio(n) => n.mac(),
            NicKind::E1000(n) => n.mac(),
        }
    }

    pub fn send(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        match self {
            NicKind::Virtio(n) => n.send(frame),
            NicKind::E1000(n) => n.send(frame),
        }
    }

    pub fn recv<'a>(&mut self, buf: &'a mut [u8]) -> Option<&'a [u8]> {
        match self {
            NicKind::Virtio(n) => n.recv(buf),
            NicKind::E1000(n) => n.recv(buf),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            NicKind::Virtio(n) => n.name(),
            NicKind::E1000(n) => n.name(),
        }
    }
}

struct NetState {
    nic: NicKind,
    config: NetConfig,
    rx_ok: u64,
    tx_ok: u64,
    rx_drop: u64,
}

static NET: Mutex<Option<NetState>> = Mutex::new(None);
static PING_REPLIES: AtomicU64 = AtomicU64::new(0);
static LAST_PING_MS: AtomicU64 = AtomicU64::new(0);

pub fn init() {
    if let Some(dev) = virtio_net::probe() {
        match virtio_net::VirtioNet::init(dev) {
            Ok(nic) => {
                let mac = nic.mac();
                println!("[ok] net {} mac {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", nic.name(), mac.0[0], mac.0[1], mac.0[2], mac.0[3], mac.0[4], mac.0[5]);
                *NET.lock() = Some(NetState {
                    nic: NicKind::Virtio(nic),
                    config: NetConfig::default(),
                    rx_ok: 0,
                    tx_ok: 0,
                    rx_drop: 0,
                });
                return;
            }
            Err(e) => println!("[warn] virtio-net init failed: {e}"),
        }
    }

    if let Some(dev) = e1000::probe() {
        match e1000::E1000::init(dev) {
            Ok(nic) => {
                let mac = nic.mac();
                println!("[ok] net {} mac {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", nic.name(), mac.0[0], mac.0[1], mac.0[2], mac.0[3], mac.0[4], mac.0[5]);
                *NET.lock() = Some(NetState {
                    nic: NicKind::E1000(nic),
                    config: NetConfig::default(),
                    rx_ok: 0,
                    tx_ok: 0,
                    rx_drop: 0,
                });
                return;
            }
            Err(e) => println!("[warn] e1000 init failed: {e}"),
        }
    }

    println!("[warn] no network NIC found");
}

pub fn poll() {
    let mut guard = NET.lock();
    let Some(state) = guard.as_mut() else {
        return;
    };
    let mut buf = [0u8; 2048];
    while let Some(frame) = state.nic.recv(&mut buf) {
        let frame = frame.to_vec();
        state.rx_ok += 1;
        handle_frame(state, &frame);
    }
}

fn handle_frame(state: &mut NetState, frame: &[u8]) {
    let Some((eth, payload)) = ethernet::parse(frame) else {
        state.rx_drop += 1;
        return;
    };
    match eth.ethertype {
        ethernet::ETHERTYPE_ARP => {
            if let Some(reply) = arp::handle(payload, state.config.ip, state.nic.mac()) {
                let _ = send_raw(state, &reply);
            }
        }
        ethernet::ETHERTYPE_IPV4 => {
            ipv4::handle(state, eth.src, payload);
        }
        _ => {}
    }
}

fn send_raw(state: &mut NetState, frame: &[u8]) -> Result<(), &'static str> {
    state.nic.send(frame)?;
    state.tx_ok += 1;
    Ok(())
}

pub fn status_lines() -> Vec<alloc::string::String> {
    use alloc::format;
    let mut lines = Vec::new();
    let guard = NET.lock();
    let Some(state) = guard.as_ref() else {
        lines.push(format!("net: down (no NIC)"));
        return lines;
    };
    let mac = state.nic.mac();
    lines.push(format!(
        "nic: {}  mac {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        state.nic.name(),
        mac.0[0], mac.0[1], mac.0[2], mac.0[3], mac.0[4], mac.0[5]
    ));
    lines.push(format!(
        "ip: {}  mask: {}  gw: {}",
        state.config.ip, state.config.netmask, state.config.gateway
    ));
    lines.push(format!(
        "stats: rx={} tx={} drop={}",
        state.rx_ok, state.tx_ok, state.rx_drop
    ));
    lines
}

pub fn ping(target: Ipv4Addr) -> Result<(), &'static str> {
    let mut guard = NET.lock();
    let state = guard.as_mut().ok_or("net down")?;
    let before = PING_REPLIES.load(Ordering::SeqCst);

    // Resolve gateway or direct host via ARP
    let next_hop = if same_subnet(target, state.config.ip, state.config.netmask) {
        target
    } else {
        state.config.gateway
    };

    let dst_mac = arp::resolve(state, next_hop)?;
    icmp::send_echo_request(state, dst_mac, target, 1, 0x1234)?;

    // Poll briefly for reply
    drop(guard);
    for _ in 0..5000 {
        poll();
        if PING_REPLIES.load(Ordering::SeqCst) > before {
            let ms = LAST_PING_MS.load(Ordering::SeqCst);
            println!("reply from {}: time={} ticks", target, ms);
            return Ok(());
        }
        for _ in 0..1000 {
            core::hint::spin_loop();
        }
    }
    Err("ping timeout")
}

pub fn udp_send(target: Ipv4Addr, port: u16, data: &[u8]) -> Result<(), &'static str> {
    let mut guard = NET.lock();
    let state = guard.as_mut().ok_or("net down")?;
    let next_hop = if same_subnet(target, state.config.ip, state.config.netmask) {
        target
    } else {
        state.config.gateway
    };
    let dst_mac = arp::resolve(state, next_hop)?;
    udp::send(state, dst_mac, target, port, 40_000, data)
}

pub(crate) fn note_ping_reply(ticks: u64) {
    PING_REPLIES.fetch_add(1, Ordering::SeqCst);
    LAST_PING_MS.store(ticks, Ordering::SeqCst);
}

fn same_subnet(a: Ipv4Addr, b: Ipv4Addr, mask: Ipv4Addr) -> bool {
    (0..4).all(|i| (a.0[i] & mask.0[i]) == (b.0[i] & mask.0[i]))
}
