//! Who goes where when one player picks a galaxy's star.
//!
//! With [`Rule::Invite`] the player who picks goes at once and the other is invited: a banner
//! in their picture says where, and holding A for a moment within [`ANSWER_TIME`] takes them
//! to the same star. With [`Rule::Together`] the pick waits ("Waiting for Luigi…") until the
//! other player says yes, and both go; a no, or no answer in time, cancels it and the player
//! who picked is back at the choice of star.
//!
//! This is the bookkeeping only: the game side tells [`Travel`] what its player did and what
//! the other game sent, and does what the returned [`Do`]s say.

use crate::msg::Msg;
use std::time::Duration;

pub use sb4_settings::Travel as Rule;

/// How long an invitation or a question stays open.
pub const ANSWER_TIME: Duration = Duration::from_secs(12);

/// Something the game side is to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    /// Send this to the other game.
    Send(Msg),
    /// Go to this galaxy's star now (this player's pick, or an invitation taken).
    Go { stage: String, scenario: u32 },
    /// Keep this player's pick waiting at the choice of star (show "Waiting for …").
    Wait { stage: String, scenario: u32 },
    /// Undo this player's pick: back to the choice of star.
    Cancel,
    /// Show the other player's invitation or question in this player's picture, until
    /// [`Do::Unshow`].
    Show { stage: String, scenario: u32, question: bool },
    Unshow,
    /// A line in this player's picture.
    Toast(String),
}

#[derive(Clone, Debug)]
struct Asked {
    id: u32,
    stage: String,
    scenario: u32,
    at: Duration,
}

/// One game's side of travelling together.
#[derive(Debug)]
pub struct Travel {
    rule: Rule,
    partner: &'static str,
    next_id: u32,
    /// This player's pick that waits for the other's yes ([`Rule::Together`]).
    mine: Option<Asked>,
    /// The other player's invitation or question, while it is open.
    theirs: Option<(Asked, bool)>,
}

impl Travel {
    /// `partner`: the other player's name, for the lines shown. `first_id` keeps the two games'
    /// ids apart (Mario's odd, Luigi's even).
    pub fn new(rule: Rule, partner: &'static str, first_id: u32) -> Self {
        Travel { rule, partner, next_id: first_id, mine: None, theirs: None }
    }

    pub fn set_rule(&mut self, rule: Rule) {
        self.rule = rule;
    }

    /// Whether this player's pick is waiting for the other player.
    pub fn waiting(&self) -> bool {
        self.mine.is_some()
    }

    /// This player picked a star. `partner_here`: the other game is running and in a file.
    pub fn pick(&mut self, now: Duration, stage: &str, scenario: u32, partner_here: bool) -> Vec<Do> {
        let mut out = self.withdraw_mine();
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(2);
        let send = Do::Send(Msg::Travel { id, stage: stage.into(), scenario });
        if !partner_here {
            out.push(Do::Go { stage: stage.into(), scenario });
            return out;
        }
        match self.rule {
            Rule::Invite => out.extend([send, Do::Go { stage: stage.into(), scenario }]),
            Rule::Together => {
                self.mine = Some(Asked { id, stage: stage.into(), scenario, at: now });
                out.extend([send, Do::Wait { stage: stage.into(), scenario }]);
            }
        }
        out
    }

    /// This player left the choice of star themselves while their pick waited.
    pub fn backed_out(&mut self) -> Vec<Do> {
        self.withdraw_mine()
    }

    fn withdraw_mine(&mut self) -> Vec<Do> {
        self.mine.take().map(|m| vec![Do::Send(Msg::Withdraw { id: m.id })]).unwrap_or_default()
    }

    /// This player answered the other's invitation or question (held A: yes; B: no).
    pub fn answer(&mut self, yes: bool) -> Vec<Do> {
        let Some((asked, question)) = self.theirs.take() else { return Vec::new() };
        let mut out = vec![Do::Unshow, Do::Send(Msg::Answer { id: asked.id, yes })];
        if yes {
            // A pick of this player's own that waited is given up for the other's.
            out.extend(self.withdraw_mine());
            if !question {
                out.push(Do::Go { stage: asked.stage, scenario: asked.scenario });
            } else {
                // Both go once the asker hears the yes; this player goes now too.
                out.push(Do::Go { stage: asked.stage, scenario: asked.scenario });
            }
        }
        out
    }

