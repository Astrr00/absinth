//! Absinth Native Free-Roam Co-op (Stage 2).
//!
//! Strictly opt-in via `LARP_COOP_MODE=host|join|loopback`: when unset or
//! `off`, zero hooks, zero sockets, and zero background threads are created.

mod net;
mod protocol;
pub(crate) mod script_vm;
mod stage2_natives;
mod sync;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use larp_hle::settings::{CoopMenuHooks, CoopMenuSnapshot};

use net::{CoopConfig, CoopMailbox, CoopMode, NetWorker};
use script_vm::ScriptVm;
use sync::{CoopSyncEngine, pick_closest_peer};

/// High-level active Co-op mode surfaced to Discord Rich Presence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoopPresenceMode {
    Host,
    Join,
    Loopback,
}

/// Snapshot of the active Co-op session consumed by `crate::discord_rpc`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoopPresence {
    pub mode: CoopPresenceMode,
    pub connected: bool,
    pub player_count: usize,
    pub max_players: usize,
}

struct CoopRuntime {
    _worker: NetWorker,
    sync: CoopSyncEngine,
}

static STATE: Mutex<Option<CoopRuntime>> = Mutex::new(None);
/// Lock-brief shared mailbox handle so Discord Rich Presence & F10 menu can
/// read live Co-op status without contending with the script-thread engine lock.
static MAILBOX: Mutex<Option<CoopMailbox>> = Mutex::new(None);
static HUD_ENABLED: AtomicBool = AtomicBool::new(true);
static TELEPORT_REQUESTED: AtomicBool = AtomicBool::new(false);
static STOPPING: AtomicBool = AtomicBool::new(false);

/// Returns a live summary of the active Co-op session for Discord Rich Presence,
/// or `None` when Co-op is inactive (`LARP_COOP_MODE=off` / unset).
pub fn presence_summary() -> Option<CoopPresence> {
    let mb = MAILBOX.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    let snap = mb.snapshot()?;
    presence_from_snapshot(&snap)
}

fn presence_from_snapshot(snap: &net::NetSnapshot) -> Option<CoopPresence> {
    let mode = match snap.mode {
        CoopMode::Off => return None,
        CoopMode::Host => CoopPresenceMode::Host,
        CoopMode::Join => CoopPresenceMode::Join,
        CoopMode::Loopback => CoopPresenceMode::Loopback,
    };
    let max_players = usize::from(protocol::MAX_PLAYERS);
    let raw_count = match mode {
        CoopPresenceMode::Host | CoopPresenceMode::Loopback => snap.peers.len() + 1,
        CoopPresenceMode::Join => {
            if snap.connected {
                snap.peers.len() + 1
            } else {
                1
            }
        }
    };
    Some(CoopPresence {
        mode,
        connected: snap.connected,
        player_count: raw_count.clamp(1, max_players),
        max_players,
    })
}

/// Installs the native Co-op script hook and starts the UDP network worker
/// when `LARP_COOP_MODE` is `host`, `join`, or `loopback`.
pub fn install(blake3_hex: &str, base: usize, size_of_image: usize) {
    let cfg = CoopConfig::from_env();
    if cfg.mode == CoopMode::Off {
        return;
    }

    let initial_status = match cfg.mode {
        CoopMode::Host => format!("Host :{} (1/{})", cfg.port, protocol::MAX_PLAYERS),
        CoopMode::Join => format!("Connecting {}:{}...", cfg.addr, cfg.port),
        CoopMode::Loopback => "Loopback Test starting...".to_owned(),
        CoopMode::Off => unreachable!(),
    };
    let mailbox = CoopMailbox::with_world_sync(cfg.mode, initial_status, cfg.sync_world);

    let worker = match NetWorker::start(cfg.clone(), mailbox.clone()) {
        Ok(w) => w,
        Err(e) => {
            tracing::warn!(error = %e, mode = cfg.mode.label(), "co-op: failed to start UDP worker");
            println!("co-op          not started: {e}");
            return;
        }
    };

    if !script_vm::install(blake3_hex, base, size_of_image, on_script_tick) {
        worker.shutdown();
        println!("co-op          not started: unsupported build or script VM hook failed");
        return;
    }

    HUD_ENABLED.store(cfg.hud, Ordering::Release);
    TELEPORT_REQUESTED.store(false, Ordering::Release);
    STOPPING.store(false, Ordering::Release);
    *MAILBOX.lock().unwrap_or_else(|e| e.into_inner()) = Some(mailbox.clone());

    let engine = CoopSyncEngine::new(cfg.clone(), mailbox);
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(CoopRuntime {
        _worker: worker,
        sync: engine,
    });
    larp_hle::settings::register_coop_menu(CoopMenuHooks {
        snapshot: menu_snapshot,
        set_hud: menu_set_hud,
        set_world_sync: menu_set_world_sync,
        teleport_to_peer: menu_teleport_to_peer,
    });
    println!(
        "co-op          {} active (name={}, port={}, world_sync={})",
        cfg.mode.label(),
        cfg.name.as_str(),
        cfg.port,
        cfg.sync_world
    );
}

