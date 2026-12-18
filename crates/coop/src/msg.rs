//! Messages between the two games, for what happens once: an invitation, an answer, a star
//! collected, a hit.
//!
//! Each game has a queue of its own in the shared block that only the other game writes to
//! and only it reads from: a ring of fixed-size slots, with the writer's and the reader's
//! counts. A message is a kind word and up to [`WORDS`] - 1 words; text goes in as UTF-8.

use std::sync::atomic::{AtomicU32, Ordering};

/// Words a slot holds.
pub const WORDS: usize = 24;
/// Slots a queue holds.
pub const SLOTS: usize = 64;

/// A name the game knows a place by (a galaxy's `StageData` folder), cut to fit a message.
pub type Name = String;

/// What one game tells the other.
#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    /// "I am going to this galaxy's star": an invitation (or with the travel rule
    /// [`sb4_settings::Travel::Together`], a question that waits for an [`Msg::Answer`]). `id`
    /// tells this request apart from earlier ones.
    Travel { id: u32, stage: Name, scenario: u32 },
    /// The answer to a [`Msg::Travel`]: `yes`, the other player comes along (or agrees to go).
    Answer { id: u32, yes: bool },
    /// A [`Msg::Travel`] that is no longer asked: the player who asked went elsewhere, or the
    /// time to answer ran out.
    Withdraw { id: u32 },
    /// A Power Star or Grand Star was collected: the other game marks it collected too.
    StarGot { stage: Name, star: u32, grand: bool },
    /// A comet, a galaxy or another event was opened in the game's save flags: the other game
    /// sets the same flag.
    EventFlag { name: Name },
    /// The other player hit this one: the game plays the reaction on its own player.
    Hit { kind: HitKind, from: [f32; 3] },
    /// Take this player to the other (the regroup input), at this place.
    Regroup { pos: [f32; 3], up: [f32; 3] },
    /// A line for this player's picture (a partner's moment, a refused invitation).
    Toast { text: String },
}

/// How one player hit the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitKind {
    /// Ran or jumped into: a small push.
    Bump = 1,
    /// A spin's hit: knocked away.
    Spin = 2,
    /// Landed on from above: stunned for a moment, as an enemy stepped on is.
    Stomp = 3,
    /// A ground pound on top: flattened.
    GroundPound = 4,
}

impl HitKind {
    fn from_word(w: u32) -> Option<Self> {
        Some(match w {
            1 => Self::Bump,
            2 => Self::Spin,
            3 => Self::Stomp,
            4 => Self::GroundPound,
            _ => return None,
        })
    }
}

const TRAVEL: u32 = 1;
const ANSWER: u32 = 2;
const WITHDRAW: u32 = 3;
const STAR_GOT: u32 = 4;
const EVENT_FLAG: u32 = 5;
const HIT: u32 = 6;
const REGROUP: u32 = 7;
const TOAST: u32 = 8;

/// Text in `words` words (4 bytes each, the first word its length).
fn put_text(out: &mut [u32], text: &str) {
    let room = (out.len() - 1) * 4;
    let mut end = text.len().min(room);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    out[0] = end as u32;
    let mut bytes = vec![0u8; room];
    bytes[..end].copy_from_slice(&text.as_bytes()[..end]);
    for (w, chunk) in out[1..].iter_mut().zip(bytes.chunks(4)) {
        *w = u32::from_le_bytes(chunk.try_into().unwrap());
    }
}

fn get_text(words: &[u32]) -> Option<String> {
    let len = *words.first()? as usize;
    let bytes: Vec<u8> = words[1..].iter().flat_map(|w| w.to_le_bytes()).collect();
    String::from_utf8(bytes.get(..len)?.to_vec()).ok()
}

fn f(v: f32) -> u32 {
    v.to_bits()
}

fn fv(w: &[u32]) -> [f32; 3] {
    [f32::from_bits(w[0]), f32::from_bits(w[1]), f32::from_bits(w[2])]
}

impl Msg {
    pub fn encode(&self) -> [u32; WORDS] {
        let mut w = [0u32; WORDS];
        match self {
            Msg::Travel { id, stage, scenario } => {
                (w[0], w[1], w[2]) = (TRAVEL, *id, *scenario);
                put_text(&mut w[3..], stage);
            }
            Msg::Answer { id, yes } => (w[0], w[1], w[2]) = (ANSWER, *id, *yes as u32),
            Msg::Withdraw { id } => (w[0], w[1]) = (WITHDRAW, *id),
            Msg::StarGot { stage, star, grand } => {
                (w[0], w[1], w[2]) = (STAR_GOT, *star, *grand as u32);
                put_text(&mut w[3..], stage);
            }
            Msg::EventFlag { name } => {
                w[0] = EVENT_FLAG;
                put_text(&mut w[1..], name);
            }
            Msg::Hit { kind, from } => (w[0], w[1], w[2], w[3], w[4]) = (HIT, *kind as u32, f(from[0]), f(from[1]), f(from[2])),
            Msg::Regroup { pos, up } => {
                w[0] = REGROUP;
                for (i, v) in pos.iter().chain(up).enumerate() {
                    w[1 + i] = f(*v);
                }
            }
            Msg::Toast { text } => {
                w[0] = TOAST;
                put_text(&mut w[1..], text);
            }
        }
        w
    }

