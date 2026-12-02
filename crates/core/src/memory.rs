//! Memorising passages: when each one is next due, and how a recall reveals it.
//!
//! Scheduling is FSRS-6 with its default weights, ported from Store the Word's scheduler (itself
//! a port of ts-fsrs 5.4.1, MIT-licensed: see `LICENSES/ts-fsrs-MIT.txt`): retention 0.9,
//! intervals of 1 to 36,500 days and no fuzz. There are no learning steps to set: Again leaves a
//! passage due, so it comes back in the same session, and FSRS-6's same-day terms (w17 to w19)
//! schedule a recall later the same day.
//!
//! A recall can show each hidden word's first letter as a hint. A passage's recalls are replayed
//! in two phases (see [`replay`]): while every recall has hints, they schedule it as usual, but
//! count for only the square root of their stability towards how well it is known; the first
//! recall without hints starts from that head start, and from then on hinted recalls never add to
//! it.
//!
//! A recall reveals a passage along one line, phrase by phrase: [`Reveal`] gives every char of
//! the passage a place on that line, with a pause after each phrase, so a reveal can stop between
//! phrases with all of one shown and none of the next.

use std::cmp::Ordering;
use std::ops::Range;

use crate::books::{ChapterIdx, VerseRef};
use crate::model::VerseView;

const DAY: i64 = 86_400;

/// How well a passage was recalled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Grade {
    Again = 1,
    Hard = 2,
    Good = 3,
    Easy = 4,
}

impl Grade {
    pub const ALL: [Grade; 4] = [Grade::Again, Grade::Hard, Grade::Good, Grade::Easy];

    /// The grade a [`Grade::name`] names.
    pub fn from_name(name: &str) -> Option<Grade> {
        Grade::ALL.into_iter().find(|g| g.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Grade::Again => "Again",
            Grade::Hard => "Hard",
            Grade::Good => "Good",
            Grade::Easy => "Easy",
        }
    }
}

/// One recall of a passage, kept so its schedule can always be worked out again (a new scheduler,
/// or weights fitted to a reader's own recalls).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Review {
    /// Unix seconds.
    pub at: i64,
    pub grade: Grade,
    /// Whether it showed first letters as hints.
    pub hints: bool,
}

/// A passage's place in the schedule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Schedule {
    /// Unix seconds when it is next due.
    pub due: i64,
    pub stability: f64,
    pub difficulty: f64,
    pub reps: u32,
    pub lapses: u32,
    /// Unix seconds of the last recall; `None` until the first.
    pub last_review: Option<i64>,
}

const W: [f64; 21] = [
    0.212, 1.2931, 2.3065, 8.2956, 6.4133, 0.8334, 3.0194, 0.001, 1.8722, 0.1666, 0.796, 1.4835, 0.0614,
    0.2629, 1.6483, 0.6014, 1.8729, 0.5425, 0.0912, 0.0658, 0.1542,
];
const RETENTION: f64 = 0.9;
const MAX_DAYS: f64 = 36_500.0;

fn round8(x: f64) -> f64 {
    (x * 100_000_000.0 + 0.5).floor() / 100_000_000.0
}

fn clamp(x: f64, low: f64, high: f64) -> f64 {
    x.max(low).min(high)
}

const DECAY: f64 = -W[20];

fn forgetting_factor() -> f64 {
    round8((RETENTION.ln() / DECAY).exp() - 1.0)
}

/// FSRS's forgetting curve: the chance a passage of this stability is recalled after
/// `elapsed_days`. It is [`RETENTION`] once as many days as the stability have passed.
fn retrievability(stability: f64, elapsed_days: f64) -> f64 {
    round8((1.0 + forgetting_factor() * elapsed_days / stability).powf(DECAY))
}

fn initial_difficulty(grade: f64) -> f64 {
    round8(W[4] - ((grade - 1.0) * W[5]).exp() + 1.0)
}

/// How many days a passage of this stability waits before it is due again: 1 to [`MAX_DAYS`].
fn interval_days(stability: f64) -> f64 {
    let interval_modifier = round8((RETENTION.powf(1.0 / DECAY) - 1.0) / forgetting_factor());
    clamp((stability * interval_modifier + 0.5).floor(), 1.0, MAX_DAYS)
}

impl Schedule {
    /// A passage just added: due now.
    pub fn new(now: i64) -> Self {
        Self { due: now, stability: 0.0, difficulty: 0.0, reps: 0, lapses: 0, last_review: None }
    }

    pub fn is_due(&self, now: i64) -> bool {
        self.due <= now
    }

    /// The last grade was Again, which left the passage due at once: relearning, as ts-fsrs has it.
    pub fn is_relearning(&self) -> bool {
        self.last_review.is_some() && self.last_review == Some(self.due)
    }

    /// FSRS's estimate, from 0 to 1, that the passage would be recalled at `now`. `None` until
    /// its first recall. Time counts by the second here, so the estimate falls through the day.
    pub fn recall_chance(&self, now: i64) -> Option<f64> {
        let last = self.last_review?;
        if self.stability <= 0.0 {
            return None;
        }
        let elapsed_days = (now - last).max(0) as f64 / DAY as f64;
        Some(retrievability(self.stability, elapsed_days))
    }

    /// When the passage would next be due after a recall at `now` graded each way, in
    /// [`Grade::ALL`] order.
    pub fn preview(&self, now: i64) -> [i64; 4] {
        Grade::ALL.map(|g| self.next(g, now).due)
    }

