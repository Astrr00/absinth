//! Non-blocking UDP networking layer for Absinth Free-Roam Co-op.
//!
//! Runs on a dedicated OS thread using standard Windows UDP sockets, completely
//! separate from `crates/larp-hle/src/modules/net.rs` so the title itself stays
//! 100% isolated from Xbox Live / Rockstar servers.
//!
//! Supports three modes:
//! - [`CoopMode::Host`]: embedded lightweight UDP relay (`0.0.0.0:<port>`) + local player as peer 0.
//! - [`CoopMode::Join`]: connects to `<addr>:<port>`, sends 25 Hz state + RTT pings.
//! - [`CoopMode::Loopback`]: real localhost UDP host + virtual Ghost peer that mirrors your own
//!   packets 250 ms later offset to your side so everything can be verified solo on one PC.

use std::collections::{HashMap, VecDeque};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::protocol::{
    DEFAULT_PORT, FLAG_IN_VEHICLE, MAX_PACKET_BYTES, MAX_PLAYERS, NameBuf, PROTOCOL_VERSION,
    Packet, PlayerStatePacket, WorldSyncPacket, decode, encode,
};

const SEND_INTERVAL: Duration = Duration::from_millis(40); // 25 Hz
const WORLD_SYNC_INTERVAL: Duration = Duration::from_secs(1);
const WAYPOINT_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(3);
const WAYPOINT_RESEND_INTERVAL: Duration = Duration::from_millis(120);
const PING_INTERVAL: Duration = Duration::from_secs(2);
const HELLO_RETRY_INTERVAL: Duration = Duration::from_secs(1);
const PEER_TIMEOUT: Duration = Duration::from_secs(10);
const LOOPBACK_DELAY: Duration = Duration::from_millis(250);
const LOOPBACK_WAYPOINT_OFFSET_M: f32 = 18.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoopMode {
    Off,
    Host,
    Join,
    Loopback,
}

impl CoopMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "host" => Self::Host,
            "join" | "client" => Self::Join,
            "loopback" | "ghost" | "test" => Self::Loopback,
            _ => Self::Off,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Host => "Host",
            Self::Join => "Join",
            Self::Loopback => "Loopback",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CoopConfig {
    pub mode: CoopMode,
    pub addr: String,
    pub port: u16,
    pub name: NameBuf,
    pub sync_world: bool,
    pub hud: bool,
}

impl CoopConfig {
    pub fn from_env() -> Self {
        let mode = std::env::var("LARP_COOP_MODE")
            .ok()
            .map(|v| CoopMode::parse(&v))
            .unwrap_or(CoopMode::Off);
        let addr = std::env::var("LARP_COOP_ADDR")
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "127.0.0.1".to_owned());
        let port = std::env::var("LARP_COOP_PORT")
            .ok()
            .and_then(|v| v.trim().parse::<u16>().ok())
            .filter(|&p| p > 0)
            .unwrap_or(DEFAULT_PORT);
        let name = std::env::var("LARP_COOP_NAME")
            .ok()
            .map(|v| NameBuf::from_str_clean(&v))
            .unwrap_or_default();
        let sync_world = env_flag_default_true("LARP_COOP_SYNC_WORLD");
        let hud = env_flag_default_true("LARP_COOP_HUD");
        Self { mode, addr, port, name, sync_world, hud }
    }
}

fn env_flag_default_true(key: &str) -> bool {
    match std::env::var(key) {
        Ok(v) => !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "off" | "no"),
        Err(_) => true,
    }
}

#[derive(Debug, Clone)]
pub struct RemotePeerView {
    pub peer_id: u8,
    pub name: String,
    pub state: Option<PlayerStatePacket>,
    pub waypoint: Option<[f32; 3]>,
    pub updated_at: Instant,
}

#[derive(Debug, Clone)]
pub struct NetSnapshot {
    pub mode: CoopMode,
    pub connected: bool,
    pub status: String,
    pub self_peer_id: u8,
    pub rtt_ms: Option<u32>,
    pub peers: Vec<RemotePeerView>,
    pub world_sync: Option<WorldSyncPacket>,
}

#[derive(Default)]
struct MailboxInner {
    local_state: Option<PlayerStatePacket>,
    local_world: Option<WorldSyncPacket>,
    local_waypoint: Option<[f32; 3]>,
    local_waypoint_rev: u64,
    snapshot: Option<NetSnapshot>,
}

/// Shared lock-protected mailbox between the script-thread sync loop and the
/// background UDP network thread.
#[derive(Clone)]
pub struct CoopMailbox {
    inner: Arc<Mutex<MailboxInner>>,
    world_sync_enabled: Arc<AtomicBool>,
}

impl CoopMailbox {
    #[cfg(test)]
    pub fn new(mode: CoopMode, initial_status: String) -> Self {
        Self::with_world_sync(mode, initial_status, true)
    }

