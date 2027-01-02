//! Asking this player's router to open the game's IPv4 port for an online lobby
//! (docs/design/coop-networking.md §7.1 and phase 4): every player, host or guest, so the
//! other side has a "mapped" candidate that needs no hole punched on this side.
//!
//! PCP, then NAT-PMP ([`nvf_nat::portmap::Mapper`], sent from the game's own socket, which
//! is the one mapped), then UPnP IGD (`igd-next`, blocking, on a thread of its own) when the
//! router answers neither. A mapping is renewed from half its lifetime and removed on
//! leaving. `NVF_COOP_PORTMAP=0` turns all of it off.
//!
//! A router that hands out an address that is not on the internet (carrier NAT,
//! 100.64.0.0/10, or a private network above this one) gives no candidate: nobody outside
//! could use it.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use nvf_nat::portmap::{Failure, Mapper, Protocol, SERVER_PORT};

/// Turns router port mapping off (`0`).
pub const ENV: &str = "NVF_COOP_PORTMAP";
/// A UPnP lease (seconds), renewed from half of it. Some routers refuse lease 0 (forever),
/// and one that outlives a crashed game should not stay open long.
const UPNP_LEASE: u32 = 7200;
const UPNP_SEARCH: Duration = Duration::from_secs(3);
const UPNP_NAME: &str = "NVForever co-op";

/// What [`PortMap`] has to say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MapEvent {
    /// The router opened the port at this public address: a mapped candidate.
    Mapped(SocketAddr),
    /// A line for the log.
    Note(String),
}

/// Process-wide coordination slot for one `(gateway_addr, external_port)` UPnP mapping.
///
/// Serializes router `add_port` / `remove_port` operations for that mapping across
/// successive `PortMap` sessions and uses a monotonic `generation` counter so a delayed
/// `release()` or `renew` from an older session never removes or overwrites a newer
/// session's active mapping.
struct UpnpPortSlot {
    lock: Mutex<()>,
    generation: AtomicU64,
    released_gen: AtomicU64,
}

impl UpnpPortSlot {
    fn new() -> Arc<Self> {
        Arc::new(Self { lock: Mutex::new(()), generation: AtomicU64::new(0), released_gen: AtomicU64::new(0) })
    }

    fn claim(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::AcqRel) + 1
    }
}

type UpnpSlotMap = HashMap<(SocketAddr, u16), Arc<UpnpPortSlot>>;

fn upnp_port_slot(gateway_addr: SocketAddr, external_port: u16) -> Arc<UpnpPortSlot> {
    static SLOTS: OnceLock<Mutex<UpnpSlotMap>> = OnceLock::new();
    let map = SLOTS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(guard.entry((gateway_addr, external_port)).or_insert_with(UpnpPortSlot::new))
}

struct Upnp {
    gateway: igd_next::Gateway,
    external_port: u16,
    slot: Arc<UpnpPortSlot>,
    generation: u64,
}

enum State {
    /// PCP or NAT-PMP under way, or a mapping it made (kept for renewing and releasing).
    Asking(Mapper),
    /// The UPnP thread is searching.
    Searching(Receiver<Result<(Upnp, Ipv4Addr), String>>),
    /// UPnP opened the port; renew at the instant.
    Upnp(Upnp, Instant),
    /// Nothing more to do.
    Idle,
}

/// One socket's port on this player's router.
pub struct PortMap {
    gateway: Ipv4Addr,
    client: Ipv4Addr,
    port: u16,
    nonce: [u8; 12],
    state: State,
    /// The address last given as a candidate, so a renewal at the same one says nothing.
    told: Option<SocketAddr>,
    events: Vec<MapEvent>,
}

impl PortMap {
    /// Start asking for `local`'s port (an IPv4 LAN address of this PC with the game
    /// socket's port), when mapping is on and the router's address is known.
    pub fn start(local: SocketAddr, now: Instant) -> Option<Self> {
        if !crate::prefs::port_mapping() {
            return None;
        }
        let IpAddr::V4(client) = local.ip() else { return None };
        let gateway = default_gateway()?;
        Some(Self::with_gateway(gateway, client, local.port(), now))
    }