    /// The schedule after a recall graded `grade` at `now`.
    pub fn next(&self, grade: Grade, now: i64) -> Schedule {
        // ts-fsrs counts UTC date boundaries crossed, not whole 24-hour periods.
        let elapsed =
            self.last_review.map_or(0.0, |last| (now.div_euclid(DAY) - last.div_euclid(DAY)).max(0) as f64);
        let (s, d) = (self.stability, self.difficulty);
        let retrievability = if s > 0.0 { retrievability(s, elapsed) } else { 0.0 };
        let reviewed = self.last_review.is_some();
        let same_day = reviewed && elapsed == 0.0;
        let relearning = self.is_relearning();

        let mut candidates = [*self; 4];
        let mut days = [0.0f64; 4];
        for (i, next) in candidates.iter_mut().enumerate() {
            let rating = (i + 1) as f64;
            if d == 0.0 && s == 0.0 {
                next.difficulty = clamp(initial_difficulty(rating), 1.0, 10.0);
                next.stability = W[i].max(0.1);
            } else {
                let delta = -W[6] * (rating - 3.0);
                let damped = d + round8(delta * (10.0 - d) / 9.0);
                next.difficulty =
                    clamp(round8(W[7] * initial_difficulty(4.0) + (1.0 - W[7]) * damped), 1.0, 10.0);
                next.stability = if same_day {
                    let growth = s.powf(-W[19]) * (W[17] * (rating - 3.0 + W[18])).exp();
                    let growth = if i >= 1 { growth.max(1.0) } else { growth };
                    round8(clamp(s * growth, 0.001, MAX_DAYS))
                } else if i == 0 {
                    let after_fail = round8(clamp(
                        W[11]
                            * d.powf(-W[12])
                            * ((s + 1.0).powf(W[13]) - 1.0)
                            * ((1.0 - retrievability) * W[14]).exp(),
                        0.001,
                        MAX_DAYS,
                    ));
                    clamp(round8(s / (W[17] * W[18]).exp()), 0.001, after_fail)
                } else {
                    let hard = if i == 1 { W[15] } else { 1.0 };
                    let easy = if i == 3 { W[16] } else { 1.0 };
                    let grown = s
                        * (1.0
                            + W[8].exp()
                                * (11.0 - d)
                                * s.powf(-W[9])
                                * (((1.0 - retrievability) * W[10]).exp() - 1.0)
                                * hard
                                * easy);
                    round8(clamp(grown, 0.001, MAX_DAYS))
                };
            }
            next.reps += 1;
            next.last_review = Some(now);
            if reviewed && !relearning && i == 0 {
                next.lapses += 1;
            }
            days[i] = interval_days(next.stability);
        }
        // Again leaves it due: it comes back in this session. Relearning, the others only keep
        // their order; otherwise each waits at least a day longer than the one before.
        days[0] = 0.0;
        let step = if relearning { 0.0 } else { 1.0 };
        for i in 1..4 {
            days[i] = days[i].max(days[i - 1] + step);
        }
        let i = grade as usize - 1;
        let mut out = candidates[i];
        out.due = now + days[i] as i64 * DAY;
        out
    }

    /// The schedule after one more recall, once a passage has gone without hints (see [`replay`]):
    /// a hinted recall counts as Hard at best and never grows the stability, though Again still
    /// lapses it.
    pub fn step(&self, r: &Review) -> Schedule {
        if !r.hints {
            return self.next(r.grade, r.at);
        }
        let stepped = self.next(r.grade.min(Grade::Hard), r.at);
        let stability = stepped.stability.min(self.stability);
        let due = if r.grade == Grade::Again { r.at } else { r.at + interval_days(stability) as i64 * DAY };
        Schedule { stability, due, ..stepped }
    }

    /// How much a recall at `now` would grow the stability, on a log scale, weighted by the chance
    /// it succeeds: FSRS's growth for Good, short of the [`MAX_DAYS`] cap. It peaks well below
    /// [`RETENTION`]: a passage still fresh has little to gain, and one mostly forgotten is likely
    /// to fail.
    pub fn expected_gain(&self, now: i64) -> f64 {
        let r = self.recall_chance(now).unwrap_or(0.0);
        let (s, d) = (self.stability, self.difficulty);
        if s <= 0.0 || r <= 0.0 {
            return 0.0;
        }
        let growth = 1.0 + W[8].exp() * (11.0 - d) * s.powf(-W[9]) * (((1.0 - r) * W[10]).exp() - 1.0);
        let next = (s * growth.max(1.0)).min(MAX_DAYS);
        (r * (next / s).max(1.0).ln()).max(0.0)
    }
}

/// How easily a passage comes back, from its recent grades and whether they had hints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fluency {
    /// Never recalled.
    New,
    Effortful,
    Clean,
    Fluent,
}

/// What a passage's recalls add up to besides its schedule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
    pub reviews: usize,
    /// The stability earned without hints: hinted recalls alone count for the square root of theirs.
    pub stability: f64,
    /// Whether the next recall shows hints: as the last one did, and hints before the first.
    pub hints: bool,
    pub fluency: Fluency,
}

impl Progress {
    pub const NEW: Progress = Progress { reviews: 0, stability: 0.0, hints: true, fluency: Fluency::New };

    /// How well the passage is known, from 0 to 1: its stability on a log scale from half a day
    /// to a year. `None` until its first recall. Short of a year it stays between 0.08 and 0.94,
    /// so even after Again a little shows, and only a year looks whole.
    pub fn mastery(&self) -> Option<f64> {
        if self.reviews == 0 {
            return None;
        }
        if self.stability >= MASTERED_DAYS {
            return Some(1.0);
        }
        let (low, high) = (0.5f64.ln(), MASTERED_DAYS.ln());
        let t = (self.stability.max(0.5).ln() - low) / (high - low);
        Some(t.clamp(0.08, 0.94))
    }
}

const MASTERED_DAYS: f64 = 365.0;
const FLUENCY_ALPHA: f64 = 0.45;
/// The most a hinted recall or an Again can show: effortful.
const FLUENCY_CAP: f64 = 0.38;

fn fluency_sample(r: &Review) -> f64 {
    match (r.hints, r.grade) {
        (_, Grade::Again) => 0.0,
        (true, Grade::Hard) => 0.15,
        (true, Grade::Good) => 0.30,
        (true, Grade::Easy) => FLUENCY_CAP,
        (false, Grade::Hard) => 0.35,
        (false, Grade::Good) => 0.72,
        (false, Grade::Easy) => 1.0,
    }
}

/// Half a hinted stability on a log scale. Under a day it is kept, so Again isn't inflated.
fn head_start(stability: f64) -> f64 {
    if stability > 1.0 { stability.sqrt() } else { stability }
}

