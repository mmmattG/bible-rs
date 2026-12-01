//! YouVersion Platform API (api.youversion.com) — licensed translations such as NIV (111) where
//! the user's YouVersion Platform App Key has accepted the publisher's license.
//!
//! Chapters are requested via `GET /v1/bibles/{bible_id}/passages/{BOOK}.{CHAPTER}?format=html`
//! with the `X-YVP-App-Key` header. Version copyright attribution is fetched from
//! `GET /v1/bibles/{bible_id}` when not already configured.

use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::Value;

use super::{BookShare, CachePolicy, FetchedChapter, Source, http_agent, read_body};
use crate::books::ChapterIdx;
use crate::model::{MarkKind, Style, Translation, TranslationBuilder, TranslationMeta};
use crate::usfm::{Para, char_style, para_kind, verse_range};
use crate::xml::{self, Tok};

pub const DEFAULT_BASE: &str = "https://api.youversion.com/v1";
pub const SIGN_UP_URL: &str = "https://platform.youversion.com";
/// YouVersion's canonical Bible ID for the New International Version (NIV 2011).
pub const NIV_BIBLE_ID: &str = "111";

pub struct YouVersion {
    base: String,
    bible_id: String,
    agent: ureq::Agent,
    copyright: Mutex<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YouVersionBible {
    pub id: String,
    pub name: String,
    pub abbreviation: String,
    pub language: String,
    pub copyright: String,
}

impl YouVersion {
    pub fn new(bible_id: &str) -> Self {
        Self::with_base(DEFAULT_BASE, bible_id)
    }

    pub fn with_base(base: &str, bible_id: &str) -> Self {
        Self {
            base: base.trim_end_matches('/').to_string(),
            bible_id: bible_id.to_string(),
            agent: http_agent(),
            copyright: Mutex::new(None),
        }
    }

