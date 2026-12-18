//! Compact binary client-server LAN protocol definitions (full transport in M3).

pub const PROTOCOL_VERSION: u16 = 1;
pub const DEFAULT_GAME_PORT: u16 = 41310;
pub const DEFAULT_DISCOVERY_PORT: u16 = 41311;
pub const MAX_PLAYERS: usize = 4;

#[derive(Clone, Copy, Debug, Default)]
pub struct MoveInput {
    pub move_x: f32,
    pub move_y: f32,
    pub facing_yaw: f32,
    pub seq: u32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PlayerSnapshot {
    pub id: u8,
    pub pos: [f32; 3],
    pub yaw: f32,
}