/// A passage's schedule and progress from its recalls, oldest first, for one added at `created`.
///
/// While every recall has hints, they schedule it as usual. The first without hints starts from
/// the hinted stability's [`head_start`] at a moderate difficulty, due as that stability says, so
/// a first miss without hints isn't a harsh lapse. Hinted recalls after that count as Hard at
/// best and never grow the stability, though Again still lapses it.
pub fn replay(created: i64, reviews: &[Review]) -> (Schedule, Progress) {
    let mut cued = Schedule::new(created);
    let mut unhinted: Option<Schedule> = None;
    for r in reviews {
        unhinted = match (unhinted, r.hints) {
            (None, true) => {
                cued = cued.next(r.grade, r.at);
                None
            }
            (None, false) => {
                let seeded = match cued.last_review {
                    Some(last) => {
                        let stability = head_start(cued.stability);
                        let due = if cued.is_relearning() {
                            last
                        } else {
                            last + (stability.round().max(1.0) as i64) * DAY
                        };
                        Schedule { due, stability, difficulty: 5.0, ..cued }
                    }
                    None => cued,
                };
                Some(seeded.next(r.grade, r.at))
            }
            (Some(s), _) => Some(s.step(r)),
        };
    }
    let Some(last) = reviews.last() else { return (cued, Progress::NEW) };
    let (schedule, stability) = match unhinted {
        Some(s) => (s, s.stability),
        None => (cued, head_start(cued.stability)),
    };
    let fluency = fluency_of(reviews);
    (schedule, Progress { reviews: reviews.len(), stability, hints: last.hints, fluency })
}

/// How fluent recalls show a passage to be: a moving average of their [`fluency_sample`]s,
/// starting from the first, capped when the last was hinted or Again.
fn fluency_of(reviews: &[Review]) -> Fluency {
    let Some((first, rest)) = reviews.split_first() else { return Fluency::New };
    let last = rest.last().unwrap_or(first);
    let mut fluency = rest
        .iter()
        .map(fluency_sample)
        .fold(fluency_sample(first), |f, sample| FLUENCY_ALPHA * sample + (1.0 - FLUENCY_ALPHA) * f);
    if last.grade == Grade::Again || last.hints {
        fluency = fluency.min(FLUENCY_CAP);
    }
    match fluency {
        f if f < 0.45 => Fluency::Effortful,
        f if f < 0.82 => Fluency::Clean,
        _ => Fluency::Fluent,
    }
}

/// How long from `now` until `due`, briefly: "today", "1 day", "5 days", "3 weeks", "2 months",
/// "1 year".
pub fn interval_label(now: i64, due: i64) -> String {
    let days = ((due - now) as f64 / DAY as f64).round() as i64;
    let (n, unit) = match days {
        ..1 => return "today".to_string(),
        1..14 => (days, "day"),
        14..60 => ((days as f64 / 7.0).round() as i64, "week"),
        60..365 => ((days as f64 / 30.0).round() as i64, "month"),
        _ => ((days as f64 / 365.0).round() as i64, "year"),
    };
    if n == 1 { format!("1 {unit}") } else { format!("{n} {unit}s") }
}

/// How a list of memorised passages is ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryOrder {
    /// Suggested first (see [`Memorised::is_suggested`]): those relearning after Again, then
    /// those a recall now would strengthen most, then those never recalled. Then the rest, those
    /// most worth practising early first, and the snoozed last.
    Priority,
    /// As the Bible has them.
    Bible,
}

/// A passage being memorised: verses `first..=last` of one book, perhaps across chapters, learnt
/// in one translation.
#[derive(Debug, Clone, PartialEq)]
pub struct Memorised {
    pub first: VerseRef,
    pub last: VerseRef,
    pub translation: String,
    pub created: i64,
    pub schedule: Schedule,
    pub progress: Progress,
    /// Tells this instance of the passage from any that replace it, even one with the same range,
    /// translation and start: a store hands out a new one each time a passage is added or
    /// replaced. Not stored or synced.
    pub version: u64,
    /// Tells this instance of the passage from any that replace it on any device: made from the
    /// stamp it was added with, and synced. Empty for passages added before it was.
    pub instance_id: String,
    /// Unix seconds until which it stays out of the suggestions: set aside by the reader, and
    /// cleared by a recall. Synced with the passage.
    pub snoozed_until: Option<i64>,
}

impl Memorised {
    pub fn contains(&self, v: VerseRef) -> bool {
        self.first <= v && v <= self.last
    }

    pub fn overlaps(&self, first: VerseRef, last: VerseRef) -> bool {
        self.first <= last && first <= self.last
    }

    /// Whether it has verses in chapter `c`.
    pub fn covers_chapter(&self, c: ChapterIdx) -> bool {
        self.first.chapter_idx() <= c && c <= self.last.chapter_idx()
    }

    /// "John 3:16", "John 3:16–18" or "Isaiah 52:13–53:12".
    pub fn reference(&self) -> String {
        format!("{} {}", self.first.book.ref_name(), self.chapter_and_verses())
    }

    /// The reference without the book: "3:16", "3:16–18" or "52:13–53:12".
    pub fn chapter_and_verses(&self) -> String {
        let (first, last) = (self.first, self.last);
        if first == last {
            format!("{}:{}", first.chapter, first.verse)
        } else if first.chapter == last.chapter {
            format!("{}:{}–{}", first.chapter, first.verse, last.verse)
        } else {
            format!("{}:{}–{}:{}", first.chapter, first.verse, last.chapter, last.verse)
        }
    }

    /// Whether this is the version of a passage a recall started on: the same range,
    /// translation, start and [`version`](Self::version). A recall of a version replaced
    /// meanwhile mustn't be graded as this one.
    pub fn is_version(
        &self,
        first: VerseRef,
        last: VerseRef,
        translation: &str,
        created: i64,
        version: u64,
    ) -> bool {
        (self.first, self.last, self.translation.as_str(), self.created, self.version)
            == (first, last, translation, created, version)
    }

    pub fn is_new(&self) -> bool {
        self.progress.reviews == 0
    }

    /// Works out the schedule and progress from this version's recalls, oldest first.
    pub fn reconcile(&mut self, reviews: &[Review]) {
        (self.schedule, self.progress) = replay(self.created, reviews);
    }

    pub fn is_relearning(&self) -> bool {
        self.schedule.is_relearning()
    }

    /// Set aside until later than `now`.
    pub fn is_snoozed(&self, now: i64) -> bool {
        self.snoozed_until.is_some_and(|until| until > now)
    }

    /// Worth recalling now: never recalled, relearning, or less than 90% likely to come back,
    /// unless it is snoozed.
    pub fn is_suggested(&self, now: i64) -> bool {
        !self.is_snoozed(now)
            && (self.is_new()
                || self.is_relearning()
                || self.schedule.recall_chance(now).is_none_or(|r| r < 0.9))
    }

