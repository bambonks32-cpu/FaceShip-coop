//! The other player, solid, in this player's world: Luigi in Mario's game and Mario in Luigi's.
//!
//! Each game has its own copy of the galaxy, so the other player is a stand-in: an actor of the
//! game's own base class (`LiveActor`) with the other player's model from the game's files,
//! placed every frame where the other game says its player is, the way gravity pulls them, and
//! playing the animation that fits what they do (`sb4_coop::PlayerState::anim`).
//!
//! It is made like any of the game's actors (its constructor, a model, a hit sensor of an
//! enemy's kind, joined to the scene's lists), with a copy of its class's table of virtual
//! functions in which three entries are native code here:
//!
//! - `attackSensor`: touching this player pushes them away, as walking into anyone does.
//! - `receiveMsgPlayerAttack`: this player's spin, a stomp on the head or a ground pound on
//!   the stand-in is sent to the other game ([`sb4_coop::Msg::Hit`]), which plays the reaction
//!   on its real player ([`hit`]): knocked away, frozen for a moment, flattened.
//! - `calcAndSetBaseMtx`: the model faces where the other player faces, upright for the other
//!   player's gravity, which the game's own angles cannot say on a round planet.
//!
//! The actor is made once the scene has settled and forgotten when the scene ends (its memory
//! goes with the scene). The native functions get guest addresses of their own, in the part of
//! memory below the game's code where no code is, through [`natives`].

use sb4_coop::Player;
use sb4_coop::link::PlayerState;
use sb4_coop::msg::{HitKind, Msg};
use sb4_runtime::{Cpu, GuestFn, Mem};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

unsafe extern "Rust" {
    /// `operator new(size)`.
    safe fn fn_80501850(c: &mut Cpu);
    /// `LiveActor::LiveActor(this, name)`.
    safe fn fn_80237320(c: &mut Cpu);
    /// `LiveActor::initModelManagerWithAnm(this, model, anim, other, bool)`.
    safe fn fn_80237b50(c: &mut Cpu);
    /// `LiveActor::initHitSensor(this, count)`.
    safe fn fn_80237c60(c: &mut Cpu);
    /// `MR::addHitSensorEnemy(actor, name, count, radius in f1, &offset)`.
    safe fn fn_800148c0(c: &mut Cpu);
    /// `MR::connectToSceneNpc(actor)`, `MR::invalidateClipping(actor)`.
    safe fn fn_8004ad40(c: &mut Cpu);
    safe fn fn_80031a10(c: &mut Cpu);
    /// `MR::startBck(actor, name, 0)`, `MR::isExistBck(actor, name)`.
    safe fn fn_800086c0(c: &mut Cpu);
    safe fn fn_8000ad40(c: &mut Cpu);
    /// `MR::setBaseTRMtx(actor, Mtx)`.
    safe fn fn_80031b00(c: &mut Cpu);
    /// `MR::getSensorWithIndex(actor, index)`, `MR::getPlayerBodySensor()`.
    safe fn fn_80015460(c: &mut Cpu);
    safe fn fn_800518e0(c: &mut Cpu);
    /// `MR::isSensorPlayer(sensor)`, `MR::sendMsgPush(receiver, sender)`.
    safe fn fn_800158d0(c: &mut Cpu);
    safe fn fn_80015e30(c: &mut Cpu);
    /// `MR::isMsgPlayerSpinAttack(msg)`, `MR::isMsgPlayerTrample(msg)`, `MR::isMsgPlayerHipDrop(msg)`.
    safe fn fn_80016b00(c: &mut Cpu);
    safe fn fn_80016b30(c: &mut Cpu);
    safe fn fn_80016b40(c: &mut Cpu);
    /// The reactions played on this game's own player, `(player's sensor, the stand-in's)`:
    /// `MR::sendMsgEnemyAttackFlipVeryWeak`, `MR::sendMsgEnemyAttackFreeze`,
    /// `MR::sendMsgEnemyAttackFlipWeak`.
    safe fn fn_80015fb0(c: &mut Cpu);
    safe fn fn_800161a0(c: &mut Cpu);
    safe fn fn_80015fc0(c: &mut Cpu);
    /// `MR::getPlayerPos()`.
    safe fn fn_8004f0f0(c: &mut Cpu);
}