    pub fn with_world_sync(mode: CoopMode, initial_status: String, sync_world: bool) -> Self {
        let snap = NetSnapshot {
            mode,
            connected: matches!(mode, CoopMode::Host),
            status: initial_status,
            self_peer_id: 0,
            rtt_ms: None,
            peers: Vec::new(),
            world_sync: None,
        };
        Self {
            inner: Arc::new(Mutex::new(MailboxInner {
                local_state: None,
                local_world: None,
                local_waypoint: None,
                local_waypoint_rev: 0,
                snapshot: Some(snap),
            })),
            world_sync_enabled: Arc::new(AtomicBool::new(sync_world)),
        }
    }

    pub fn world_sync_enabled(&self) -> bool {
        self.world_sync_enabled.load(Ordering::Acquire)
    }

    pub fn set_world_sync_enabled(&self, enabled: bool) {
        self.world_sync_enabled.store(enabled, Ordering::Release);
    }

    pub fn push_local(&self, state: PlayerStatePacket, world: Option<WorldSyncPacket>) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.local_state = Some(state);
        if world.is_some() {
            g.local_world = world;
        }
    }

    pub fn take_local(&self) -> (Option<PlayerStatePacket>, Option<WorldSyncPacket>) {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        (g.local_state, g.local_world)
    }

    pub fn set_local_waypoint(&self, waypoint: Option<[f32; 3]>) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.local_waypoint = waypoint;
        g.local_waypoint_rev = g.local_waypoint_rev.wrapping_add(1).max(1);
    }

    pub fn local_waypoint(&self) -> (Option<[f32; 3]>, u64) {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        (g.local_waypoint, g.local_waypoint_rev)
    }

    pub fn publish_snapshot(&self, snap: NetSnapshot) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.snapshot = Some(snap);
    }

    pub fn snapshot(&self) -> Option<NetSnapshot> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).snapshot.clone()
    }
}

pub struct NetWorker {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    #[allow(dead_code)]
    bound_addr: Option<SocketAddr>,
}

