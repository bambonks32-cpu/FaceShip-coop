//! Two players' pictures in one window (see `crates/coop`).
//!
//! **Mario's window** is shared: the game's picture goes into Mario's pane ([`letterbox`] puts
//! it there, so everything that places the picture or maps the pointer onto it follows), the
//! rest of the window is the space Luigi's window covers, and the overlay draws the line
//! between the two and each pane's frame in its player's colour. The second pane's place on the
//! screen is told to Luigi's game ([`second_pane_on_screen`]).
//!
//! **Luigi's window** has no frame of its own and follows the place Mario's game gives it
//! ([`follow`]), above Mario's window.
//!
//! Both: a line of text in the picture ([`notice`]: an invitation, a partner's moment).
//!
//! The game side sets these from its own thread; the window's thread reads them each frame.

use sb4_coop::layout::{self, Cut, Panes};
pub use sb4_coop::layout::Rect;
use sb4_settings::Split;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// How Mario's window is shared now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitView {
    /// How far the second picture has slid in, 0 to 1.
    pub share: f32,
    pub split: Split,
    /// The divider, in pixels at 1080 lines.
    pub divider: u32,
    /// The panes' frames in the players' colours.
    pub colours: bool,
}

#[derive(Default)]
struct State {
    split: Option<SplitView>,
    /// The window's client area: its top left corner on the screen and its size.
    window: Option<((i32, i32), (u32, u32))>,
    /// Luigi's game: where its window goes on the screen, `None` while hidden.
    follow: Option<Option<Rect>>,
    /// The line shown: an invitation or question (kept until taken away), or a passing line.
    asking: Option<String>,
    toast: Option<String>,
}

static STATE: Mutex<State> = Mutex::new(State { split: None, window: None, follow: None, asking: None, toast: None });
/// The picture's shape changed with the split: the swapchain's picture is placed again.
static REFIT: AtomicBool = AtomicBool::new(false);
static FOCUSED: AtomicBool = AtomicBool::new(true);
static PAN: AtomicU32 = AtomicU32::new(0);
static PARTNER_FRONT: AtomicBool = AtomicBool::new(false);
static LUIGI: AtomicBool = AtomicBool::new(false);

/// This is the second player's (Luigi's) game.
pub fn set_luigi(luigi: bool) {
    LUIGI.store(luigi, Ordering::Relaxed);
}

pub(crate) fn is_luigi() -> bool {
    LUIGI.load(Ordering::Relaxed)
}

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Mario's game: shares the window (or gives it back whole, with `None`).
pub fn set_split(split: Option<SplitView>) {
    let mut s = state();
    if s.split != split {
        let cut = |v: &Option<SplitView>| v.map(|v| (v.split, v.share > 0.0));
        if cut(&s.split) != cut(&split) || split.is_some() {
            REFIT.store(true, Ordering::Release);
        }
        s.split = split;
    }
}

/// Whether the picture has to be placed again since this was last asked.
pub(crate) fn take_refit() -> bool {
    REFIT.swap(false, Ordering::AcqRel)
}

/// The window's client area as the window's thread last saw it.
pub(crate) fn note_window(origin: (i32, i32), size: (u32, u32)) {
    let mut s = state();
    if s.window.map(|(_, sz)| sz) != Some(size) && s.split.is_some() {
        REFIT.store(true, Ordering::Release);
    }
    s.window = Some((origin, size));
}

pub(crate) fn note_focus(focused: bool) {
    FOCUSED.store(focused, Ordering::Relaxed);
}

/// Whether this game's window has the focus.
pub fn focused() -> bool {
    FOCUSED.load(Ordering::Relaxed)
}

/// The panes of a window this size as the split stands now, if it is shared.
fn panes_now(s: &State, width: u32, height: u32) -> Option<Panes> {
    let v = s.split.filter(|v| v.share > 0.0)?;
    let gap = sb4_settings::CoopSettings { divider: v.divider, ..Default::default() }.divider_at(height);
    Some(layout::sliding(width, height, v.split, gap, v.share))
}

/// Which way the window is cut, while it is shared.
pub fn cut() -> Option<Cut> {
    let s = state();
    let (_, (w, h)) = s.window?;
    panes_now(&s, w, h).map(|p| p.cut)
}

/// Mario's game: where the second pane is on the screen, while the window is shared.
pub fn second_pane_on_screen() -> Option<Rect> {
    let s = state();
    let (origin, (w, h)) = s.window?;
    // Where it ends up: Luigi's window is placed there from the start of the slide.
    let v = s.split?;
    let gap = sb4_settings::CoopSettings { divider: v.divider, ..Default::default() }.divider_at(h);
    let end = layout::panes(w, h, v.split, gap);
    Some(end.panes[1].moved(origin))
}

/// The size of the second pane where the slide ends, for a game started to fill it.
pub fn second_pane_size(split: Split, divider: u32) -> Option<(u32, u32)> {
    let s = state();
    let (_, (w, h)) = s.window?;
    let gap = sb4_settings::CoopSettings { divider, ..Default::default() }.divider_at(h);
    let p = layout::panes(w, h, split, gap).panes[1];
    Some((p.width as u32, p.height as u32))
}

/// Luigi's game: puts its window there (`None`: hidden).
pub fn follow(rect: Option<Rect>) {
    state().follow = Some(rect);
}

/// Where Luigi's window is to go, if it was told since the last look.
pub(crate) fn take_follow() -> Option<Option<Rect>> {
    state().follow.take()
}