    /// [`MemoryOrder::Priority`]'s order.
    pub fn priority_cmp(&self, other: &Memorised, now: i64) -> Ordering {
        let tier = |m: &Memorised| match () {
            _ if m.is_snoozed(now) => 4,
            _ if !m.is_suggested(now) => 3,
            _ if m.is_relearning() => 0,
            _ if m.is_new() => 2,
            _ => 1,
        };
        let (a, b) = (tier(self), tier(other));
        a.cmp(&b).then_with(|| match a {
            0 => self.schedule.last_review.cmp(&other.schedule.last_review),
            2 => Ordering::Equal,
            _ => other.schedule.expected_gain(now).total_cmp(&self.schedule.expected_gain(now)),
        })
    }
}

/// Where each char of a passage appears as a recall reveals it.
///
/// The reveal runs along one line measured in units, about one per char. A char starts to show
/// when the reveal reaches its place and is fully shown `soft` units later, so the reveal's edge
/// is soft. After each phrase the line pauses for longer than that, so a reveal resting at a
/// phrase's [`stop`](Phrase::stop) shows all of that phrase and none of the next.
#[derive(Debug, Clone, PartialEq)]
pub struct Reveal {
    /// Each verse's chars: their place on the line, or `None` for spaces.
    pub places: Vec<Vec<Option<f32>>>,
    /// Each verse's chars: whether it is a word's first letter.
    pub first_letters: Vec<Vec<bool>>,
    pub phrases: Vec<Phrase>,
    /// Where each word is fully shown, in order.
    pub word_ends: Vec<f32>,
    /// Where the whole passage is shown.
    pub end: f32,
    pub soft: f32,
}

/// A phrase: chars of one or more verses (verse index, char range), ending at punctuation or at a
/// line or verse end.
#[derive(Debug, Clone, PartialEq)]
pub struct Phrase {
    pub parts: Vec<(usize, Range<usize>)>,
    /// Where its last char is fully shown.
    pub shown: f32,
    /// Where a reveal rests after it: in the pause before the next phrase.
    pub stop: f32,
}

/// The pause after a phrase, beyond the soft edge.
const PAUSE: f32 = 3.0;

fn ends_phrase(word: &[char]) -> bool {
    let mut trimmed = word.iter().rev().skip_while(|c| matches!(c, '”' | '’' | '"' | '\'' | ')' | ']'));
    matches!(trimmed.next(), Some(',' | ';' | ':' | '.' | '!' | '?' | '—'))
}

impl Reveal {
    /// The reveal of verses' texts. `breaks` are each verse's char offsets where a new line
    /// starts inside it (a poetry line, a paragraph): stored text has no space there.
    pub fn new(verses: &[(&str, Vec<usize>)], soft: f32) -> Self {
        let soft = soft.max(1.0);
        let mut places = Vec::with_capacity(verses.len());
        let mut first_letters = Vec::with_capacity(verses.len());
        let mut phrases: Vec<Phrase> = Vec::new();
        let mut word_ends = Vec::new();
        let mut unit = 0.0f32;
        let mut current: Option<Phrase> = None;

        let close = |current: &mut Option<Phrase>, phrases: &mut Vec<Phrase>, unit: &mut f32, last: f32| {
            if let Some(mut p) = current.take() {
                p.shown = last + soft;
                p.stop = p.shown + PAUSE / 2.0;
                *unit = last + 1.0 + soft + PAUSE;
                phrases.push(p);
            }
        };

        for (vi, (text, breaks)) in verses.iter().enumerate() {
            let chars: Vec<char> = text.chars().collect();
            let mut verse_places = vec![None; chars.len()];
            let mut verse_firsts = vec![false; chars.len()];
            // Words: runs of non-space chars, also split at line breaks and after a dash.
            let mut words: Vec<Range<usize>> = Vec::new();
            let mut start: Option<usize> = None;
            for (i, c) in chars.iter().enumerate() {
                if breaks.contains(&i)
                    && let Some(s) = start.take()
                {
                    words.push(s..i);
                }
                if c.is_whitespace() {
                    if let Some(s) = start.take() {
                        words.push(s..i);
                    }
                    continue;
                }
                start.get_or_insert(i);
                if *c == '—' {
                    words.push(start.take().unwrap()..i + 1);
                }
            }
            if let Some(s) = start {
                words.push(s..chars.len());
            }

            let mut last_place = unit;
            for (wi, w) in words.iter().enumerate() {
                if current.as_ref().is_some_and(|p| !p.parts.is_empty()) {
                    // Between words, a pause as long as the soft edge: a reveal resting at a
                    // word's end shows none of the next.
                    unit += soft;
                }
                let phrase =
                    current.get_or_insert_with(|| Phrase { parts: Vec::new(), shown: 0.0, stop: 0.0 });
                match phrase.parts.last_mut() {
                    Some((v, r)) if *v == vi => r.end = w.end,
                    _ => phrase.parts.push((vi, w.clone())),
                }
                let first_letter = (w.start..w.end).find(|&i| chars[i].is_alphanumeric());
                for i in w.clone() {
                    verse_places[i] = Some(unit);
                    verse_firsts[i] = Some(i) == first_letter;
                    last_place = unit;
                    unit += 1.0;
                }
                unit -= 1.0;
                word_ends.push(unit + soft);
                unit += 1.0;
                let line_ends = words
                    .get(wi + 1)
                    .is_none_or(|next| breaks.iter().any(|&b| w.end <= b && b <= next.start));
                if ends_phrase(&chars[w.clone()]) || line_ends {
                    close(&mut current, &mut phrases, &mut unit, last_place);
                }
            }
            places.push(verse_places);
            first_letters.push(verse_firsts);
        }
        let last = unit - 1.0;
        close(&mut current, &mut phrases, &mut unit, last);
        let end = phrases.last().map_or(0.0, |p| p.shown);
        if let Some(p) = phrases.last_mut() {
            p.stop = end;
        }
        Self { places, first_letters, phrases, word_ends, end, soft }
    }