    /// As [`PortMap::start`], with the router at `gateway`.
    pub fn with_gateway(gateway: Ipv4Addr, client: Ipv4Addr, port: u16, now: Instant) -> Self {
        let nonce = nonce();
        let mapper = Mapper::new(IpAddr::V4(gateway), IpAddr::V4(client), port, nonce, now);
        PortMap { gateway, client, port, nonce, state: State::Asking(mapper), told: None, events: Vec::new() }
    }

    pub fn take_events(&mut self) -> Vec<MapEvent> {
        std::mem::take(&mut self.events)
    }

    /// The router's PCP/NAT-PMP address: packets from it go to [`PortMap::on_packet`].
    pub fn gateway(&self) -> SocketAddr {
        SocketAddr::new(IpAddr::V4(self.gateway), SERVER_PORT)
    }

    /// Once a tick: the packets for the router, to send from the mapped socket.
    pub fn tick(&mut self, now: Instant) -> Vec<(SocketAddr, Vec<u8>)> {
        let mut send = Vec::new();
        let to = self.gateway();
        match &mut self.state {
            State::Asking(m) => {
                if let Some(b) = m.poll(now) {
                    send.push((to, b));
                }
                match m.outcome() {
                    Some(Ok(mapping)) if now >= mapping.renew_at() => {
                        // Renew: the same nonce asks for the same mapping (RFC 6887 §11.2.1)
                        // [documented].
                        self.state = State::Asking(Mapper::new(IpAddr::V4(self.gateway), IpAddr::V4(self.client), self.port, self.nonce, now));
                    }
                    Some(Err(why)) => {
                        let said = match why {
                            Failure::NoAnswer => "no PCP or NAT-PMP answer".to_string(),
                            Failure::Refused { protocol, result } => format!("{protocol:?} refused (result {result})"),
                        };
                        self.events.push(MapEvent::Note(format!("router port mapping: {said}; trying UPnP")));
                        self.state = State::Searching(upnp_thread(self.client, self.port));
                    }
                    _ => {}
                }
            }
            State::Searching(rx) => match rx.try_recv() {
                Ok(Ok((u, ip))) => {
                    let at = SocketAddr::new(IpAddr::V4(ip), u.external_port);
                    self.tell(at, "UPnP");
                    self.state = State::Upnp(u, now + Duration::from_secs(UPNP_LEASE as u64 / 2));
                }
                Ok(Err(why)) => {
                    self.events.push(MapEvent::Note(format!("router port mapping: UPnP {why}; none on this router")));
                    self.state = State::Idle;
                }
                Err(TryRecvError::Disconnected) => self.state = State::Idle,
                Err(TryRecvError::Empty) => {}
            },
            State::Upnp(u, renew) if now >= *renew => {
                *renew = now + Duration::from_secs(UPNP_LEASE as u64 / 2);
                let (gw, port, client, slot, generation) = (u.gateway.clone(), u.external_port, self.client, Arc::clone(&u.slot), u.generation);
                let local = SocketAddr::V4(SocketAddrV4::new(client, self.port));
                let _ = spawn_upnp_renew(slot, generation, move || {
                    let _ = gw.add_port(igd_next::PortMappingProtocol::UDP, port, local, UPNP_LEASE, UPNP_NAME);
                });
            }
            State::Upnp(..) | State::Idle => {}
        }
        send
    }

    /// A datagram from `from`: whether it was the router's answer (and so not the game's).
    pub fn on_packet(&mut self, from: SocketAddr, bytes: &[u8], now: Instant) -> bool {
        if from.port() != SERVER_PORT {
            return false;
        }
        let State::Asking(m) = &mut self.state else { return false };
        if !m.on_packet(from, bytes, now) {
            return false;
        }
        if let Some(Ok(mapping)) = m.outcome() {
            let how = match mapping.protocol {
                Protocol::Pcp => "PCP",
                Protocol::NatPmp => "NAT-PMP",
                Protocol::Upnp => "UPnP",
            };
            self.tell(mapping.external, how);
        }
        true
    }

