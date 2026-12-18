//! Two players at once: Mario in this game, Luigi in a second game started beside it (see
//! `crates/coop`).
//!
//! **Mario's game** keeps the second gamepad for the second player. Its Start starts Luigi's
//! game (this program again, with `--coop-luigi <link>`), on a copy of the saves made just then
//! so both play the same file; Start and Select held together end it. Every frame it hands
//! that gamepad's remote to Luigi's game through the link, tells the renderer to share the
//! window, and tells Luigi's game where its picture goes.
//!
//! **Luigi's game** plays the game's own Luigi (`GameDataFunction::isLuigiPlayer` says yes),
//! reads its remote from the link, and places its window over its part of Mario's. It ends when
//! Mario's game asks it to or is gone.
//!
//! **Both** say each frame what their player is doing (where, in which galaxy, in a cutscene
//! or not), pass on stars collected and the save's event flags so the adventure is one, ask or
//! invite the other before a galaxy is entered ([`sb4_coop::travel`]), share the music
//! ([`sb4_coop::music`]), and show the other player in their world ([`crate::partner`]).
//!
//! Addresses are for SB4E01 (see `game/sb4.cfg`).

use sb4_audio::volumes::Class;
use sb4_coop::link::{PlayerState, RemoteState, flag};
use sb4_coop::music::{self, Fader, Mix};
use sb4_coop::travel::{self, Do, Travel};
use sb4_coop::{Link, Msg, Player, layout::Cut};
use sb4_runtime::Cpu;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

unsafe extern "Rust" {
    safe fn orig_fn_804d3040(c: &mut Cpu);
    safe fn orig_fn_804d2520(c: &mut Cpu);
    safe fn orig_fn_804d2cd0(c: &mut Cpu);
    /// `MR::isStageMarioFaceShip()`, `MR::isStageWorldMap()`, `MR::isStageFileSelect()`.
    safe fn fn_80056a20(c: &mut Cpu);
    safe fn fn_80056a30(c: &mut Cpu);
    safe fn fn_80056830(c: &mut Cpu);
    /// `MR::getCurrentStageName()`, `MR::getCurrentScenarioNo()`.
    safe fn fn_80056550(c: &mut Cpu);
    safe fn fn_800564c0(c: &mut Cpu);
    /// `MR::isDemoActive()`: one of the game's cutscenes runs.
    safe fn fn_80020b80(c: &mut Cpu);
    /// `MR::isPlayerDead()`.
    safe fn fn_8004f040(c: &mut Cpu);
    /// `MR::getPlayerPos()`, `MR::getPlayerVelocity()` (pointers to three floats),
    /// `MR::getPlayerUpVec(out)`, `MR::getPlayerFrontVec(out)`.
    safe fn fn_8004f0f0(c: &mut Cpu);
    safe fn fn_8004f280(c: &mut Cpu);
    safe fn fn_8004f3d0(c: &mut Cpu);
    safe fn fn_8004f410(c: &mut Cpu);
    /// `MR::isOnGroundPlayer()`, `MR::isPlayerJumpRising()`, `MR::isPlayerHipDropFalling()`,
    /// `MR::isPlayerSquat()`.
    safe fn fn_8004efa0(c: &mut Cpu);
    safe fn fn_80050420(c: &mut Cpu);
    safe fn fn_8004fdf0(c: &mut Cpu);
    safe fn fn_8004ff30(c: &mut Cpu);
    /// `MR::getPowerStarNum()`: stars collected in the file.
    safe fn fn_80024d50(c: &mut Cpu);
    /// `MR::setPlayerPos(pos)`.
    safe fn fn_8004f180(c: &mut Cpu);
    /// `MR::getSceneController()`, `GameSystemSceneController::isExistRequest(this)`.
    safe fn fn_80056540(c: &mut Cpu);
    safe fn fn_804baf60(c: &mut Cpu);
    /// `LayoutActor::isNerve(this, nerve)`, `LayoutActor::setNerve(this, nerve)`.
    safe fn fn_8047a430(c: &mut Cpu);
    safe fn fn_8047a420(c: &mut Cpu);
}

/// Where the scene controller keeps its scenario select scene, and in it what the warp tool
/// uses too (see `warp.rs`).
const SELECT_SCENE: u32 = 0x138;
const SELECT_LAYOUT: u32 = 0x18;
const LAYOUT_CHOSEN_SCENARIO: u32 = 0x2c;
const LAYOUT_CHOSEN: u32 = 0x34;
const NERVE_WAIT_SELECT: u32 = (-7020i32) as u32;
const NERVE_DECIDE: u32 = (-7012i32) as u32;

