//! Two players at once, Mario and Luigi, each in a game of their own.
//!
//! The game was made for one player: one Mario, one camera, one scene in memory. So the second
//! player gets a second game: the same program started again beside the first, playing Luigi.
//! Each game has its own camera, its own HUD and its own place in the world, which is what
//! lets the players be in different galaxies, and the screen is shared between the two
//! pictures ([`layout`]).
//!
//! The two games are two processes. They share one small block of memory ([`link`]): what each
//! is doing (where its player is, whether a cutscene runs), what the first game reads from the
//! second player's gamepad, where the second game's window goes, and a queue of messages each
//! way ([`msg`]) for what happens once: an invitation to a galaxy, a star collected, a hit.
//!
//! What follows from having two games is decided here, in plain code with no game addresses,
//! so that it can be tested without the game: who is asked before a galaxy is entered
//! ([`travel`]) and whose music is heard ([`music`]).

pub mod layout;
pub mod link;
pub mod msg;
pub mod music;
pub mod travel;

pub use layout::{Panes, Rect};
pub use link::{Link, PlayerBlock, PlayerState, RemoteState, Shared, flag};
pub use msg::{Msg, Name};

/// Which of the two players a game is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Player {
    /// Mario: the game that owns the window, reads the gamepads and starts the other.
    Mario,
    /// Luigi: the game started for the second player.
    Luigi,
}

impl Player {
    pub const BOTH: [Self; 2] = [Self::Mario, Self::Luigi];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn other(self) -> Self {
        match self {
            Self::Mario => Self::Luigi,
            Self::Luigi => Self::Mario,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Mario => "Mario",
            Self::Luigi => "Luigi",
        }
    }

    /// The player's colour (red, green) as sRGB, for the frame round the picture and the
    /// pointer.
    pub fn colour(self) -> [u8; 3] {
        match self {
            Self::Mario => [0xE5, 0x25, 0x21],
            Self::Luigi => [0x43, 0xB0, 0x47],
        }
    }
}
