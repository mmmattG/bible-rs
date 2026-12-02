//! Study › Memory: every passage being memorised, by reference only so the list never gives one
//! away. Suggested passages lead and the rest stay steady, with any snoozed (from a row's context
//! menu) last; nothing is counted or dated. A row recalls its passage, and Practise recalls the
//! suggested ones in turn: of those the page shows, so a filter or a book's own Practise queues
//! just what is on screen.

use std::f32::consts::{FRAC_PI_2, TAU};

use eframe::egui::{Color32, Painter, Pos2, Rect, Role, Sense, Shape, Stroke, Ui, WidgetInfo, pos2, vec2};

use bible_core::VerseRef;
use bible_core::memory::{Fluency, Memorised, MemoryOrder};

use super::{Empty, PageEnv, Tone, group_label, text};
use crate::actions::Action;
use crate::icons;
use crate::theme::{self, Palette, Theme};
use crate::widgets::{self, Button, Kind};

const ROW: f32 = 44.0;
/// The mastery ring's diameter.
const RING: f32 = 18.0;
/// How long a passage can be snoozed for, in days.
pub const SNOOZE_DAYS: [u32; 4] = [1, 3, 7, 30];

/// "1 day", "3 days", "1 week" or "1 month".
pub fn snooze_length(days: u32) -> String {
    match days {
        1 => "1 day".into(),
        7 => "1 week".into(),
        30 => "1 month".into(),
        n => format!("{n} days"),
    }
}

#[derive(Default)]
pub struct State {
    /// In the Bible's order rather than by priority.
    bible_order: bool,
}

impl State {
    pub fn order(&self) -> MemoryOrder {
        if self.bible_order { MemoryOrder::Bible } else { MemoryOrder::Priority }
    }

    pub fn show(&mut self, ui: &mut Ui, content: Rect, env: &PageEnv<'_>, actions: &mut Vec<Action>) -> f32 {
        let p = env.settings.theme.palette();
        let painter = ui.painter().clone();
        let (left, right, top) = (content.left(), content.right(), content.top());
        let now = bible_core::study::now();
        let any = env.study.has_memorised();

        let subtitle = if !any { "Nothing memorised yet" } else { "Passages you are memorising" };
        super::title(&painter, p, left, top, "Memory", subtitle);
        if !any {
            let empty = Empty {
                glyph: icons::cards,
                tone: Tone::Accent,
                title: "Passages you memorise will live here",
                body: "Select verses and press M to memorise them, then practise them here from memory.",
                buttons: &[Button::new(Kind::Primary, "Open John 1")],
                hints: &[(&["M"], "Memorise the selected verses")],
                width: 360.0,
            };
            return super::bookmarks::empty_page(ui, p, content, &empty, actions);
        }

        // The rows, filtered by the toolbar field on the reference and the book's name.
        let t = super::reading_text(env);
        let book_name = |m: &Memorised| {
            t.as_ref()
                .map(|t| t.meta.book_short(m.first.book).to_string())
                .unwrap_or_else(|| m.first.book.name().into())
        };
        let q = env.query.trim().to_lowercase();
        let shown = |order: MemoryOrder| -> Vec<&Memorised> {
            env.study
                .memorised_by(order, now)
                .into_iter()
                .filter(|m| {
                    q.is_empty()
                        || m.reference().to_lowercase().contains(&q)
                        || book_name(m).to_lowercase().contains(&q)
                })
                .collect()
        };
        let rows = shown(self.order());

        let cy = top + 26.0 + 16.0;
        let (label, queue) = practise_button(&rows, now);
        let (button, resp) =
            Button::new(Kind::Primary, label).show_right(ui, p, right, cy, ui.scope_id().with("practise"));
        if resp.clicked() {
            actions.push(Action::PractisePassages(queue));
        }
        let (_, pick) = widgets::segmented_tight(
            ui,
            p,
            pos2(button.left() - 8.0, cy),
            ui.scope_id().with("order"),
            &["Priority", "Bible order"],
            usize::from(self.bible_order),
        );
        if let Some(i) = pick {
            self.bible_order = i == 1;
        }
        // In the order just picked, if it changed.
        let rows = if pick.is_some() { shown(self.order()) } else { rows };

        let theme = env.settings.theme;
        let mut y = top + 58.0 + 20.0;
        if self.bible_order {
            for book in rows.chunk_by(|a, b| a.first.book == b.first.book) {
                let first = book[0].first;
                group_label(&painter, p, left, y + 12.0, &book_name(book[0]));
                let (label, queue) = practise_button(book, now);
                let id = ui.scope_id().with(("practise-book", first.book.0));
                let ghost = Button::new(Kind::Ghost, label).small();
                let (_, resp) = ghost.show_right(ui, p, right - 16.0 + ghost.rest_inset(), y + 20.0, id);
                if resp.clicked() {
                    actions.push(Action::PractisePassages(queue));
                }
                y += 32.0;
                for m in book {
                    let label = m.chapter_and_verses();
                    let row = Row { m, label: &label, lead: m.is_suggested(now), snoozed: m.is_snoozed(now) };
                    y = passage_row(ui, &painter, p, theme, content, y, row, actions);
                }
            }
        } else {
            let (snoozed, awake): (Vec<&Memorised>, Vec<&Memorised>) =
                rows.into_iter().partition(|m| m.is_snoozed(now));
            let (suggested, steady): (Vec<&Memorised>, Vec<&Memorised>) =
                awake.into_iter().partition(|m| m.is_suggested(now));
            let sections =
                [("Suggested", suggested, true), ("Steady", steady, false), ("Snoozed", snoozed, false)];
            for (name, section, lead) in sections {
                if section.is_empty() {
                    continue;
                }
                group_label(&painter, p, left, y + 12.0, name);
                y += 32.0;
                for m in section {
                    let label = m.reference();
                    let row = Row { m, label: &label, lead, snoozed: m.is_snoozed(now) };
                    y = passage_row(ui, &painter, p, theme, content, y, row, actions);
                }
            }
        }
        y
    }
}