    fn fetch_copyright(&self, key: &str) -> Option<String> {
        if let Some(cached) = self.copyright.lock().unwrap().clone() {
            return (!cached.is_empty()).then_some(cached);
        }
        let url = format!("{}/bibles/{}", self.base, self.bible_id);
        let body = read_body(
            self.agent.get(&url).header("X-YVP-App-Key", key).header("Accept", "application/json").call(),
            "YouVersion Platform",
        )
        .ok()?;
        let v: Value = serde_json::from_str(&body).ok()?;
        let obj = v.get("data").filter(|d| d.is_object()).unwrap_or(&v);
        let copyright = obj
            .get("copyright")
            .and_then(Value::as_str)
            .or_else(|| obj.get("promotional_content").and_then(Value::as_str))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        *self.copyright.lock().unwrap() = Some(copyright.clone());
        (!copyright.is_empty()).then_some(copyright)
    }
}

/// Lists the Bibles a YouVersion Platform App Key is licensed to access.
///
/// `language` is an ISO 639-3 / BCP47 language range (defaults to `"eng"`, since the API requires
/// `language_ranges[]`).
pub fn list_bibles(base: &str, key: &str, language: Option<&str>) -> Result<Vec<YouVersionBible>> {
    let base = base.trim_end_matches('/');
    let lang = language.filter(|l| !l.trim().is_empty()).unwrap_or("eng");
    let agent = http_agent();
    let mut out = Vec::new();
    let mut next_token: Option<String> = None;

    for _ in 0..10 {
        let mut url = format!("{base}/bibles?language_ranges[]={lang}");
        if let Some(tok) = &next_token {
            url.push_str(&format!("&page_token={}", url_encode(tok)));
        }
        let body = read_body(
            agent.get(&url).header("X-YVP-App-Key", key).header("Accept", "application/json").call(),
            "YouVersion Platform",
        )?;
        let v: Value = serde_json::from_str(&body).context("unexpected YouVersion Platform response")?;
        let items = v
            .get("data")
            .and_then(Value::as_array)
            .or_else(|| v.as_array())
            .context("YouVersion Platform response has no data")?;
        for item in items {
            let Some(id) = bible_id_string(item.get("id")) else { continue };
            let abbrev =
                first_non_empty(item, &["localized_abbreviation", "abbreviation"]).unwrap_or_default();
            let name = first_non_empty(item, &["localized_title", "title", "name"])
                .unwrap_or_else(|| abbrev.clone());
            let language = first_non_empty(item, &["language_tag", "language"]).unwrap_or_default();
            let copyright = first_non_empty(item, &["copyright", "promotional_content"]).unwrap_or_default();
            if !id.is_empty() && (!abbrev.is_empty() || !name.is_empty()) {
                out.push(YouVersionBible { id, name, abbreviation: abbrev, language, copyright });
            }
        }
        next_token = v
            .get("next_page_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if next_token.is_none() {
            break;
        }
    }

    // Put NIV (111) first if present, then sort alphabetically by abbreviation.
    out.sort_by(|a, b| {
        let a_niv = a.id == NIV_BIBLE_ID;
        let b_niv = b.id == NIV_BIBLE_ID;
        b_niv
            .cmp(&a_niv)
            .then_with(|| a.abbreviation.to_lowercase().cmp(&b.abbreviation.to_lowercase()))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out.dedup_by(|a, b| a.id == b.id);
    Ok(out)
}

fn bible_id_string(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => {
            let s = s.trim();
            (!s.is_empty()).then(|| s.to_string())
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn first_non_empty(obj: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|k| obj.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(str::to_string)
}

fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

impl Source for YouVersion {
    fn policy(&self) -> CachePolicy {
        CachePolicy {
            // Conservative cap honoring publisher non-archiving / general-use boundaries
            // (Biblica NIV, etc.): at most 500 verses, never a complete book, refreshed within 14 days.
            max_verses: 500,
            book_share: BookShare::LessThanWhole,
            max_age_secs: 14 * 86_400,
            min_request_interval: Duration::from_secs(1),
        }
    }

    fn fetch(&self, key: &str, c: ChapterIdx) -> Result<FetchedChapter> {
        let passage = format!("{}.{}", c.book().info().code, c.chapter());
        let url = format!(
            "{}/bibles/{}/passages/{passage}?format=html&include_headings=true&include_notes=false",
            self.base, self.bible_id
        );
        let body = read_body(
            self.agent.get(&url).header("X-YVP-App-Key", key).header("Accept", "application/json").call(),
            "YouVersion Platform",
        )?;
        let v: Value = serde_json::from_str(&body).context("unexpected YouVersion Platform response")?;
        let payload = v.get("data").filter(|d| d.is_object()).unwrap_or(&v);
        let content = payload
            .get("content")
            .and_then(Value::as_str)
            .context("YouVersion Platform response has no content")?;
        let mut chapter = parse_html(c, content);
        if chapter.verse_count() == 0 {
            chapter = super::esv::parse_text(c, content);
        }
        anyhow::ensure!(
            chapter.verse_count() > 0,
            "YouVersion Platform: no text came back for {}",
            c.display()
        );
        let copyright = payload
            .get("copyright")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| self.fetch_copyright(key));
        Ok(FetchedChapter { chapter, copyright, fums_token: None })
    }
}

#[derive(Clone, Copy)]
enum Frame {
    Other,
    Skip,
    VerseLabel { active_verse: Option<u32> },
    Heading,
    Style(Style),
}

/// Parses YouVersion Platform passage HTML into the common translation model.
pub fn parse_html(c: ChapterIdx, html: &str) -> Translation {
    let mut b = TranslationBuilder::new(TranslationMeta::default());
    b.begin_book(c.book());
    b.begin_chapter(c.chapter() as u32);

    let mut stack: Vec<Frame> = Vec::new();
    let mut skip_depth = 0usize;
    let mut heading_buf: Option<(MarkKind, u8, String)> = None;
    let mut label_buf: Option<(Option<u32>, String)> = None;
    let mut current_verse: Option<u32> = None;

    for tok in xml::tokens(html) {
        match tok {
            Tok::Start { name, attrs } => {
                if skip_depth > 0 {
                    skip_depth += 1;
                    stack.push(Frame::Skip);
                    continue;
                }
                let classes = xml::attr(attrs, "class").unwrap_or_default();
                if is_skip_tag(name, &classes) {
                    skip_depth = 1;
                    stack.push(Frame::Skip);
                    continue;
                }
                if is_verse_label(&classes) {
                    label_buf = Some((current_verse, String::new()));
                    stack.push(Frame::VerseLabel { active_verse: current_verse });
                    continue;
                }
                if let Some((start, end)) = verse_from_attrs(attrs, &classes) {
                    if current_verse != Some(start) {
                        b.begin_verse(start, end);
                        current_verse = Some(start);
                    }
                    stack.push(Frame::Other);
                    continue;
                }
                if let Some((kind, level)) = heading_from_tag(name, &classes) {
                    heading_buf = Some((kind, level, String::new()));
                    stack.push(Frame::Heading);
                    continue;
                }
                if let Some((kind, level)) = block_mark_from_tag(name, &classes) {
                    b.mark(kind, level);
                    stack.push(Frame::Other);
                    continue;
                }
                if let Some(style) = style_from_tag(name, &classes) {
                    if heading_buf.is_none() {
                        b.push_style(style);
                        stack.push(Frame::Style(style));
                    } else {
                        stack.push(Frame::Other);
                    }
                    continue;
                }
                stack.push(Frame::Other);
            }
            Tok::Empty { name, attrs } => {
                if skip_depth > 0 {
                    continue;
                }
                let classes = xml::attr(attrs, "class").unwrap_or_default();
                if let Some((start, end)) = verse_from_attrs(attrs, &classes) {
                    if current_verse != Some(start) {
                        b.begin_verse(start, end);
                        current_verse = Some(start);
                    }
                } else if name.eq_ignore_ascii_case("br") && heading_buf.is_none() {
                    b.mark(MarkKind::Poetry, 1);
                }
            }
            Tok::End { .. } => {
                let Some(frame) = stack.pop() else { continue };
                match frame {
                    Frame::Skip => skip_depth = skip_depth.saturating_sub(1),
                    Frame::VerseLabel { active_verse } => {
                        if let Some((_, text)) = label_buf.take() {
                            let (start, end) = verse_range(text.trim());
                            // Only open a verse from the label when the parent didn't already open it.
                            if start > 0 && active_verse != Some(start) && current_verse != Some(start) {
                                b.begin_verse(start, end);
                                current_verse = Some(start);
                            }
                        }
                    }
                    Frame::Heading => {
                        if let Some((kind, level, text)) = heading_buf.take() {
                            let trimmed = text.trim();
                            if !trimmed.is_empty() {
                                b.heading(kind, level, trimmed);
                            }
                        }
                    }
                    Frame::Style(style) => b.pop_style(style),
                    Frame::Other => {}
                }
            }
            Tok::Text(t) => {
                if skip_depth > 0 {
                    continue;
                }
                if let Some((_, buf)) = &mut label_buf {
                    buf.push_str(&t);
                } else if let Some((_, _, buf)) = &mut heading_buf {
                    buf.push_str(&t);
                } else {
                    b.text(&t);
                }
            }
        }
    }
    if let Some((kind, level, text)) = heading_buf.take() {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            b.heading(kind, level, trimmed);
        }
    }
    b.finish()
}

fn has_class(classes: &str, needle: &str) -> bool {
    classes.split_whitespace().any(|c| c == needle)
}

fn is_skip_tag(name: &str, classes: &str) -> bool {
    if matches!(name, "script" | "style" | "sup") && !is_verse_label(classes) {
        return true;
    }
    classes.split_whitespace().any(|c| {
        matches!(c, "yv-n" | "note" | "footnote" | "ft" | "fr" | "fq" | "fqa" | "x" | "xt" | "xo" | "rq")
            || c.starts_with("yv-n")
            || c.contains("footnote")
    })
}

fn is_verse_label(classes: &str) -> bool {
    has_class(classes, "yv-vlbl") || has_class(classes, "label") || has_class(classes, "versenum")
}

fn verse_from_attrs(attrs: &str, classes: &str) -> Option<(u32, u32)> {
    // `<span class="yv-v" v="16">` or `<span class="yv-v" v="17" ev="18">`
    if let Some(v) = xml::attr(attrs, "v") {
        let (start, mut end) = verse_range(&v);
        if start > 0 {
            if let Some(ev) = xml::attr(attrs, "ev")
                && let Ok(e) = ev.trim().parse::<u32>()
                && e >= start
            {
                end = e;
            }
            return Some((start, end));
        }
    }
    // `<span class="verse" data-usfm="JHN.3.16">` or `JHN.3.17+JHN.3.18`
    if let Some(usfm) = xml::attr(attrs, "data-usfm") {
        let mut start = 0u32;
        let mut end = 0u32;
        for part in usfm.split('+') {
            if let Some(v_part) = part.split('.').nth(2) {
                let (s, e) = verse_range(v_part);
                if s > 0 {
                    if start == 0 {
                        start = s;
                    }
                    end = end.max(e);
                }
            }
        }
        if start > 0 {
            return Some((start, end.max(start)));
        }
    }
    if has_class(classes, "yv-v")
        && let Some(num) = xml::attr(attrs, "data-verse")
    {
        let (s, e) = verse_range(&num);
        if s > 0 {
            return Some((s, e));
        }
    }
    None
}

fn heading_from_tag(name: &str, classes: &str) -> Option<(MarkKind, u8)> {
    for cls in classes.split_whitespace() {
        let raw = cls.strip_prefix("yv-").unwrap_or(cls);
        if let Para::Heading(kind, level) = para_kind(raw) {
            return Some((kind, level));
        }
        if matches!(cls, "yv-h" | "heading" | "subhead") {
            return Some((MarkKind::Heading, 1));
        }
    }
    match name {
        "h1" => Some((MarkKind::Heading, 0)),
        "h2" | "h3" | "h4" => Some((MarkKind::Heading, 1)),
        _ => None,
    }
}

fn block_mark_from_tag(name: &str, classes: &str) -> Option<(MarkKind, u8)> {
    for cls in classes.split_whitespace() {
        let raw = cls.strip_prefix("yv-").unwrap_or(cls);
        if let Para::Break(kind, level) = para_kind(raw) {
            return Some((kind, level));
        }
    }
    if name == "p" { Some((MarkKind::Paragraph, 0)) } else { None }
}

fn style_from_tag(name: &str, classes: &str) -> Option<Style> {
    for cls in classes.split_whitespace() {
        let raw = cls.strip_prefix("yv-").unwrap_or(cls);
        if let Some(Some(style)) = char_style(raw) {
            return Some(style);
        }
        match cls {
            "words-of-jesus" => return Some(Style::WordsOfJesus),
            "smcaps" | "small-caps" => return Some(Style::DivineName),
            _ => {}
        }
    }
    match name {
        "i" | "em" => Some(Style::Italic),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::books::{BookId, VerseRef};

    // The *format* of YouVersion Platform HTML responses, filled with public-domain (KJV) wording.
    const JOHN_HTML: &str = r#"<div class="yv-content">
      <div class="s1">Jesus and Nicodemus</div>
      <div class="p">
        <span class="yv-v" v="16"><span class="yv-vlbl">16&nbsp;</span>For God so loved the world, <span class="wj">that he gave</span><span class="yv-n"><span class="ft">a footnote</span></span></span>
        <span class="yv-v" v="17" ev="18"><span class="yv-vlbl">17-18 </span>For God sent not his Son.</span>
      </div>
    </div>"#;

    const PSALM_HTML: &str = r#"<div class="yv-content">
      <div class="d">A Psalm of David.</div>
      <div class="q1"><span class="yv-v" v="1"></span><span class="yv-vlbl">1 </span>The <span class="nd">LORD</span> is my shepherd;</div>
      <div class="q2">I shall not want.</div>
      <div class="b"></div>
      <div class="q1"><span class="yv-v" v="2"></span><span class="yv-vlbl">2 </span>He maketh me to lie down in <i>green</i> pastures.</div>
    </div>"#;

    const LABEL_ONLY_HTML: &str = r#"<div class="yv-content">
      <p class="verse"><span class="label">16</span>For God so loved the world.</p>
    </div>"#;

    #[test]
    fn parses_prose_headings_red_letters_and_bridges() {
        let c = ChapterIdx::new(BookId(42), 3).unwrap();
        let t = parse_html(c, JOHN_HTML);
        let v16 = t.find(VerseRef::new(BookId(42), 3, 16)).unwrap();
        assert_eq!(v16.plain_text(), "For God so loved the world, that he gave");
        assert_eq!(
            v16.marks.iter().map(|m| m.kind).collect::<Vec<_>>(),
            [MarkKind::Heading, MarkKind::Paragraph]
        );
        assert_eq!(v16.spans[0].style, Style::WordsOfJesus);
        let v17 = t.find(VerseRef::new(BookId(42), 3, 18)).unwrap();
        assert_eq!((v17.number, v17.number_end), (17, 18));
        assert_eq!(v17.plain_text(), "For God sent not his Son.");
    }

    #[test]
    fn parses_psalm_poetry_milestones_and_styles() {
        let c = ChapterIdx::new(BookId::PSALMS, 23).unwrap();
        let t = parse_html(c, PSALM_HTML);
        let v1 = t.find(VerseRef::new(BookId::PSALMS, 23, 1)).unwrap();
        assert_eq!(v1.plain_text(), "The LORD is my shepherd; I shall not want.");
        assert_eq!(
            v1.marks.iter().map(|m| (m.kind, m.level)).collect::<Vec<_>>(),
            [(MarkKind::PsalmTitle, 0), (MarkKind::Poetry, 1), (MarkKind::Poetry, 2)]
        );
        assert_eq!(v1.spans[0].style, Style::DivineName);
        let v2 = t.find(VerseRef::new(BookId::PSALMS, 23, 2)).unwrap();
        assert_eq!(v2.plain_text(), "He maketh me to lie down in green pastures.");
        assert_eq!(v2.marks[0].kind, MarkKind::Blank);
        assert_eq!(v2.spans[0].style, Style::Italic);
    }

    #[test]
    fn parses_label_only_fallback() {
        let c = ChapterIdx::new(BookId(42), 3).unwrap();
        let t = parse_html(c, LABEL_ONLY_HTML);
        let v16 = t.find(VerseRef::new(BookId(42), 3, 16)).unwrap();
        assert_eq!(v16.plain_text(), "For God so loved the world.");
    }
}
