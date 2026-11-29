//! Styled captions: layout from word timings, presets, and export.
//!
//! * Layout respects characters per line, lines per caption, reading speed
//!   (characters per second), minimum/maximum duration, pauses and sentence
//!   ends, and Slovak/Czech typography: a line never ends with a one-letter
//!   word (v, s, z, k, a, i, o, u).
//! * Styles describe font, size, colours, outline, box, position and an
//!   optional highlight of the word being spoken (Reels / TikTok style).
//! * Export: SRT (editable subtitle track in Resolve and Premiere), ASS (full
//!   styling incl. word highlight — also usable for burn-in), and FCPXML
//!   titles for DaVinci Resolve.

use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

use crate::timecode::FrameRate;
use crate::transcription::{Segment, Word};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Position {
    Top,
    Middle,
    Bottom,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Aspect {
    /// 1920×1080
    Landscape,
    /// 1080×1920 (Reels, TikTok, Shorts)
    Portrait,
}

impl Aspect {
    pub fn size(self) -> (u32, u32) {
        match self {
            Aspect::Landscape => (1920, 1080),
            Aspect::Portrait => (1080, 1920),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CaptionStyle {
    pub font_family: String,
    /// Pixels at the reference resolution of `aspect`.
    pub font_size: u32,
    pub bold: bool,
    pub uppercase: bool,
    /// "#RRGGBB"
    pub text_color: String,
    /// Colour of the word being spoken; `None` = no highlight.
    pub highlight_color: Option<String>,
    pub outline_color: String,
    pub outline_width: f32,
    pub shadow: f32,
    /// Box behind the text, "#RRGGBBAA"; `None` = outline only.
    pub box_color: Option<String>,
    pub position: Position,
    /// Distance from the top/bottom edge, % of frame height.
    pub margin_percent: f32,
    pub aspect: Aspect,
}

impl Default for CaptionStyle {
    fn default() -> Self {
        Self {
            font_family: "Inter".into(),
            font_size: 46,
            bold: false,
            uppercase: false,
            text_color: "#FFFFFF".into(),
            highlight_color: None,
            outline_color: "#000000".into(),
            outline_width: 2.0,
            shadow: 1.0,
            box_color: None,
            position: Position::Bottom,
            margin_percent: 7.0,
            aspect: Aspect::Landscape,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CaptionLayout {
    pub max_chars_per_line: usize,
    pub max_lines: usize,
    /// Hard limit of words per caption (1–3 for punchy Reels captions).
    pub max_words: Option<usize>,
    pub min_duration_s: f64,
    pub max_duration_s: f64,
    /// Reading speed limit (characters per second).
    pub max_cps: f64,
    /// Break captions at pauses longer than this.
    pub pause_break_s: f64,
    /// Minimum gap between consecutive captions.
    pub min_gap_s: f64,
    /// Keep one-letter prepositions/conjunctions with the next word.
    pub keep_short_words_together: bool,
}

impl Default for CaptionLayout {
    fn default() -> Self {
        Self {
            max_chars_per_line: 42,
            max_lines: 2,
            max_words: None,
            min_duration_s: 1.0,
            max_duration_s: 6.0,
            max_cps: 17.0,
            pause_break_s: 0.7,
            min_gap_s: 0.08,
            keep_short_words_together: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub style: CaptionStyle,
    pub layout: CaptionLayout,
}

/// Popular free fonts (SIL Open Font License) with full Slovak/Czech coverage.
pub const FONTS: &[&str] = &["Montserrat", "Poppins", "Inter", "Bebas Neue", "Roboto", "Open Sans", "Anton", "Lato"];

pub fn presets() -> Vec<Preset> {
    let reels = CaptionLayout { max_chars_per_line: 18, max_lines: 1, max_words: Some(3), min_duration_s: 0.4, max_duration_s: 2.5, max_cps: 25.0, pause_break_s: 0.4, ..Default::default() };
    vec![
        Preset {
            id: "reels_bold",
            name: "Reels · Bold",
            description: "Big uppercase words, spoken word highlighted in yellow.",
            style: CaptionStyle {
                font_family: "Montserrat".into(),
                font_size: 86,
                bold: true,
                uppercase: true,
                highlight_color: Some("#FFE14D".into()),
                outline_width: 6.0,
                shadow: 0.0,
                position: Position::Middle,
                margin_percent: 0.0,
                aspect: Aspect::Portrait,
                ..Default::default()
            },
            layout: reels.clone(),
        },
        Preset {
            id: "reels_box",
            name: "Reels · Box",
            description: "Two short lines on a dark box, highlight in green.",
            style: CaptionStyle {
                font_family: "Poppins".into(),
                font_size: 64,
                bold: true,
                highlight_color: Some("#4ADE80".into()),
                outline_width: 0.0,
                shadow: 0.0,
                box_color: Some("#000000B3".into()),
                position: Position::Bottom,
                margin_percent: 22.0,
                aspect: Aspect::Portrait,
                ..Default::default()
            },
            layout: CaptionLayout { max_chars_per_line: 22, max_lines: 2, max_words: Some(6), ..reels.clone() },
        },
        Preset {
            id: "reels_one_word",
            name: "Reels · One word",
            description: "One word at a time, condensed display font.",
            style: CaptionStyle {
                font_family: "Bebas Neue".into(),
                font_size: 140,
                uppercase: true,
                outline_width: 5.0,
                shadow: 2.0,
                position: Position::Middle,
                margin_percent: 0.0,
                aspect: Aspect::Portrait,
                ..Default::default()
            },
            layout: CaptionLayout { max_words: Some(1), max_chars_per_line: 14, ..reels },
        },
        Preset {
            id: "youtube_classic",
            name: "YouTube · Classic",
            description: "Two lines at the bottom, outline and soft shadow.",
            style: CaptionStyle::default(),
            layout: CaptionLayout::default(),
        },
        Preset {
            id: "youtube_box",
            name: "YouTube · Box",
            description: "Broadcast-style captions on a translucent box.",
            style: CaptionStyle { font_family: "Roboto".into(), font_size: 44, outline_width: 0.0, shadow: 0.0, box_color: Some("#000000A6".into()), ..Default::default() },
            layout: CaptionLayout::default(),
        },
        Preset {
            id: "podcast_minimal",
            name: "Podcast · Minimal",
            description: "Single calm line, ideal for long interviews.",
            style: CaptionStyle { font_family: "Open Sans".into(), font_size: 40, text_color: "#F1F1F1".into(), outline_width: 1.5, ..Default::default() },
            layout: CaptionLayout { max_lines: 1, max_chars_per_line: 48, ..Default::default() },
        },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CaptionWord {
    pub start_s: f64,
    pub end_s: f64,
    pub text: String,
    /// 0-based line within the caption.
    pub line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Caption {
    pub start_s: f64,
    pub end_s: f64,
    pub lines: Vec<String>,
    pub words: Vec<CaptionWord>,
    pub speaker: Option<String>,
}

impl Caption {
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }
}

// ---------------------------------------------------------------- layout

const ONE_LETTER: &[&str] = &["v", "s", "z", "k", "a", "i", "o", "u", "V", "S", "Z", "K", "A", "I", "O", "U"];

/// Words with timings; segments without word timing get evenly spread words.
fn collect_words(segments: &[Segment]) -> Vec<(Word, Option<String>)> {
    let mut out = Vec::new();
    for s in segments {
        if !s.words.is_empty() {
            out.extend(s.words.iter().filter(|w| !w.text.trim().is_empty()).map(|w| (w.clone(), s.speaker.clone())));
            continue;
        }
        let tokens: Vec<&str> = s.text.split_whitespace().collect();
        let total: usize = tokens.iter().map(|t| t.chars().count() + 1).sum();
        let dur = (s.end_s - s.start_s).max(0.0);
        let mut t = s.start_s;
        for tok in tokens {
            let d = dur * (tok.chars().count() + 1) as f64 / total.max(1) as f64;
            out.push((Word { start_s: t, end_s: t + d, text: tok.to_string(), probability: 1.0 }, s.speaker.clone()));
            t += d;
        }
    }
    out
}

/// A unit is one word, or a one-letter word glued to the next word.
struct Unit {
    words: Vec<(Word, Option<String>)>,
}

impl Unit {
    fn text(&self) -> String {
        self.words.iter().map(|w| w.0.text.as_str()).collect::<Vec<_>>().join(" ")
    }
    fn len(&self) -> usize {
        self.text().chars().count()
    }
    fn start(&self) -> f64 {
        self.words[0].0.start_s
    }
    fn end(&self) -> f64 {
        self.words.last().unwrap().0.end_s
    }
    fn ends_sentence(&self) -> bool {
        self.words.last().map(|w| w.0.text.ends_with(['.', '?', '!', '…'])).unwrap_or(false)
    }
}

fn units(words: Vec<(Word, Option<String>)>, keep_short: bool) -> Vec<Unit> {
    let mut out: Vec<Unit> = Vec::new();
    let mut pending: Vec<(Word, Option<String>)> = Vec::new();
    for w in words {
        let short = keep_short && ONE_LETTER.contains(&w.0.text.as_str());
        pending.push(w);
        if !short {
            out.push(Unit { words: std::mem::take(&mut pending) });
        }
    }
    if !pending.is_empty() {
        out.push(Unit { words: pending });
    }
    out
}

/// Split units into ≤ `max_lines` lines of ≤ `max_chars`, balancing line lengths.
fn wrap(units: &[&Unit], max_chars: usize, max_lines: usize) -> Option<Vec<Vec<usize>>> {
    let total: usize = units.iter().map(|u| u.len()).sum::<usize>() + units.len().saturating_sub(1);
    if total <= max_chars {
        return Some(vec![(0..units.len()).collect()]);
    }
    if max_lines < 2 || units.len() < 2 {
        return None;
    }
    // Two lines: choose the split with the most even lengths (bottom line may be longer).
    let mut best: Option<(usize, usize)> = None;
    for k in 1..units.len() {
        let a: usize = units[..k].iter().map(|u| u.len()).sum::<usize>() + k - 1;
        let b: usize = units[k..].iter().map(|u| u.len()).sum::<usize>() + units.len() - k - 1;
        if a <= max_chars && b <= max_chars {
            let score = a.abs_diff(b) + if a > b { 2 } else { 0 };
            if best.map(|(s, _)| score < s).unwrap_or(true) {
                best = Some((score, k));
            }
        }
    }
    best.map(|(_, k)| vec![(0..k).collect(), (k..units.len()).collect()])
}

pub fn build(segments: &[Segment], l: &CaptionLayout) -> Vec<Caption> {
    let us = units(collect_words(segments), l.keep_short_words_together);
    let mut groups: Vec<Vec<&Unit>> = Vec::new();
    let mut cur: Vec<&Unit> = Vec::new();
    let capacity = l.max_chars_per_line * l.max_lines.max(1);
    for u in &us {
        if let Some(last) = cur.last() {
            let mut trial = cur.clone();
            trial.push(u);
            let words: usize = trial.iter().map(|x| x.words.len()).sum();
            let chars: usize = trial.iter().map(|x| x.len() + 1).sum();
            let too_many_words = l.max_words.map(|m| words > m && cur.iter().map(|x| x.words.len()).sum::<usize>() >= 1).unwrap_or(false);
            let pause = u.start() - last.end() > l.pause_break_s;
            let too_long = u.end() - cur[0].start() > l.max_duration_s;
            let speaker_change = u.words[0].1 != last.words[0].1 && u.words[0].1.is_some();
            let sentence = last.ends_sentence() && chars > capacity / 2;
            let no_fit = wrap(&trial, l.max_chars_per_line, l.max_lines).is_none();
            if too_many_words || pause || too_long || speaker_change || sentence || no_fit {
                groups.push(std::mem::take(&mut cur));
            }
        }
        cur.push(u);
    }
    if !cur.is_empty() {
        groups.push(cur);
    }

    let mut caps: Vec<Caption> = Vec::new();
    for g in groups {
        // A single over-long unit still becomes its own caption.
        let lines_idx = wrap(&g, l.max_chars_per_line, l.max_lines).unwrap_or_else(|| vec![(0..g.len()).collect()]);
        let mut lines = Vec::new();
        let mut words = Vec::new();
        for (li, idx) in lines_idx.iter().enumerate() {
            lines.push(idx.iter().map(|&i| g[i].text()).collect::<Vec<_>>().join(" "));
            for &i in idx {
                for (w, _) in &g[i].words {
                    words.push(CaptionWord { start_s: w.start_s, end_s: w.end_s, text: w.text.clone(), line: li });
                }
            }
        }
        caps.push(Caption { start_s: g[0].start(), end_s: g.last().unwrap().end(), lines, words, speaker: g[0].words[0].1.clone() });
    }

    // Timing: minimum duration and reading speed, never overlapping the next caption.
    for i in 0..caps.len() {
        let next_start = caps.get(i + 1).map(|c| c.start_s - l.min_gap_s).unwrap_or(f64::INFINITY);
        let chars = caps[i].text().chars().count() as f64;
        let want = l.min_duration_s.max(chars / l.max_cps.max(1.0));
        let c = &mut caps[i];
        if c.end_s - c.start_s < want {
            c.end_s = (c.start_s + want).min(next_start).max(c.end_s);
        }
        if c.end_s > next_start {
            // Never overlap the next caption; keep a sliver only if there is room.
            c.end_s = if next_start > c.start_s { next_start } else { c.start_s + 0.05 };
        }
    }
    caps
}

// ---------------------------------------------------------------- colours

/// "#RRGGBB[AA]" → (r, g, b, a) with a = 255 opaque.
fn rgba(hex: &str) -> (u8, u8, u8, u8) {
    let h = hex.trim_start_matches('#');
    let p = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("ff"), 16).unwrap_or(255);
    (p(0), p(2), p(4), if h.len() >= 8 { p(6) } else { 255 })
}

/// ASS colour &HAABBGGRR (AA: 00 = opaque).
fn ass_color(hex: &str) -> String {
    let (r, g, b, a) = rgba(hex);
    format!("&H{:02X}{:02X}{:02X}{:02X}", 255 - a, b, g, r)
}

fn fcpx_color(hex: &str) -> String {
    let (r, g, b, a) = rgba(hex);
    format!("{:.3} {:.3} {:.3} {:.3}", r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a as f32 / 255.0)
}

fn shape(s: &str, style: &CaptionStyle) -> String {
    if style.uppercase {
        s.to_uppercase()
    } else {
        s.to_string()
    }
}

// ---------------------------------------------------------------- SRT

pub fn to_srt(caps: &[Caption], style: &CaptionStyle) -> String {
    fn ts(t: f64) -> String {
        let ms = (t.max(0.0) * 1000.0).round() as u64;
        format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
    }
    let mut o = String::new();
    for (i, c) in caps.iter().enumerate() {
        let _ = write!(o, "{}\n{} --> {}\n{}\n\n", i + 1, ts(c.start_s), ts(c.end_s), shape(&c.text(), style));
    }
    o
}

// ---------------------------------------------------------------- ASS

fn ass_time(t: f64) -> String {
    let cs = (t.max(0.0) * 100.0).round() as u64;
    format!("{}:{:02}:{:02}.{:02}", cs / 360_000, cs / 6000 % 60, cs / 100 % 60, cs % 100)
}

fn ass_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('{', "(").replace('}', ")")
}

pub fn to_ass(caps: &[Caption], style: &CaptionStyle) -> String {
    let (w, h) = style.aspect.size();
    let align = match style.position {
        Position::Bottom => 2,
        Position::Middle => 5,
        Position::Top => 8,
    };
    let margin_v = (h as f32 * style.margin_percent / 100.0).round() as i32;
    let (border_style, outline, back) = match &style.box_color {
        Some(b) => (3, (style.font_size as f32 * 0.18).max(4.0), ass_color(b)),
        None => (1, style.outline_width, ass_color("#00000080")),
    };
    let mut o = String::new();
    let _ = write!(
        o,
        "[Script Info]\nTitle: ClipFlow captions\nScriptType: v4.00+\nPlayResX: {w}\nPlayResY: {h}\nWrapStyle: 2\nScaledBorderAndShadow: yes\n\n\
[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
Style: Default,{},{},{},{},{},{},{},0,0,0,100,100,0,0,{},{:.1},{:.1},{},{},{},{},1\n\n\
[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        style.font_family,
        style.font_size,
        ass_color(&style.text_color),
        ass_color(style.highlight_color.as_deref().unwrap_or(&style.text_color)),
        if style.box_color.is_some() { back.clone() } else { ass_color(&style.outline_color) },
        back,
        if style.bold { -1 } else { 0 },
        border_style,
        outline,
        style.shadow,
        align,
        (w as f32 * 0.06) as i32,
        (w as f32 * 0.06) as i32,
        margin_v,
    );
    let line_text = |c: &Caption, active: Option<usize>| -> String {
        let mut lines: Vec<String> = vec![String::new(); c.lines.len().max(1)];
        for (i, wd) in c.words.iter().enumerate() {
            let t = ass_escape(&shape(&wd.text, style));
            let last = lines.len() - 1;
            let l = &mut lines[wd.line.min(last)];
            if !l.is_empty() {
                l.push(' ');
            }
            match (active, &style.highlight_color) {
                (Some(a), Some(hc)) if a == i => {
                    let _ = write!(l, "{{\\c{}}}{t}{{\\c{}}}", ass_color(hc), ass_color(&style.text_color));
                }
                _ => l.push_str(&t),
            }
        }
        lines.join("\\N")
    };
    for c in caps {
        if style.highlight_color.is_some() && !c.words.is_empty() {
            // One event per word: the whole caption, current word highlighted.
            for i in 0..c.words.len() {
                let s = if i == 0 { c.start_s } else { c.words[i].start_s };
                let e = c.words.get(i + 1).map(|n| n.start_s).unwrap_or(c.end_s);
                if e - s <= 0.0 {
                    continue;
                }
                let _ = writeln!(o, "Dialogue: 0,{},{},Default,,0,0,0,,{}", ass_time(s), ass_time(e), line_text(c, Some(i)));
            }
        } else {
            let _ = writeln!(o, "Dialogue: 0,{},{},Default,,0,0,0,,{}", ass_time(c.start_s), ass_time(c.end_s), line_text(c, None));
        }
    }
    o
}

// ---------------------------------------------------------------- FCPXML titles (Resolve)

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Captions as editable title clips on their own timeline (import into
/// DaVinci Resolve, then copy the title track onto your edit).
pub fn to_fcpxml_titles(caps: &[Caption], style: &CaptionStyle, rate: FrameRate, name: &str) -> String {
    let (w, h) = style.aspect.size();
    let total = caps.last().map(|c| rate.frames(c.end_s)).unwrap_or(0);
    let mut o = String::new();
    let _ = write!(
        o,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE fcpxml>\n<fcpxml version=\"1.9\">\n<resources>\n\
<format id=\"r0\" frameDuration=\"{}\" width=\"{w}\" height=\"{h}\"/>\n\
<effect id=\"r1\" name=\"Basic Title\" uid=\".../Titles.localized/Bumper:Opener.localized/Basic Title.localized/Basic Title.moti\"/>\n\
</resources>\n<library>\n<event name=\"ClipFlow\">\n<project name=\"{}\">\n\
<sequence format=\"r0\" duration=\"{}\" tcStart=\"0s\" tcFormat=\"NDF\">\n<spine>\n<gap name=\"Gap\" offset=\"0s\" start=\"0s\" duration=\"{}\">\n",
        rate.fcpx_frame_duration(),
        esc(name),
        rate.fcpx_time(total),
        rate.fcpx_time(total),
    );
    let mut id = 0;
    let mut title = |o: &mut String, s: f64, e: f64, c: &Caption, active: Option<usize>| {
        let (a, b) = (rate.frames(s), rate.frames(e));
        if b <= a {
            return;
        }
        id += 1;
        let _ = write!(o, "<title ref=\"r1\" lane=\"1\" offset=\"{}\" start=\"0s\" duration=\"{}\" name=\"{}\">\n<text>",
            rate.fcpx_time(a), rate.fcpx_time(b - a), esc(&shape(&c.lines.join(" "), style)));
        let mut line = 0;
        for (i, wd) in c.words.iter().enumerate() {
            let sep = if i == 0 { "" } else if wd.line != line { "\n" } else { " " };
            line = wd.line;
            let ts = if active == Some(i) { "h" } else { "n" };
            let _ = write!(o, "<text-style ref=\"ts{id}{ts}\">{}{}</text-style>", esc(sep), esc(&shape(&wd.text, style)));
        }
        o.push_str("</text>\n");
        for (suffix, color) in [("n", &style.text_color), ("h", style.highlight_color.as_ref().unwrap_or(&style.text_color))] {
            let _ = write!(
                o,
                "<text-style-def id=\"ts{id}{suffix}\"><text-style font=\"{}\" fontSize=\"{}\" fontColor=\"{}\" bold=\"{}\" strokeColor=\"{}\" strokeWidth=\"{:.1}\" alignment=\"center\"/></text-style-def>\n",
                esc(&style.font_family),
                style.font_size,
                fcpx_color(color),
                style.bold as u8,
                fcpx_color(&style.outline_color),
                style.outline_width,
            );
        }
        o.push_str("</title>\n");
    };
    for c in caps {
        if style.highlight_color.is_some() && !c.words.is_empty() {
            for i in 0..c.words.len() {
                let s = if i == 0 { c.start_s } else { c.words[i].start_s };
                let e = c.words.get(i + 1).map(|n| n.start_s).unwrap_or(c.end_s);
                title(&mut o, s, e, c, Some(i));
            }
        } else {
            title(&mut o, c.start_s, c.end_s, c, None);
        }
    }
    o.push_str("</gap>\n</spine>\n</sequence>\n</project>\n</event>\n</library>\n</fcpxml>\n");
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(start: f64, words: &[&str], step: f64) -> Segment {
        let ws: Vec<Word> = words
            .iter()
            .enumerate()
            .map(|(i, w)| Word { start_s: start + i as f64 * step, end_s: start + (i as f64 + 0.8) * step, text: w.to_string(), probability: 0.9 })
            .collect();
        Segment { start_s: start, end_s: start + words.len() as f64 * step, text: words.join(" "), confidence: None, speaker: None, words: ws }
    }

    #[test]
    fn respects_line_length_and_slovak_rule() {
        let s = seg(0.0, &["Dnes", "sa", "porozprávame", "o", "strihaní", "videa", "v", "Bratislave", "a", "v", "Košiciach."], 0.3);
        let l = CaptionLayout { max_chars_per_line: 20, max_lines: 2, ..Default::default() };
        let caps = build(&[s], &l);
        for c in &caps {
            for line in &c.lines {
                assert!(line.chars().count() <= 20, "{line}");
                let last = line.split(' ').last().unwrap();
                assert!(!ONE_LETTER.contains(&last), "line ends with one-letter word: {line}");
            }
        }
        let all: Vec<String> = caps.iter().flat_map(|c| c.lines.clone()).collect();
        assert_eq!(all.join(" "), "Dnes sa porozprávame o strihaní videa v Bratislave a v Košiciach.");
    }

    #[test]
    fn reels_limits_words_and_pauses_split() {
        let mut a = seg(0.0, &["Toto", "je", "fakt", "dobrý", "tip"], 0.25);
        let b = seg(5.0, &["Ďalší"], 0.3);
        a.words.extend(b.words.clone());
        let p = presets().into_iter().find(|p| p.id == "reels_bold").unwrap();
        let caps = build(&[a], &p.layout);
        assert!(caps.iter().all(|c| c.words.len() <= 3));
        assert_eq!(caps.last().unwrap().lines[0], "Ďalší");
        for w in caps.windows(2) {
            assert!(w[0].end_s <= w[1].start_s, "no overlap");
        }
    }

    #[test]
    fn segments_without_words_are_spread() {
        let s = Segment { start_s: 10.0, end_s: 12.0, text: "Ahoj svet".into(), confidence: None, speaker: None, words: vec![] };
        let caps = build(&[s], &CaptionLayout::default());
        assert_eq!(caps.len(), 1);
        assert_eq!(caps[0].words.len(), 2);
        assert!((caps[0].start_s - 10.0).abs() < 1e-9);
    }

    #[test]
    fn exports_are_well_formed() {
        let caps = build(&[seg(0.0, &["Ahoj", "&", "vitajte", "<tu>"], 0.4)], &CaptionLayout::default());
        let mut st = presets()[0].style.clone();
        let ass = to_ass(&caps, &st);
        assert!(ass.contains("PlayResX: 1080") && ass.contains("{\\c&H004DE1FF}AHOJ"), "{ass}");
        assert_eq!(ass.matches("Dialogue:").count(), 4, "one event per highlighted word");
        st.highlight_color = None;
        assert_eq!(to_ass(&caps, &st).matches("Dialogue:").count(), 1);
        let srt = to_srt(&caps, &st);
        assert!(srt.starts_with("1\n00:00:00,000 --> "));
        let x = to_fcpxml_titles(&caps, &presets()[0].style, FrameRate::new(25, 1), "Captions");
        assert!(x.contains("&amp;") && x.contains("&lt;TU&gt;"));
        // Our own parser accepts it.
        assert!(roxmltree::Document::parse_with_options(&x, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).is_ok());
    }
}