    /// The reveal of verses as a translation has them.
    pub fn of_verses(verses: &[VerseView<'_>], soft: f32) -> Self {
        let input: Vec<(&str, Vec<usize>)> = verses
            .iter()
            .map(|v| {
                let breaks = v
                    .marks
                    .iter()
                    .filter(|m| m.kind.breaks_line() && m.offset > 0)
                    .filter_map(|m| v.text.get(..m.offset as usize).map(|before| before.chars().count()))
                    .collect();
                (v.text, breaks)
            })
            .collect();
        Self::new(&input, soft)
    }

    /// How much of a char at `place` shows when the reveal is at `position`: 0 to 1, eased.
    pub fn amount(&self, place: f32, position: f32) -> f32 {
        let t = ((position - place) / self.soft).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// Where a reveal can rest: the start, and after each phrase.
    pub fn stops(&self) -> impl DoubleEndedIterator<Item = f32> + '_ {
        std::iter::once(0.0).chain(self.phrases.iter().map(|p| p.stop))
    }

    pub fn nearest_stop(&self, position: f32) -> f32 {
        self.stops().min_by(|a, b| (a - position).abs().total_cmp(&(b - position).abs())).unwrap_or(0.0)
    }

    /// The first stop after `position`, or the end.
    pub fn next_stop(&self, position: f32) -> f32 {
        self.stops().find(|s| *s > position + 0.05).unwrap_or(self.end)
    }

    /// The last stop before `position`, or the start.
    pub fn previous_stop(&self, position: f32) -> f32 {
        self.stops().rev().find(|s| *s < position - 0.05).unwrap_or(0.0)
    }

    /// Where a reveal rests with each word shown: just after it, or at its phrase's stop for the
    /// last word of a phrase.
    pub fn word_rests(&self) -> impl DoubleEndedIterator<Item = f32> + '_ {
        self.word_ends
            .iter()
            .map(|&e| self.phrases.iter().find(|p| (p.shown - e).abs() < 0.01).map_or(e, |p| p.stop))
    }

    pub fn next_word(&self, position: f32) -> f32 {
        self.word_rests().find(|r| *r > position + 0.05).unwrap_or(self.end)
    }

    pub fn previous_word(&self, position: f32) -> f32 {
        self.word_rests().rev().find(|r| *r < position - 0.05).unwrap_or(0.0)
    }

    /// Where a reveal let go of at `position` comes to rest: back at the end of the last word it
    /// fully showed (or the start). Never further, so letting go never shows more.
    pub fn settle(&self, position: f32) -> f32 {
        std::iter::once(0.0).chain(self.word_rests()).rev().find(|r| *r <= position + 0.05).unwrap_or(0.0)
    }