    /// A message from the other game.
    pub fn receive(&mut self, now: Duration, msg: &Msg) -> Vec<Do> {
        match msg {
            Msg::Travel { id, stage, scenario } => {
                let question = self.rule == Rule::Together;
                // Two picks at once, both waiting: the earlier id (Mario's, odd) wins.
                if let Some(mine) = &self.mine {
                    if mine.id % 2 == 1 {
                        return vec![Do::Send(Msg::Answer { id: *id, yes: false })];
                    }
                    let mut out = self.withdraw_mine();
                    out.push(Do::Cancel);
                    self.theirs = Some((Asked { id: *id, stage: stage.clone(), scenario: *scenario, at: now }, question));
                    out.push(Do::Show { stage: stage.clone(), scenario: *scenario, question });
                    return out;
                }
                self.theirs = Some((Asked { id: *id, stage: stage.clone(), scenario: *scenario, at: now }, question));
                vec![Do::Show { stage: stage.clone(), scenario: *scenario, question }]
            }
            Msg::Answer { id, yes } => match &self.mine {
                Some(mine) if mine.id == *id => {
                    let mine = self.mine.take().unwrap();
                    if *yes {
                        vec![Do::Go { stage: mine.stage, scenario: mine.scenario }]
                    } else {
                        vec![Do::Cancel, Do::Toast(format!("{} would rather stay", self.partner))]
                    }
                }
                // An answer to an invitation: nothing waits on it; a no is only said.
                _ if !*yes => vec![Do::Toast(format!("{} stays where they are", self.partner))],
                _ => Vec::new(),
            },
            Msg::Withdraw { id } => match &self.theirs {
                Some((asked, _)) if asked.id == *id => {
                    self.theirs = None;
                    vec![Do::Unshow]
                }
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    /// Time has passed: what was asked too long ago is given up.
    pub fn tick(&mut self, now: Duration) -> Vec<Do> {
        let mut out = Vec::new();
        if self.mine.as_ref().is_some_and(|m| now.saturating_sub(m.at) >= ANSWER_TIME) {
            out.extend(self.withdraw_mine());
            out.extend([Do::Cancel, Do::Toast(format!("{} did not answer", self.partner))]);
        }
        if self.theirs.as_ref().is_some_and(|(a, _)| now.saturating_sub(a.at) >= ANSWER_TIME) {
            let (asked, _) = self.theirs.take().unwrap();
            out.extend([Do::Unshow, Do::Send(Msg::Answer { id: asked.id, yes: false })]);
        }
        out
    }

    /// The other game is gone: nothing waits for it any more.
    pub fn partner_left(&mut self) -> Vec<Do> {
        let mut out = Vec::new();
        if let Some(mine) = self.mine.take() {
            out.push(Do::Go { stage: mine.stage, scenario: mine.scenario });
        }
        if self.theirs.take().is_some() {
            out.push(Do::Unshow);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: Duration = Duration::ZERO;
    fn sent(d: &[Do]) -> Vec<Msg> {
        d.iter().filter_map(|d| if let Do::Send(m) = d { Some(m.clone()) } else { None }).collect()
    }
    fn go(d: &[Do]) -> bool {
        d.iter().any(|d| matches!(d, Do::Go { .. }))
    }

    #[test]
    fn an_invitation_goes_at_once_and_can_be_taken() {
        let (mut m, mut l) = (Travel::new(Rule::Invite, "Luigi", 1), Travel::new(Rule::Invite, "Mario", 2));
        let d = m.pick(T0, "SkyStationGalaxy", 1, true);
        assert!(go(&d));
        let shown = l.receive(T0, &sent(&d)[0]);
        assert!(matches!(&shown[0], Do::Show { question: false, .. }));
        let a = l.answer(true);
        assert!(go(&a));
        assert!(m.receive(T0, &sent(&a)[0]).is_empty());
    }

    #[test]
    fn together_waits_for_a_yes_and_a_no_cancels() {
        let (mut m, mut l) = (Travel::new(Rule::Together, "Luigi", 1), Travel::new(Rule::Together, "Mario", 2));
        let d = m.pick(T0, "SkyStationGalaxy", 1, true);
        assert!(!go(&d) && m.waiting());
        l.receive(T0, &sent(&d)[0]);
        let no = l.answer(false);
        let back = m.receive(T0, &sent(&no)[0]);
        assert_eq!(back[0], Do::Cancel);
        assert!(!m.waiting());

        let d = m.pick(T0, "SkyStationGalaxy", 2, true);
        l.receive(T0, &sent(&d)[0]);
        let yes = l.answer(true);
        assert!(go(&yes));
        assert!(go(&m.receive(T0, &sent(&yes)[0])));
    }

    #[test]
    fn unanswered_picks_and_invitations_run_out() {
        let (mut m, mut l) = (Travel::new(Rule::Together, "Luigi", 1), Travel::new(Rule::Together, "Mario", 2));
        let d = m.pick(T0, "A", 1, true);
        l.receive(T0, &sent(&d)[0]);
        assert!(m.tick(ANSWER_TIME / 2).is_empty());
        assert!(m.tick(ANSWER_TIME).contains(&Do::Cancel));
        assert!(l.tick(ANSWER_TIME).contains(&Do::Unshow));
    }

    #[test]
    fn crossing_picks_go_to_mario() {
        let (mut m, mut l) = (Travel::new(Rule::Together, "Luigi", 1), Travel::new(Rule::Together, "Mario", 2));
        let dm = m.pick(T0, "A", 1, true);
        let dl = l.pick(T0, "B", 1, true);
        // Mario's game refuses Luigi's; Luigi's gives its own up and shows Mario's.
        assert_eq!(sent(&m.receive(T0, &sent(&dl)[0])), vec![Msg::Answer { id: 2, yes: false }]);
        let r = l.receive(T0, &sent(&dm)[0]);
        assert!(r.contains(&Do::Cancel) && r.iter().any(|d| matches!(d, Do::Show { .. })));
    }

    #[test]
    fn alone_a_pick_just_goes() {
        let mut m = Travel::new(Rule::Together, "Luigi", 1);
        assert_eq!(m.pick(T0, "A", 1, false), vec![Do::Go { stage: "A".into(), scenario: 1 }]);
    }
}