    fn tell(&mut self, at: SocketAddr, how: &str) {
        if self.told == Some(at) {
            return;
        }
        if !reachable(at.ip()) {
            self.events.push(MapEvent::Note(format!("router port mapping ({how}): {at} is not on the internet (carrier NAT?); not offered")));
            return;
        }
        self.told = Some(at);
        self.events.push(MapEvent::Note(format!("router port mapping ({how}): port {} open at {at}", self.port)));
        self.events.push(MapEvent::Mapped(at));
    }

    /// Leaving: the PCP/NAT-PMP packet that removes the mapping (to send from the mapped
    /// socket). A UPnP mapping is removed on a background thread on a best-effort basis
    /// without blocking the caller; its finite lease (`UPNP_LEASE`, 7200 s) expires it if
    /// the process exits before the worker finishes.
    pub fn release(&mut self) -> Option<(SocketAddr, Vec<u8>)> {
        let gateway = self.gateway();
        release_with(&mut self.state, gateway, |u| {
            let _ = u.gateway.remove_port(igd_next::PortMappingProtocol::UDP, u.external_port);
        })
    }
}

/// An address someone on the internet could send to: not private, loopback, link-local,
/// unspecified or carrier NAT (100.64.0.0/10).
fn reachable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            !(v4.is_private() || v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() || (a == 100 && (64..128).contains(&b)))
        }
        IpAddr::V6(v6) => nvf_nat::candidate::is_global_v6(v6),
    }
}

/// The default route's IPv4 gateway: this PC's router.
fn default_gateway() -> Option<Ipv4Addr> {
    netdev::get_default_gateway().ok()?.ipv4.into_iter().find(|ip| !ip.is_unspecified())
}

/// UPnP on a thread: the router found, `port` opened (the same external port, else any),
/// and its public address.
fn upnp_thread(client: Ipv4Addr, port: u16) -> Receiver<Result<(Upnp, Ipv4Addr), String>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("coop-upnp".into())
        .spawn(move || {
            let _ = tx.send(upnp(client, port));
        })
        .ok();
    rx
}

fn release_with(state: &mut State, gateway: SocketAddr, remove_upnp: impl FnOnce(Upnp) + Send + 'static) -> Option<(SocketAddr, Vec<u8>)> {
    match std::mem::replace(state, State::Idle) {
        State::Asking(m) => m.release().map(|b| (gateway, b)),
        State::Upnp(u, _) => {
            let slot = Arc::clone(&u.slot);
            let generation = u.generation;
            let _ = spawn_upnp_release(slot, generation, move || remove_upnp(u));
            None
        }
        State::Searching(_) | State::Idle => None,
    }
}

fn spawn_upnp_renew(slot: Arc<UpnpPortSlot>, generation: u64, op: impl FnOnce() + Send + 'static) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("coop-upnp".into())
        .spawn(move || {
            let _guard = slot.lock.lock().unwrap_or_else(|e| e.into_inner());
            if slot.generation.load(Ordering::Acquire) != generation || slot.released_gen.load(Ordering::Acquire) >= generation {
                return;
            }
            op();
        })
        .ok()
}

fn spawn_upnp_release(slot: Arc<UpnpPortSlot>, generation: u64, op: impl FnOnce() + Send + 'static) -> Option<std::thread::JoinHandle<()>> {
    slot.released_gen.fetch_max(generation, Ordering::AcqRel);
    std::thread::Builder::new()
        .name("coop-upnp".into())
        .spawn(move || {
            let _guard = slot.lock.lock().unwrap_or_else(|e| e.into_inner());
            if slot.generation.load(Ordering::Acquire) != generation {
                return;
            }
            op();
        })
        .ok()
}