/// `LiveActor`'s functions as its table of virtual functions holds them, to find their places
/// in it: `appear`, `calcAndSetBaseMtx`, `attackSensor`, `receiveMsgPush`.
const APPEAR: u32 = 0x8023_7420;
const CALC_AND_SET_BASE_MTX: u32 = 0x8023_78c0;
const ATTACK_SENSOR: u32 = 0x8023_8190;
const RECEIVE_MSG_PUSH: u32 = 0x8004_e980;
/// From `appear` to the others, in entries, by the class's declaration (`LiveActor.h`): the
/// table is looked through for `appear` and checked by the others, rather than trusted.
const FROM_APPEAR_TO_BASE_MTX: u32 = 10;
const FROM_APPEAR_TO_ATTACK: u32 = 12;
const FROM_APPEAR_TO_PUSH: u32 = 13;
const FROM_APPEAR_TO_PLAYER_ATTACK: u32 = 14;

/// A `LiveActor`'s size, and where its position is.
const LIVE_ACTOR_SIZE: u32 = 0x90;
const TRANSLATION: u32 = 0x14;

/// Where the native functions sit in the guest's address space: below the game's code, where
/// the function table has nothing.
const NATIVE_BASE: u32 = 0x8000_3f00;

/// The native functions and their guest addresses, to be installed with the game's own.
pub fn natives() -> [(u32, GuestFn); 3] {
    [(NATIVE_BASE, native_attack_sensor), (NATIVE_BASE + 4, native_receive_player_attack), (NATIVE_BASE + 8, native_base_mtx)]
}

/// The stand-in as it is now.
struct Partner {
    /// The game's files, for the models there are.
    object_data: PathBuf,
    /// The actor, while there is one in this scene, and the animation it plays.
    actor: u32,
    anim: String,
    /// Frames the scene has been settled; the actor is made after a few.
    settled: u32,
    /// Where it is and how it stands, for its base matrix.
    pos: [f32; 3],
    front: [f32; 3],
    up: [f32; 3],
    hidden: bool,
    /// The last hit sent, so one spin is not sent ten times.
    last_hit: Option<Instant>,
    /// It could not be made in this game (no model, or the table was not as expected): said
    /// once.
    failed: bool,
}

static PARTNER: Mutex<Option<Partner>> = Mutex::new(None);
static MODEL: OnceLock<Option<String>> = OnceLock::new();

/// Frames of a settled scene before the stand-in is made.
const SETTLE_FRAMES: u32 = 60;
/// The hit sensor's size, about a player's.
const BODY_RADIUS: f32 = 70.0;
const BODY_HEIGHT: f32 = 80.0;
/// How long after one hit is sent the next can be.
const HIT_GAP: Duration = Duration::from_millis(800);

/// The game's files: the stand-in's model is looked for in `files/ObjectData`.
pub fn configure(files: PathBuf) {
    *PARTNER.lock().unwrap_or_else(|e| e.into_inner()) = Some(Partner {
        object_data: files.join("ObjectData"),
        actor: 0,
        anim: String::new(),
        settled: 0,
        pos: [0.0; 3],
        front: [0.0, 0.0, 1.0],
        up: [0.0, 1.0, 0.0],
        hidden: true,
        last_hit: None,
        failed: false,
    });
}

/// The model the stand-in for `who` uses: `SB4_PARTNER_MODEL` if set, else the first of the
/// game's own archives for that player that is there.
fn model_for(object_data: &std::path::Path, who: Player) -> Option<String> {
    if let Ok(name) = std::env::var("SB4_PARTNER_MODEL") {
        return Some(name);
    }
    let names: &[&str] = match who {
        Player::Luigi => &["LuigiNPC", "Luigi", "GhostLuigi"],
        Player::Mario => &["MarioNPC", "Mario", "GhostMario"],
    };
    names.iter().find(|n| object_data.join(format!("{n}.arc")).is_file()).map(|n| n.to_string())
}