/// How long the slide of the second picture in or out takes.
const SLIDE: Duration = Duration::from_millis(450);
/// How long the remote's − (yes) or 2 (no) is held to answer an invitation.
const ANSWER_HOLD: Duration = Duration::from_millis(600);
/// How long the regroup input (1 and − together) is held.
const REGROUP_HOLD: Duration = Duration::from_millis(800);
/// How long a line stays in a player's picture.
const TOAST_TIME: Duration = Duration::from_secs(4);

fn call(c: &mut Cpu, f: fn(&mut Cpu), r3: u32, r4: u32) -> u32 {
    c.r[3] = r3;
    c.r[4] = r4;
    f(c);
    c.r[3]
}

fn yes(c: &mut Cpu, f: fn(&mut Cpu)) -> bool {
    call(c, f, 0, 0) & 0xFF != 0
}

fn read_vec(c: &Cpu, at: u32) -> [f32; 3] {
    if at == 0 || !sb4_runtime::Mem::is_ram(at, 12) {
        return [0.0; 3];
    }
    [c.mem.rf32(at), c.mem.rf32(at + 4), c.mem.rf32(at + 8)]
}

fn read_text(c: &Cpu, at: u32) -> String {
    let mut out = Vec::new();
    if at != 0 {
        while out.len() < 63 && sb4_runtime::Mem::is_ram(at + out.len() as u32, 1) {
            let b = c.mem.r8(at + out.len() as u32);
            if b == 0 {
                break;
            }
            out.push(b);
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Writes `text` with a terminating zero on the guest stack below the frame, at `at`.
fn write_text(c: &mut Cpu, at: u32, text: &str) -> u32 {
    c.mem.write_bytes(at, text.as_bytes());
    c.mem.w8(at + text.len() as u32, 0);
    at
}

/// The game's co-op state: the link, and what each frame needs to remember.
struct Coop {
    link: Option<Link>,
    /// Mario's game: Luigi's game, while it runs, and the saves it was given.
    child: Option<Child>,
    /// Mario's game: how far in the second picture is (0 to 1) and where it is going.
    share: f32,
    sliding_in: bool,
    last_frame: Option<Instant>,
    travel: Travel,
    fader: Fader,
    /// The last state written, to notice changes (a galaxy entered, a cutscene begun).
    last: PlayerState,
    /// Mario's game: the picture's shape before the window was shared, to go back to.
    whole_aspect: Option<f64>,
    /// The scenario select's pick, waiting for the other player ([`travel::Rule::Together`]).
    holding_pick: bool,
    /// A pick this module makes itself (an invitation taken), not to be taken for the player's.
    own_decide: bool,
    /// An invitation shown: when − or 2 began to be held.
    answer_held: Option<(bool, Instant)>,
    regroup_held: Option<Instant>,
    /// The remote buttons this game's player holds now, as last read.
    buttons: u32,
    started: Instant,
    toast_until: Option<Instant>,
}

static COOP: Mutex<Option<Coop>> = Mutex::new(None);
/// This game is Luigi's.
static LUIGI: AtomicBool = AtomicBool::new(false);
/// A star or flag being set because the other game said so: not to be sent back.
static RELAYING: AtomicBool = AtomicBool::new(false);
/// What the window's thread reads without the lock: the music and effects gain, as `f32` bits.
static GAIN: [AtomicU32; 2] = [AtomicU32::new(0x3f80_0000), AtomicU32::new(0x3f80_0000)];

/// What starting Luigi's game takes, kept from the start of this one.
struct Launch {
    settings_file: PathBuf,
    disc: PathBuf,
    nand: PathBuf,
}
static LAUNCH: OnceLock<Launch> = OnceLock::new();

fn settings() -> sb4_settings::CoopSettings {
    SETTINGS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
static SETTINGS: Mutex<sb4_settings::CoopSettings> =
    Mutex::new(sb4_settings::CoopSettings { enabled: true, split: sb4_settings::Split::Auto, travel: sb4_settings::Travel::Invite, player_colours: true, regroup: true, divider: 4 });

/// The co-op settings changed (the settings menu).
pub fn configure(coop: &sb4_settings::CoopSettings) {
    *SETTINGS.lock().unwrap_or_else(|e| e.into_inner()) = coop.clone();
    let luigi = LUIGI.load(Ordering::Relaxed);
    sb4_input::set_coop(coop.enabled && !luigi, with(|c| c.link.is_some()).unwrap_or(false) && !luigi);
    with(|c| c.travel.set_rule(coop.travel));
}

fn with<R>(f: impl FnOnce(&mut Coop) -> R) -> Option<R> {
    COOP.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(f)
}

fn new_state(link: Option<Link>, partner: &'static str, first_id: u32) -> Coop {
    Coop {
        link,
        child: None,
        share: 0.0,
        sliding_in: false,
        last_frame: None,
        travel: Travel::new(settings().travel, partner, first_id),
        fader: Fader::default(),
        last: PlayerState::default(),
        whole_aspect: None,
        holding_pick: false,
        own_decide: false,
        answer_held: None,
        regroup_held: None,
        buttons: 0,
        started: Instant::now(),
        toast_until: None,
    }
}

/// Mario's game, at its start: what a second player's game will need.
pub fn start_host(settings: &sb4_settings::CoopSettings, settings_file: PathBuf, disc: PathBuf, nand: PathBuf) {
    let _ = LAUNCH.set(Launch { settings_file, disc, nand });
    *COOP.lock().unwrap_or_else(|e| e.into_inner()) = Some(new_state(None, "Luigi", 1));
    configure(settings);
}

/// Luigi's game, at its start: joins the link Mario's game made.
pub fn start_luigi(link: &Path, settings: &sb4_settings::CoopSettings) -> Result<(), String> {
    let link = Link::open(link).map_err(|e| format!("--coop-luigi: {e}"))?;
    link.beat();
    LUIGI.store(true, Ordering::Relaxed);
    sb4_render::coop::set_luigi(true);
    *COOP.lock().unwrap_or_else(|e| e.into_inner()) = Some(new_state(Some(link), "Mario", 2));
    configure(settings);
    eprintln!("[coop] playing Luigi beside Mario's game");
    Ok(())
}

/// This game plays Luigi.
pub fn is_luigi() -> bool {
    LUIGI.load(Ordering::Relaxed)
}

/// The gain the co-op mix puts on sounds of `class` (1 with no second player).
pub fn gain(class: Class) -> f32 {
    f32::from_bits(GAIN[class as usize].load(Ordering::Relaxed))
}

/// Luigi's game: the remote Mario's game read from the second gamepad, in place of this
/// game's own input. `None` in Mario's game.
pub fn luigi_remote() -> Option<sb4_input::Remote> {
    if !is_luigi() {
        return None;
    }
    with(|c| {
        let link = c.link.as_ref()?;
        let r = link.shared().remote.read();
        c.buttons = r.buttons;
        Some(sb4_input::Remote { buttons: r.buttons, stick: r.stick, pointer: r.pointer, shake: r.shake, lean: r.lean })
    })
    .flatten()
}

/// Mario's game, after its own remote is read: the second player's goes to Luigi's game, and
/// what Luigi's game asks of that gamepad's motor comes back.
pub fn after_sample(remote: &sb4_input::Remote) {
    with(|c| {
        c.buttons = remote.buttons;
        let Some(link) = c.link.as_ref().filter(|l| l.me() == Player::Mario) else { return };
        if let Some(r) = sb4_input::sample_coop() {
            link.shared().remote.write(&RemoteState { buttons: r.buttons, stick: r.stick, pointer: r.pointer, shake: r.shake, lean: r.lean });
        }
        sb4_input::rumble_second(link.shared().remote.rumble.load(Ordering::Relaxed) != 0);
    });
}

/// Luigi's game: its remote's motor, which shakes the second player's gamepad in Mario's game.
pub fn luigi_rumble(on: bool) -> bool {
    if !is_luigi() {
        return false;
    }
    with(|c| {
        if let Some(link) = &c.link {
            link.shared().remote.rumble.store(on as u32, Ordering::Relaxed);
        }
    });
    true
}

/// `GameDataFunction::isLuigiPlayer()`: yes in Luigi's game, the save's word in Mario's.
#[unsafe(no_mangle)]
pub fn hle_is_luigi_player(c: &mut Cpu) {
    if is_luigi() {
        c.r[3] = 1;
    } else {
        orig_fn_804d3040(c);
    }
}

/// `GameDataFunction::setPowerStar(stage, star)`: a star is collected; the other game marks it
/// collected too.
#[unsafe(no_mangle)]
pub fn hle_set_power_star(c: &mut Cpu) {
    let (stage, star) = (read_text(c, c.r[3]), c.r[4]);
    orig_fn_804d2520(c);
    if !RELAYING.load(Ordering::Relaxed) {
        send(Msg::StarGot { stage, star, grand: false });
    }
}

/// `GameDataFunction::onGameEventFlag(name)`: something opened in the file (a world, a comet, a
/// story step); the other game opens it too.
#[unsafe(no_mangle)]
pub fn hle_on_game_event_flag(c: &mut Cpu) {
    let name = read_text(c, c.r[3]);
    orig_fn_804d2cd0(c);
    if !RELAYING.load(Ordering::Relaxed) && !name.is_empty() {
        send(Msg::EventFlag { name });
    }
}

/// Sends a message to the other game, if there is one.
pub fn send(msg: Msg) {
    with(|c| {
        if let Some(link) = c.link.as_ref().filter(|l| l.partner_alive()) {
            if !link.send(&msg) {
                eprintln!("[coop] the other game's queue is full; {msg:?} is dropped");
            }
        }
    });
}

/// The main loop's frame, after the game's own: everything the two games do together.
pub fn frame(c: &mut Cpu) {
    let mut guard = COOP.lock().unwrap_or_else(|e| e.into_inner());
    let Some(coop) = guard.as_mut() else { return };
    let now = Instant::now();
    let dt = coop.last_frame.map_or(Duration::ZERO, |t| now - t);
    coop.last_frame = Some(now);
    let saved = (c.r[1], c.r[3], c.r[4], c.lr);
    c.r[1] -= 256;
    if is_luigi() {
        luigi_frame(c, coop);
    } else {
        mario_frame(c, coop, dt);
    }
    if coop.link.is_some() {
        together(c, coop, now, dt);
    }
    (c.r[1], c.r[3], c.r[4], c.lr) = saved;
}

/// Mario's game: the second player comes and goes, and the window is shared.
fn mario_frame(c: &mut Cpu, coop: &mut Coop, dt: Duration) {
    match sb4_input::coop_request() {
        sb4_input::CoopRequest::Join if coop.link.is_none() => join(coop),
        sb4_input::CoopRequest::Leave if coop.link.is_some() => leave(coop, "Luigi left"),
        _ => {}
    }
    // Luigi's game ended on its own (closed, crashed).
    if let Some(child) = coop.child.as_mut() {
        if let Ok(Some(status)) = child.try_wait() {
            eprintln!("[coop] Luigi's game ended ({status})");
            coop.child = None;
            leave(coop, "Luigi's game ended");
        }
    }
    // The game draws in the shape of Mario's pane from the slide's start, and in the whole
    // window's again once Luigi's picture is gone.
    let s = settings();
    if coop.sliding_in && coop.whole_aspect.is_none() {
        if let Some((pane, _)) = sb4_render::coop::picture_aspects(s.split, s.divider) {
            coop.whole_aspect = Some(crate::widescreen::aspect());
            crate::widescreen::set_aspect(&c.mem, f64::from(pane));
        }
    } else if !coop.sliding_in && coop.share == 0.0 {
        if let Some(whole) = coop.whole_aspect.take() {
            crate::widescreen::set_aspect(&c.mem, whole);
        }
    }
    let step = dt.as_secs_f32() / SLIDE.as_secs_f32();
    coop.share = if coop.sliding_in { (coop.share + step).min(1.0) } else { (coop.share - step).max(0.0) };
    sb4_render::coop::set_split((coop.share > 0.0).then(|| sb4_render::coop::SplitView {
        share: coop.share,
        split: s.split,
        divider: s.divider,
        colours: s.player_colours,
    }));
    if let Some(link) = &coop.link {
        let (rect, shown) = match sb4_render::coop::second_pane_on_screen() {
            Some(rect) => (rect, coop.share > 0.0 && link.partner_alive()),
            None => (Default::default(), false),
        };
        link.shared().pane.write(rect, shown);
        link.shared().travel.store((s.travel == sb4_settings::Travel::Together) as u32, Ordering::Relaxed);
        // Luigi's picture slides in once his game draws.
        if link.partner_alive() && !coop.sliding_in {
            coop.sliding_in = true;
        }
    } else if coop.share == 0.0 {
        sb4_render::coop::set_split(None);
    }
}

/// Starts Luigi's game.
fn join(coop: &mut Coop) {
    let Some(launch) = LAUNCH.get() else { return };
    let s = settings();
    let Some((width, height)) = sb4_render::coop::second_pane_size(s.split, s.divider) else {
        eprintln!("[coop] two players need the game's window on Windows or Linux");
        return;
    };
    let link_path = sb4_coop::Link::default_path(launch.settings_file.parent().unwrap_or(Path::new(".")));
    let link = match Link::create(&link_path) {
        Ok(link) => link,
        Err(e) => {
            eprintln!("[coop] the link for the second player cannot be made at {}: {e}", link_path.display());
            return;
        }
    };
    // Luigi plays the same file: a copy of the saves as they are now. Stars and flags each
    // game sets from then on are passed to the other.
    let luigi_nand = launch.nand.with_file_name(format!("{}-luigi", launch.nand.file_name().and_then(|n| n.to_str()).unwrap_or("nand")));
    if let Err(e) = copy_dir(&launch.nand, &luigi_nand) {
        eprintln!("[coop] the saves cannot be copied for Luigi ({e}); Luigi starts without them");
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => {
            eprintln!("[coop] this program's path is not known ({e}), so Luigi's game cannot start");
            return;
        }
    };
    let mut command = Command::new(exe);
    command
        .arg("--coop-luigi")
        .arg(link.path())
        .arg("--settings")
        .arg(&launch.settings_file)
        .arg("--disc")
        .arg(&launch.disc)
        .arg("--nand")
        .arg(&luigi_nand)
        // Its picture is made in the shape of its pane, from the start.
        .arg("--window")
        .arg(format!("{width}x{height}"))
        .arg("--aspect")
        .arg(format!("{width}:{height}"));
    match command.spawn() {
        Ok(child) => {
            eprintln!("[coop] Luigi's game started (process {})", child.id());
            coop.child = Some(child);
            coop.link = Some(link);
            coop.sliding_in = false;
            sb4_input::set_coop(true, true);
        }
        Err(e) => eprintln!("[coop] Luigi's game cannot start: {e}"),
    }
}

/// Ends Luigi's game, and slides his picture away.
fn leave(coop: &mut Coop, why: &str) {
    if let Some(link) = coop.link.take() {
        link.shared().leave.store(1, Ordering::Release);
        link.shared().pane.write(Default::default(), false);
        for d in coop.travel.partner_left() {
            if let Do::Go { stage, scenario } = d {
                crate::warp::go(&stage, scenario);
            }
        }
        // Luigi's game has a moment to end by itself; the link is gone with it.
        let child = coop.child.take();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            if let Some(mut child) = child {
                if child.try_wait().ok().flatten().is_none() {
                    let _ = child.kill();
                }
                let _ = child.wait();
            }
            drop(link);
        });
    }
    coop.sliding_in = false;
    sb4_input::set_coop(settings().enabled, false);
    crate::partner::gone();
    sb4_render::coop::notice(Some(why.to_string()), false);
    coop.toast_until = Some(Instant::now() + TOAST_TIME);
    for class in [Class::Music, Class::Effects] {
        GAIN[class as usize].store(1f32.to_bits(), Ordering::Relaxed);
    }
    eprintln!("[coop] {why}");
}

/// Luigi's game: follows Mario's window, and ends with it.
fn luigi_frame(_c: &mut Cpu, coop: &mut Coop) {
    let Some(link) = &coop.link else { return };
    if link.shared().leave.load(Ordering::Acquire) != 0 || !link.partner_alive() && coop.started.elapsed() > Duration::from_secs(10) {
        eprintln!("[coop] Mario's game asks Luigi's to end, or is gone");
        sb4_render::exit(0);
    }
    let (rect, shown) = link.shared().pane.read();
    sb4_render::coop::follow(shown.then_some(rect));
    sb4_render::coop::set_partner_in_front(link.theirs().flags.load(Ordering::Relaxed) & flag::FOCUSED != 0);
}

/// What a game's player is doing, from the game's own answers.
fn observe(c: &mut Cpu) -> PlayerState {
    let mut s = PlayerState::default();
    let controller = call(c, fn_80056540, 0, 0);
    let loading = controller != 0 && call(c, fn_804baf60, controller, 0) & 0xFF != 0;
    if loading {
        s.flags |= flag::LOADING;
        return s;
    }
    if yes(c, fn_80056830) {
        s.flags |= flag::TITLE;
        return s;
    }
    let ship = yes(c, fn_80056a20);
    let map = yes(c, fn_80056a30);
    s.flags |= if ship { flag::ON_SHIP } else if map { flag::WORLD_MAP } else { flag::IN_STAGE };
    let name = call(c, fn_80056550, 0, 0);
    s.stage = read_text(c, name);
    s.scenario = call(c, fn_800564c0, 0, 0);
    if s.stage.is_empty() || s.stage.starts_with("Title") {
        s.flags = flag::TITLE;
        return s;
    }
    s.flags |= flag::IN_GAME;
    if selecting(c) {
        s.flags |= flag::SELECTING;
    }
    if yes(c, fn_80020b80) {
        s.flags |= flag::CUTSCENE;
    }
    s.stars = call(c, fn_80024d50, 0, 0);
    if !crate::warp::mario_is_there(c) {
        return s;
    }
    if yes(c, fn_8004f040) {
        s.flags |= flag::DEAD;
    }
    let pos = call(c, fn_8004f0f0, 0, 0);
    s.pos = read_vec(c, pos);
    let vel = call(c, fn_8004f280, 0, 0);
    s.velocity = read_vec(c, vel);
    let out = c.r[1] + 32;
    call(c, fn_8004f3d0, out, 0);
    s.up = read_vec(c, out);
    call(c, fn_8004f410, out, 0);
    s.front = read_vec(c, out);
    let speed = (s.velocity[0].powi(2) + s.velocity[1].powi(2) + s.velocity[2].powi(2)).sqrt();
    let ground = yes(c, fn_8004efa0);
    s.anim = if yes(c, fn_8004fdf0) {
        "HipDrop"
    } else if yes(c, fn_8004ff30) {
        "Squat"
    } else if yes(c, fn_80050420) {
        "Jump"
    } else if !ground {
        "Fall"
    } else if speed > 9.0 {
        "Run"
    } else if speed > 0.5 {
        "Walk"
    } else {
        "Wait"
    }
    .to_string();
    s
}

/// The scenario select's layout, while it is open.
fn select_layout(c: &mut Cpu) -> Option<u32> {
    let controller = call(c, fn_80056540, 0, 0);
    if controller == 0 {
        return None;
    }
    let scene = c.mem.r32(controller + SELECT_SCENE);
    if scene == 0 || !sb4_runtime::Mem::is_ram(scene + SELECT_LAYOUT, 4) {
        return None;
    }
    Some(c.mem.r32(scene + SELECT_LAYOUT)).filter(|&l| l != 0 && sb4_runtime::Mem::is_ram(l, 0x40))
}

fn selecting(c: &mut Cpu) -> bool {
    let Some(layout) = select_layout(c) else { return false };
    let wait = c.r[13].wrapping_add(NERVE_WAIT_SELECT);
    call(c, fn_8047a430, layout, wait) & 0xFF != 0
}

/// The player's pick of a star in the scenario select, just made: `(scenario)`.
fn picked(c: &mut Cpu) -> Option<u32> {
    let layout = select_layout(c)?;
    let decide = c.r[13].wrapping_add(NERVE_DECIDE);
    (call(c, fn_8047a430, layout, decide) & 0xFF != 0 && c.mem.r8(layout + LAYOUT_CHOSEN) != 0).then(|| c.mem.r32(layout + LAYOUT_CHOSEN_SCENARIO))
}

/// Puts the scenario select back to waiting for a pick.
fn unpick(c: &mut Cpu) {
    if let Some(layout) = select_layout(c) {
        c.mem.w8(layout + LAYOUT_CHOSEN, 0);
        let wait = c.r[13].wrapping_add(NERVE_WAIT_SELECT);
        call(c, fn_8047a420, layout, wait);
    }
}

/// Makes the pick in the open scenario select, as a click on the star would.
fn repick(c: &mut Cpu, scenario: u32) -> bool {
    let Some(layout) = select_layout(c) else { return false };
    c.mem.w32(layout + LAYOUT_CHOSEN_SCENARIO, scenario);
    c.mem.w8(layout + LAYOUT_CHOSEN, 1);
    let decide = c.r[13].wrapping_add(NERVE_DECIDE);
    call(c, fn_8047a420, layout, decide);
    true
}

/// What both games do each frame while they play together.
fn together(c: &mut Cpu, coop: &mut Coop, now: Instant, dt: Duration) {
    let Some(link) = coop.link.as_ref() else { return };
    let me = link.me();
    link.beat();
    let state = observe(c);
    // Music is claimed by entering a galaxy or a cutscene.
    let entered = state.has(flag::IN_STAGE) && (!coop.last.has(flag::IN_STAGE) || state.stage != coop.last.stage);
    let scene = state.has(flag::CUTSCENE) && !coop.last.has(flag::CUTSCENE);
    if entered || scene {
        link.mine().music_claim.store(sb4_coop::link::now_ms(), Ordering::Release);
    }
    let focused = sb4_render::coop::focused();
    link.mine().write(&PlayerState { flags: state.flags | if focused { flag::FOCUSED } else { 0 }, ..state.clone() });
    let partner = link.partner_alive().then(|| link.theirs().read());
    let rule = if link.shared().travel.load(Ordering::Relaxed) != 0 { travel::Rule::Together } else { travel::Rule::Invite };
    coop.travel.set_rule(rule);
    let elapsed = now - coop.started;

    // Messages from the other game.
    let mut todo = coop.travel.tick(elapsed);
    while let Some(msg) = link.receive() {
        match &msg {
            Msg::StarGot { stage, star, .. } => {
                let name = write_text(c, c.r[1] + 64, stage);
                RELAYING.store(true, Ordering::Relaxed);
                c.r[3] = name;
                c.r[4] = *star;
                orig_fn_804d2520(c);
                RELAYING.store(false, Ordering::Relaxed);
                todo.push(Do::Toast(format!("{} got a Power Star!", me.other().name())));
            }
            Msg::EventFlag { name } => {
                let at = write_text(c, c.r[1] + 64, name);
                RELAYING.store(true, Ordering::Relaxed);
                c.r[3] = at;
                orig_fn_804d2cd0(c);
                RELAYING.store(false, Ordering::Relaxed);
            }
            Msg::Hit { kind, from } => crate::partner::hit(c, *kind, *from),
            Msg::Regroup { pos, .. } => {
                if crate::warp::mario_is_there(c) && !state.has(flag::CUTSCENE) {
                    let at = c.r[1] + 32;
                    for (i, v) in pos.iter().enumerate() {
                        c.mem.wf32(at + 4 * i as u32, *v);
                    }
                    call(c, fn_8004f180, at, 0);
                }
            }
            Msg::Toast { text } => todo.push(Do::Toast(text.clone())),
            Msg::Travel { .. } | Msg::Answer { .. } | Msg::Withdraw { .. } => todo.extend(coop.travel.receive(elapsed, &msg)),
        }
    }

    // This player's own pick of a star.
    if let Some(scenario) = picked(c) {
        if std::mem::take(&mut coop.own_decide) {
            // (Ours: an invitation taken, or a waited pick let go.)
        } else if !coop.holding_pick {
            let partner_here = partner.as_ref().is_some_and(|p| p.has(flag::IN_GAME));
            todo.extend(coop.travel.pick(elapsed, &state.stage, scenario, partner_here));
        }
    } else if coop.holding_pick && !state.has(flag::SELECTING) {
        // Left the select while the pick waited.
        coop.holding_pick = false;
        todo.extend(coop.travel.backed_out());
    }

    // Answering an invitation: hold − for yes, 2 for no.
    let answering = sb4_render::coop::asking();
    let pressed = |bit: u32| coop.buttons & bit != 0;
    let choice = if pressed(sb4_input::button::MINUS) && !pressed(sb4_input::button::ONE) {
        Some(true)
    } else if pressed(sb4_input::button::TWO) {
        Some(false)
    } else {
        None
    };
    match (answering, choice, coop.answer_held) {
        (true, Some(c1), Some((c0, since))) if c1 == c0 && now - since >= ANSWER_HOLD => {
            coop.answer_held = None;
            todo.extend(coop.travel.answer(c1));
        }
        (true, Some(c1), Some((c0, _))) if c1 == c0 => {}
        (true, Some(c1), _) => coop.answer_held = Some((c1, now)),
        _ => coop.answer_held = None,
    }

    // Regroup: hold 1 and − together to go to the other player, in the same galaxy.
    let regroup = settings().regroup && pressed(sb4_input::button::ONE) && pressed(sb4_input::button::MINUS);
    match (regroup, coop.regroup_held) {
        (true, Some(since)) if now - since >= REGROUP_HOLD => {
            coop.regroup_held = None;
            match &partner {
                Some(p) if p.same_place(&state) && !p.has(flag::DEAD) => {
                    // This game moves its own player, a little above the other, so the move
                    // is seen at once and nobody lands inside the other.
                    let at = c.r[1] + 32;
                    let lift = [p.pos[0] + p.up[0] * 120.0, p.pos[1] + p.up[1] * 120.0, p.pos[2] + p.up[2] * 120.0];
                    for (i, v) in lift.iter().enumerate() {
                        c.mem.wf32(at + 4 * i as u32, *v);
                    }
                    call(c, fn_8004f180, at, 0);
                }
                _ => todo.push(Do::Toast(format!("{} is not in this galaxy", me.other().name()))),
            }
        }
        (true, Some(_)) => {}
        (true, None) => coop.regroup_held = Some(now),
        (false, _) => coop.regroup_held = None,
    }

    for d in todo {
        match d {
            Do::Send(msg) => {
                if !link.send(&msg) {
                    eprintln!("[coop] the other game's queue is full; {msg:?} is dropped");
                }
            }
            Do::Go { stage, scenario } => {
                if coop.holding_pick && stage == state.stage {
                    // The waited pick, let go.
                    coop.holding_pick = false;
                    coop.own_decide = true;
                    repick(c, scenario);
                } else if state.has(flag::SELECTING) && stage == state.stage {
                    coop.own_decide = true;
                    repick(c, scenario);
                } else if !(state.has(flag::IN_STAGE) && stage == state.stage && scenario == state.scenario) {
                    coop.holding_pick = false;
                    crate::warp::go(&stage, scenario);
                }
                sb4_render::coop::notice(None, true);
            }
            Do::Wait { .. } => {
                coop.holding_pick = true;
                unpick(c);
                sb4_render::coop::notice(Some(format!("Waiting for {}…  (B to choose again)", me.other().name())), true);
            }
            Do::Cancel => {
                coop.holding_pick = false;
                unpick(c);
                sb4_render::coop::notice(None, true);
            }
            Do::Show { stage, scenario, question } => {
                let place = galaxy_name(&stage);
                let what = if question { "wants to go to" } else { "is heading to" };
                sb4_render::coop::notice(Some(format!("{} {what} {place}, star {scenario}.  Hold − to join · hold 2 to stay", me.other().name())), true);
            }
            Do::Unshow => sb4_render::coop::notice(None, true),
            Do::Toast(text) => {
                sb4_render::coop::notice(Some(text), false);
                coop.toast_until = Some(now + TOAST_TIME);
            }
        }
    }
    // While a pick waits, the select is kept from taking a new one by itself: B goes back.
    if coop.holding_pick && state.has(flag::SELECTING) && pressed(sb4_input::button::B) {
        coop.holding_pick = false;
        for d in coop.travel.backed_out() {
            if let Do::Send(m) = d {
                let _ = link.send(&m);
            }
        }
        sb4_render::coop::notice(None, true);
    }
    if coop.toast_until.is_some_and(|until| now >= until) {
        coop.toast_until = None;
        sb4_render::coop::notice(None, false);
    }

    // The music.
    let claims = [0, 1].map(|i| link.shared().players[i].music_claim.load(Ordering::Acquire));
    let cut = sb4_render::coop::cut().unwrap_or(Cut::TopBottom);
    let target = music::target(me, &state, partner.as_ref(), claims, cut);
    let mix: Mix = coop.fader.step(target, dt);
    GAIN[Class::Music as usize].store(mix.music.to_bits(), Ordering::Relaxed);
    GAIN[Class::Effects as usize].store(mix.effects.to_bits(), Ordering::Relaxed);
    sb4_render::coop::set_pan(mix.pan);

    // The other player in this player's world.
    let near = partner.filter(|p| p.same_place(&state) && !state.has(flag::CUTSCENE) && !p.has(flag::LOADING));
    crate::partner::update(c, me.other(), near.as_ref());
    coop.last = state;
}

/// A galaxy's name for the lines shown: its folder's, words apart ("SkyStationGalaxy" → "Sky
/// Station Galaxy").
fn galaxy_name(stage: &str) -> String {
    let mut out = String::new();
    for (i, ch) in stage.chars().enumerate() {
        if i > 0 && ch.is_uppercase() {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    if to.exists() {
        std::fs::remove_dir_all(to)?;
    }
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn galaxy_names_read_as_words() {
        assert_eq!(galaxy_name("SkyStationGalaxy"), "Sky Station Galaxy");
    }

    #[test]
    fn saves_are_copied_whole() {
        let dir = std::env::temp_dir().join(format!("sb4-coop-copy-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::write(dir.join("a/b/GameData.bin"), b"save").unwrap();
        copy_dir(&dir.join("a"), &dir.join("c")).unwrap();
        assert_eq!(std::fs::read(dir.join("c/b/GameData.bin")).unwrap(), b"save");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