/// What a Practise button over `passages` says, and the passages it queues: the suggested ones, or
/// all of them if none are.
fn practise_button(passages: &[&Memorised], now: i64) -> (&'static str, Vec<VerseRef>) {
    let label = if passages.iter().any(|m| m.is_suggested(now)) { "Practise" } else { "Practise all" };
    let queue = practice(passages.to_vec(), now).iter().map(|m| m.first).collect();
    (label, queue)
}

/// The passages to practise of `passages`, in their order: the suggested ones; if none are, the
/// ones not snoozed; and if every one is, all of them.
pub fn practice(passages: Vec<&Memorised>, now: i64) -> Vec<&Memorised> {
    if passages.iter().any(|m| m.is_suggested(now)) {
        passages.into_iter().filter(|m| m.is_suggested(now)).collect()
    } else if passages.iter().any(|m| !m.is_snoozed(now)) {
        passages.into_iter().filter(|m| !m.is_snoozed(now)).collect()
    } else {
        passages
    }
}

/// A passage's row: its label (the reference, or chapter and verses under its book's heading),
/// whether it is suggested, in full contrast, rather than steady and muted, and whether snoozed.
struct Row<'a> {
    m: &'a Memorised,
    label: &'a str,
    lead: bool,
    snoozed: bool,
}

/// One passage: its reference and mastery ring, recalled on a click, with remove on hover or in
/// its context menu, which also snoozes it. Returns the row's bottom.
#[allow(clippy::too_many_arguments)]
fn passage_row(
    ui: &mut Ui,
    painter: &Painter,
    p: &Palette,
    theme: Theme,
    content: Rect,
    y: f32,
    Row { m, label, lead, snoozed }: Row<'_>,
    actions: &mut Vec<Action>,
) -> f32 {
    let (left, right) = (content.left(), content.right());
    let row = Rect::from_min_size(pos2(left, y), vec2(right - left, ROW));
    let resp = ui.interact(row, ui.scope_id().with(("memory", m.first.key())), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, accessible_label(m, lead, snoozed)));
    let hovered = ui.rect_contains_pointer(row);
    if hovered {
        let fill = if resp.is_pointer_button_down_on() { p.fill_strong } else { p.fill };
        painter.rect_filled(row, 12.0, fill);
    } else {
        painter.hline(row.x_range(), row.bottom() - 0.5, Stroke::new(1.0, p.separator));
    }
    let ink = if lead { p.ink } else { p.ink_2 };
    text(painter, left + 14.0, y + 12.0, 20.0, label, theme::ui_semibold(13.0), ink, false);

    let bin = Rect::from_min_size(pos2(right - 16.0 - 28.0, y + (ROW - 28.0) / 2.0), vec2(28.0, 28.0));
    let ring = pos2(bin.left() - 8.0 - RING / 2.0, row.center().y);
    mastery_ring(painter, p, theme, ring, m, if lead { 1.0 } else { steady(theme) });
    let meta = match () {
        _ if !lead => None,
        _ if m.is_relearning() => Some("Again"),
        _ if m.is_new() => Some("New"),
        _ => None,
    };
    if let Some(meta) = meta {
        let x = ring.x - RING / 2.0 - 10.0;
        text(painter, x, y + 14.0, 16.0, meta, theme::ui_font(12.0), p.ink_3, true);
    }

    let mut acted = false;
    if hovered {
        let id = ui.scope_id().with(("memory-forget", m.first.key()));
        if widgets::round_button(ui, p, bin, icons::trash, id).on_hover_text("Stop memorising").clicked() {
            acted = true;
            actions.push(Action::ForgetPassage(m.first));
        }
    }
    if resp.clicked() && !acted {
        actions.push(Action::RecallPassage(m.first));
    }
    resp.context_menu(|ui| {
        if snoozed && ui.button("Unsnooze").clicked() {
            actions.push(Action::UnsnoozePassage(m.first));
        }
        ui.menu_button("Snooze", |ui| {
            for days in SNOOZE_DAYS {
                if ui.button(snooze_length(days)).clicked() {
                    actions.push(Action::SnoozePassage(m.first, days));
                }
            }
        });
        if ui.button("Stop memorising").clicked() {
            actions.push(Action::ForgetPassage(m.first));
        }
    });
    y + ROW
}

