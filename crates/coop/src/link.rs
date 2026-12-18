//! The block of memory the two games share: a file that both map.
//!
//! Every field is an atomic, so either game can read or write it at any time. A field is
//! written by one game only (the comments say which); a group of fields that has to be read
//! whole (a player's place, the second player's controls) is kept by a counter that is odd
//! while it is being written ([`Seq`]), and read again until it was even and unchanged.
//!
//! Mario's game makes the file and starts Luigi's game with its path; when Mario's game ends,
//! Luigi's sees its heartbeat stop and ends too.

use crate::msg::{Msg, Queue};
use crate::{Player, Rect};
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The first word of the block, so that a file of something else is never taken for one.
pub const MAGIC: u32 = u32::from_be_bytes(*b"SB4C");
/// Changed whenever the block's layout changes: a game of another build does not join.
pub const VERSION: u32 = 1;
/// A game whose heartbeat is older than this has stopped.
pub const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(5);

/// What a game is doing, as bits of [`PlayerBlock::flags`].
pub mod flag {
    /// The game is running and has a player in a scene.
    pub const IN_GAME: u32 = 1 << 0;
    /// On the Starship (the hub).
    pub const ON_SHIP: u32 = 1 << 1;
    /// In a galaxy.
    pub const IN_STAGE: u32 = 1 << 2;
    /// One of the game's own cutscenes runs (a "demo": an intro, a star's appearance, a boss).
    pub const CUTSCENE: u32 = 1 << 3;
    /// The game's pause menu is open.
    pub const PAUSED: u32 = 1 << 4;
    /// The player has lost a life and the scene is ending.
    pub const DEAD: u32 = 1 << 5;
    /// A scene is loading: the picture is black or a wipe.
    pub const LOADING: u32 = 1 << 6;
    /// The game's window has the keyboard's focus.
    pub const FOCUSED: u32 = 1 << 7;
    /// The galaxy's scenario select (the choice of star) is open.
    pub const SELECTING: u32 = 1 << 8;
    /// On the world map.
    pub const WORLD_MAP: u32 = 1 << 9;
    /// On the title screen or the file select: no file is being played yet.
    pub const TITLE: u32 = 1 << 10;
}

/// A counter for a group of fields written together: odd while they are being written.
#[repr(C)]
#[derive(Default)]
pub struct Seq(AtomicU32);

impl Seq {
    /// Writes the group: `write` stores the fields (relaxed is enough; the counter orders them).
    pub fn write(&self, write: impl FnOnce()) {
        let n = self.0.load(Ordering::Relaxed);
        self.0.store(n.wrapping_add(1), Ordering::Relaxed);
        std::sync::atomic::fence(Ordering::Release);
        write();
        self.0.store(n.wrapping_add(2), Ordering::Release);
    }

    /// Reads the group whole: `read` is called until no write came between.
    pub fn read<T>(&self, mut read: impl FnMut() -> T) -> T {
        loop {
            let before = self.0.load(Ordering::Acquire);
            if before % 2 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let value = read();
            std::sync::atomic::fence(Ordering::Acquire);
            if self.0.load(Ordering::Relaxed) == before {
                return value;
            }
        }
    }
}

fn store_f32s(to: &[AtomicU32], from: &[f32]) {
    for (a, v) in to.iter().zip(from) {
        a.store(v.to_bits(), Ordering::Relaxed);
    }
}

fn load_f32s<const N: usize>(from: &[AtomicU32; N]) -> [f32; N] {
    std::array::from_fn(|i| f32::from_bits(from[i].load(Ordering::Relaxed)))
}

fn store_text(to: &[AtomicU32], text: &str) {
    let mut bytes = [0u8; 64];
    let n = text.len().min(to.len() * 4 - 1).min(64);
    bytes[..n].copy_from_slice(&text.as_bytes()[..n]);
    for (i, a) in to.iter().enumerate() {
        a.store(u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()), Ordering::Relaxed);
    }
}

fn load_text(from: &[AtomicU32]) -> String {
    let bytes: Vec<u8> = from.iter().flat_map(|a| a.load(Ordering::Relaxed).to_le_bytes()).collect();
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// A player's state as the other game sees it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerState {
    pub flags: u32,
    /// The galaxy (its `StageData` folder) and scenario, while in one.
    pub stage: String,
    pub scenario: u32,
    /// Where the player is, which way they face and which way is up for them, in the
    /// galaxy's own coordinates.
    pub pos: [f32; 3],
    pub front: [f32; 3],
    pub up: [f32; 3],
    pub velocity: [f32; 3],
    /// The animation the player's model plays (the game's own name for it), how far into it,
    /// and the power-up form (see the game's `MarioConst` forms; 0 is plain).
    pub anim: String,
    pub anim_frame: f32,
    pub form: u32,
    /// What the HUD shows.
    pub lives: u32,
    pub coins: u32,
    pub star_bits: u32,
    pub stars: u32,
}