impl NetWorker {
    pub fn start(cfg: CoopConfig, mailbox: CoopMailbox) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        match cfg.mode {
            CoopMode::Off => Ok(Self { stop, handle: None, bound_addr: None }),
            CoopMode::Host => {
                let bind_addr = format!("0.0.0.0:{}", cfg.port);
                let sock = UdpSocket::bind(&bind_addr)?;
                sock.set_nonblocking(true)?;
                let local_addr = sock.local_addr().ok();
                tracing::info!(addr = ?local_addr, name = cfg.name.as_str(), "co-op: hosting UDP session");
                let handle = thread::Builder::new()
                    .name("absinth-coop-host".into())
                    .spawn(move || run_host(sock, cfg, mailbox, stop_bg))?;
                Ok(Self { stop, handle: Some(handle), bound_addr: local_addr })
            }
            CoopMode::Join => {
                let sock = UdpSocket::bind("0.0.0.0:0")?;
                sock.set_nonblocking(true)?;
                let target = format!("{}:{}", cfg.addr, cfg.port);
                tracing::info!(%target, name = cfg.name.as_str(), "co-op: joining UDP session");
                let handle = thread::Builder::new()
                    .name("absinth-coop-client".into())
                    .spawn(move || run_client(sock, target, cfg, mailbox, stop_bg))?;
                Ok(Self { stop, handle: Some(handle), bound_addr: None })
            }
            CoopMode::Loopback => {
                let host_sock = UdpSocket::bind("127.0.0.1:0")?;
                host_sock.set_nonblocking(true)?;
                let host_addr = host_sock.local_addr()?;
                let ghost_sock = UdpSocket::bind("127.0.0.1:0")?;
                ghost_sock.set_nonblocking(true)?;
                tracing::info!(%host_addr, "co-op: starting solo loopback ghost test");
                let handle = thread::Builder::new()
                    .name("absinth-coop-loopback".into())
                    .spawn(move || run_loopback(host_sock, ghost_sock, host_addr, cfg, mailbox, stop_bg))?;
                Ok(Self { stop, handle: Some(handle), bound_addr: Some(host_addr) })
            }
        }
    }

    #[cfg(test)]
    pub fn bound_addr(&self) -> Option<SocketAddr> {
        self.bound_addr
    }

    pub fn shutdown(mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for NetWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

struct HostClient {
    peer_id: u8,
    addr: SocketAddr,
    name: NameBuf,
    state: Option<PlayerStatePacket>,
    waypoint: Option<[f32; 3]>,
    last_seen: Instant,
    updated_at: Instant,
}

fn run_host(sock: UdpSocket, cfg: CoopConfig, mailbox: CoopMailbox, stop: Arc<AtomicBool>) {
    let mut clients: HashMap<SocketAddr, HostClient> = HashMap::new();
    let mut seq = 0u32;
    let mut last_send = Instant::now() - SEND_INTERVAL;
    let mut last_world = Instant::now() - WORLD_SYNC_INTERVAL;
    let mut last_wp_rev = 0u64;
    let mut wp_resends = 0u8;
    let mut last_wp_tx = Instant::now() - WAYPOINT_KEEPALIVE_INTERVAL;
    let mut buf = [0u8; MAX_PACKET_BYTES];

    while !stop.load(Ordering::Acquire) {
        let now = Instant::now();
        let (local_wp, wp_rev) = mailbox.local_waypoint();
        // Drain incoming packets.
        loop {
            match sock.recv_from(&mut buf) {
                Ok((n, src)) => {
                    if let Some(pkt) = decode(&buf[..n]) {
                        handle_host_packet(&sock, &cfg, &mut clients, local_wp, src, pkt, now);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }

        // Drop timed-out peers.
        let mut expired: Vec<(SocketAddr, u8)> = Vec::new();
        for (&addr, c) in &clients {
            if now.duration_since(c.last_seen) > PEER_TIMEOUT {
                expired.push((addr, c.peer_id));
            }
        }
        for (addr, pid) in expired {
            clients.remove(&addr);
            tracing::info!(peer_id = pid, %addr, "co-op host: peer timed out");
            let left = encode(&Packet::PeerLeft { peer_id: pid });
            for c in clients.values() {
                let _ = sock.send_to(&left, c.addr);
            }
        }

        // Broadcast host's own state at 25 Hz.
        let (local_state, local_world) = mailbox.take_local();
        if now.duration_since(last_send) >= SEND_INTERVAL {
            last_send = now;
            if let Some(mut st) = local_state {
                seq = seq.wrapping_add(1);
                st.peer_id = 0;
                st.seq = seq;
                let wire = encode(&Packet::PlayerState(st));
                for c in clients.values() {
                    let _ = sock.send_to(&wire, c.addr);
                }
            }
        }

        // Broadcast host waypoint changes immediately (+ 1 safety resend & 3s active keepalive).
        let wp_changed = wp_rev != last_wp_rev;
        if wp_changed {
            last_wp_rev = wp_rev;
            wp_resends = 2;
        }
        let wp_due = wp_changed
            || (wp_resends > 0 && now.duration_since(last_wp_tx) >= WAYPOINT_RESEND_INTERVAL)
            || (local_wp.is_some()
                && now.duration_since(last_wp_tx) >= WAYPOINT_KEEPALIVE_INTERVAL);
        if wp_due && !clients.is_empty() {
            last_wp_tx = now;
            wp_resends = wp_resends.saturating_sub(1);
            let wire = encode(&Packet::Waypoint {
                peer_id: 0,
                active: local_wp.is_some(),
                pos: local_wp.unwrap_or([0.0; 3]),
            });
            for c in clients.values() {
                let _ = sock.send_to(&wire, c.addr);
            }
        }

        // Broadcast host weather/clock at 1 Hz when enabled.
        if mailbox.world_sync_enabled() && now.duration_since(last_world) >= WORLD_SYNC_INTERVAL {
            last_world = now;
            if let Some(ws) = local_world {
                let wire = encode(&Packet::WorldSync(ws));
                for c in clients.values() {
                    let _ = sock.send_to(&wire, c.addr);
                }
            }
        }

        // Publish snapshot for script thread.
        let peers: Vec<RemotePeerView> = clients
            .values()
            .map(|c| RemotePeerView {
                peer_id: c.peer_id,
                name: c.name.as_str().to_owned(),
                state: c.state,
                waypoint: c.waypoint,
                updated_at: c.updated_at,
            })
            .collect();
        let count = peers.len() + 1;
        mailbox.publish_snapshot(NetSnapshot {
            mode: CoopMode::Host,
            connected: true,
            status: format!("Host :{port} ({count}/{MAX_PLAYERS})", port = cfg.port),
            self_peer_id: 0,
            rtt_ms: Some(0),
            peers,
            world_sync: None,
        });

        thread::sleep(Duration::from_millis(8));
    }

    // Notify clients cleanly on shutdown.
    let bye = encode(&Packet::Disconnect { peer_id: 0 });
    for c in clients.values() {
        let _ = sock.send_to(&bye, c.addr);
    }
}

fn allocate_peer_id(clients: &HashMap<SocketAddr, HostClient>) -> Option<u8> {
    (1..MAX_PLAYERS).find(|&id| !clients.values().any(|c| c.peer_id == id))
}

fn handle_host_packet(
    sock: &UdpSocket,
    cfg: &CoopConfig,
    clients: &mut HashMap<SocketAddr, HostClient>,
    host_waypoint: Option<[f32; 3]>,
    src: SocketAddr,
    pkt: Packet,
    now: Instant,
) {
    match pkt {
        Packet::Hello { proto, name } => {
            if proto != PROTOCOL_VERSION {
                return;
            }
            let peer_id = if let Some(existing) = clients.get_mut(&src) {
                existing.last_seen = now;
                existing.name = name;
                existing.peer_id
            } else {
                let Some(id) = allocate_peer_id(clients) else {
                    return;
                };
                clients.insert(
                    src,
                    HostClient {
                        peer_id: id,
                        addr: src,
                        name,
                        state: None,
                        waypoint: None,
                        last_seen: now,
                        updated_at: now,
                    },
                );
                tracing::info!(peer_id = id, name = name.as_str(), %src, "co-op host: peer joined");
                id
            };
            // Welcome new client.
            let welcome = encode(&Packet::Welcome {
                peer_id,
                max_players: MAX_PLAYERS,
                host_name: cfg.name,
            });
            let _ = sock.send_to(&welcome, src);
            // Tell new client about host (peer 0) and existing peers.
            let host_join = encode(&Packet::PeerJoined { peer_id: 0, name: cfg.name });
            let _ = sock.send_to(&host_join, src);
            if let Some(pos) = host_waypoint {
                let wp = encode(&Packet::Waypoint { peer_id: 0, active: true, pos });
                let _ = sock.send_to(&wp, src);
            }
            for c in clients.values() {
                if c.peer_id != peer_id {
                    let msg = encode(&Packet::PeerJoined { peer_id: c.peer_id, name: c.name });
                    let _ = sock.send_to(&msg, src);
                    if let Some(pos) = c.waypoint {
                        let wp =
                            encode(&Packet::Waypoint { peer_id: c.peer_id, active: true, pos });
                        let _ = sock.send_to(&wp, src);
                    }
                }
            }
            // Broadcast new peer to everyone else.
            let announce = encode(&Packet::PeerJoined { peer_id, name });
            for c in clients.values() {
                if c.peer_id != peer_id {
                    let _ = sock.send_to(&announce, c.addr);
                }
            }
        }
        Packet::PlayerState(mut st) => {
            let Some(sender_id) = clients.get_mut(&src).map(|c| {
                c.last_seen = now;
                c.updated_at = now;
                st.peer_id = c.peer_id;
                c.state = Some(st);
                c.peer_id
            }) else {
                return;
            };
            // Relay to all other clients.
            let wire = encode(&Packet::PlayerState(st));
            for c in clients.values() {
                if c.peer_id != sender_id {
                    let _ = sock.send_to(&wire, c.addr);
                }
            }
        }
        Packet::Waypoint { active, pos, .. } => {
            let Some(sender_id) = clients.get_mut(&src).map(|c| {
                c.last_seen = now;
                c.updated_at = now;
                c.waypoint = active.then_some(pos);
                c.peer_id
            }) else {
                return;
            };
            let wire = encode(&Packet::Waypoint { peer_id: sender_id, active, pos });
            for c in clients.values() {
                if c.peer_id != sender_id {
                    let _ = sock.send_to(&wire, c.addr);
                }
            }
        }
        Packet::Ping { token } => {
            if let Some(c) = clients.get_mut(&src) {
                c.last_seen = now;
            }
            let pong = encode(&Packet::Pong { token });
            let _ = sock.send_to(&pong, src);
        }
        Packet::Disconnect { .. } => {
            if let Some(removed) = clients.remove(&src) {
                tracing::info!(peer_id = removed.peer_id, %src, "co-op host: peer disconnected");
                let left = encode(&Packet::PeerLeft { peer_id: removed.peer_id });
                for c in clients.values() {
                    let _ = sock.send_to(&left, c.addr);
                }
            }
        }
        _ => {}
    }
}

fn run_client(
    sock: UdpSocket,
    target: String,
    cfg: CoopConfig,
    mailbox: CoopMailbox,
    stop: Arc<AtomicBool>,
) {
    let target_addr: Option<SocketAddr> = std::net::ToSocketAddrs::to_socket_addrs(&target)
        .ok()
        .and_then(|mut it| it.next());
    let Some(server_addr) = target_addr else {
        tracing::warn!(%target, "co-op client: could not resolve host address");
        mailbox.publish_snapshot(NetSnapshot {
            mode: CoopMode::Join,
            connected: false,
            status: format!("Invalid host: {target}"),
            self_peer_id: 0,
            rtt_ms: None,
            peers: Vec::new(),
            world_sync: None,
        });
        return;
    };

    let mut self_peer_id: Option<u8> = None;
    let mut peers: HashMap<u8, RemotePeerView> = HashMap::new();
    let mut world_sync: Option<WorldSyncPacket> = None;
    let mut seq = 0u32;
    let mut ping_token = 1u32;
    let mut pending_ping: Option<(u32, Instant)> = None;
    let mut rtt_ms: Option<u32> = None;
    let mut last_hello = Instant::now() - HELLO_RETRY_INTERVAL;
    let mut last_send = Instant::now() - SEND_INTERVAL;
    let mut last_ping = Instant::now() - PING_INTERVAL;
    let mut last_server_rx = Instant::now();
    let mut last_wp_rev = 0u64;
    let mut wp_resends = 0u8;
    let mut last_wp_tx = Instant::now() - WAYPOINT_KEEPALIVE_INTERVAL;
    let mut buf = [0u8; MAX_PACKET_BYTES];

    while !stop.load(Ordering::Acquire) {
        let now = Instant::now();

        // Drain incoming packets.
        loop {
            match sock.recv_from(&mut buf) {
                Ok((n, src)) if src == server_addr => {
                    last_server_rx = now;
                    if let Some(pkt) = decode(&buf[..n]) {
                        match pkt {
                            Packet::Welcome { peer_id, host_name, .. } => {
                                if self_peer_id != Some(peer_id) {
                                    last_wp_rev = 0;
                                }
                                self_peer_id = Some(peer_id);
                                peers.entry(0).or_insert_with(|| RemotePeerView {
                                    peer_id: 0,
                                    name: host_name.as_str().to_owned(),
                                    state: None,
                                    waypoint: None,
                                    updated_at: now,
                                });
                            }
                            Packet::PeerJoined { peer_id, name } => {
                                if Some(peer_id) != self_peer_id {
                                    peers
                                        .entry(peer_id)
                                        .and_modify(|p| {
                                            p.name = name.as_str().to_owned();
                                            p.updated_at = now;
                                        })
                                        .or_insert_with(|| RemotePeerView {
                                            peer_id,
                                            name: name.as_str().to_owned(),
                                            state: None,
                                            waypoint: None,
                                            updated_at: now,
                                        });
                                }
                            }
                            Packet::PeerLeft { peer_id } => {
                                peers.remove(&peer_id);
                            }
                            Packet::PlayerState(st) => {
                                if Some(st.peer_id) != self_peer_id {
                                    peers
                                        .entry(st.peer_id)
                                        .and_modify(|p| {
                                            p.state = Some(st);
                                            p.updated_at = now;
                                        })
                                        .or_insert_with(|| RemotePeerView {
                                            peer_id: st.peer_id,
                                            name: format!("Player {}", st.peer_id),
                                            state: Some(st),
                                            waypoint: None,
                                            updated_at: now,
                                        });
                                }
                            }
                            Packet::Waypoint { peer_id, active, pos } => {
                                if Some(peer_id) != self_peer_id {
                                    let wp = active.then_some(pos);
                                    peers
                                        .entry(peer_id)
                                        .and_modify(|p| {
                                            p.waypoint = wp;
                                            p.updated_at = now;
                                        })
                                        .or_insert_with(|| RemotePeerView {
                                            peer_id,
                                            name: format!("Player {peer_id}"),
                                            state: None,
                                            waypoint: wp,
                                            updated_at: now,
                                        });
                                }
                            }
                            Packet::WorldSync(ws) => {
                                if mailbox.world_sync_enabled() {
                                    world_sync = Some(ws);
                                }
                            }
                            Packet::Pong { token } => {
                                if let Some((expected, sent_at)) = pending_ping
                                    && expected == token
                                {
                                    rtt_ms = Some(now.duration_since(sent_at).as_millis() as u32);
                                    pending_ping = None;
                                }
                            }
                            Packet::Disconnect { peer_id: 0 } => {
                                self_peer_id = None;
                                peers.clear();
                                rtt_ms = None;
                            }
                            _ => {}
                        }
                    }
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }

        // Detect host timeout.
        if self_peer_id.is_some() && now.duration_since(last_server_rx) > PEER_TIMEOUT {
            self_peer_id = None;
            peers.clear();
            rtt_ms = None;
        }

        // Handshake or send local state.
        if let Some(my_id) = self_peer_id {
            if now.duration_since(last_send) >= SEND_INTERVAL {
                last_send = now;
                let (local_state, _) = mailbox.take_local();
                if let Some(mut st) = local_state {
                    seq = seq.wrapping_add(1);
                    st.peer_id = my_id;
                    st.seq = seq;
                    let wire = encode(&Packet::PlayerState(st));
                    let _ = sock.send_to(&wire, server_addr);
                }
            }
            let (local_wp, wp_rev) = mailbox.local_waypoint();
            let wp_changed = wp_rev != last_wp_rev;
            if wp_changed {
                last_wp_rev = wp_rev;
                wp_resends = 2;
            }
            let wp_due = wp_changed
                || (wp_resends > 0 && now.duration_since(last_wp_tx) >= WAYPOINT_RESEND_INTERVAL)
                || (local_wp.is_some()
                    && now.duration_since(last_wp_tx) >= WAYPOINT_KEEPALIVE_INTERVAL);
            if wp_due {
                last_wp_tx = now;
                wp_resends = wp_resends.saturating_sub(1);
                let wire = encode(&Packet::Waypoint {
                    peer_id: my_id,
                    active: local_wp.is_some(),
                    pos: local_wp.unwrap_or([0.0; 3]),
                });
                let _ = sock.send_to(&wire, server_addr);
            }
            if now.duration_since(last_ping) >= PING_INTERVAL {
                last_ping = now;
                ping_token = ping_token.wrapping_add(1);
                pending_ping = Some((ping_token, now));
                let wire = encode(&Packet::Ping { token: ping_token });
                let _ = sock.send_to(&wire, server_addr);
            }
        } else if now.duration_since(last_hello) >= HELLO_RETRY_INTERVAL {
            last_hello = now;
            let hello = encode(&Packet::Hello { proto: PROTOCOL_VERSION, name: cfg.name });
            let _ = sock.send_to(&hello, server_addr);
        }

        if !mailbox.world_sync_enabled() {
            world_sync = None;
        }
        let connected = self_peer_id.is_some();
        let peer_list: Vec<RemotePeerView> = peers.values().cloned().collect();
        let total = peer_list.len() + usize::from(connected);
        let status = if connected {
            match rtt_ms {
                Some(ms) => format!("Connected ({total}/{MAX_PLAYERS}) {ms} ms"),
                None => format!("Connected ({total}/{MAX_PLAYERS})"),
            }
        } else {
            format!("Connecting {target}...")
        };
        mailbox.publish_snapshot(NetSnapshot {
            mode: CoopMode::Join,
            connected,
            status,
            self_peer_id: self_peer_id.unwrap_or(0),
            rtt_ms,
            peers: peer_list,
            world_sync,
        });

        thread::sleep(Duration::from_millis(8));
    }

    if let Some(my_id) = self_peer_id {
        let bye = encode(&Packet::Disconnect { peer_id: my_id });
        let _ = sock.send_to(&bye, server_addr);
    }
}

/// Solo Loopback Ghost mode: runs a real localhost UDP host and a virtual Ghost
/// client that mirrors the local player's UDP packets with a 250 ms delay and a
/// lateral offset so spawning, interpolation, and vehicle sync can be verified
/// end-to-end on one machine.
fn run_loopback(
    host_sock: UdpSocket,
    ghost_sock: UdpSocket,
    host_addr: SocketAddr,
    cfg: CoopConfig,
    mailbox: CoopMailbox,
    stop: Arc<AtomicBool>,
) {
    let mut clients: HashMap<SocketAddr, HostClient> = HashMap::new();
    let mut ghost_queue: VecDeque<(Instant, PlayerStatePacket)> = VecDeque::new();
    let mut ghost_wp_queue: VecDeque<(Instant, bool, [f32; 3])> = VecDeque::new();
    let mut ghost_id: Option<u8> = None;
    let mut seq = 0u32;
    let mut last_send = Instant::now() - SEND_INTERVAL;
    let mut last_wp_rev = 0u64;
    let mut buf = [0u8; MAX_PACKET_BYTES];

    // Kick off real UDP Hello from the virtual Ghost client.
    let hello = encode(&Packet::Hello {
        proto: PROTOCOL_VERSION,
        name: NameBuf::from_str_clean("Ghost (Test)"),
    });
    let _ = ghost_sock.send_to(&hello, host_addr);

    while !stop.load(Ordering::Acquire) {
        let now = Instant::now();
        let (local_wp, wp_rev) = mailbox.local_waypoint();

        // 1. Host receives from ghost client.
        loop {
            match host_sock.recv_from(&mut buf) {
                Ok((n, src)) => {
                    if let Some(pkt) = decode(&buf[..n]) {
                        handle_host_packet(&host_sock, &cfg, &mut clients, local_wp, src, pkt, now);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }

        // 2. Host sends local player's state and waypoint updates to ghost client.
        let (local_state, _) = mailbox.take_local();
        if now.duration_since(last_send) >= SEND_INTERVAL {
            last_send = now;
            if let Some(mut st) = local_state {
                seq = seq.wrapping_add(1);
                st.peer_id = 0;
                st.seq = seq;
                let wire = encode(&Packet::PlayerState(st));
                for c in clients.values() {
                    let _ = host_sock.send_to(&wire, c.addr);
                }
            }
        }
        if wp_rev != last_wp_rev && !clients.is_empty() {
            last_wp_rev = wp_rev;
            let wire = encode(&Packet::Waypoint {
                peer_id: 0,
                active: local_wp.is_some(),
                pos: local_wp.unwrap_or([0.0; 3]),
            });
            for c in clients.values() {
                let _ = host_sock.send_to(&wire, c.addr);
            }
        }

        // 3. Ghost client receives host's packets and queues delayed mirrored echo.
        loop {
            match ghost_sock.recv_from(&mut buf) {
                Ok((n, _)) => {
                    if let Some(pkt) = decode(&buf[..n]) {
                        match pkt {
                            Packet::Welcome { peer_id, .. } => ghost_id = Some(peer_id),
                            Packet::PlayerState(st) if st.peer_id == 0 => {
                                ghost_queue.push_back((now + LOOPBACK_DELAY, st));
                            }
                            Packet::Waypoint { peer_id: 0, active, pos } => {
                                ghost_wp_queue.push_back((now + LOOPBACK_DELAY, active, pos));
                            }
                            _ => {}
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }

        // 4. Flush ready delayed ghost states and waypoints back to host over real UDP.
        if let Some(gid) = ghost_id {
            while let Some(&(due, _)) = ghost_queue.front() {
                if due > now {
                    break;
                }
                let (_, mut mirrored) = ghost_queue.pop_front().unwrap();
                mirrored.peer_id = gid;
                let offset = if (mirrored.flags & FLAG_IN_VEHICLE) != 0 { 5.5 } else { 3.5 };
                mirrored.pos[0] += offset;
                mirrored.veh_pos[0] += offset;
                let wire = encode(&Packet::PlayerState(mirrored));
                let _ = ghost_sock.send_to(&wire, host_addr);
            }
            while let Some(&(due, _, _)) = ghost_wp_queue.front() {
                if due > now {
                    break;
                }
                let (_, active, pos) = ghost_wp_queue.pop_front().unwrap();
                let mirrored_pos = if active {
                    [pos[0] + LOOPBACK_WAYPOINT_OFFSET_M, pos[1], pos[2]]
                } else {
                    [0.0; 3]
                };
                let wire = encode(&Packet::Waypoint {
                    peer_id: gid,
                    active,
                    pos: mirrored_pos,
                });
                let _ = ghost_sock.send_to(&wire, host_addr);
            }
        }

        // 5. Publish live snapshot.
        let peers: Vec<RemotePeerView> = clients
            .values()
            .map(|c| RemotePeerView {
                peer_id: c.peer_id,
                name: c.name.as_str().to_owned(),
                state: c.state,
                waypoint: c.waypoint,
                updated_at: c.updated_at,
            })
            .collect();
        mailbox.publish_snapshot(NetSnapshot {
            mode: CoopMode::Loopback,
            connected: ghost_id.is_some(),
            status: format!("Loopback Test ({}/{})", peers.len() + 1, MAX_PLAYERS),
            self_peer_id: 0,
            rtt_ms: Some(1),
            peers,
            world_sync: None,
        });

        thread::sleep(Duration::from_millis(8));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_and_two_clients_exchange_states_and_world_sync_over_udp() {
        let host_box = CoopMailbox::new(CoopMode::Host, "starting".into());
        let host_cfg = CoopConfig {
            mode: CoopMode::Host,
            addr: "127.0.0.1".into(),
            port: 0, // ephemeral test port
            name: NameBuf::from_str_clean("Host"),
            sync_world: true,
            hud: false,
        };
        let host = NetWorker::start(host_cfg, host_box.clone()).unwrap();
        let port = host.bound_addr().unwrap().port();

        let c1_box = CoopMailbox::new(CoopMode::Join, "connecting".into());
        let c1 = NetWorker::start(
            CoopConfig {
                mode: CoopMode::Join,
                addr: "127.0.0.1".into(),
                port,
                name: NameBuf::from_str_clean("Alice"),
                sync_world: true,
                hud: false,
            },
            c1_box.clone(),
        )
        .unwrap();

        let c2_box = CoopMailbox::new(CoopMode::Join, "connecting".into());
        let c2 = NetWorker::start(
            CoopConfig {
                mode: CoopMode::Join,
                addr: "127.0.0.1".into(),
                port,
                name: NameBuf::from_str_clean("Bob"),
                sync_world: true,
                hud: false,
            },
            c2_box.clone(),
        )
        .unwrap();

        host_box.push_local(
            PlayerStatePacket { pos: [10.0, 20.0, 30.0], ped_model: 0xAA, ..Default::default() },
            Some(WorldSyncPacket {
                hour: 14,
                minute: 30,
                second: 0,
                prev_weather: 0x1111,
                next_weather: 0x2222,
            }),
        );
        c1_box.push_local(
            PlayerStatePacket { pos: [100.0, 200.0, 5.0], ped_model: 0xBB, ..Default::default() },
            None,
        );
        c2_box.push_local(
            PlayerStatePacket { pos: [-50.0, 40.0, 8.0], ped_model: 0xCC, ..Default::default() },
            None,
        );

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut synced = false;
        while Instant::now() < deadline {
            let hs = host_box.snapshot().unwrap();
            let s1 = c1_box.snapshot().unwrap();
            let s2 = c2_box.snapshot().unwrap();
            let host_sees_both = hs.peers.len() == 2 && hs.peers.iter().all(|p| p.state.is_some());
            let c1_sees_bob_and_world = s1.connected
                && s1.world_sync.is_some_and(|w| w.hour == 14 && w.minute == 30)
                && s1.peers.iter().any(|p| p.name == "Bob" && p.state.is_some_and(|st| st.pos[0] == -50.0));
            let c2_sees_alice = s2.connected
                && s2.peers.iter().any(|p| p.name == "Alice" && p.state.is_some_and(|st| st.pos[0] == 100.0));
            if host_sees_both && c1_sees_bob_and_world && c2_sees_alice {
                synced = true;
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        assert!(synced, "host + 2 clients did not converge over localhost UDP");

        c2.shutdown();
        let drop_deadline = Instant::now() + Duration::from_secs(2);
        let mut bob_removed = false;
        while Instant::now() < drop_deadline {
            if host_box.snapshot().unwrap().peers.len() == 1 {
                bob_removed = true;
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(bob_removed, "disconnect did not notify host");

        c1.shutdown();
        host.shutdown();
    }

    #[test]
    fn loopback_mode_mirrors_local_player_with_lateral_offset() {
        let mb = CoopMailbox::new(CoopMode::Loopback, "starting".into());
        let worker = NetWorker::start(
            CoopConfig {
                mode: CoopMode::Loopback,
                addr: "127.0.0.1".into(),
                port: DEFAULT_PORT,
                name: NameBuf::from_str_clean("Solo"),
                sync_world: false,
                hud: false,
            },
            mb.clone(),
        )
        .unwrap();

        mb.push_local(
            PlayerStatePacket {
                pos: [10.0, 20.0, 30.0],
                ped_model: 0x6B13_B6B4_3F95_9856,
                ..Default::default()
            },
            None,
        );

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_ghost = false;
        while Instant::now() < deadline {
            if let Some(snap) = mb.snapshot()
                && let Some(ghost) = snap.peers.first()
                && let Some(st) = ghost.state
                && ghost.name == "Ghost (Test)"
                && (st.pos[0] - 13.5).abs() < 0.01
            {
                saw_ghost = true;
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        assert!(saw_ghost, "loopback ghost did not mirror player state");

        // Verify loopback also mirrors map waypoints with an offset and clears them cleanly.
        mb.set_local_waypoint(Some([200.0, -400.0, 12.0]));
        let wp_deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_wp = false;
        while Instant::now() < wp_deadline {
            if let Some(snap) = mb.snapshot()
                && let Some(ghost) = snap.peers.first()
                && let Some(wp) = ghost.waypoint
                && (wp[0] - (200.0 + LOOPBACK_WAYPOINT_OFFSET_M)).abs() < 0.01
                && (wp[1] + 400.0).abs() < 0.01
            {
                saw_wp = true;
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        assert!(saw_wp, "loopback ghost did not mirror map waypoint");

        mb.set_local_waypoint(None);
        let clear_deadline = Instant::now() + Duration::from_secs(3);
        let mut cleared_wp = false;
        while Instant::now() < clear_deadline {
            if let Some(snap) = mb.snapshot()
                && let Some(ghost) = snap.peers.first()
                && ghost.waypoint.is_none()
            {
                cleared_wp = true;
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        assert!(cleared_wp, "loopback ghost did not clear mirrored map waypoint");
        worker.shutdown();
    }

    #[test]
    fn host_relays_waypoints_between_peers_and_clears_on_deactivate() {
        let host_box = CoopMailbox::new(CoopMode::Host, "starting".into());
        let host = NetWorker::start(
            CoopConfig {
                mode: CoopMode::Host,
                addr: "127.0.0.1".into(),
                port: 0,
                name: NameBuf::from_str_clean("Host"),
                sync_world: false,
                hud: false,
            },
            host_box.clone(),
        )
        .unwrap();
        let port = host.bound_addr().unwrap().port();
        host_box.set_local_waypoint(Some([50.0, 60.0, 10.0]));

        let c1_box = CoopMailbox::new(CoopMode::Join, "connecting".into());
        let c1 = NetWorker::start(
            CoopConfig {
                mode: CoopMode::Join,
                addr: "127.0.0.1".into(),
                port,
                name: NameBuf::from_str_clean("Alice"),
                sync_world: false,
                hud: false,
            },
            c1_box.clone(),
        )
        .unwrap();

        let c2_box = CoopMailbox::new(CoopMode::Join, "connecting".into());
        let c2 = NetWorker::start(
            CoopConfig {
                mode: CoopMode::Join,
                addr: "127.0.0.1".into(),
                port,
                name: NameBuf::from_str_clean("Bob"),
                sync_world: false,
                hud: false,
            },
            c2_box.clone(),
        )
        .unwrap();

        c1_box.set_local_waypoint(Some([-120.0, 340.0, 15.0]));

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut converged = false;
        while Instant::now() < deadline {
            let hs = host_box.snapshot().unwrap();
            let s1 = c1_box.snapshot().unwrap();
            let s2 = c2_box.snapshot().unwrap();
            let c1_sees_host_wp = s1
                .peers
                .iter()
                .any(|p| p.peer_id == 0 && p.waypoint == Some([50.0, 60.0, 10.0]));
            let host_sees_alice_wp = hs
                .peers
                .iter()
                .any(|p| p.name == "Alice" && p.waypoint == Some([-120.0, 340.0, 15.0]));
            let bob_sees_alice_wp = s2
                .peers
                .iter()
                .any(|p| p.name == "Alice" && p.waypoint == Some([-120.0, 340.0, 15.0]));
            if c1_sees_host_wp && host_sees_alice_wp && bob_sees_alice_wp {
                converged = true;
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        assert!(converged, "host and clients did not converge on synced waypoints");

        // Clearing Alice's waypoint propagates to both Host and Bob.
        c1_box.set_local_waypoint(None);
        let clear_deadline = Instant::now() + Duration::from_secs(3);
        let mut cleared = false;
        while Instant::now() < clear_deadline {
            let hs = host_box.snapshot().unwrap();
            let s2 = c2_box.snapshot().unwrap();
            let host_cleared = hs.peers.iter().any(|p| p.name == "Alice" && p.waypoint.is_none());
            let bob_cleared = s2.peers.iter().any(|p| p.name == "Alice" && p.waypoint.is_none());
            if host_cleared && bob_cleared {
                cleared = true;
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        assert!(cleared, "cleared waypoint did not propagate to host and peers");

        c2.shutdown();
        c1.shutdown();
        host.shutdown();
    }
}
