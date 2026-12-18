//! Two players at once: Mario on the first game, Luigi on a second one beside it, sharing the
//! window (see `crates/coop`).

use serde::{Deserialize, Serialize};

/// Which way the window is shared between the two players' pictures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Split {
    /// Mario's picture on the left, Luigi's on the right.
    SideBySide,
    /// Mario's picture above, Luigi's below.
    TopBottom,
    /// The cut that shows the most of both pictures: across on a 16:9 or 16:10 screen, down
    /// the middle on a 32:9 one. Last, as serde wants it so: also what any word the file has
    /// here that is not known reads as.
    #[default]
    #[serde(other)]
    Auto,
}

impl Split {
    pub const ALL: [Self; 3] = [Self::Auto, Self::SideBySide, Self::TopBottom];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automatic",
            Self::SideBySide => "Side by side",
            Self::TopBottom => "Top and bottom",
        }
    }
}

/// What happens to the other player when one picks a galaxy's star.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Travel {
    /// The pick waits until the other player says yes; a no cancels it, and nobody goes.
    Together,
    /// The other player is invited, and may join within a few seconds or stay where they are.
    /// Last, as serde wants it so: also what any word the file has here that is not known
    /// reads as.
    #[default]
    #[serde(other)]
    Invite,
}

impl Travel {
    pub const ALL: [Self; 2] = [Self::Invite, Self::Together];

    pub fn label(self) -> &'static str {
        match self {
            Self::Invite => "Invite",
            Self::Together => "Stay together",
        }
    }
}

/// The `[coop]` table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CoopSettings {
    /// A second gamepad's Start (its + button) brings Luigi in. Off: the second gamepad is
    /// left to the Co-Star setting, as before.
    pub enabled: bool,
    pub split: Split,
    pub travel: Travel,
    /// Each player's picture has a thin frame in their colour (red, green), and the line
    /// between the two pictures is drawn.
    pub player_colours: bool,
    /// Holding the regroup input takes a player to the other, when both are in one galaxy.
    pub regroup: bool,
    /// Pixels between the two pictures, at 1080 lines (more on a taller window).
    pub divider: u32,
}

impl Default for CoopSettings {
    fn default() -> Self {
        CoopSettings { enabled: true, split: Split::Auto, travel: Travel::Invite, player_colours: true, regroup: true, divider: 4 }
    }
}

impl CoopSettings {
    /// The widest divider, in pixels at 1080 lines.
    pub const MAX_DIVIDER: u32 = 32;

    pub fn sanitize(&mut self) {
        self.divider = self.divider.min(Self::MAX_DIVIDER);
    }

    /// The divider's width in a window this many lines high.
    pub fn divider_at(&self, lines: u32) -> u32 {
        (self.divider * lines).div_ceil(1080)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_words_read_as_the_defaults() {
        #[derive(Deserialize)]
        struct T {
            split: Split,
            travel: Travel,
        }
        let t: T = toml::from_str("split = \"diagonal\"\ntravel = \"teleport\"").unwrap();
        assert_eq!((t.split, t.travel), (Split::Auto, Travel::Invite));
    }

    #[test]
    fn the_divider_grows_with_the_window() {
        let c = CoopSettings::default();
        assert_eq!(c.divider_at(1080), 4);
        assert_eq!(c.divider_at(2160), 8);
        assert_eq!(c.divider_at(720), 3);
    }
}