/// A line in this player's picture: with `asking`, an invitation or question kept until taken
/// away; otherwise a passing line. `None` takes it away.
pub fn notice(text: Option<String>, asking: bool) {
    let mut s = state();
    if asking {
        s.asking = text;
    } else {
        s.toast = text;
    }
}

/// Whether an invitation or question is shown.
pub fn asking() -> bool {
    state().asking.is_some()
}

/// Where this game's sound is heard from, -1 (left) to 1 (right).
pub fn set_pan(pan: f32) {
    PAN.store(pan.to_bits(), Ordering::Relaxed);
}

pub fn pan() -> f32 {
    f32::from_bits(PAN.load(Ordering::Relaxed))
}

/// The largest rectangle of the given shape centred in the window, or, while it is shared, in
/// Mario's pane: left, top, right, bottom. A shared window's picture takes the pane's shape
/// (never narrower than 4:3).
pub(crate) fn letterbox(width: u32, height: u32, aspect: f64) -> (i32, i32, i32, i32) {
    let s = state();
    let Some(p) = panes_now(&s, width, height) else { return fit(0, 0, width, height, aspect) };
    // In the shape of the pane where the slide ends (the game draws in that shape from the
    // slide's start), fitted to where the pane is now.
    let v = s.split.unwrap();
    let gap = sb4_settings::CoopSettings { divider: v.divider, ..Default::default() }.divider_at(height);
    let end = layout::panes(width, height, v.split, gap).panes[0];
    let pane = p.panes[0];
    fit(pane.x, pane.y, pane.width.max(1) as u32, pane.height.max(1) as u32, f64::from(layout::picture_aspect(end)))
}

/// The shape of the picture in Mario's pane where the slide ends, and of the whole window: for
/// the game to draw in.
pub fn picture_aspects(split: Split, divider: u32) -> Option<(f32, f32)> {
    let s = state();
    let (_, (w, h)) = s.window?;
    let gap = sb4_settings::CoopSettings { divider, ..Default::default() }.divider_at(h);
    let pane = layout::panes(w, h, split, gap).panes[0];
    Some((layout::picture_aspect(pane), layout::picture_aspect(layout::alone(w, h))))
}

/// Luigi's game: whether Mario's window is the one in front (then Luigi's stays above it).
pub fn set_partner_in_front(front: bool) {
    PARTNER_FRONT.store(front, Ordering::Relaxed);
}

pub(crate) fn partner_in_front() -> bool {
    PARTNER_FRONT.load(Ordering::Relaxed)
}

fn fit(x: i32, y: i32, width: u32, height: u32, aspect: f64) -> (i32, i32, i32, i32) {
    let (w, h) = (f64::from(width), f64::from(height));
    let (bw, bh) = if w / h.max(1.0) > aspect { (h * aspect, h) } else { (w, w / aspect) };
    let x = x + ((w - bw) / 2.0).round() as i32;
    let y = y + ((h - bh) / 2.0).round() as i32;
    (x, y, x + bw.round() as i32, y + bh.round() as i32)
}

/// What the overlay draws for the two players on a window this size: the panes' frames and
/// the divider (Mario's window), and the line shown in this game's picture `picture`.
pub(crate) struct Layer {
    /// Rectangles (left, top, right, bottom) and their colours.
    pub fills: Vec<([f32; 4], [u8; 4])>,
    pub line: Option<String>,
}

pub(crate) fn layer(width: u32, height: u32, luigi: bool) -> Layer {
    let s = state();
    let mut fills = Vec::new();
    let colours = s.split.is_some_and(|v| v.colours);
    let frame = |r: Rect, c: [u8; 3], fills: &mut Vec<([f32; 4], [u8; 4])>| {
        let t = (height as f32 / 360.0).max(2.0);
        let [x0, y0, x1, y1] = [r.x as f32, r.y as f32, (r.x + r.width) as f32, (r.y + r.height) as f32];
        let c = [c[0], c[1], c[2], 220];
        fills.extend([([x0, y0, x1, y0 + t], c), ([x0, y1 - t, x1, y1], c), ([x0, y0, x0 + t, y1], c), ([x1 - t, y0, x1, y1], c)]);
    };
    if luigi {
        if colours || s.follow.is_some() {
            frame(Rect::new(0, 0, width as i32, height as i32), sb4_coop::Player::Luigi.colour(), &mut fills);
        }
    } else if let Some(p) = panes_now(&s, width, height) {
        // The divider: what lies between the panes, dark.
        let [a, b] = p.panes;
        let gap = match p.cut {
            Cut::SideBySide => [(a.x + a.width) as f32, 0.0, b.x as f32, height as f32],
            Cut::TopBottom => [0.0, (a.y + a.height) as f32, width as f32, b.y as f32],
        };
        fills.push((gap, [8, 8, 16, 255]));
        if colours {
            frame(a, sb4_coop::Player::Mario.colour(), &mut fills);
        }
    }
    Layer { fills, line: s.asking.clone().or_else(|| s.toast.clone()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_window_puts_the_picture_in_marios_pane_in_its_shape() {
        set_split(Some(SplitView { share: 1.0, split: Split::TopBottom, divider: 0, colours: true }));
        let (x0, y0, x1, y1) = letterbox(1920, 1080, 16.0 / 9.0);
        assert_eq!((x0, y0, x1, y1), (0, 0, 1920, 540));
        let l = layer(1920, 1080, false);
        assert!(l.fills.len() >= 5);
        set_split(None);
        assert_eq!(letterbox(1920, 1080, 16.0 / 9.0), (0, 0, 1920, 1080));
        assert!(take_refit());
    }
}
