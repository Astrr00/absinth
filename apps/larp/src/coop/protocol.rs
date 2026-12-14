//! Compact, versioned binary UDP wire protocol for Absinth Free-Roam Co-op.
//!
//! Pure standard-library serialization (zero external crates), strict bounds
//! checks, and finite-float sanitization so malformed or adversarial remote
//! packets can never feed `NaN`/`Inf` into game natives.

pub const MAGIC: [u8; 4] = *b"ABCP";
pub const PROTOCOL_VERSION: u16 = 1;
pub const MAX_PLAYERS: u8 = 8;
pub const DEFAULT_PORT: u16 = 27060;
pub const MAX_NAME_BYTES: usize = 24;
pub const MAX_PACKET_BYTES: usize = 512;

/// Player state bitflags inside [`PlayerStatePacket::flags`].
pub const FLAG_IN_VEHICLE: u16 = 1 << 0;
pub const FLAG_RUNNING: u16 = 1 << 1;
pub const FLAG_SPRINTING: u16 = 1 << 2;
pub const FLAG_SWIMMING: u16 = 1 << 3;
pub const FLAG_DEAD: u16 = 1 << 4;

/// Vehicle seat index constants inside [`PlayerStatePacket::seat_index`].
pub const SEAT_ON_FOOT: i8 = -2;
pub const SEAT_DRIVER: i8 = -1;
pub const MAX_PASSENGER_SEAT: i8 = 6;

/// Weapon / aiming status bitflags inside [`PlayerStatePacket::aim_flags`].
pub const AIM_FLAG_AIMING: u8 = 1 << 0;
pub const AIM_FLAG_SHOOTING: u8 = 1 << 1;
pub const AIM_FLAG_RELOADING: u8 = 1 << 2;
const AIM_FLAG_MASK: u8 = AIM_FLAG_AIMING | AIM_FLAG_SHOOTING | AIM_FLAG_RELOADING;

const TAG_HELLO: u8 = 1;
const TAG_WELCOME: u8 = 2;
const TAG_PEER_JOINED: u8 = 3;
const TAG_PEER_LEFT: u8 = 4;
const TAG_PLAYER_STATE: u8 = 5;
const TAG_WORLD_SYNC: u8 = 6;
const TAG_PING: u8 = 7;
const TAG_PONG: u8 = 8;
const TAG_DISCONNECT: u8 = 9;
/// Stage-2 synced map waypoint packet (uses tag 10 so ABCP v1 `TAG_DISCONNECT = 9` stays intact).
const TAG_WAYPOINT: u8 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NameBuf {
    pub len: u8,
    pub bytes: [u8; MAX_NAME_BYTES],
}

impl NameBuf {
    pub fn from_str_clean(raw: &str) -> Self {
        let trimmed = raw.trim();
        let src = if trimmed.is_empty() { "Player" } else { trimmed };
        let mut bytes = [0u8; MAX_NAME_BYTES];
        let mut len = 0usize;
        for ch in src.chars() {
            if ch.is_control() {
                continue;
            }
            let ch_len = ch.len_utf8();
            if len + ch_len > MAX_NAME_BYTES {
                break;
            }
            ch.encode_utf8(&mut bytes[len..len + ch_len]);
            len += ch_len;
        }
        if len == 0 {
            let fallback = b"Player";
            bytes[..fallback.len()].copy_from_slice(fallback);
            len = fallback.len();
        }
        Self { len: len as u8, bytes }
    }

    pub fn as_str(&self) -> &str {
        let n = (self.len as usize).min(MAX_NAME_BYTES);
        std::str::from_utf8(&self.bytes[..n]).unwrap_or("Player")
    }
}