/// What a screen reader says for a row: the reference and its state, never a number or date.
fn accessible_label(m: &Memorised, lead: bool, snoozed: bool) -> String {
    let state = match () {
        _ if snoozed => "Snoozed",
        _ if lead => "Suggested",
        _ => "Steady",
    };
    let mut parts = vec![m.reference(), state.to_string()];
    if m.is_relearning() {
        parts.push("Again".into());
    }
    parts.push(fluency_name(m.progress.fluency).into());
    parts.join(", ")
}

fn fluency_name(fluency: Fluency) -> &'static str {
    match fluency {
        Fluency::New => "New",
        Fluency::Effortful => "Effortful",
        Fluency::Clean => "Clean",
        Fluency::Fluent => "Fluent",
    }
}

/// How strongly a steady passage shows its ring: muted, while keeping 3:1 against the page and
/// hover fill in every theme.
fn steady(theme: Theme) -> f32 {
    match theme {
        Theme::Dark => 0.78,
        Theme::Sepia => 0.92,
        Theme::Light => 0.85,
    }
}

/// How well a passage is known: a ring filled clockwise from 12 o'clock by its mastery, coloured
/// by how easily it comes back; a dashed circle before its first recall. `strength` softens it.
fn mastery_ring(painter: &Painter, p: &Palette, theme: Theme, center: Pos2, m: &Memorised, strength: f32) {
    let r = RING / 2.0 - 1.0;
    let Some(mastery) = m.progress.mastery() else {
        let circle = arc_points(center, r, 1.0);
        let stroke = Stroke::new(1.5, p.ink_2.gamma_multiply(strength));
        painter.extend(Shape::dashed_line(&circle, stroke, 2.4, 2.4));
        return;
    };
    let width = 2.0;
    painter.circle_stroke(center, r, Stroke::new(width, p.ink_3.gamma_multiply(0.25 * strength)));
    // Softened against the page rather than made translucent, so the round caps don't show
    // darker where they overlap the arc.
    let color = p.paper.lerp_to_gamma(fluency_color(p, theme, m.progress.fluency), strength);
    let arc = arc_points(center, r, mastery as f32);
    if mastery < 1.0 {
        for end in [arc[0], arc[arc.len() - 1]] {
            painter.circle_filled(end, width / 2.0, color);
        }
    }
    painter.add(Shape::line(arc, Stroke::new(width, color)));
}

fn fluency_color(p: &Palette, theme: Theme, fluency: Fluency) -> Color32 {
    match fluency {
        Fluency::New => p.ink_3,
        // An ochre dark enough for 3:1 on each theme's page, where the orange highlight isn't.
        Fluency::Effortful => match theme {
            Theme::Light => Color32::from_rgb(0x9A, 0x5A, 0x0A),
            Theme::Sepia => Color32::from_rgb(0x87, 0x4D, 0x09),
            Theme::Dark => Color32::from_rgb(0xE0, 0xA8, 0x4E),
        },
        Fluency::Clean => p.accent,
        Fluency::Fluent => p.success,
    }
}

/// Points along a circle of radius `r` from 12 o'clock clockwise, `t` of the way round.
fn arc_points(center: Pos2, r: f32, t: f32) -> Vec<Pos2> {
    let n = ((64.0 * t).ceil() as usize).max(2);
    (0..=n)
        .map(|i| {
            let a = -FRAC_PI_2 + TAU * t * i as f32 / n as f32;
            center + r * vec2(a.cos(), a.sin())
        })
        .collect()
}
