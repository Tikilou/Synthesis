// SPDX-License-Identifier: AGPL-3.0-only
//! Native input/score chain. The lesson adapter supplies song time and
//! selected-track states. Physical audio ownership remains separate.
use crate::native_score::{Ledger, Note};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    pub pitch: i16,
    pub channel: u8,
    pub consumed: bool,
    pub matched: bool,
}
impl Held {
    fn key(&self) -> (i16, u8, bool) {
        (self.pitch, self.channel, self.consumed)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Input {
    pub status: u8,
    pub data1: u8,
    pub data2: u8,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Attack(Input, i64),
    Off(Input),
    Gate(i64),
    Score(usize, i64, u32, f64),
    Wrong,
    Release(i16, u8, i64),
    Send(Input),
}
#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub mode: u8,
    pub practice: bool,
    pub concurrent: bool,
    pub first: i64,
    pub wide: i64,
    pub narrow: i64,
    pub mask: u8,
    pub low: i16,
    pub high: i16,
    pub base: u32,
}
impl Config {
    fn wait(self) -> bool {
        self.mode == 1 && self.practice
    }
    fn gate(self) -> bool {
        self.wait() && self.concurrent
    }
    fn eligible(self, hand: u8) -> bool {
        (hand == 1 && self.mask & 2 != 0) || (hand == 2 && self.mask & 1 != 0)
    }
}
pub struct Chain {
    pub ledger: Ledger,
    pub held: Vec<Held>,
    pub config: Config,
    pub cursor: usize,
    hands: Vec<u8>,
    last_channel: u8,
}
impl Chain {
    pub fn new(notes: impl IntoIterator<Item = (Note, u8, u8)>, config: Config) -> Self {
        let v = notes.into_iter().collect::<Vec<_>>();
        let mut ledger = Ledger::new(v.iter().map(|n| n.0), config.mode == 1);
        for (r, n) in ledger.records.iter_mut().zip(&v) {
            r.state = n.2;
        }
        Self {
            ledger,
            held: Vec::new(),
            config,
            cursor: 0,
            hands: v.iter().map(|n| n.1).collect(),
            last_channel: 0,
        }
    }
    /// Unmatched held keys freeze strict melody practice unless the pitch
    /// is currently sounding in the selected score range.
    pub(crate) fn strict_transport_blocked(&self, at: i64, enabled: bool) -> bool {
        enabled
            && self.config.wait()
            && self.held.iter().filter(|h| !h.matched).any(|h| {
                !self
                    .ledger
                    .records
                    .iter()
                    .enumerate()
                    .skip(self.cursor)
                    .take_while(|(_, r)| r.note.start <= at)
                    .any(|(i, r)| {
                        r.note.pitch == h.pitch
                            && at <= r.note.end
                            && self.config.eligible(self.hands[i])
                    })
            })
    }
    pub fn cap_transport(&self, at: i64, delta: i64, budget: i64, loop_end: Option<i64>) -> i64 {
        crate::melody_concurrent::TransportWindow {
            at,
            delta,
            budget,
            mask: self.config.mask,
            practice: self.config.wait(),
            range: (self.config.low, self.config.high),
            loop_end,
        }
        .cap_records(
            self.ledger
                .records
                .iter()
                .zip(&self.hands)
                .skip(self.cursor)
                .map(|(r, &h)| (r.note.start, r.note.pitch, h, r.state)),
        )
    }
    pub fn advance_states(&mut self, at: i64, loop_end: Option<i64>) {
        self.advance_states_report(at, loop_end, |_| {});
    }
    pub fn advance_states_report(
        &mut self,
        at: i64,
        loop_end: Option<i64>,
        mut missed: impl FnMut(usize),
    ) {
        let window = crate::melody_concurrent::StateWindow {
            at,
            mask: self.config.mask,
            practice: self.config.wait(),
            loop_end,
            wide: self.config.wide,
            narrow: self.config.narrow,
        };
        let mut prefix = true;
        for i in self.cursor..self.ledger.records.len() {
            let r = self.ledger.records[i];
            let state = window.transition(r.note.start, self.hands[i], r.state);
            if state == 3 && r.state != 3 {
                self.ledger.miss(i, self.config.base);
                missed(i);
            } else {
                self.ledger.records[i].state = state;
            }
            if r.note.start > at.saturating_add(window.wide) {
                break;
            }
            prefix &= r.note.start.saturating_add(window.wide.saturating_mul(4)) <= at
                && r.note.end <= at;
            if prefix {
                self.cursor = i + 1;
            }
        }
    }
    fn expected_notes(&self) -> Vec<crate::native_score_result::ExpectedNote> {
        use crate::native_score_result::ExpectedNote;
        self.ledger
            .records
            .iter()
            .zip(&self.hands)
            .map(|(r, &hand)| ExpectedNote {
                start: r.note.start,
                end: r.note.end,
                pitch: i32::from(r.note.pitch),
                hand,
            })
            .collect()
    }
    pub fn final_result(
        &self,
        elapsed: i64,
        length: i64,
    ) -> crate::native_score_result::FinalResult {
        use crate::native_score_result::{expected_duration, score_key};
        let notes = self.expected_notes();
        let mut result = self.ledger.final_result(
            self.config.mode,
            expected_duration(&notes, self.config.mask),
            elapsed,
            length,
        );
        result.prepared_key = Some(score_key(&notes, self.config.mask, self.config.mode == 1));
        result
    }
    pub fn clear_held(&mut self) {
        self.held.clear();
    }
    fn add(&mut self, h: Held) {
        let i = self.held.partition_point(|x| x.key() <= h.key());
        self.held.insert(i, h);
    }
    fn hit(&mut self, i: usize, at: i64, acc: f64, out: &mut Vec<Action>) {
        if self.ledger.hit(i, at, self.config.base, acc) {
            out.push(Action::Score(i, at, self.config.base, acc));
        }
    }
    fn wrong(&mut self, out: &mut Vec<Action>) {
        self.ledger.wrong();
        out.push(Action::Wrong);
    }
    fn gate(&mut self, at: i64, out: &mut Vec<Action>) {
        out.push(Action::Gate(at));
        let mut candidates = Vec::new();
        for (i, r) in self.ledger.records.iter().enumerate().skip(self.cursor) {
            let p = r.note.pitch;
            if !(self.config.low..=self.config.high).contains(&p) {
                continue;
            }
            if self.config.eligible(self.hands[i]) && r.state == 0 {
                break;
            }
            if r.state == 1 && r.note.start >= at {
                candidates.push(i);
            }
        }
        candidates.sort_by_key(|&i| self.ledger.records[i].note.start);
        let mut replacements = Vec::with_capacity(candidates.len());
        for &i in &candidates {
            let n = self.ledger.records[i].note;
            let Some(h) = self.held.iter().find(|h| h.pitch == n.pitch && !h.consumed) else {
                return;
            };
            replacements.push(Held {
                pitch: n.pitch,
                channel: n.channel,
                consumed: false,
                matched: h.matched,
            });
        }
        for i in candidates {
            self.hit(i, at, 1., out);
        }
        replacements.sort_by_key(Held::key);
        for h in replacements {
            if let Some(i) = self.held.iter().position(|x| x.key() == h.key()) {
                self.held.remove(i);
                self.add(Held {
                    consumed: true,
                    ..h
                });
            }
        }
    }
    fn attack(&mut self, input: Input, at: i64, out: &mut Vec<Action>) {
        out.push(Action::Attack(input, at));
        let p = i16::from(input.data1);
        let mut window = self.config.wide;
        let mut candidates = Vec::new();
        for (i, r) in self.ledger.records.iter().enumerate().skip(self.cursor) {
            let n = r.note;
            if r.state == 1 {
                window = self.config.narrow;
            }
            if at < n.start.saturating_sub(window) {
                break;
            }
            if self.config.eligible(self.hands[i])
                && r.state < 2
                && at <= n.start.saturating_add(window)
                && n.pitch == p
            {
                candidates.push((at.abs_diff(n.start), i));
            }
        }
        candidates.sort_unstable();
        let count = candidates.len();
        if let Some(&(d0, i0)) = candidates.first() {
            let start0 = self.ledger.records[i0].note.start;
            for (d, i) in candidates {
                let n = self.ledger.records[i].note;
                if d > d0.saturating_add(self.config.narrow.max(0) as u64)
                    || (!self.config.wait() && n.start != start0)
                {
                    break;
                }
                self.last_channel = n.channel;
                self.add(Held {
                    pitch: p,
                    channel: n.channel,
                    consumed: false,
                    matched: true,
                });
                if self.config.gate() {
                    self.gate(at, out);
                } else {
                    self.hit(
                        i,
                        at,
                        if self.config.wait() {
                            1.
                        } else {
                            crate::praise::accuracy(d as f64, self.config.wide as f64)
                        },
                        out,
                    );
                }
            }
        } else {
            self.add(Held {
                pitch: p,
                channel: self.last_channel,
                consumed: true,
                matched: false,
            });
            if at >= self.config.first
                && !self
                    .ledger
                    .records
                    .iter()
                    .enumerate()
                    .skip(self.cursor)
                    .take_while(|(_, r)| r.note.start <= at)
                    .any(|(i, r)| {
                        r.note.pitch == p
                            && self.config.eligible(self.hands[i])
                            && r.note.start <= at
                            && at <= r.note.end
                    })
            {
                self.wrong(out);
            }
        }
        self.ledger.count_press(count);
    }
    fn release(&mut self, input: Input, at: i64, all: bool, out: &mut Vec<Action>) {
        out.push(Action::Off(input));
        let mut retained = Vec::with_capacity(self.held.len());
        for h in std::mem::take(&mut self.held) {
            if !all && h.pitch != i16::from(input.data1) {
                retained.push(h);
                continue;
            }
            out.push(Action::Send(Input {
                status: 0x80 | h.channel,
                data1: h.pitch as u8,
                data2: 0,
            }));
            if self.config.gate() && !h.consumed && !h.matched && at >= self.config.first {
                self.wrong(out);
            } else {
                out.push(Action::Release(h.pitch, h.channel, at));
                self.ledger.release(h.pitch, h.channel, at);
            }
        }
        self.held = retained;
        if all {
            out.push(Action::Send(input));
        }
    }
    /// All events in one dispatch use the same transport snapshot. The
    /// native gate runs after each accepted candidate AND once at batch end.
    /// Unsupported messages are not fabricated as note attacks.
    pub fn event(&mut self, e: Input, at: i64, out: &mut Vec<Action>) {
        match e.status & 0xf0 {
            0x80 => self.release(e, at, false, out),
            0x90 if e.data2 == 0 => self.release(e, at, false, out),
            0x90 => self.attack(e, at, out),
            0xb0 if e.data1 == 123 => self.release(e, at, true, out),
            _ => {}
        }
    }
    pub fn finish_batch(&mut self, at: i64, out: &mut Vec<Action>) {
        if self.config.gate() {
            self.gate(at, out);
        }
    }
}