impl Default for NameBuf {
    fn default() -> Self {
        Self::from_str_clean("Player")
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerStatePacket {
    pub peer_id: u8,
    pub seq: u32,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub heading: f32,
    pub speed: f32,
    pub ped_model: u64,
    pub veh_model: u64,
    pub veh_pos: [f32; 3],
    pub veh_rot: [f32; 3],
    pub veh_heading: f32,
    pub flags: u16,
    /// World-space linear velocity (m/s) of the active entity (vehicle if driving, else ped).
    /// Encoded at the tail of `TAG_PLAYER_STATE` for full backwards compatibility with v1 peers.
    pub vel: [f32; 3],
    /// Stage-2 trailing vehicle seat index (`-2` = on foot, `-1` = driver, `0..=6` = passenger).
    pub seat_index: i8,
    /// Stage-2 trailing active weapon JOAAT hash (`0` = unarmed / holstered).
    pub weapon_hash: u32,
    /// Stage-2 trailing combat bitflags (`AIM_FLAG_*`).
    pub aim_flags: u8,
}

impl Default for PlayerStatePacket {
    fn default() -> Self {
        Self {
            peer_id: 0,
            seq: 0,
            pos: [0.0; 3],
            rot: [0.0; 3],
            heading: 0.0,
            speed: 0.0,
            ped_model: 0,
            veh_model: 0,
            veh_pos: [0.0; 3],
            veh_rot: [0.0; 3],
            veh_heading: 0.0,
            flags: 0,
            vel: [0.0; 3],
            seat_index: SEAT_ON_FOOT,
            weapon_hash: 0,
            aim_flags: 0,
        }
    }
}

impl PlayerStatePacket {
    pub fn in_vehicle(&self) -> bool {
        (self.flags & FLAG_IN_VEHICLE) != 0 && self.veh_model != 0
    }

    pub fn is_passenger(&self) -> bool {
        self.in_vehicle() && self.seat_index >= 0
    }

    pub fn sanitized(mut self) -> Self {
        self.pos = sanitize_vec3(self.pos);
        self.rot = sanitize_vec3(self.rot);
        self.heading = sanitize_f32(self.heading);
        self.speed = sanitize_f32(self.speed).clamp(0.0, 250.0);
        self.veh_pos = sanitize_vec3(self.veh_pos);
        self.veh_rot = sanitize_vec3(self.veh_rot);
        self.veh_heading = sanitize_f32(self.veh_heading);
        self.vel = [
            sanitize_f32(self.vel[0]).clamp(-250.0, 250.0),
            sanitize_f32(self.vel[1]).clamp(-250.0, 250.0),
            sanitize_f32(self.vel[2]).clamp(-250.0, 250.0),
        ];
        self.seat_index = if self.in_vehicle() {
            self.seat_index.clamp(SEAT_DRIVER, MAX_PASSENGER_SEAT)
        } else {
            SEAT_ON_FOOT
        };
        self.aim_flags &= AIM_FLAG_MASK;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorldSyncPacket {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub prev_weather: u32,
    pub next_weather: u32,
}

impl WorldSyncPacket {
    pub fn sanitized(self) -> Self {
        Self {
            hour: self.hour % 24,
            minute: self.minute % 60,
            second: self.second % 60,
            prev_weather: self.prev_weather,
            next_weather: self.next_weather,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Packet {
    Hello {
        proto: u16,
        name: NameBuf,
    },
    Welcome {
        peer_id: u8,
        max_players: u8,
        host_name: NameBuf,
    },
    PeerJoined {
        peer_id: u8,
        name: NameBuf,
    },
    PeerLeft {
        peer_id: u8,
    },
    PlayerState(PlayerStatePacket),
    WorldSync(WorldSyncPacket),
    Ping {
        token: u32,
    },
    Pong {
        token: u32,
    },
    Disconnect {
        peer_id: u8,
    },
    Waypoint {
        peer_id: u8,
        active: bool,
        pos: [f32; 3],
    },
}

#[inline]
fn sanitize_f32(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

#[inline]
fn sanitize_vec3(v: [f32; 3]) -> [f32; 3] {
    [sanitize_f32(v[0]), sanitize_f32(v[1]), sanitize_f32(v[2])]
}

struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    fn new(tag: u8) -> Self {
        let mut buf = Vec::with_capacity(128);
        buf.extend_from_slice(&MAGIC);
        buf.extend_from_slice(&PROTOCOL_VERSION.to_le_bytes());
        buf.push(tag);
        Self { buf }
    }

    fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    fn i8(&mut self, v: i8) {
        self.buf.push(v as u8);
    }

    fn u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn f32(&mut self, v: f32) {
        self.buf.extend_from_slice(&sanitize_f32(v).to_le_bytes());
    }

    fn vec3(&mut self, v: [f32; 3]) {
        self.f32(v[0]);
        self.f32(v[1]);
        self.f32(v[2]);
    }

    fn name(&mut self, n: NameBuf) {
        let len = (n.len as usize).min(MAX_NAME_BYTES);
        self.u8(len as u8);
        self.buf.extend_from_slice(&n.bytes[..len]);
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let slice = self.bytes.get(self.pos..end)?;
        self.pos = end;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn i8(&mut self) -> Option<i8> {
        Some(self.u8()? as i8)
    }

    fn u16(&mut self) -> Option<u16> {
        let b: [u8; 2] = self.take(2)?.try_into().ok()?;
        Some(u16::from_le_bytes(b))
    }

    fn u32(&mut self) -> Option<u32> {
        let b: [u8; 4] = self.take(4)?.try_into().ok()?;
        Some(u32::from_le_bytes(b))
    }

    fn u64(&mut self) -> Option<u64> {
        let b: [u8; 8] = self.take(8)?.try_into().ok()?;
        Some(u64::from_le_bytes(b))
    }

    fn f32(&mut self) -> Option<f32> {
        let b: [u8; 4] = self.take(4)?.try_into().ok()?;
        Some(sanitize_f32(f32::from_le_bytes(b)))
    }

    fn vec3(&mut self) -> Option<[f32; 3]> {
        Some([self.f32()?, self.f32()?, self.f32()?])
    }

    fn name(&mut self) -> Option<NameBuf> {
        let len = self.u8()? as usize;
        if len > MAX_NAME_BYTES {
            return None;
        }
        let raw = self.take(len)?;
        let s = std::str::from_utf8(raw).ok()?;
        Some(NameBuf::from_str_clean(s))
    }
}

pub fn encode(packet: &Packet) -> Vec<u8> {
    match *packet {
        Packet::Hello { proto, name } => {
            let mut w = Writer::new(TAG_HELLO);
            w.u16(proto);
            w.name(name);
            w.buf
        }
        Packet::Welcome { peer_id, max_players, host_name } => {
            let mut w = Writer::new(TAG_WELCOME);
            w.u8(peer_id);
            w.u8(max_players);
            w.name(host_name);
            w.buf
        }
        Packet::PeerJoined { peer_id, name } => {
            let mut w = Writer::new(TAG_PEER_JOINED);
            w.u8(peer_id);
            w.name(name);
            w.buf
        }
        Packet::PeerLeft { peer_id } => {
            let mut w = Writer::new(TAG_PEER_LEFT);
            w.u8(peer_id);
            w.buf
        }
        Packet::PlayerState(st) => {
            let st = st.sanitized();
            let mut w = Writer::new(TAG_PLAYER_STATE);
            w.u8(st.peer_id);
            w.u32(st.seq);
            w.vec3(st.pos);
            w.vec3(st.rot);
            w.f32(st.heading);
            w.f32(st.speed);
            w.u64(st.ped_model);
            w.u64(st.veh_model);
            w.vec3(st.veh_pos);
            w.vec3(st.veh_rot);
            w.f32(st.veh_heading);
            w.u16(st.flags);
            w.vec3(st.vel);
            w.i8(st.seat_index);
            w.u32(st.weapon_hash);
            w.u8(st.aim_flags);
            w.buf
        }
        Packet::WorldSync(ws) => {
            let ws = ws.sanitized();
            let mut w = Writer::new(TAG_WORLD_SYNC);
            w.u8(ws.hour);
            w.u8(ws.minute);
            w.u8(ws.second);
            w.u32(ws.prev_weather);
            w.u32(ws.next_weather);
            w.buf
        }
        Packet::Ping { token } => {
            let mut w = Writer::new(TAG_PING);
            w.u32(token);
            w.buf
        }
        Packet::Pong { token } => {
            let mut w = Writer::new(TAG_PONG);
            w.u32(token);
            w.buf
        }
        Packet::Disconnect { peer_id } => {
            let mut w = Writer::new(TAG_DISCONNECT);
            w.u8(peer_id);
            w.buf
        }
        Packet::Waypoint { peer_id, active, pos } => {
            let mut w = Writer::new(TAG_WAYPOINT);
            w.u8(peer_id);
            w.u8(u8::from(active));
            w.vec3(if active { sanitize_vec3(pos) } else { [0.0; 3] });
            w.buf
        }
    }
}

pub fn decode(bytes: &[u8]) -> Option<Packet> {
    if bytes.len() < 7 || bytes.len() > MAX_PACKET_BYTES {
        return None;
    }
    let mut r = Reader::new(bytes);
    if r.take(4)? != MAGIC {
        return None;
    }
    let ver = r.u16()?;
    if ver != PROTOCOL_VERSION {
        return None;
    }
    let tag = r.u8()?;
    let pkt = match tag {
        TAG_HELLO => Packet::Hello { proto: r.u16()?, name: r.name()? },
        TAG_WELCOME => Packet::Welcome {
            peer_id: r.u8()?,
            max_players: r.u8()?,
            host_name: r.name()?,
        },
        TAG_PEER_JOINED => Packet::PeerJoined { peer_id: r.u8()?, name: r.name()? },
        TAG_PEER_LEFT => Packet::PeerLeft { peer_id: r.u8()? },
        TAG_PLAYER_STATE => {
            let peer_id = r.u8()?;
            let seq = r.u32()?;
            let pos = r.vec3()?;
            let rot = r.vec3()?;
            let heading = r.f32()?;
            let speed = r.f32()?;
            let ped_model = r.u64()?;
            let veh_model = r.u64()?;
            let veh_pos = r.vec3()?;
            let veh_rot = r.vec3()?;
            let veh_heading = r.f32()?;
            let flags = r.u16()?;
            let vel = if r.remaining() >= 12 { r.vec3()? } else { [0.0; 3] };
            let in_veh = (flags & FLAG_IN_VEHICLE) != 0 && veh_model != 0;
            let (seat_index, weapon_hash, aim_flags) = if r.remaining() >= 6 {
                (r.i8()?, r.u32()?, r.u8()?)
            } else {
                (if in_veh { SEAT_DRIVER } else { SEAT_ON_FOOT }, 0, 0)
            };
            Packet::PlayerState(
                PlayerStatePacket {
                    peer_id,
                    seq,
                    pos,
                    rot,
                    heading,
                    speed,
                    ped_model,
                    veh_model,
                    veh_pos,
                    veh_rot,
                    veh_heading,
                    flags,
                    vel,
                    seat_index,
                    weapon_hash,
                    aim_flags,
                }
                .sanitized(),
            )
        }
        TAG_WORLD_SYNC => Packet::WorldSync(
            WorldSyncPacket {
                hour: r.u8()?,
                minute: r.u8()?,
                second: r.u8()?,
                prev_weather: r.u32()?,
                next_weather: r.u32()?,
            }
            .sanitized(),
        ),
        TAG_PING => Packet::Ping { token: r.u32()? },
        TAG_PONG => Packet::Pong { token: r.u32()? },
        TAG_DISCONNECT => Packet::Disconnect { peer_id: r.u8()? },
        TAG_WAYPOINT => {
            let peer_id = r.u8()?;
            let active = r.u8()? != 0;
            let raw_pos = r.vec3()?;
            Packet::Waypoint {
                peer_id,
                active,
                pos: if active { sanitize_vec3(raw_pos) } else { [0.0; 3] },
            }
        }
        _ => return None,
    };
    Some(pkt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_packet_variant_round_trips() {
        let samples = [
            Packet::Hello { proto: PROTOCOL_VERSION, name: NameBuf::from_str_clean("Conner") },
            Packet::Welcome {
                peer_id: 2,
                max_players: MAX_PLAYERS,
                host_name: NameBuf::from_str_clean("HostPlayer"),
            },
            Packet::PeerJoined { peer_id: 3, name: NameBuf::from_str_clean("Lucia") },
            Packet::PeerLeft { peer_id: 3 },
            Packet::PlayerState(PlayerStatePacket {
                peer_id: 1,
                seq: 42,
                pos: [120.5, -340.25, 14.0],
                rot: [0.1, -0.2, 87.5],
                heading: 87.5,
                speed: 24.75,
                ped_model: 0x6B13_B6B4_3F95_9856,
                veh_model: 0x1234_5678_9ABC_DEF0,
                veh_pos: [120.5, -340.25, 13.8],
                veh_rot: [0.0, 0.0, 87.5],
                veh_heading: 87.5,
                flags: FLAG_IN_VEHICLE | FLAG_RUNNING,
                vel: [12.5, -4.25, 0.5],
                seat_index: 1,
                weapon_hash: 0x1B06_D571,
                aim_flags: AIM_FLAG_AIMING | AIM_FLAG_SHOOTING,
            }),
            Packet::WorldSync(WorldSyncPacket {
                hour: 18,
                minute: 45,
                second: 12,
                prev_weather: 0xAABB_CCDD,
                next_weather: 0x1122_3344,
            }),
            Packet::Ping { token: 0xDEAD_BEEF },
            Packet::Pong { token: 0xDEAD_BEEF },
            Packet::Disconnect { peer_id: 4 },
            Packet::Waypoint { peer_id: 2, active: true, pos: [412.5, -918.25, 22.0] },
            Packet::Waypoint { peer_id: 2, active: false, pos: [0.0, 0.0, 0.0] },
        ];
        for pkt in samples {
            let encoded = encode(&pkt);
            assert!(encoded.len() <= MAX_PACKET_BYTES);
            assert_eq!(decode(&encoded), Some(pkt));
        }
    }

    #[test]
    fn corrupt_and_nonfinite_packets_are_rejected_or_sanitized() {
        assert_eq!(decode(b""), None);
        assert_eq!(decode(b"NOPE\x01\x00\x07\x00\x00\x00\x00"), None);
        let mut bad_ver = encode(&Packet::Ping { token: 1 });
        bad_ver[4] = 99;
        assert_eq!(decode(&bad_ver), None);
        let mut truncated = encode(&Packet::PlayerState(PlayerStatePacket::default()));
        truncated.truncate(12);
        assert_eq!(decode(&truncated), None);

        let dirty = PlayerStatePacket {
            pos: [f32::NAN, f32::INFINITY, -10.0],
            heading: f32::NEG_INFINITY,
            speed: 9999.0,
            vel: [f32::NAN, 999.0, -999.0],
            seat_index: 42,
            weapon_hash: 0xABCD_1234,
            aim_flags: 0xFF,
            ..PlayerStatePacket::default()
        };
        let Packet::PlayerState(clean) = decode(&encode(&Packet::PlayerState(dirty))).unwrap() else {
            panic!("expected PlayerState");
        };
        assert_eq!(clean.pos, [0.0, 0.0, -10.0]);
        assert_eq!(clean.heading, 0.0);
        assert_eq!(clean.speed, 250.0);
        assert_eq!(clean.vel, [0.0, 250.0, -250.0]);
        assert_eq!(clean.seat_index, SEAT_ON_FOOT);
        assert_eq!(clean.weapon_hash, 0xABCD_1234);
        assert_eq!(clean.aim_flags, AIM_FLAG_AIMING | AIM_FLAG_SHOOTING | AIM_FLAG_RELOADING);

        let dirty_wp = Packet::Waypoint {
            peer_id: 3,
            active: true,
            pos: [f32::NAN, f32::INFINITY, -42.5],
        };
        assert_eq!(
            decode(&encode(&dirty_wp)),
            Some(Packet::Waypoint { peer_id: 3, active: true, pos: [0.0, 0.0, -42.5] })
        );
        let cleared_wp = Packet::Waypoint {
            peer_id: 3,
            active: false,
            pos: [100.0, 200.0, 300.0],
        };
        assert_eq!(
            decode(&encode(&cleared_wp)),
            Some(Packet::Waypoint { peer_id: 3, active: false, pos: [0.0, 0.0, 0.0] })
        );
    }

    #[test]
    fn legacy_v1_player_state_without_velocity_or_stage2_decodes_cleanly_and_ping_wire_format_is_stable() {
        let on_foot = PlayerStatePacket {
            peer_id: 2,
            seq: 9,
            pos: [1.0, 2.0, 3.0],
            vel: [5.0, 6.0, 7.0],
            weapon_hash: 0x9999,
            aim_flags: AIM_FLAG_AIMING,
            ..Default::default()
        };
        let full_wire = encode(&Packet::PlayerState(on_foot));

        // 1. Strip Stage-2 trailing 6 bytes to simulate a Stage-1 v0.4.2 sender (with velocity).
        let stage1_with_vel = &full_wire[..full_wire.len() - 6];
        let Packet::PlayerState(dec_s1) =
            decode(stage1_with_vel).expect("Stage-1 PlayerState with vel must decode")
        else {
            panic!("expected PlayerState");
        };
        assert_eq!(dec_s1.peer_id, 2);
        assert_eq!(dec_s1.vel, [5.0, 6.0, 7.0]);
        assert_eq!(dec_s1.seat_index, SEAT_ON_FOOT);
        assert_eq!(dec_s1.weapon_hash, 0);
        assert_eq!(dec_s1.aim_flags, 0);

        // 2. Strip both velocity (12B) + Stage-2 (6B) to simulate a legacy v0.4.1 sender.
        let legacy_no_vel = &full_wire[..full_wire.len() - 18];
        let Packet::PlayerState(dec_legacy) =
            decode(legacy_no_vel).expect("legacy PlayerState without vel must decode")
        else {
            panic!("expected PlayerState");
        };
        assert_eq!(dec_legacy.peer_id, 2);
        assert_eq!(dec_legacy.pos, [1.0, 2.0, 3.0]);
        assert_eq!(dec_legacy.vel, [0.0, 0.0, 0.0]);
        assert_eq!(dec_legacy.seat_index, SEAT_ON_FOOT);
        assert_eq!(dec_legacy.weapon_hash, 0);
        assert_eq!(dec_legacy.aim_flags, 0);

        // 3. Legacy in-vehicle payload defaults seat_index to driver (-1).
        let in_veh = PlayerStatePacket {
            peer_id: 4,
            veh_model: 0xDEAD_BEEF,
            flags: FLAG_IN_VEHICLE,
            seat_index: 2,
            ..Default::default()
        };
        let in_veh_wire = encode(&Packet::PlayerState(in_veh));
        let Packet::PlayerState(dec_veh_legacy) =
            decode(&in_veh_wire[..in_veh_wire.len() - 6]).expect("legacy in-veh must decode")
        else {
            panic!("expected PlayerState");
        };
        assert_eq!(dec_veh_legacy.seat_index, SEAT_DRIVER);
        assert_eq!(dec_veh_legacy.weapon_hash, 0);
        assert_eq!(dec_veh_legacy.aim_flags, 0);

        // Verify Ping/Pong/Disconnect wire contract used by Launcher and v1 peers.
        let ping = encode(&Packet::Ping { token: 0x0102_0304 });
        assert_eq!(ping, [b'A', b'B', b'C', b'P', 1, 0, 7, 4, 3, 2, 1]);
        let pong = encode(&Packet::Pong { token: 0x0102_0304 });
        assert_eq!(pong, [b'A', b'B', b'C', b'P', 1, 0, 8, 4, 3, 2, 1]);
        let disc = encode(&Packet::Disconnect { peer_id: 3 });
        assert_eq!(disc, [b'A', b'B', b'C', b'P', 1, 0, 9, 3]);
    }

    #[test]
    fn name_sanitization_strips_controls_and_clamps_utf8_boundaries() {
        assert_eq!(NameBuf::from_str_clean("  \n\t ").as_str(), "Player");
        assert_eq!(NameBuf::from_str_clean("Al\x07ex\n").as_str(), "Alex");
        let long = "Ä".repeat(20); // 40 bytes UTF-8
        let buf = NameBuf::from_str_clean(&long);
        assert!(buf.as_str().len() <= MAX_NAME_BYTES);
        assert_eq!(buf.as_str(), "Ä".repeat(12));
    }
}