fn menu_snapshot() -> CoopMenuSnapshot {
    let hud_enabled = HUD_ENABLED.load(Ordering::Acquire);
    let mb = MAILBOX.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let Some(mb) = mb else {
        return CoopMenuSnapshot {
            status_line: "Co-op inactive".into(),
            hud_enabled,
            world_sync_enabled: false,
            peer_count: 0,
            closest_peer_label: None,
        };
    };
    let world_sync_enabled = mb.world_sync_enabled();
    let Some(snap) = mb.snapshot() else {
        return CoopMenuSnapshot {
            status_line: "Co-op starting...".into(),
            hud_enabled,
            world_sync_enabled,
            peer_count: 0,
            closest_peer_label: None,
        };
    };
    let local_pos = STATE
        .try_lock()
        .ok()
        .and_then(|g| g.as_ref().map(|rt| rt.sync.last_local_pos()))
        .unwrap_or([0.0; 3]);
    let closest_peer_label = pick_closest_peer(&snap.peers, local_pos)
        .map(|(peer, _, dist)| format!("{} ({}m)", peer.name, dist.round() as u32));
    CoopMenuSnapshot {
        status_line: snap.status,
        hud_enabled,
        world_sync_enabled,
        peer_count: snap.peers.len(),
        closest_peer_label,
    }
}

fn menu_set_hud(enabled: bool) {
    HUD_ENABLED.store(enabled, Ordering::Release);
    if !enabled {
        larp_gpu::overlay::hide_coop();
    }
}

fn menu_set_world_sync(enabled: bool) {
    if let Some(mb) = MAILBOX.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        mb.set_world_sync_enabled(enabled);
    }
}

fn menu_teleport_to_peer() -> String {
    let mb = MAILBOX.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let Some(snap) = mb.and_then(|m| m.snapshot()) else {
        return "Co-op is not active.".into();
    };
    let local_pos = STATE
        .try_lock()
        .ok()
        .and_then(|g| g.as_ref().map(|rt| rt.sync.last_local_pos()))
        .unwrap_or([0.0; 3]);
    let Some((peer, _, dist)) = pick_closest_peer(&snap.peers, local_pos) else {
        return "No connected remote peer with live coordinates.".into();
    };
    TELEPORT_REQUESTED.store(true, Ordering::Release);
    format!("Queued teleport beside {} ({}m).", peer.name, dist.round() as u32)
}

fn on_script_tick(vm: &ScriptVm) {
    let Ok(mut guard) = STATE.try_lock() else {
        return;
    };
    if let Some(rt) = guard.as_mut() {
        if STOPPING.load(Ordering::Acquire) {
            rt.sync.cleanup_all(vm);
            script_vm::deactivate();
            return;
        }
        let hud = HUD_ENABLED.load(Ordering::Acquire);
        let tp = TELEPORT_REQUESTED.swap(false, Ordering::AcqRel);
        rt.sync.tick(vm, hud, tp);
    }
}

/// Stops the UDP network worker cleanly, sends disconnect, unregisters F10
/// Co-op controls, clears Discord presence summary, and hides the HUD.
pub fn shutdown() {
    STOPPING.store(true, Ordering::Release);
    script_vm::deactivate();
    larp_hle::settings::unregister_coop_menu();
    *MAILBOX.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let taken = STATE.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(rt) = taken {
        rt._worker.shutdown();
        larp_gpu::overlay::hide_coop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn presence_summary_is_none_when_coop_inactive() {
        *MAILBOX.lock().unwrap_or_else(|e| e.into_inner()) = None;
        assert_eq!(presence_summary(), None);
    }

    #[test]
    fn presence_from_snapshot_reports_host_join_and_loopback_counts() {
        let now = Instant::now();
        let peer = |id: u8| net::RemotePeerView {
            peer_id: id,
            name: format!("P{id}"),
            state: None,
            waypoint: None,
            updated_at: now,
        };
        let host = presence_from_snapshot(&net::NetSnapshot {
            mode: CoopMode::Host,
            connected: true,
            status: "Host".into(),
            self_peer_id: 0,
            rtt_ms: Some(0),
            peers: vec![peer(1)],
            world_sync: None,
        })
        .unwrap();
        assert_eq!(
            host,
            CoopPresence {
                mode: CoopPresenceMode::Host,
                connected: true,
                player_count: 2,
                max_players: 8,
            }
        );

        let join = presence_from_snapshot(&net::NetSnapshot {
            mode: CoopMode::Join,
            connected: true,
            status: "Connected".into(),
            self_peer_id: 2,
            rtt_ms: Some(15),
            peers: vec![peer(0), peer(1)],
            world_sync: None,
        })
        .unwrap();
        assert_eq!(
            join,
            CoopPresence {
                mode: CoopPresenceMode::Join,
                connected: true,
                player_count: 3,
                max_players: 8,
            }
        );

        let loopback = presence_from_snapshot(&net::NetSnapshot {
            mode: CoopMode::Loopback,
            connected: true,
            status: "Loopback".into(),
            self_peer_id: 0,
            rtt_ms: Some(1),
            peers: vec![peer(1)],
            world_sync: None,
        })
        .unwrap();
        assert_eq!(loopback.mode, CoopPresenceMode::Loopback);
        assert_eq!(loopback.player_count, 2);
    }
}
