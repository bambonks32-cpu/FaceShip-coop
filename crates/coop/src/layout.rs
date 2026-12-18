//! How the screen is shared between the two players' pictures.
//!
//! The game draws a picture of any shape from 4:3 up (`sb4_settings::NARROWEST_ASPECT`); a
//! narrower one gets the 4:3 picture with bars above and below. So which way the screen is cut
//! matters: a 16:9 screen cut down the middle gives two halves of 8:9, each a third bars, while
//! cut across it gives two 32:9 pictures with nothing lost. A 32:9 screen cut down the middle
//! gives two of 16:9. [`Split::Auto`] takes the cut that shows the most picture, and of two that
//! show as much, the one whose pictures are nearer 16:9.

use sb4_settings::{NARROWEST_ASPECT, NATIVE_ASPECT, Split};

/// A rectangle in pixels, from the top left corner of whatever it lies in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self { x, y, width, height }
    }

    pub fn aspect(self) -> f32 {
        self.width.max(1) as f32 / self.height.max(1) as f32
    }

    /// The rectangle `share` of the way from `self` to `to` (0: self, 1: to).
    pub fn towards(self, to: Rect, share: f32) -> Rect {
        let mix = |a: i32, b: i32| (a as f32 + (b - a) as f32 * share.clamp(0.0, 1.0)).round() as i32;
        Rect::new(mix(self.x, to.x), mix(self.y, to.y), mix(self.width, to.width), mix(self.height, to.height))
    }

    /// The same rectangle counted from a corner `by` further up and to the left.
    pub fn moved(self, by: (i32, i32)) -> Rect {
        Rect { x: self.x + by.0, y: self.y + by.1, ..self }
    }
}

/// Which way the screen is cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cut {
    /// Mario's picture on the left, Luigi's on the right.
    SideBySide,
    /// Mario's picture above, Luigi's below.
    TopBottom,
}

/// The two players' parts of the window, Mario's first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Panes {
    pub cut: Cut,
    pub panes: [Rect; 2],
}

/// The part of a pane of this shape that the game's picture fills: all of it from 4:3 up, less
/// where the picture gets bars.
fn shown(aspect: f32) -> f32 {
    (aspect / NARROWEST_ASPECT).min(1.0)
}

/// How far a picture's shape is from the game's own 16:9, as a ratio of at least 1.
fn from_native(aspect: f32) -> f32 {
    let aspect = aspect.max(NARROWEST_ASPECT);
    (aspect / NATIVE_ASPECT).max(NATIVE_ASPECT / aspect)
}

/// The cut [`Split::Auto`] takes for a window of this size.
pub fn best_cut(width: u32, height: u32) -> Cut {
    let (w, h) = (width.max(2) as f32, height.max(2) as f32);
    let side = w / 2.0 / h;
    let stacked = w / (h / 2.0);
    let (a, b) = (shown(side), shown(stacked));
    if (a - b).abs() > 0.005 {
        return if a > b { Cut::SideBySide } else { Cut::TopBottom };
    }
    if from_native(side) <= from_native(stacked) { Cut::SideBySide } else { Cut::TopBottom }
}

/// The two panes of a window `width` by `height` pixels, with `gap` pixels between them (the
/// dividing line; the odd pixel of a window that does not halve evenly goes to it too).
pub fn panes(width: u32, height: u32, split: Split, gap: u32) -> Panes {
    let cut = match split {
        Split::Auto => best_cut(width, height),
        Split::SideBySide => Cut::SideBySide,
        Split::TopBottom => Cut::TopBottom,
    };
    let (w, h, gap) = (width as i32, height as i32, gap as i32);
    let panes = match cut {
        Cut::SideBySide => {
            let each = ((w - gap) / 2).max(1);
            [Rect::new(0, 0, each, h), Rect::new(w - each, 0, each, h)]
        }
        Cut::TopBottom => {
            let each = ((h - gap) / 2).max(1);
            [Rect::new(0, 0, w, each), Rect::new(0, h - each, w, each)]
        }
    };
    Panes { cut, panes }
}