/// Search options for SSDP discovery with explicit SSDP source-address binding.
fn upnp_search_options(client: Ipv4Addr) -> igd_next::SearchOptions {
    let mut o = igd_next::SearchOptions::default();
    o.timeout = Some(UPNP_SEARCH);
    o.bind_addr = SocketAddr::V4(SocketAddrV4::new(client, 0));
    o
}

fn acquire_upnp_with<E1: std::fmt::Display, E2: std::fmt::Display>(
    gateway_addr: SocketAddr,
    port: u16,
    mut add_port: impl FnMut(u16) -> Result<(), E1>,
    add_any_port: impl FnOnce() -> Result<u16, E2>,
) -> Result<(u16, Arc<UpnpPortSlot>, u64), String> {
    let preferred_slot = upnp_port_slot(gateway_addr, port);
    let preferred_gen = {
        let _guard = preferred_slot.lock.lock().unwrap_or_else(|e| e.into_inner());
        add_port(port).ok().map(|()| preferred_slot.claim())
    };
    if let Some(generation) = preferred_gen {
        return Ok((port, preferred_slot, generation));
    }
    let any_port = add_any_port().map_err(|e| format!("was refused ({e})"))?;
    let any_slot = upnp_port_slot(gateway_addr, any_port);
    // Wait for any in-flight prior removal on `any_port`, ensure our mapping is live,
    // and claim ownership only if restoration succeeds.
    let any_gen = {
        let _guard = any_slot.lock.lock().unwrap_or_else(|e| e.into_inner());
        add_port(any_port).map_err(|e| format!("was refused ({e})"))?;
        any_slot.claim()
    };
    Ok((any_port, any_slot, any_gen))
}

fn upnp(client: Ipv4Addr, port: u16) -> Result<(Upnp, Ipv4Addr), String> {
    let gateway = igd_next::search_gateway(upnp_search_options(client)).map_err(|_| "found no router".to_string())?;
    let local = SocketAddr::V4(SocketAddrV4::new(client, port));
    let proto = igd_next::PortMappingProtocol::UDP;
    let (external_port, slot, generation) = acquire_upnp_with(
        gateway.addr,
        port,
        |external_port| gateway.add_port(proto, external_port, local, UPNP_LEASE, UPNP_NAME),
        || gateway.add_any_port(proto, local, UPNP_LEASE, UPNP_NAME),
    )?;
    let ip = match gateway.get_external_ip() {
        Ok(IpAddr::V4(ip)) => ip,
        _ => {
            slot.released_gen.fetch_max(generation, Ordering::AcqRel);
            let _guard = slot.lock.lock().unwrap_or_else(|e| e.into_inner());
            if slot.generation.load(Ordering::Acquire) == generation {
                let _ = gateway.remove_port(proto, external_port);
            }
            return Err("did not say the router's address".into());
        }
    };
    Ok((Upnp { gateway, external_port, slot, generation }, ip))
}