    pub fn is_done(&self, position: f32) -> bool {
        position >= self.end - 0.01
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_790_000_000;

    #[test]
    fn a_new_passage_is_due_at_once_and_good_waits_days() {
        let s = Schedule::new(NOW);
        assert!(s.is_due(NOW));
        let good = s.next(Grade::Good, NOW);
        let again = s.next(Grade::Again, NOW);
        let easy = s.next(Grade::Easy, NOW);
        assert!(!good.is_due(NOW + DAY - 1));
        assert!(again.due <= good.due && good.due < easy.due, "{again:?} {good:?} {easy:?}");
        assert_eq!(good.reps, 1);
        assert_eq!(again.lapses, 0, "a first recall is not a lapse");
    }

    #[test]
    fn intervals_grow_with_good_recalls_and_shrink_after_a_lapse() {
        let mut s = Schedule::new(NOW).next(Grade::Good, NOW);
        let mut gaps = Vec::new();
        for _ in 0..4 {
            let now = s.due;
            let next = s.next(Grade::Good, now);
            gaps.push(next.due - now);
            s = next;
        }
        assert!(gaps.windows(2).all(|w| w[1] > w[0]), "{gaps:?}");
        let lapsed = s.next(Grade::Again, s.due);
        assert_eq!(lapsed.lapses, 1);
        assert!(lapsed.due - s.due < *gaps.last().unwrap());
    }

    #[test]
    fn recall_chance_starts_whole_and_fades_to_the_retention_at_the_stability() {
        assert_eq!(Schedule::new(NOW).recall_chance(NOW), None, "never recalled");
        let s = Schedule::new(NOW).next(Grade::Good, NOW);
        assert_eq!(s.recall_chance(NOW), Some(1.0));
        let at = |days: f64| s.recall_chance(NOW + (days * DAY as f64) as i64).unwrap();
        assert!((at(s.stability) - RETENTION).abs() < 1e-4, "{}", at(s.stability));
        assert!(at(0.5) < 1.0 && at(0.5) > at(1.0), "it fades within a day");
        assert!(at(30.0) < at(10.0));
        assert_eq!(s.recall_chance(NOW - DAY), Some(1.0), "a clock set back");
    }

    #[test]
    fn first_ratings_match_fsrs_initial_stability() {
        let s = Schedule::new(NOW);
        for (g, w) in Grade::ALL.into_iter().zip(W) {
            assert_eq!(s.next(g, NOW).stability, w.max(0.1));
        }
    }

    #[test]
    fn each_grade_previews_when_it_comes_back() {
        let s = Schedule::new(NOW);
        let due = s.preview(NOW);
        assert!(due.windows(2).all(|w| w[0] < w[1]), "Again soonest, Easy latest: {due:?}");
        let labels: Vec<String> = due.iter().map(|&d| interval_label(NOW, d)).collect();
        assert_eq!(labels, ["today", "1 day", "2 days", "8 days"]);
        assert_eq!(interval_label(NOW, NOW + 20 * DAY), "3 weeks");
        assert_eq!(interval_label(NOW, NOW + 100 * DAY), "3 months");
        assert_eq!(interval_label(NOW, NOW + 800 * DAY), "2 years");
    }

    #[test]
    fn again_leaves_it_due_and_a_recall_later_that_day_schedules_it() {
        let again = Schedule::new(NOW).next(Grade::Again, NOW);
        assert!(again.is_due(NOW), "Again brings it back in the same session");
        let later = NOW + 600;
        let good = again.next(Grade::Good, later);
        assert!(good.stability > again.stability, "same-day terms grow it a little");
        assert!(!good.is_due(later + DAY - 1), "then it waits a day or more");
        let labels: Vec<String> = again.preview(later).iter().map(|&d| interval_label(later, d)).collect();
        assert_eq!(labels[2], "1 day", "Good after Again isn't pushed back to keep a gap: {labels:?}");
        let again_twice = again.next(Grade::Again, later);
        assert!(again_twice.stability < again.stability);
        let lapsed = good.next(Grade::Again, good.due).next(Grade::Again, good.due + 60);
        assert_eq!(lapsed.lapses, 1, "Again while relearning isn't another lapse");
    }

    #[test]
    fn practising_early_never_brings_a_passage_back_sooner() {
        let s = Schedule::new(NOW).next(Grade::Good, NOW);
        for at in [NOW + 600, NOW + DAY] {
            let practised = s.next(Grade::Good, at);
            assert!(practised.due >= s.due, "{at}: {practised:?} vs {s:?}");
        }
    }

    fn review(day: i64, grade: Grade, hints: bool) -> Review {
        Review { at: NOW + day * DAY, grade, hints }
    }

    fn progress_of(reviews: &[Review]) -> Progress {
        replay(NOW, reviews).1
    }

    #[test]
    fn a_passage_never_recalled_is_new_with_hints() {
        let (schedule, progress) = replay(NOW, &[]);
        assert_eq!(schedule, Schedule::new(NOW));
        assert_eq!(progress, Progress::NEW);
        assert_eq!(progress.mastery(), None);
        assert!(progress.hints);
    }

    #[test]
    fn recalls_without_hints_schedule_as_fsrs_does() {
        let log =
            [review(0, Grade::Good, false), review(3, Grade::Hard, false), review(9, Grade::Good, false)];
        let fsrs = log.iter().fold(Schedule::new(NOW), |s, r| s.next(r.grade, r.at));
        let (schedule, progress) = replay(NOW, &log);
        assert_eq!(schedule, fsrs);
        assert_eq!(progress.stability, fsrs.stability);
        assert!(!progress.hints);
    }

    #[test]
    fn hinted_recalls_schedule_as_usual_but_count_for_the_square_root() {
        let log = [review(0, Grade::Good, true), review(3, Grade::Good, true), review(10, Grade::Good, true)];
        let cued = log.iter().fold(Schedule::new(NOW), |s, r| s.next(r.grade, r.at));
        let (schedule, progress) = replay(NOW, &log);
        assert_eq!(schedule, cued, "timing follows the recalls as they went");
        assert!(cued.stability > 1.0);
        assert_eq!(progress.stability, cued.stability.sqrt());
        assert!(progress.hints);

        let again = progress_of(&[review(0, Grade::Again, true)]);
        assert_eq!(again.stability, W[0], "under a day isn't inflated by the square root");
    }

    #[test]
    fn letting_go_of_hints_starts_from_a_head_start() {
        let hinted =
            [review(0, Grade::Good, true), review(3, Grade::Good, true), review(10, Grade::Good, true)];
        let (cued, before) = replay(NOW, &hinted);
        let mut log = hinted.to_vec();
        log.push(review(10 + cued.stability.sqrt().round() as i64, Grade::Good, false));
        let (schedule, after) = replay(NOW, &log);
        assert!(after.mastery() >= before.mastery(), "{before:?} -> {after:?}");
        assert!(after.stability > before.stability, "a clean recall on time grows it");
        assert!((schedule.difficulty - 5.0).abs() < 0.1, "from a moderate difficulty: {schedule:?}");
        assert_eq!(schedule.reps, cued.reps + 1);
        assert!(!after.hints);

        // Growth without hints is unlocked: it soon passes anything hints alone could earn.
        let mut s = schedule;
        for _ in 0..3 {
            log.push(Review { at: s.due, grade: Grade::Good, hints: false });
            s = replay(NOW, &log).0;
        }
        assert!(s.stability > cued.stability, "{s:?} vs {cued:?}");

        // A first miss without hints is a lapse, but not relearning from scratch.
        let mut missed = hinted.to_vec();
        missed.push(review(14, Grade::Again, false));
        let (schedule, progress) = replay(NOW, &missed);
        assert!(schedule.is_relearning());
        assert_eq!(schedule.lapses, 1);
        assert!(progress.mastery().is_some_and(|m| m >= 0.08));
    }

    #[test]
    fn a_first_recall_without_hints_is_plain_fsrs() {
        let (schedule, _) = replay(NOW, &[review(0, Grade::Good, false)]);
        assert_eq!(schedule, Schedule::new(NOW).next(Grade::Good, NOW));
    }

    #[test]
    fn hints_after_going_without_never_grow_the_stability() {
        let clean = [review(0, Grade::Good, false), review(3, Grade::Good, false)];
        let (s, before) = replay(NOW, &clean);
        let mut log = clean.to_vec();
        log.push(Review { at: s.due, grade: Grade::Easy, hints: true });
        let (schedule, after) = replay(NOW, &log);
        assert_eq!(after.stability, before.stability, "an easy hinted recall adds nothing");
        assert_eq!(schedule.last_review, Some(s.due));
        assert!(schedule.due > s.due, "but it is scheduled on from it");
        assert!(after.hints, "and the next recall offers hints again");
        assert_eq!(after.fluency, Fluency::Effortful, "a hinted recall shows as effortful");

        log.push(Review { at: schedule.due, grade: Grade::Again, hints: true });
        let (lapsed, progress) = replay(NOW, &log);
        assert!(progress.stability < after.stability, "Again with hints still lapses it");
        assert!(lapsed.is_relearning());
        assert_eq!(lapsed.due, schedule.due);
    }

    #[test]
    fn mastery_runs_on_a_log_scale_from_half_a_day_to_a_year() {
        let at = |stability: f64| Progress { reviews: 1, stability, ..Progress::NEW }.mastery().unwrap();
        assert!((at((0.5f64 * 365.0).sqrt()) - 0.5).abs() < 1e-9, "halfway is the geometric mean");
        assert_eq!(at(0.1), 0.08, "a sliver shows even after Again");
        assert_eq!(at(0.5), 0.08);
        assert_eq!(at(360.0), 0.94, "short of a year never looks whole");
        assert_eq!(at(365.0), 1.0);
        assert_eq!(at(5000.0), 1.0);
        assert!(at(10.0) < at(30.0));
    }

    #[test]
    fn fluency_follows_recent_grades_and_hints() {
        use Fluency::*;
        let fluency = |log: &[Review]| progress_of(log).fluency;
        assert_eq!(fluency(&[]), New);
        assert_eq!(fluency(&[review(0, Grade::Easy, true)]), Effortful, "hints cap it");
        assert_eq!(fluency(&[review(0, Grade::Good, false)]), Clean);
        assert_eq!(fluency(&[review(0, Grade::Hard, false)]), Effortful);
        let mut log = vec![review(0, Grade::Good, false), review(2, Grade::Good, false)];
        assert_eq!(fluency(&log), Clean);
        log.push(review(6, Grade::Easy, false));
        assert_eq!(fluency(&log), Fluent, "an easy recall lifts it");
        log.push(review(60, Grade::Again, false));
        assert_eq!(fluency(&log), Effortful, "a miss shows at once");
        log.push(review(60, Grade::Good, false));
        assert_eq!(fluency(&log), Clean, "and recovers with clean recalls");
        log.push(review(61, Grade::Easy, true));
        assert_eq!(fluency(&log), Effortful);
    }

    #[test]
    fn expected_gain_peaks_in_the_sweet_spot() {
        let s = Schedule {
            due: NOW,
            stability: 10.0,
            difficulty: 5.0,
            reps: 3,
            lapses: 0,
            last_review: Some(NOW),
        };
        let when = |chance: f64| {
            (0..).map(|h| NOW + h * 3600).find(|&t| s.recall_chance(t).unwrap() <= chance).unwrap()
        };
        let gain = |chance: f64| s.expected_gain(when(chance));
        assert!(gain(0.75) > gain(0.95), "a fresh passage has little to gain");
        assert!(gain(0.75) > gain(0.35), "a faded one is likely to fail");
        assert_eq!(Schedule::new(NOW).expected_gain(NOW), 0.0, "never recalled");
    }

    #[test]
    fn letting_go_of_hints_while_relearning_keeps_relearning() {
        let hinted_again = review(0, Grade::Again, true);
        let (schedule, _) = replay(NOW, &[hinted_again, review(0, Grade::Again, false)]);
        assert_eq!(schedule.lapses, 0, "Again while relearning isn't another lapse");
        assert!(schedule.is_relearning());
        let later = NOW + 600;
        let log = [hinted_again, Review { at: later, grade: Grade::Good, hints: false }];
        let (schedule, _) = replay(NOW, &log);
        assert_eq!(schedule.due - later, DAY, "Good after Again comes back the next day");
    }

    #[test]
    fn a_hinted_recall_after_going_without_is_due_by_its_capped_stability() {
        let easy = review(0, Grade::Easy, false);
        let (before, _) = replay(NOW, &[easy]);
        let hinted = review(90, Grade::Easy, true);
        let (after, progress) = replay(NOW, &[easy, hinted]);
        assert!((after.stability - 8.2956).abs() < 1e-6, "{after:?}");
        assert_eq!(after.stability, before.stability);
        assert_eq!(progress.stability, before.stability);
        assert_eq!(after.due - hinted.at, 8 * DAY, "due as the capped stability says: {after:?}");
        assert_eq!(after.last_review, Some(hinted.at));
    }

    #[test]
    fn nothing_is_gained_at_the_longest_interval() {
        let s = Schedule {
            due: NOW,
            stability: MAX_DAYS,
            difficulty: 5.0,
            reps: 20,
            lapses: 0,
            last_review: Some(NOW),
        };
        let now = NOW + MAX_DAYS as i64 * DAY;
        assert!((s.recall_chance(now).unwrap() - RETENTION).abs() < 1e-4);
        assert_eq!(s.expected_gain(now), 0.0);
        let below = Schedule { stability: MAX_DAYS / 2.0, ..s };
        assert!(below.expected_gain(NOW + (MAX_DAYS / 2.0) as i64 * DAY) > 0.0);
    }

    #[test]
    fn reconciling_works_everything_out_from_the_log() {
        let log = [review(0, Grade::Good, false), review(3, Grade::Again, false)];
        let recalled = passage(1, &log);

        let mut m = passage(1, &[]);
        m.reconcile(&log);
        assert_eq!((m.schedule, m.progress), (recalled.schedule, recalled.progress), "from the log");

        let mut trimmed = recalled.clone();
        trimmed.reconcile(&log[..1]);
        assert_eq!(trimmed.schedule, replay(NOW, &log[..1]).0, "a deleted recall is replayed away");

        let mut emptied = recalled.clone();
        emptied.reconcile(&[]);
        assert_eq!((emptied.schedule, emptied.progress), (Schedule::new(NOW), Progress::NEW));
        assert!(emptied.is_new() && !emptied.is_relearning());
    }

    #[test]
    fn a_version_is_its_range_translation_start_and_instance() {
        let m = passage(1, &[]);
        assert!(m.is_version(m.first, m.last, "kjv", NOW, 0));
        assert!(!m.is_version(m.first, m.last, "kjv", NOW + 1, 0), "re-added later");
        assert!(!m.is_version(m.first, m.last, "web", NOW, 0));
        let longer = VerseRef { verse: 2, ..m.last };
        assert!(!m.is_version(m.first, longer, "kjv", NOW, 0));
        assert!(!m.is_version(m.first, m.last, "kjv", NOW, 1), "re-added in the same second");
    }

    #[test]
    fn once_without_hints_a_recall_steps_as_replay_does() {
        let log = [review(0, Grade::Good, false), review(3, Grade::Good, false)];
        let (s, _) = replay(NOW, &log);
        for hints in [false, true] {
            let next = review(9, Grade::Good, hints);
            let mut full = log.to_vec();
            full.push(next);
            assert_eq!(s.step(&next), replay(NOW, &full).0, "hints: {hints}");
        }
    }

    #[test]
    fn a_reference_names_the_last_chapter_only_when_it_is_another() {
        let isaiah = crate::books::BookId::from_code("ISA").unwrap();
        let mut m = passage(16, &[]);
        assert_eq!((m.reference(), m.chapter_and_verses()), ("John 3:16".into(), "3:16".into()));
        m.last.verse = 18;
        assert_eq!((m.reference(), m.chapter_and_verses()), ("John 3:16–18".into(), "3:16–18".into()));
        m.first = VerseRef::new(isaiah, 52, 13);
        m.last = VerseRef::new(isaiah, 53, 12);
        assert_eq!(m.reference(), "Isaiah 52:13–53:12");
        assert_eq!(m.chapter_and_verses(), "52:13–53:12");
    }

    #[test]
    fn a_passage_across_chapters_contains_and_overlaps_by_whole_verses() {
        let isaiah = crate::books::BookId::from_code("ISA").unwrap();
        let v = |c, n| VerseRef::new(isaiah, c, n);
        let mut m = passage(1, &[]);
        (m.first, m.last) = (v(52, 13), v(53, 12));
        assert!(m.contains(v(52, 15)) && m.contains(v(53, 1)) && m.contains(v(53, 12)));
        assert!(!m.contains(v(52, 12)) && !m.contains(v(53, 13)) && !m.contains(v(54, 1)));
        assert!(m.overlaps(v(53, 1), v(53, 5)), "inside the second chapter");
        assert!(m.overlaps(v(52, 1), v(52, 13)));
        assert!(m.overlaps(v(53, 12), v(54, 3)));
        assert!(!m.overlaps(v(52, 1), v(52, 12)));
        assert!(!m.overlaps(v(53, 13), v(54, 3)));
        let chapter = |c| crate::books::ChapterIdx::new(isaiah, c).unwrap();
        assert!(m.covers_chapter(chapter(52)) && m.covers_chapter(chapter(53)));
        assert!(!m.covers_chapter(chapter(51)) && !m.covers_chapter(chapter(54)));
        assert!(m.is_version(v(52, 13), v(53, 12), "kjv", NOW, 0));
        assert!(!m.is_version(v(52, 13), v(52, 12), "kjv", NOW, 0), "the same last verse of another chapter");
    }

    fn passage(verse: u8, log: &[Review]) -> Memorised {
        let v = VerseRef::new(crate::books::BookId(42), 3, verse);
        let (schedule, progress) = replay(NOW, log);
        Memorised {
            first: v,
            last: v,
            translation: "kjv".into(),
            created: NOW,
            schedule,
            progress,
            version: 0,
            instance_id: String::new(),
            snoozed_until: None,
        }
    }

    #[test]
    fn a_snoozed_passage_is_not_suggested_until_it_wakes() {
        let now = NOW + 200 * DAY;
        let mut m = passage(1, &[]);
        assert!(!m.is_snoozed(now) && m.is_suggested(now));
        m.snoozed_until = Some(now + 3 * DAY);
        assert!(m.is_snoozed(now) && !m.is_suggested(now));
        assert!(m.is_snoozed(now + 3 * DAY - 1));
        assert!(
            !m.is_snoozed(now + 3 * DAY) && m.is_suggested(now + 3 * DAY),
            "it wakes when the time comes"
        );
        let again = passage(2, &[review(199, Grade::Good, false), review(199, Grade::Again, false)]);
        let snoozed = Memorised { snoozed_until: Some(now + DAY), ..again.clone() };
        assert!(!snoozed.is_suggested(now), "even relearning");
        assert_eq!(snoozed.priority_cmp(&again, now), Ordering::Greater);
    }

    #[test]
    fn again_stays_suggested_and_leads() {
        let now = NOW + 200 * DAY;
        let again = passage(1, &[review(199, Grade::Good, false), review(199, Grade::Again, false)]);
        assert!(again.is_relearning());
        assert!(again.is_suggested(now), "Again isn't steady however recently it was graded");
        assert!(again.is_suggested(again.schedule.last_review.unwrap()));
        let fresh = passage(2, &[review(199, Grade::Good, false)]);
        assert!(!fresh.is_suggested(now));
        assert!(passage(3, &[]).is_suggested(now));
        assert_eq!(again.priority_cmp(&passage(3, &[]), now), Ordering::Less);
    }

    fn phrase_text(r: &Reveal, texts: &[&str], i: usize) -> String {
        r.phrases[i]
            .parts
            .iter()
            .map(|(v, range)| texts[*v].chars().skip(range.start).take(range.len()).collect::<String>())
            .collect::<Vec<_>>()
            .join(" / ")
    }

    #[test]
    fn phrases_end_at_punctuation_and_verse_ends() {
        let texts = ["For God so loved the world, that he gave his only begotten Son.", "And so on"];
        let r = Reveal::new(&[(texts[0], vec![]), (texts[1], vec![])], 4.0);
        let phrases: Vec<String> = (0..r.phrases.len()).map(|i| phrase_text(&r, &texts, i)).collect();
        assert_eq!(
            phrases,
            ["For God so loved the world,", "that he gave his only begotten Son.", "And so on"]
        );
    }

    #[test]
    fn a_line_break_without_a_space_splits_words_and_phrases() {
        let text = "I have hidden Your word in my heartthat I might not sin against You.";
        let at = text.find("that").unwrap();
        let r = Reveal::new(&[(text, vec![at])], 4.0);
        assert_eq!(phrase_text(&r, &[text], 0), "I have hidden Your word in my heart");
        assert!(r.first_letters[0][at], "the line's first word has its own first letter");
    }

    #[test]
    fn resting_at_a_stop_shows_one_phrase_and_none_of_the_next() {
        let text = "Jesus wept, and the Jews said, Behold how he loved him!";
        let r = Reveal::new(&[(text, vec![])], 5.0);
        let stop = r.phrases[0].stop;
        let shown: String = text
            .chars()
            .zip(&r.places[0])
            .filter(|(_, p)| p.is_some_and(|p| r.amount(p, stop) >= 1.0))
            .map(|(c, _)| c)
            .collect();
        assert_eq!(shown, "Jesuswept,");
        let started = r.places[0].iter().flatten().filter(|p| r.amount(**p, stop) > 0.0).count();
        assert_eq!(started, "Jesuswept,".len());
        assert_eq!(r.next_stop(0.0), stop);
        assert_eq!(r.previous_stop(stop), 0.0);
        assert!(r.is_done(r.next_stop(r.phrases[2].stop - 0.1)));
    }

    #[test]
    fn letting_go_settles_back_on_the_last_whole_word() {
        let r = Reveal::new(&[("In the beginning was the Word, and the Word was God.", vec![])], 5.0);
        let rests: Vec<f32> = r.word_rests().collect();
        // Resting at a word's end shows all of it and none of the next.
        let shown = |at: f32| -> String {
            let text = "In the beginning was the Word, and the Word was God.";
            text.chars()
                .zip(&r.places[0])
                .filter(|(_, p)| p.is_some_and(|p| r.amount(p, at) > 0.0))
                .map(|(c, _)| c)
                .collect()
        };
        assert_eq!(shown(rests[2]), "Inthebeginning");
        assert!(r.places[0].iter().flatten().all(|p| {
            let a = r.amount(*p, rests[2]);
            a == 0.0 || a == 1.0
        }));
        // Just past "the": back to the end of "the".
        assert_eq!(r.settle(rests[1] + 1.0), rests[1]);
        // Most of the way through "beginning": still back to "the".
        assert_eq!(r.settle(rests[2] - 1.0), rests[1]);
        assert_eq!(r.settle(rests[2]), rests[2]);
        assert_eq!(r.settle(0.5), 0.0);
        assert_eq!(r.settle(r.end), r.end);
    }
}