impl PlayerState {
    pub fn has(&self, f: u32) -> bool {
        self.flags & f != 0
    }

    /// Both players are in the same galaxy and scenario (so they may see each other).
    pub fn same_place(&self, other: &PlayerState) -> bool {
        self.has(crate::flag::IN_STAGE) && other.has(crate::flag::IN_STAGE) && self.stage == other.stage && self.scenario == other.scenario
    }
}

/// One player's part of the block: written by that player's game only.
#[repr(C)]
#[derive(Default)]
pub struct PlayerBlock {
    /// Milliseconds since 1970 when the game last said it was there.
    pub heartbeat: AtomicU64,
    /// When the player last did something that wants the music (entered a galaxy, a cutscene
    /// began), in the same milliseconds: see [`crate::music`].
    pub music_claim: AtomicU64,
    /// [`flag`]s: written on their own, outside [`PlayerBlock::seq`].
    pub flags: AtomicU32,
    pub seq: Seq,
    stage: [AtomicU32; 12],
    scenario: AtomicU32,
    pos: [AtomicU32; 3],
    front: [AtomicU32; 3],
    up: [AtomicU32; 3],
    velocity: [AtomicU32; 3],
    anim: [AtomicU32; 8],
    anim_frame: AtomicU32,
    form: AtomicU32,
    lives: AtomicU32,
    coins: AtomicU32,
    star_bits: AtomicU32,
    stars: AtomicU32,
}

impl PlayerBlock {
    pub fn write(&self, s: &PlayerState) {
        self.flags.store(s.flags, Ordering::Release);
        self.seq.write(|| {
            store_text(&self.stage, &s.stage);
            self.scenario.store(s.scenario, Ordering::Relaxed);
            store_f32s(&self.pos, &s.pos);
            store_f32s(&self.front, &s.front);
            store_f32s(&self.up, &s.up);
            store_f32s(&self.velocity, &s.velocity);
            store_text(&self.anim, &s.anim);
            self.anim_frame.store(s.anim_frame.to_bits(), Ordering::Relaxed);
            self.form.store(s.form, Ordering::Relaxed);
            self.lives.store(s.lives, Ordering::Relaxed);
            self.coins.store(s.coins, Ordering::Relaxed);
            self.star_bits.store(s.star_bits, Ordering::Relaxed);
            self.stars.store(s.stars, Ordering::Relaxed);
        });
    }

    pub fn read(&self) -> PlayerState {
        let flags = self.flags.load(Ordering::Acquire);
        self.seq.read(|| PlayerState {
            flags,
            stage: load_text(&self.stage),
            scenario: self.scenario.load(Ordering::Relaxed),
            pos: load_f32s(&self.pos),
            front: load_f32s(&self.front),
            up: load_f32s(&self.up),
            velocity: load_f32s(&self.velocity),
            anim: load_text(&self.anim),
            anim_frame: f32::from_bits(self.anim_frame.load(Ordering::Relaxed)),
            form: self.form.load(Ordering::Relaxed),
            lives: self.lives.load(Ordering::Relaxed),
            coins: self.coins.load(Ordering::Relaxed),
            star_bits: self.star_bits.load(Ordering::Relaxed),
            stars: self.stars.load(Ordering::Relaxed),
        })
    }

    pub fn set_flags(&self, set: u32, on: bool) {
        if on {
            self.flags.fetch_or(set, Ordering::AcqRel);
        } else {
            self.flags.fetch_and(!set, Ordering::AcqRel);
        }
    }
}

/// The second player's controls, read from the gamepads by Mario's game (which has them all)
/// and played by Luigi's: a Wii Remote with a Nunchuk.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RemoteState {
    pub buttons: u32,
    pub stick: [f32; 2],
    pub pointer: Option<[f32; 2]>,
    pub shake: bool,
    pub lean: Option<[f32; 2]>,
}

#[repr(C)]
#[derive(Default)]
pub struct RemoteBlock {
    seq: Seq,
    buttons: AtomicU32,
    stick: [AtomicU32; 2],
    pointer: [AtomicU32; 2],
    lean: [AtomicU32; 2],
    /// Bit 0: pointer on the screen; bit 1: shaken; bit 2: lean known.
    bits: AtomicU32,
    /// Written by Luigi's game: the game runs the remote's motor (Luigi's gamepad shakes).
    pub rumble: AtomicU32,
}