    pub fn decode(w: &[u32; WORDS]) -> Option<Msg> {
        Some(match w[0] {
            TRAVEL => Msg::Travel { id: w[1], scenario: w[2], stage: get_text(&w[3..])? },
            ANSWER => Msg::Answer { id: w[1], yes: w[2] != 0 },
            WITHDRAW => Msg::Withdraw { id: w[1] },
            STAR_GOT => Msg::StarGot { star: w[1], grand: w[2] != 0, stage: get_text(&w[3..])? },
            EVENT_FLAG => Msg::EventFlag { name: get_text(&w[1..])? },
            HIT => Msg::Hit { kind: HitKind::from_word(w[1])?, from: fv(&w[2..5]) },
            REGROUP => Msg::Regroup { pos: fv(&w[1..4]), up: fv(&w[4..7]) },
            TOAST => Msg::Toast { text: get_text(&w[1..])? },
            _ => return None,
        })
    }
}

/// One game's queue: written by the other game, read by this one.
#[repr(C)]
pub struct Queue {
    /// Messages written so far (the writer's), and read so far (the reader's).
    written: AtomicU32,
    read: AtomicU32,
    slots: [[AtomicU32; WORDS]; SLOTS],
}

impl Default for Queue {
    fn default() -> Self {
        Queue { written: AtomicU32::new(0), read: AtomicU32::new(0), slots: std::array::from_fn(|_| std::array::from_fn(|_| AtomicU32::new(0))) }
    }
}

impl Queue {
    /// Adds a message, `false` if the queue is full.
    pub fn push(&self, msg: &Msg) -> bool {
        let written = self.written.load(Ordering::Relaxed);
        if written.wrapping_sub(self.read.load(Ordering::Acquire)) as usize >= SLOTS {
            return false;
        }
        let slot = &self.slots[written as usize % SLOTS];
        for (a, v) in slot.iter().zip(msg.encode()) {
            a.store(v, Ordering::Relaxed);
        }
        self.written.store(written.wrapping_add(1), Ordering::Release);
        true
    }

    /// Takes the oldest message. One the reader cannot make out (from another build) is
    /// skipped.
    pub fn pop(&self) -> Option<Msg> {
        loop {
            let read = self.read.load(Ordering::Relaxed);
            if read == self.written.load(Ordering::Acquire) {
                return None;
            }
            let slot = &self.slots[read as usize % SLOTS];
            let words: [u32; WORDS] = std::array::from_fn(|i| slot[i].load(Ordering::Relaxed));
            self.read.store(read.wrapping_add(1), Ordering::Release);
            if let Some(msg) = Msg::decode(&words) {
                return Some(msg);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_message_comes_back_as_it_was() {
        let all = [
            Msg::Travel { id: 7, stage: "IslandFleetGalaxy".into(), scenario: 3 },
            Msg::Answer { id: 7, yes: true },
            Msg::Withdraw { id: 9 },
            Msg::StarGot { stage: "SkyStationGalaxy".into(), star: 2, grand: false },
            Msg::EventFlag { name: "SpecialStarGrand1".into() },
            Msg::Hit { kind: HitKind::GroundPound, from: [1.5, -2.0, 3.25] },
            Msg::Regroup { pos: [1.0, 2.0, 3.0], up: [0.0, 1.0, 0.0] },
            Msg::Toast { text: "Luigi a obtenu une étoile !".into() },
        ];
        for m in all {
            assert_eq!(Msg::decode(&m.encode()), Some(m.clone()), "{m:?}");
        }
    }

    #[test]
    fn long_text_is_cut_on_a_character() {
        let text = "é".repeat(80);
        let Some(Msg::Toast { text: back }) = Msg::decode(&Msg::Toast { text }.encode()) else { panic!() };
        assert!(back.len() <= (WORDS - 2) * 4 && back.chars().all(|c| c == 'é'));
    }

    #[test]
    fn the_queue_keeps_order_and_says_when_full() {
        let q = Queue::default();
        for i in 0..SLOTS as u32 {
            assert!(q.push(&Msg::Withdraw { id: i }));
        }
        assert!(!q.push(&Msg::Withdraw { id: 999 }));
        for i in 0..SLOTS as u32 {
            assert_eq!(q.pop(), Some(Msg::Withdraw { id: i }));
        }
        assert_eq!(q.pop(), None);
        assert!(q.push(&Msg::Answer { id: 1, yes: false }));
        assert_eq!(q.pop(), Some(Msg::Answer { id: 1, yes: false }));
    }
}
