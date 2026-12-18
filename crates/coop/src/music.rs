//! Whose music is heard, and how loud each game's sound is.
//!
//! Two games make two soundtracks, and two tunes at once clash. So only one game's music plays
//! at a time:
//!
//! - A player in one of the game's cutscenes has it (its music and voices are the scene's),
//!   and the other game's sound effects are turned down for as long as it lasts.
//! - Otherwise, in the same galaxy or both on the Starship, Mario's game plays it for both.
//! - Otherwise it is the music of whoever last entered a galaxy or a cutscene
//!   ([`crate::PlayerBlock::music_claim`]).
//!
//! Each game works out the same answer from the shared block and fades its own music to it
//! over [`FADE`]. Side by side, the game whose music is not heard has its sound moved a little
//! towards its own half of the screen.

use crate::link::{PlayerState, flag};
use crate::{Player, layout::Cut};
use std::time::Duration;

/// How long the music takes to pass from one game to the other.
pub const FADE: Duration = Duration::from_millis(900);
/// The sound effects of the game that is not in a cutscene while the other is.
pub const DUCKED_EFFECTS: f32 = 0.45;
/// How far towards its own side the sound of the game without the music is moved (0: the
/// middle, 1: all the way).
pub const SIDE_PAN: f32 = 0.35;

/// What a game's sound should be: music and effects volume (0 to 1) and where it is heard
/// from left to right (-1 to 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mix {
    pub music: f32,
    pub effects: f32,
    pub pan: f32,
}

impl Mix {
    pub const FULL: Mix = Mix { music: 1.0, effects: 1.0, pan: 0.0 };
}

/// The player whose game's music is heard.
pub fn music_holder(mario: &PlayerState, luigi: &PlayerState, claims: [u64; 2]) -> Player {
    let scene = |s: &PlayerState| s.has(flag::CUTSCENE);
    match (scene(mario), scene(luigi)) {
        (true, false) => return Player::Mario,
        (false, true) => return Player::Luigi,
        _ => {}
    }
    let hub = |s: &PlayerState| s.has(flag::ON_SHIP) || s.has(flag::WORLD_MAP) || s.has(flag::TITLE);
    if mario.same_place(luigi) || (hub(mario) && hub(luigi)) {
        return Player::Mario;
    }
    if claims[1] > claims[0] { Player::Luigi } else { Player::Mario }
}

/// The mix `me`'s game should have now. `partner`: the other player's state while their game
/// runs.
pub fn target(me: Player, mine: &PlayerState, partner: Option<&PlayerState>, claims: [u64; 2], cut: Cut) -> Mix {
    let Some(theirs) = partner else { return Mix::FULL };
    let (mario, luigi) = match me {
        Player::Mario => (mine, theirs),
        Player::Luigi => (theirs, mine),
    };
    let holder = music_holder(mario, luigi, claims);
    if holder == me {
        return Mix::FULL;
    }
    let effects = if theirs.has(flag::CUTSCENE) && !mine.has(flag::CUTSCENE) { DUCKED_EFFECTS } else { 1.0 };
    let pan = match (cut, me) {
        (Cut::SideBySide, Player::Mario) => -SIDE_PAN,
        (Cut::SideBySide, Player::Luigi) => SIDE_PAN,
        (Cut::TopBottom, _) => 0.0,
    };
    Mix { music: 0.0, effects, pan }
}

/// Moves a game's mix towards its target a frame at a time.
#[derive(Debug)]
pub struct Fader {
    now: Mix,
}

impl Default for Fader {
    fn default() -> Self {
        Fader { now: Mix::FULL }
    }
}

impl Fader {
    pub fn step(&mut self, target: Mix, dt: Duration) -> Mix {
        let by = (dt.as_secs_f32() / FADE.as_secs_f32()).min(1.0);
        let toward = |a: f32, b: f32| if (b - a).abs() <= by { b } else { a + by * (b - a).signum() };
        self.now = Mix { music: toward(self.now.music, target.music), effects: toward(self.now.effects, target.effects), pan: toward(self.now.pan, target.pan) };
        self.now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(flags: u32, stage: &str) -> PlayerState {
        PlayerState { flags, stage: stage.into(), scenario: 1, ..Default::default() }
    }

    #[test]
    fn a_cutscene_takes_the_music_and_ducks_the_other() {
        let (m, l) = (at(flag::IN_STAGE, "A"), at(flag::IN_STAGE | flag::CUTSCENE, "B"));
        assert_eq!(music_holder(&m, &l, [5, 1]), Player::Luigi);
        let mix = target(Player::Mario, &m, Some(&l), [5, 1], Cut::SideBySide);
        assert_eq!(mix, Mix { music: 0.0, effects: DUCKED_EFFECTS, pan: -SIDE_PAN });
    }

    #[test]
    fn together_mario_plays_apart_the_latest_does() {
        let (m, l) = (at(flag::IN_STAGE, "A"), at(flag::IN_STAGE, "A"));
        assert_eq!(music_holder(&m, &l, [1, 9]), Player::Mario);
        let l = at(flag::IN_STAGE, "B");
        assert_eq!(music_holder(&m, &l, [1, 9]), Player::Luigi);
        assert_eq!(target(Player::Luigi, &l, Some(&m), [1, 9], Cut::TopBottom), Mix::FULL);
        assert_eq!(target(Player::Mario, &m, None, [1, 9], Cut::TopBottom), Mix::FULL);
    }

    #[test]
    fn the_fade_takes_its_time() {
        let mut f = Fader::default();
        let off = Mix { music: 0.0, effects: 1.0, pan: 0.0 };
        assert!((f.step(off, FADE / 2).music - 0.5).abs() < 1e-3);
        assert_eq!(f.step(off, FADE).music, 0.0);
    }
}