/// The whole window, as one player has it while the other is not there.
pub fn alone(width: u32, height: u32) -> Rect {
    Rect::new(0, 0, width as i32, height as i32)
}

/// Where the two panes are while the second player's slides in or out: `share` is how far in
/// it is, 0 (Mario has the whole window, Luigi's pane lies just outside it, on the side it
/// comes in from) to 1 (the panes of [`panes`]). Eased, so the slide starts and ends softly.
pub fn sliding(width: u32, height: u32, split: Split, gap: u32, share: f32) -> Panes {
    let end = panes(width, height, split, gap);
    let s = share.clamp(0.0, 1.0);
    let eased = s * s * (3.0 - 2.0 * s);
    let (w, h) = (width as i32, height as i32);
    let outside = match end.cut {
        Cut::SideBySide => Rect::new(w, 0, end.panes[1].width, h),
        Cut::TopBottom => Rect::new(0, h, w, end.panes[1].height),
    };
    Panes { cut: end.cut, panes: [alone(width, height).towards(end.panes[0], eased), outside.towards(end.panes[1], eased)] }
}

/// The shape of the picture the game draws in a pane: the pane's, but never narrower than 4:3.
pub fn picture_aspect(pane: Rect) -> f32 {
    pane.aspect().max(NARROWEST_ASPECT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_16_9_screen_is_cut_across_and_a_32_9_one_down() {
        assert_eq!(best_cut(1920, 1080), Cut::TopBottom);
        assert_eq!(best_cut(2560, 1440), Cut::TopBottom);
        assert_eq!(best_cut(1920, 1200), Cut::TopBottom);
        assert_eq!(best_cut(3440, 1440), Cut::TopBottom);
        assert_eq!(best_cut(5120, 1440), Cut::SideBySide);
        assert_eq!(best_cut(3840, 1080), Cut::SideBySide);
    }

    #[test]
    fn a_screen_on_its_side_is_cut_across() {
        assert_eq!(best_cut(1080, 1920), Cut::TopBottom);
    }

    #[test]
    fn the_panes_cover_the_window_but_for_the_gap() {
        let p = panes(1920, 1080, Split::Auto, 4);
        assert_eq!(p.panes, [Rect::new(0, 0, 1920, 538), Rect::new(0, 542, 1920, 538)]);
        let p = panes(1921, 1080, Split::SideBySide, 4);
        assert_eq!(p.panes, [Rect::new(0, 0, 958, 1080), Rect::new(963, 0, 958, 1080)]);
        assert_eq!(p.cut, Cut::SideBySide);
    }

    #[test]
    fn the_override_is_kept() {
        assert_eq!(panes(1920, 1080, Split::SideBySide, 0).cut, Cut::SideBySide);
        assert_eq!(panes(5120, 1440, Split::TopBottom, 0).cut, Cut::TopBottom);
    }

    #[test]
    fn the_slide_goes_from_one_picture_to_two() {
        let start = sliding(1920, 1080, Split::Auto, 4, 0.0);
        assert_eq!(start.panes[0], Rect::new(0, 0, 1920, 1080));
        assert_eq!(start.panes[1].y, 1080);
        let end = sliding(1920, 1080, Split::Auto, 4, 1.0);
        assert_eq!(end, panes(1920, 1080, Split::Auto, 4));
        let half = sliding(1920, 1080, Split::Auto, 4, 0.5);
        assert!(half.panes[0].height < 1080 && half.panes[0].height > 538);
        // The two never overlap on the way.
        for step in 0..=20 {
            let p = sliding(1920, 1080, Split::Auto, 4, step as f32 / 20.0);
            assert!(p.panes[0].y + p.panes[0].height <= p.panes[1].y, "{p:?}");
        }
    }

    #[test]
    fn a_narrow_pane_gets_the_4_3_picture() {
        assert_eq!(picture_aspect(Rect::new(0, 0, 960, 1080)), NARROWEST_ASPECT);
        assert!((picture_aspect(Rect::new(0, 0, 1920, 540)) - 32.0 / 9.0).abs() < 1e-4);
    }
}