fn call(c: &mut Cpu, f: fn(&mut Cpu), args: &[u32]) -> u32 {
    for (i, a) in args.iter().enumerate() {
        c.r[3 + i] = *a;
    }
    f(c);
    c.r[3]
}

/// Room on the guest stack for a string or a vector, under the caller's frame.
fn scratch(c: &Cpu, offset: u32) -> u32 {
    c.r[1] + 64 + offset
}

fn text_at(c: &mut Cpu, at: u32, text: &str) -> u32 {
    c.mem.write_bytes(at, text.as_bytes());
    c.mem.w8(at + text.len() as u32, 0);
    at
}

/// A string that stays: the actor keeps a pointer to its name.
fn lasting_text(c: &mut Cpu, text: &str) -> u32 {
    let at = call(c, fn_80501850, &[(text.len() as u32 + 4) & !3]);
    if at != 0 {
        text_at(c, at, text);
    }
    at
}

/// The scene ended (the other player left, a scene change): the actor is gone with it.
pub fn gone() {
    if let Some(p) = PARTNER.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        p.actor = 0;
        p.settled = 0;
        p.anim.clear();
    }
}

/// Each frame: the other player's state while they are in this galaxy (`None` otherwise).
pub fn update(c: &mut Cpu, who: Player, partner: Option<&PlayerState>) {
    let mut guard = PARTNER.lock().unwrap_or_else(|e| e.into_inner());
    let Some(p) = guard.as_mut() else { return };
    let Some(state) = partner else {
        // Not in this galaxy: no stand-in. The actor stays in the scene, out of sight, until
        // the scene ends.
        if p.actor != 0 {
            p.hidden = true;
        }
        if !crate::warp::mario_is_there(c) {
            p.actor = 0;
            p.settled = 0;
        }
        return;
    };
    if !crate::warp::mario_is_there(c) {
        p.actor = 0;
        p.settled = 0;
        return;
    }
    p.settled = p.settled.saturating_add(1);
    if p.actor == 0 && !p.failed && p.settled >= SETTLE_FRAMES {
        let model = MODEL.get_or_init(|| model_for(&p.object_data, who)).clone();
        match model {
            Some(model) => match make(c, &model) {
                Ok(actor) => {
                    p.actor = actor;
                    eprintln!("[coop] {} is shown in this galaxy with the model {model}", who.name());
                }
                Err(why) => {
                    p.failed = true;
                    eprintln!("[coop] {} cannot be shown in this galaxy: {why}", who.name());
                }
            },
            None => {
                p.failed = true;
                eprintln!("[coop] no model for {} in {} (SB4_PARTNER_MODEL names one)", who.name(), p.object_data.display());
            }
        }
    }
    if p.actor == 0 {
        return;
    }
    p.hidden = state.has(sb4_coop::flag::DEAD);
    p.pos = state.pos;
    let len = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len(state.up) > 0.5 {
        p.up = state.up;
    }
    if len(state.front) > 0.5 {
        p.front = state.front;
    }
    for (i, v) in p.pos.iter().enumerate() {
        c.mem.wf32(p.actor + TRANSLATION + 4 * i as u32, *v);
    }
    if state.anim != p.anim {
        play(c, p.actor, &state.anim);
        p.anim = state.anim.clone();
    }
}

/// Plays the animation that fits `wanted`, or the nearest the model has.
fn play(c: &mut Cpu, actor: u32, wanted: &str) {
    let chain: &[&str] = match wanted {
        "Run" => &["Run", "Walk", "Wait"],
        "Walk" => &["Walk", "Wait"],
        "Jump" => &["Jump", "Fall", "Wait"],
        "Fall" => &["Fall", "Jump", "Wait"],
        "HipDrop" => &["HipDrop", "Fall", "Wait"],
        "Squat" => &["Squat", "Wait"],
        _ => &["Wait"],
    };
    for name in chain {
        let at = text_at(c, scratch(c, 0), name);
        if call(c, fn_8000ad40, &[actor, at]) & 0xFF != 0 {
            call(c, fn_800086c0, &[actor, at, 0]);
            return;
        }
    }
}