impl RemoteBlock {
    pub fn write(&self, r: &RemoteState) {
        self.seq.write(|| {
            self.buttons.store(r.buttons, Ordering::Relaxed);
            store_f32s(&self.stick, &r.stick);
            store_f32s(&self.pointer, &r.pointer.unwrap_or_default());
            store_f32s(&self.lean, &r.lean.unwrap_or_default());
            let bits = r.pointer.is_some() as u32 | (r.shake as u32) << 1 | (r.lean.is_some() as u32) << 2;
            self.bits.store(bits, Ordering::Relaxed);
        });
    }

    pub fn read(&self) -> RemoteState {
        self.seq.read(|| {
            let bits = self.bits.load(Ordering::Relaxed);
            RemoteState {
                buttons: self.buttons.load(Ordering::Relaxed),
                stick: load_f32s(&self.stick),
                pointer: (bits & 1 != 0).then(|| load_f32s(&self.pointer)),
                shake: bits & 2 != 0,
                lean: (bits & 4 != 0).then(|| load_f32s(&self.lean)),
            }
        })
    }
}

/// Where Luigi's picture goes, written by Mario's game (which owns the window and the layout).
#[repr(C)]
#[derive(Default)]
pub struct PaneBlock {
    seq: Seq,
    /// In the screen's pixels: Luigi's window is placed there, over Mario's.
    rect: [AtomicU32; 4],
    /// 0: not shown (Luigi's game runs, its window hidden); 1: shown.
    shown: AtomicU32,
}

impl PaneBlock {
    pub fn write(&self, rect: Rect, shown: bool) {
        self.seq.write(|| {
            for (a, v) in self.rect.iter().zip([rect.x, rect.y, rect.width, rect.height]) {
                a.store(v as u32, Ordering::Relaxed);
            }
            self.shown.store(shown as u32, Ordering::Relaxed);
        });
    }

    pub fn read(&self) -> (Rect, bool) {
        self.seq.read(|| {
            let [x, y, w, h] = std::array::from_fn(|i| self.rect[i].load(Ordering::Relaxed) as i32);
            (Rect::new(x, y, w, h), self.shown.load(Ordering::Relaxed) != 0)
        })
    }
}

/// The whole block.
#[repr(C)]
pub struct Shared {
    pub magic: AtomicU32,
    pub version: AtomicU32,
    /// Set by Mario's game to ask Luigi's to end (the second player left); Luigi's game sets it
    /// as it ends on its own.
    pub leave: AtomicU32,
    /// The settings' travel rule as Mario's game has it now (0: invite, 1: together), so that
    /// both games follow the same one.
    pub travel: AtomicU32,
    pub players: [PlayerBlock; 2],
    pub remote: RemoteBlock,
    pub pane: PaneBlock,
    /// `queues[p]`: messages for player `p`'s game.
    pub queues: [Queue; 2],
}

impl Default for Shared {
    fn default() -> Self {
        Shared {
            magic: AtomicU32::new(MAGIC),
            version: AtomicU32::new(VERSION),
            leave: AtomicU32::new(0),
            travel: AtomicU32::new(0),
            players: Default::default(),
            remote: RemoteBlock::default(),
            pane: PaneBlock::default(),
            queues: Default::default(),
        }
    }
}

/// Milliseconds since 1970: a clock both games read alike.
pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// One game's end of the link.
pub struct Link {
    me: Player,
    path: PathBuf,
    /// The mapping, kept for as long as the link is.
    _map: memmap2::MmapMut,
    shared: &'static Shared,
}

// The block is only ever touched through atomics.
unsafe impl Send for Link {}
unsafe impl Sync for Link {}

impl Link {
    /// The link file Mario's game makes for the second player, beside the settings file.
    pub fn default_path(settings_dir: &Path) -> PathBuf {
        settings_dir.join(format!("coop-{}.link", std::process::id()))
    }