fn nonce() -> [u8; 12] {
    let mut n = [0u8; 12];
    n[..8].copy_from_slice(&crate::net::new_token().to_le_bytes());
    n[8..].copy_from_slice(&(crate::net::new_token() as u32).to_le_bytes());
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PCP MAP response (RFC 6887 §7.2, §11.1): result 0, `lifetime`, the request's nonce
    /// and port, the external address.
    fn pcp_answer(request: &[u8], lifetime: u32, external: SocketAddrV4) -> Vec<u8> {
        let mut b = vec![0u8; 60];
        b[0] = 2;
        b[1] = 0x81;
        b[4..8].copy_from_slice(&lifetime.to_be_bytes());
        b[24..36].copy_from_slice(&request[24..36]);
        b[36] = 17;
        b[40..42].copy_from_slice(&request[40..42]);
        b[42..44].copy_from_slice(&external.port().to_be_bytes());
        b[44..60].copy_from_slice(&external.ip().to_ipv6_mapped().octets());
        b
    }

    /// Against this PC's own router (run by hand: `--ignored --nocapture`): asks for a
    /// socket's port for up to 10 s, prints what happened, then removes the mapping.
    #[test]
    #[ignore = "against this PC's own router, run by hand"]
    fn live_router() {
        let sock = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        sock.set_nonblocking(true).unwrap();
        let ip = crate::reach::local_ip().expect("a LAN address");
        let local = SocketAddr::new(IpAddr::V4(ip), sock.local_addr().unwrap().port());
        println!("gateway {:?}, local {local}", default_gateway());
        let mut pm = PortMap::start(local, Instant::now()).expect("a gateway");
        let end = Instant::now() + Duration::from_secs(10);
        let mut buf = [0u8; 1500];
        let mut mapped = false;
        while Instant::now() < end && !mapped {
            for (to, b) in pm.tick(Instant::now()) {
                sock.send_to(&b, to).unwrap();
            }
            while let Ok((n, from)) = sock.recv_from(&mut buf) {
                pm.on_packet(from, &buf[..n], Instant::now());
            }
            for e in pm.take_events() {
                println!("{e:?}");
                mapped |= matches!(e, MapEvent::Mapped(_));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if let Some((to, b)) = pm.release() {
            sock.send_to(&b, to).unwrap();
        }
        println!("mapped: {mapped}");
    }

    const GW: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 1);

    #[test]
    fn pcp_mapping_is_offered_then_renewed() {
        let now = Instant::now();
        let mut pm = PortMap::with_gateway(GW, Ipv4Addr::new(192, 168, 1, 20), 47960, now);
        let send = pm.tick(now);
        assert_eq!(send.len(), 1);
        assert_eq!(send[0].0, SocketAddr::from((GW, 5351)));
        let at = SocketAddrV4::new(Ipv4Addr::new(203, 0, 113, 9), 40000);
        // Someone else's packet at the PCP port is not the router's answer.
        assert!(!pm.on_packet(SocketAddr::from((Ipv4Addr::new(192, 168, 1, 7), 5351)), &pcp_answer(&send[0].1, 600, at), now));
        assert!(pm.on_packet(pm.gateway(), &pcp_answer(&send[0].1, 600, at), now));
        assert!(pm.take_events().contains(&MapEvent::Mapped(at.into())));
        // Half the lifetime on, the same nonce asks again; the same answer says nothing new.
        let later = now + Duration::from_secs(300);
        pm.tick(later);
        let again = pm.tick(later);
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].1[24..36], send[0].1[24..36], "a renewal keeps the nonce");
        assert!(pm.on_packet(pm.gateway(), &pcp_answer(&again[0].1, 600, at), later));
        assert!(!pm.take_events().iter().any(|e| matches!(e, MapEvent::Mapped(_))));
        assert!(pm.release().is_some(), "leaving removes the mapping");
    }

    #[test]
    fn a_carrier_nat_address_is_not_offered() {
        let now = Instant::now();
        let mut pm = PortMap::with_gateway(GW, Ipv4Addr::new(192, 168, 1, 20), 47960, now);
        let send = pm.tick(now);
        assert!(pm.on_packet(pm.gateway(), &pcp_answer(&send[0].1, 600, SocketAddrV4::new(Ipv4Addr::new(100, 70, 1, 2), 47960)), now));
        assert!(!pm.take_events().iter().any(|e| matches!(e, MapEvent::Mapped(_))));
    }

    #[test]
    fn game_packets_are_not_the_routers() {
        let now = Instant::now();
        let mut pm = PortMap::with_gateway(GW, Ipv4Addr::new(192, 168, 1, 20), 47960, now);
        pm.tick(now);
        assert!(!pm.on_packet(SocketAddr::from((GW, 47960)), &[0xE0; 40], now));
    }

    fn dummy_upnp() -> Upnp {
        let gateway = igd_next::Gateway {
            addr: SocketAddr::from((GW, 80)),
            root_url: String::new(),
            control_url: String::new(),
            control_schema_url: String::new(),
            control_schema: Default::default(),
            service_type: String::new(),
        };
        let slot = UpnpPortSlot::new();
        let generation = slot.claim();
        Upnp { gateway, external_port: 47960, slot, generation }
    }

    #[test]
    fn upnp_search_options_bind_selected_client_and_preserve_defaults() {
        let client = Ipv4Addr::new(192, 168, 1, 20);
        let opts = upnp_search_options(client);
        let defaults = igd_next::SearchOptions::default();
        assert_eq!(opts.bind_addr, SocketAddr::V4(SocketAddrV4::new(client, 0)));
        assert_eq!(opts.timeout, Some(UPNP_SEARCH));
        assert_eq!(opts.broadcast_address, defaults.broadcast_address);
        assert_eq!(opts.single_search_timeout, defaults.single_search_timeout);
        assert_eq!(opts.gateway_ip_version, defaults.gateway_ip_version);
        assert_eq!(opts.allowed_gateway_ips, defaults.allowed_gateway_ips);
    }

    #[test]
    fn upnp_release_is_nonblocking_and_idempotent_and_pcp_returns_once() {
        use std::sync::atomic::AtomicUsize;

        // UPnP release returns immediately while removal is blocked, transitions to Idle, and fires once.
        let mut state = State::Upnp(dummy_upnp(), Instant::now());
        let (entered_tx, entered_rx) = mpsc::channel();
        let (allow_exit_tx, allow_exit_rx) = mpsc::channel();
        let (finished_tx, finished_rx) = mpsc::channel();
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_first = Arc::clone(&calls);

        assert!(release_with(&mut state, SocketAddr::from((GW, SERVER_PORT)), move |_| {
            calls_first.fetch_add(1, Ordering::SeqCst);
            let _ = entered_tx.send(());
            let _ = allow_exit_rx.recv();
            let _ = finished_tx.send(());
        })
        .is_none());
        assert!(matches!(state, State::Idle));
        entered_rx.recv_timeout(Duration::from_secs(5)).expect("release worker started");

        // Second release call does nothing and invokes no second removal.
        let calls_second = Arc::clone(&calls);
        assert!(release_with(&mut state, SocketAddr::from((GW, SERVER_PORT)), move |_| {
            calls_second.fetch_add(1, Ordering::SeqCst);
        })
        .is_none());
        assert!(matches!(state, State::Idle));

        let _ = allow_exit_tx.send(());
        finished_rx.recv_timeout(Duration::from_secs(5)).expect("release worker finished");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // PCP release still returns its packet synchronously once, then None.
        let now = Instant::now();
        let mut pm = PortMap::with_gateway(GW, Ipv4Addr::new(192, 168, 1, 20), 47960, now);
        let send = pm.tick(now);
        let at = SocketAddrV4::new(Ipv4Addr::new(203, 0, 113, 9), 40000);
        assert!(pm.on_packet(pm.gateway(), &pcp_answer(&send[0].1, 600, at), now));
        assert!(pm.release().is_some());
        assert!(pm.release().is_none());
    }

    #[test]
    fn upnp_release_orders_after_in_flight_renew_and_cancels_queued_renew() {
        // Part A: release runs strictly after an already-in-flight renew.
        let slot = UpnpPortSlot::new();
        let gen1 = slot.claim();
        let log = Arc::new(Mutex::new(Vec::new()));
        let (renew_started_tx, renew_started_rx) = mpsc::channel();
        let (allow_renew_exit_tx, allow_renew_exit_rx) = mpsc::channel();

        let log_renew = Arc::clone(&log);
        let renew_handle = spawn_upnp_renew(Arc::clone(&slot), gen1, move || {
            let _ = renew_started_tx.send(());
            let _ = allow_renew_exit_rx.recv();
            log_renew.lock().unwrap().push("renew");
        })
        .expect("renew thread spawned");
        renew_started_rx.recv_timeout(Duration::from_secs(5)).expect("renew entered critical section");

        let log_release = Arc::clone(&log);
        let release_handle = spawn_upnp_release(Arc::clone(&slot), gen1, move || {
            log_release.lock().unwrap().push("release");
        })
        .expect("release thread spawned");
        assert!(slot.released_gen.load(Ordering::Acquire) >= gen1);
        assert!(log.lock().unwrap().is_empty(), "release must wait for in-flight renew");

        let _ = allow_renew_exit_tx.send(());
        renew_handle.join().unwrap();
        release_handle.join().unwrap();
        assert_eq!(*log.lock().unwrap(), vec!["renew", "release"]);

        // Part B: a queued renew that acquires the lock after release is cancelled.
        let slot2 = UpnpPortSlot::new();
        let gen2 = slot2.claim();
        let log2 = Arc::new(Mutex::new(Vec::new()));
        let held = slot2.lock.lock().unwrap();
        let log2_renew = Arc::clone(&log2);
        let renew_handle2 = spawn_upnp_renew(Arc::clone(&slot2), gen2, move || {
            log2_renew.lock().unwrap().push("renew");
        })
        .expect("queued renew thread spawned");
        let log2_release = Arc::clone(&log2);
        let release_handle2 = spawn_upnp_release(Arc::clone(&slot2), gen2, move || {
            log2_release.lock().unwrap().push("release");
        })
        .expect("release thread spawned");
        drop(held);
        renew_handle2.join().unwrap();
        release_handle2.join().unwrap();
        assert_eq!(*log2.lock().unwrap(), vec!["release"]);
    }

    #[test]
    fn upnp_delayed_release_from_prior_session_does_not_remove_newer_sessions_mapping() {
        use std::sync::atomic::AtomicUsize;

        let gw_addr = SocketAddr::from((GW, 8080));
        let ext_port = 47961;

        // Session 1 acquires the (gateway, external_port) slot through the production seam.
        let (p1, slot_s1, gen1) =
            acquire_upnp_with(gw_addr, ext_port, |_| Ok::<(), &str>(()), || Err::<u16, &str>("unused")).expect("session 1 acquires port");
        assert_eq!(p1, ext_port);

        // Session 2 acquires the exact same (gateway, external_port) before Session 1's delayed release runs.
        let (p2, slot_s2, gen2) =
            acquire_upnp_with(gw_addr, ext_port, |_| Ok::<(), &str>(()), || Err::<u16, &str>("unused")).expect("session 2 acquires port");
        assert_eq!(p2, ext_port);
        assert!(Arc::ptr_eq(&slot_s1, &slot_s2), "same (gateway, external_port) shares one slot");
        assert!(gen2 > gen1);

        // Session 1's delayed release runs after Session 2 claimed the slot: it must skip remove_port.
        let removed_s1 = Arc::new(AtomicUsize::new(0));
        let r1 = Arc::clone(&removed_s1);
        let s1_release = spawn_upnp_release(Arc::clone(&slot_s1), gen1, move || {
            r1.fetch_add(1, Ordering::SeqCst);
        })
        .expect("session 1 release thread spawned");
        s1_release.join().unwrap();
        assert_eq!(removed_s1.load(Ordering::SeqCst), 0, "delayed session 1 release must not delete session 2 mapping");

        // Session 2's own renew and release still execute normally.
        let renewed_s2 = Arc::new(AtomicUsize::new(0));
        let rn2 = Arc::clone(&renewed_s2);
        let s2_renew = spawn_upnp_renew(Arc::clone(&slot_s2), gen2, move || {
            rn2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("session 2 renew thread spawned");
        s2_renew.join().unwrap();
        assert_eq!(renewed_s2.load(Ordering::SeqCst), 1, "active session 2 renew still runs");

        let removed_s2 = Arc::new(AtomicUsize::new(0));
        let r2 = Arc::clone(&removed_s2);
        let s2_release = spawn_upnp_release(Arc::clone(&slot_s2), gen2, move || {
            r2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("session 2 release thread spawned");
        s2_release.join().unwrap();
        assert_eq!(removed_s2.load(Ordering::SeqCst), 1, "active session 2 release runs once");
    }

    #[test]
    fn upnp_failed_preferred_add_preserves_prior_owner_generation() {
        use std::sync::atomic::AtomicUsize;

        let gw_addr = SocketAddr::from((GW, 8081));
        let preferred_port = 47962;
        let fallback_port = 47963;

        // Session 1 owns `preferred_port`.
        let (_, slot1, gen1) =
            acquire_upnp_with(gw_addr, preferred_port, |_| Ok::<(), &str>(()), || Err::<u16, &str>("unused")).expect("session 1 acquires preferred");

        // Session 2 fails on `preferred_port` and fails fallback too: `slot1` must keep `gen1`.
        let err = acquire_upnp_with(gw_addr, preferred_port, |_| Err::<(), &str>("port in use"), || Err::<u16, &str>("table full"));
        assert!(err.is_err());
        assert_eq!(slot1.generation.load(Ordering::Acquire), gen1, "failed preferred add must not bump prior owner's generation");

        // Session 3 fails on `preferred_port` and succeeds on `fallback_port`: `slot1` still keeps `gen1`.
        let (got_port, fallback_slot, fallback_gen) = acquire_upnp_with(
            gw_addr,
            preferred_port,
            |p| if p == fallback_port { Ok::<(), &str>(()) } else { Err("port in use") },
            || Ok::<u16, &str>(fallback_port),
        )
        .expect("fallback succeeds");
        assert_eq!(got_port, fallback_port);
        assert!(!Arc::ptr_eq(&slot1, &fallback_slot));
        assert!(fallback_gen >= 1);
        assert_eq!(slot1.generation.load(Ordering::Acquire), gen1, "fallback to another port must not disturb preferred slot owner");

        // Session 1 can still renew and release its mapping on `preferred_port`.
        let ops = Arc::new(AtomicUsize::new(0));
        let o1 = Arc::clone(&ops);
        spawn_upnp_renew(Arc::clone(&slot1), gen1, move || {
            o1.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap()
        .join()
        .unwrap();
        let o2 = Arc::clone(&ops);
        spawn_upnp_release(Arc::clone(&slot1), gen1, move || {
            o2.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap()
        .join()
        .unwrap();
        assert_eq!(ops.load(Ordering::SeqCst), 2, "prior owner retains renew and release rights after competitor's failed add_port");
    }

    #[test]
    fn upnp_fallback_restoration_failure_returns_err_without_claiming_slot() {
        let gw_addr = SocketAddr::from((GW, 8082));
        let preferred_port = 47964;
        let fallback_port = 47965;

        // Establish a prior owner on `fallback_port` so we can verify its generation is preserved on restoration failure.
        let (_, fallback_slot, prior_gen) =
            acquire_upnp_with(gw_addr, fallback_port, |_| Ok::<(), &str>(()), || Err::<u16, &str>("unused")).expect("prior owner on fallback port");

        let mut add_attempts = Vec::new();
        let res = acquire_upnp_with(
            gw_addr,
            preferred_port,
            |p| {
                add_attempts.push(p);
                Err::<(), &str>("add_port refused")
            },
            || Ok::<u16, &str>(fallback_port),
        );
        assert!(res.is_err(), "fallback restoration failure must propagate Err instead of reporting an active mapping");
        assert_eq!(add_attempts, vec![preferred_port, fallback_port]);
        assert_eq!(
            fallback_slot.generation.load(Ordering::Acquire),
            prior_gen,
            "failed fallback restoration must not claim or invalidate the slot"
        );
    }
}