/// Makes the stand-in in the scene: a `LiveActor` with `model`, a hit sensor and the native
/// entries in its table.
fn make(c: &mut Cpu, model: &str) -> Result<u32, String> {
    let actor = call(c, fn_80501850, &[LIVE_ACTOR_SIZE]);
    if actor == 0 || !Mem::is_ram(actor, LIVE_ACTOR_SIZE) {
        return Err("no memory for it".into());
    }
    let name = lasting_text(c, "CoopPartner");
    call(c, fn_80237320, &[actor, name]);
    // A copy of the class's table, with the native entries.
    let table = c.mem.r32(actor);
    let slots = 40u32;
    if !Mem::is_ram(table, slots * 4) {
        return Err(format!("its table of functions is not in memory ({table:#010x})"));
    }
    let appear = (0..slots).find(|&i| c.mem.r32(table + 4 * i) == APPEAR).ok_or("its table has no appear()")?;
    let at = |i: u32| table + 4 * (appear + i);
    if c.mem.r32(at(FROM_APPEAR_TO_BASE_MTX)) != CALC_AND_SET_BASE_MTX || c.mem.r32(at(FROM_APPEAR_TO_ATTACK)) != ATTACK_SENSOR || c.mem.r32(at(FROM_APPEAR_TO_PUSH)) != RECEIVE_MSG_PUSH {
        return Err("its table of functions is not laid out as expected".into());
    }
    let copy = call(c, fn_80501850, &[slots * 4]);
    if copy == 0 {
        return Err("no memory for its table".into());
    }
    for i in 0..slots {
        c.mem.w32(copy + 4 * i, c.mem.r32(table + 4 * i));
    }
    let entry = |i: u32| copy + 4 * (appear + i);
    c.mem.w32(entry(FROM_APPEAR_TO_BASE_MTX), NATIVE_BASE + 8);
    c.mem.w32(entry(FROM_APPEAR_TO_ATTACK), NATIVE_BASE);
    c.mem.w32(entry(FROM_APPEAR_TO_PLAYER_ATTACK), NATIVE_BASE + 4);
    c.mem.w32(actor, copy);

    let model_name = lasting_text(c, model);
    call(c, fn_80237b50, &[actor, model_name, 0, 0, 0]);
    call(c, fn_80237c60, &[actor, 1]);
    let offset = scratch(c, 32);
    for (i, v) in [0.0, BODY_HEIGHT, 0.0].iter().enumerate() {
        c.mem.wf32(offset + 4 * i as u32, *v);
    }
    let body = text_at(c, scratch(c, 0), "Body");
    c.f[1] = sb4_runtime::Ps::s(BODY_RADIUS as f64);
    call(c, fn_800148c0, &[actor, body, 8, offset]);
    call(c, fn_8004ad40, &[actor]);
    call(c, fn_80031a10, &[actor]);
    let appear_fn = c.mem.r32(table + 4 * appear);
    let saved = c.save_registers();
    c.r[3] = actor;
    c.call_indirect(appear_fn);
    c.restore_registers(&saved);
    Ok(actor)
}

/// `attackSensor(this, mine, theirs)`: a player who touches the stand-in is pushed away.
fn native_attack_sensor(c: &mut Cpu) {
    let (mine, theirs) = (c.r[4], c.r[5]);
    let hidden = PARTNER.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_none_or(|p| p.hidden);
    if !hidden && call(c, fn_800158d0, &[theirs]) & 0xFF != 0 {
        call(c, fn_80015e30, &[theirs, mine]);
    }
}