    /// Makes the block (Mario's game).
    pub fn create(path: &Path) -> std::io::Result<Link> {
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path)?;
        file.set_len(std::mem::size_of::<Shared>() as u64)?;
        let mut map = unsafe { memmap2::MmapMut::map_mut(&file)? };
        let ptr = map.as_mut_ptr() as *mut Shared;
        unsafe { ptr.write(Shared::default()) };
        map.flush()?;
        Ok(Link::over(Player::Mario, path, map))
    }

    /// Opens the block Mario's game made (Luigi's game).
    pub fn open(path: &Path) -> std::io::Result<Link> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        let bad = |why: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{}: {why}", path.display()));
        if file.metadata()?.len() < std::mem::size_of::<Shared>() as u64 {
            return Err(bad("too short for a link block"));
        }
        let map = unsafe { memmap2::MmapMut::map_mut(&file)? };
        let link = Link::over(Player::Luigi, path, map);
        if link.shared.magic.load(Ordering::Acquire) != MAGIC {
            return Err(bad("not a link block"));
        }
        if link.shared.version.load(Ordering::Acquire) != VERSION {
            return Err(bad("made by another build of the game"));
        }
        Ok(link)
    }

    fn over(me: Player, path: &Path, mut map: memmap2::MmapMut) -> Link {
        // Page-aligned, so every atomic in it is aligned.
        let shared = unsafe { &*(map.as_mut_ptr() as *const Shared) };
        Link { me, path: path.to_path_buf(), _map: map, shared }
    }

    pub fn me(&self) -> Player {
        self.me
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn shared(&self) -> &'static Shared {
        self.shared
    }

    pub fn mine(&self) -> &'static PlayerBlock {
        &self.shared.players[self.me.index()]
    }

    pub fn theirs(&self) -> &'static PlayerBlock {
        &self.shared.players[self.me.other().index()]
    }

    /// Says this game is still there.
    pub fn beat(&self) {
        self.mine().heartbeat.store(now_ms(), Ordering::Release);
    }

    /// Whether the other game is there: it has beaten within [`HEARTBEAT_TIMEOUT`].
    pub fn partner_alive(&self) -> bool {
        let beat = self.theirs().heartbeat.load(Ordering::Acquire);
        beat != 0 && now_ms().saturating_sub(beat) < HEARTBEAT_TIMEOUT.as_millis() as u64
    }

    /// Sends a message to the other game. `false` when its queue is full (it is not reading).
    pub fn send(&self, msg: &Msg) -> bool {
        self.shared.queues[self.me.other().index()].push(msg)
    }

    /// The next message for this game, if any.
    pub fn receive(&self) -> Option<Msg> {
        self.shared.queues[self.me.index()].pop()
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.mine().heartbeat.store(0, Ordering::Release);
        if self.me == Player::Mario {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("sb4-coop-test-{}-{name}.link", std::process::id()))
    }

    #[test]
    fn both_ends_see_one_block() {
        let path = temp("block");
        let mario = Link::create(&path).unwrap();
        let luigi = Link::open(&path).unwrap();
        assert!(!mario.partner_alive());
        luigi.beat();
        assert!(mario.partner_alive());

        let state = PlayerState {
            flags: flag::IN_STAGE | flag::IN_GAME,
            stage: "IslandFleetGalaxy".into(),
            scenario: 2,
            pos: [1.0, 2.0, 3.0],
            anim: "Run".into(),
            form: 3,
            stars: 12,
            ..Default::default()
        };
        luigi.mine().write(&state);
        assert_eq!(mario.theirs().read(), state);

        let r = RemoteState { buttons: 0x800, stick: [0.5, -1.0], pointer: Some([0.1, 0.2]), shake: true, lean: None };
        mario.shared().remote.write(&r);
        assert_eq!(luigi.shared().remote.read(), r);

        mario.shared().pane.write(Rect::new(0, 540, 1920, 540), true);
        assert_eq!(luigi.shared().pane.read(), (Rect::new(0, 540, 1920, 540), true));

        assert!(mario.send(&Msg::Toast { text: "hello".into() }));
        assert_eq!(luigi.receive(), Some(Msg::Toast { text: "hello".into() }));
        assert_eq!(luigi.receive(), None);
        drop(luigi);
        drop(mario);
        assert!(!path.exists());
    }

    #[test]
    fn a_file_of_something_else_is_refused() {
        let path = temp("other");
        std::fs::write(&path, vec![7u8; std::mem::size_of::<Shared>()]).unwrap();
        assert!(Link::open(&path).is_err());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn long_names_are_cut_not_overrun() {
        let path = temp("long");
        let mario = Link::create(&path).unwrap();
        let long = "X".repeat(200);
        mario.mine().write(&PlayerState { stage: long.clone(), anim: long, ..Default::default() });
        let back = mario.mine().read();
        assert_eq!(back.stage.len(), 47);
        assert_eq!(back.anim.len(), 31);
    }
}