/// `receiveMsgPlayerAttack(this, msg, sender, receiver)`: this player hit the stand-in; the
/// other game plays it on its player.
fn native_receive_player_attack(c: &mut Cpu) {
    let msg = c.r[4];
    let kind = if call(c, fn_80016b40, &[msg]) & 0xFF != 0 {
        Some(HitKind::GroundPound)
    } else if call(c, fn_80016b30, &[msg]) & 0xFF != 0 {
        Some(HitKind::Stomp)
    } else if call(c, fn_80016b00, &[msg]) & 0xFF != 0 {
        Some(HitKind::Spin)
    } else {
        None
    };
    let Some(kind) = kind else {
        c.r[3] = 0;
        return;
    };
    let send = {
        let mut guard = PARTNER.lock().unwrap_or_else(|e| e.into_inner());
        match guard.as_mut() {
            Some(p) if !p.hidden && p.last_hit.is_none_or(|t| t.elapsed() >= HIT_GAP) => {
                p.last_hit = Some(Instant::now());
                true
            }
            _ => false,
        }
    };
    if send {
        let pos = call(c, fn_8004f0f0, &[]);
        let from = if Mem::is_ram(pos, 12) { [c.mem.rf32(pos), c.mem.rf32(pos + 4), c.mem.rf32(pos + 8)] } else { [0.0; 3] };
        crate::coop::send(Msg::Hit { kind, from });
    }
    // Taken: the attacker bounces off a stomp as off an enemy's head.
    c.r[3] = 1;
}

/// `calcAndSetBaseMtx(this)`: the model upright for the other player's gravity, facing their
/// way, where they are.
fn native_base_mtx(c: &mut Cpu) {
    let actor = c.r[3];
    let pose = PARTNER.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|p| (p.pos, p.front, p.up, p.hidden));
    let Some((pos, front, up, hidden)) = pose else { return };
    // Out of sight while hidden: far below the world.
    let pos = if hidden { [pos[0], pos[1] - 100_000.0, pos[2]] } else { pos };
    let m = base_matrix(pos, front, up);
    let at = c.r[1] - 128;
    for (i, v) in m.iter().enumerate() {
        c.mem.wf32(at + 4 * i as u32, *v);
    }
    let saved = c.r[1];
    c.r[1] -= 192;
    call(c, fn_80031b00, &[actor, at]);
    c.r[1] = saved;
}

/// A 3×4 matrix, rows first, whose columns are the side, up and front directions and the
/// position: `front` is made square to `up` first.
pub fn base_matrix(pos: [f32; 3], front: [f32; 3], up: [f32; 3]) -> [f32; 12] {
    let norm = |v: [f32; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if l > 1e-6 { [v[0] / l, v[1] / l, v[2] / l] } else { v }
    };
    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let up = norm(up);
    let side = norm(cross(up, front));
    let front = cross(side, up);
    [side[0], up[0], front[0], pos[0], side[1], up[1], front[1], pos[1], side[2], up[2], front[2], pos[2]]
}

/// The other player hit this one: the game's own reaction on its own player.
pub fn hit(c: &mut Cpu, kind: HitKind, _from: [f32; 3]) {
    let actor = PARTNER.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, |p| p.actor);
    if actor == 0 || !crate::warp::mario_is_there(c) {
        return;
    }
    let player = call(c, fn_800518e0, &[]);
    let mine = call(c, fn_80015460, &[actor, 0]);
    if player == 0 || mine == 0 {
        return;
    }
    let react: fn(&mut Cpu) = match kind {
        HitKind::Spin => fn_80015fb0,
        HitKind::Stomp => fn_800161a0,
        HitKind::GroundPound => fn_80015fc0,
        HitKind::Bump => fn_80015e30,
    };
    call(c, react, &[player, mine]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_base_matrix_stands_on_the_gravity_given() {
        // Upside down (gravity pulling up), facing +x.
        let m = base_matrix([1.0, 2.0, 3.0], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0]);
        let col = |j: usize| [m[j], m[4 + j], m[8 + j]];
        assert_eq!(col(1), [0.0, -1.0, 0.0]);
        assert_eq!(col(2), [1.0, 0.0, 0.0]);
        assert_eq!(col(3), [1.0, 2.0, 3.0]);
        // The three directions are square to each other and of length 1.
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        assert!(dot(col(0), col(1)).abs() < 1e-6 && dot(col(0), col(2)).abs() < 1e-6);
        assert!((dot(col(0), col(0)) - 1.0).abs() < 1e-6);
    }
}
