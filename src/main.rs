#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gpui::{
    Animation, AnimationExt, App, AppContext, BorderStyle, Bounds, ClipboardItem, Context,
    ElementId, FocusHandle, IntoElement, Render, SharedString, TextLayout, Window, WindowBounds,
    WindowOptions, canvas, div, point, prelude::*, px, quad, size,
};
use gpui_base::{ElementExt as _, SelectableText};
use gpui_component::{
    Disableable, Icon, Root, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    progress::Progress,
    select::{SearchableVec, Select, SelectEvent, SelectState},
    switch::Switch,
};
use query_routing::{QueryKind, QueryPlan, contains_han as has_chinese_characters};
use sentence_tools::{SentenceToolKind, SentenceToolResult};
use settings_store::{
    AppearancePreferences, FONT_FAMILY_OPTIONS, FONT_SIZE_OPTIONS, LOADING_OPTIONS, MOTION_OPTIONS,
    TEXT_REVEAL_OPTIONS,
};
use std::io::Write;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

mod about;
mod appearance_motion;
mod cache_generation;
mod cache_page;
mod cache_storage;
mod correction_card;
mod dictionary;
mod dictionary_composer;
mod dictionary_manager;
mod explanation_cache;
mod expression_correction;
mod lookup_counts;
mod main_scroll;
#[cfg(target_os = "windows")]
mod main_window_icon;
mod mini_mode;
mod mini_window;
mod model_client;
mod query_routing;
mod selection;
mod selection_translation;
mod selection_windows;
mod sentence_tool_view;
mod sentence_tools;
mod settings_store;
mod sidebar;
#[cfg(target_os = "windows")]
mod single_instance;
mod speech_playback;
mod speech_wave;
#[cfg(target_os = "windows")]
mod tray;
mod tts;
mod update_check;
mod update_install;

fn dictionary_result_text(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    focus: &FocusHandle,
) -> SelectableText {
    SelectableText::new(id, text)
        .in_paint_order()
        .selection_color(gpui::rgba(0x007aff40).into())
        .focus_on_press(focus.clone())
}

fn render_ai_output(
    text: &str,
    explanation_focus: Option<&FocusHandle>,
    streaming: bool,
    id_prefix: &str,
    generation: u64,
    preferences: AppearancePreferences,
) -> impl IntoElement {
    let text = if explanation_focus.is_some() && streaming {
        let markers = text.match_indices("==").collect::<Vec<_>>();
        if markers.len() % 2 != 0 {
            &text[..markers.last().map_or(text.len(), |(index, _)| *index)]
        } else {
            text
        }
    } else {
        text
    };
    let lines = text.trim().lines().collect::<Vec<_>>();
    let best_core_line = select_core_highlight_line(&lines);

    let mut in_core_section = false;
    let mut legacy_highlight_section = None;
    div()
        .flex()
        .flex_col()
        .gap_2()
        .children(lines.iter().enumerate().filter_map(|(index, line)| {
            if let Some(is_core_heading) = core_heading_state(line) {
                in_core_section = is_core_heading;
            }
            if markdown_heading(line).is_some() {
                legacy_highlight_section = legacy_highlight_section_state(line);
            }
            let content = if let Some(focus) = explanation_focus {
                (!line.trim().is_empty()).then(|| {
                    render_ai_markdown_line(
                        line,
                        in_core_section,
                        best_core_line == Some(index),
                        legacy_highlight_section,
                        ElementId::from(format!("{id_prefix}-text-{generation}-{index}")),
                        focus,
                    )
                })?
            } else {
                div()
                    .text_color(gpui::rgb(0x334155))
                    .child(if line.is_empty() { " " } else { line }.to_owned())
            };
            let id = gpui::ElementId::from(format!(
                "{id_prefix}-{generation}-{index}-{}-{}",
                preferences.text_reveal_style, preferences.motion_level,
            ));
            let content = content.into_any_element();
            Some(if preferences.text_reveal_style == 1 {
                appearance_motion::scramble_reveal(
                    content,
                    line,
                    id,
                    preferences.motion_level,
                    gpui::rgb(0x3f4854).into(),
                )
            } else {
                appearance_motion::reveal(
                    content,
                    id,
                    preferences.text_reveal_style,
                    preferences.motion_level,
                    false,
                )
            })
        }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LegacyHighlightSection {
    Exam,
    Collocations,
    Synonyms,
}

fn legacy_highlight_section_state(line: &str) -> Option<LegacyHighlightSection> {
    let (_, title) = markdown_heading(line)?;
    let title = title.strip_prefix("• ").unwrap_or(title).trim();
    let title = title
        .strip_prefix("**")
        .and_then(|title| title.strip_suffix("**"))
        .unwrap_or(title)
        .trim();
    match title {
        "考试解析" => Some(LegacyHighlightSection::Exam),
        "常见用法与搭配" => Some(LegacyHighlightSection::Collocations),
        "近义词与词性辨析" => Some(LegacyHighlightSection::Synonyms),
        _ => None,
    }
}

fn reading_typography(preferences: AppearancePreferences, cx: &App) -> (gpui::Font, gpui::Pixels) {
    (
        appearance_motion::reading_font(preferences.font_family, cx),
        px(f32::from(FONT_SIZE_OPTIONS[preferences.font_size].0)),
    )
}

fn feedback_button(id: impl Into<gpui::ElementId>) -> Button {
    Button::new(id)
        .hover(|style| style.opacity(0.96))
        .active(|style| style.opacity(0.86))
}

fn rotating_icon(
    icon: Icon,
    id: impl Into<gpui::ElementId>,
    motion_level: usize,
    active: bool,
) -> gpui::AnyElement {
    if !active || motion_level == 0 {
        return icon.into_any_element();
    }

    icon.with_animation(
        id,
        Animation::new(std::time::Duration::from_millis(520))
            .repeat()
            .with_max_fps(24.0),
        |icon, progress| icon.rotate(gpui::Radians(progress * std::f32::consts::TAU)),
    )
    .into_any_element()
}

fn fading_icon(
    icon: Icon,
    id: impl Into<gpui::ElementId>,
    motion_level: usize,
    active: bool,
) -> gpui::AnyElement {
    if !active || motion_level == 0 {
        return icon.into_any_element();
    }

    icon.with_animation(
        id,
        Animation::new(std::time::Duration::from_millis(150))
            .with_easing(|progress| 1. - (1. - progress).powi(3)),
        |icon, progress| icon.opacity(1. - 0.72 * progress),
    )
    .into_any_element()
}

fn markdown_heading(line: &str) -> Option<(usize, &str)> {
    let trimmed = line.trim();
    let level = trimmed.bytes().take_while(|byte| *byte == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let title = trimmed[level..].strip_prefix(char::is_whitespace)?.trim();
    Some((level, title))
}

fn core_heading_state(line: &str) -> Option<bool> {
    let (level, title) = markdown_heading(line)?;
    if level != 3 {
        return Some(false);
    }
    let title = title.strip_prefix("• ").unwrap_or(title).trim();
    let title = title
        .strip_prefix("**")
        .and_then(|title| title.strip_suffix("**"))
        .unwrap_or(title)
        .trim();
    Some(title == "核心画面 / 一句话释义")
}

fn cached_chinese_explanation_matches_headword(markdown: &str, english_headword: &str) -> bool {
    let expected = english_headword.trim();
    if expected.is_empty() {
        return true;
    }
    let mut in_core_section = false;
    for line in markdown.lines() {
        if let Some(is_core_heading) = core_heading_state(line) {
            in_core_section = is_core_heading;
            continue;
        }
        if !in_core_section {
            continue;
        }
        // Match the explicit headword before the UI shortens or infers highlights.
        let mut parsed = ParsedInlineMarkdown::default();
        parse_inline_markdown_into(line, InlineMarkdownStyle::default(), true, &mut parsed);
        if let Some(range) = parsed.core_ranges.first() {
            return parsed.text[range.clone()].trim().eq_ignore_ascii_case(expected);
        }
    }
    false
}

fn cached_dictionary_core(markdown: &str) -> Option<String> {
    let mut in_core_section = false;
    for line in markdown.lines() {
        if let Some(is_core_heading) = core_heading_state(line) {
            in_core_section = is_core_heading;
        } else if in_core_section {
            let mut parsed = ParsedInlineMarkdown::default();
            parse_inline_markdown_into(line, InlineMarkdownStyle::default(), true, &mut parsed);
            if let Some(range) = parsed.core_ranges.first() {
                return Some(parsed.text[range.clone()].trim().to_owned());
            }
        }
    }
    None
}

fn cached_chinese_basic_headword(markdown: &str) -> Option<dictionary::ChineseHeadwordLookup> {
    let word = cached_dictionary_core(markdown)?;
    if !word.bytes().any(|byte| byte.is_ascii_alphabetic())
        || !word
            .bytes()
            .all(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'-' | b'\'' | b' '))
    {
        return None;
    }
    Some(dictionary::ChineseHeadwordLookup {
        word,
        short_def: String::new(),
        uk_phonetic: String::new(),
        us_phonetic: String::new(),
        definitions: Vec::new(),
        word_forms: Vec::new(),
    })
}

fn explanation_plain_text(markdown: &str) -> String {
    let mut output = String::new();
    let mut paragraph_break = false;
    for line in markdown.lines().map(str::trim) {
        if line.is_empty() {
            paragraph_break = true;
            continue;
        }
        let heading = markdown_heading(line);
        let item = line.strip_prefix("- ");
        let content = heading.map(|(_, title)| title).or(item).unwrap_or(line);
        let parsed = parse_inline_markdown(content, false);
        if parsed.text.trim().is_empty() {
            continue;
        }
        if !output.is_empty() {
            output.push('\n');
            if paragraph_break || heading.is_some() {
                output.push('\n');
            }
        }
        if item.is_some() {
            output.push_str("• ");
        }
        output.push_str(parsed.text.trim());
        paragraph_break = false;
    }
    output
}

fn render_ai_markdown_line(
    line: &str,
    in_core_section: bool,
    paint_core_highlight: bool,
    legacy_highlight_section: Option<LegacyHighlightSection>,
    id: ElementId,
    focus: &FocusHandle,
) -> gpui::Div {
    let trimmed = line.trim();
    if let Some(heading) = trimmed.strip_prefix("### ") {
        return div()
            .flex()
            .items_stretch()
            .gap_2()
            .pt_1()
            .child(div().w(px(3.)).rounded_full().bg(gpui::rgb(0xe58b87)))
            .child(styled_markdown_line(heading, 0x27364a, false, false, None, id, focus));
    }

    if let Some(item) = trimmed.strip_prefix("- ") {
        return div()
            .flex()
            .w_full()
            .min_w(px(0.))
            .overflow_hidden()
            .items_start()
            .gap_2()
            .pl_2()
            .child(
                div()
                    .mt(px(7.))
                    .size(px(5.))
                    .rounded_full()
                    .bg(gpui::rgb(0x77a5d5)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .child(styled_markdown_line(
                        item,
                        0x3f4854,
                        in_core_section,
                        paint_core_highlight,
                        legacy_highlight_section,
                        id,
                        focus,
                    )),
            );
    }

    div().child(styled_markdown_line(
        trimmed,
        0x3f4854,
        in_core_section,
        paint_core_highlight,
        legacy_highlight_section,
        id,
        focus,
    ))
}

fn core_highlight_candidate_length(line: &str, allow_fallback: bool) -> Option<usize> {
    let inline = line
        .trim()
        .strip_prefix("- ")
        .unwrap_or_else(|| line.trim());
    let parsed = parse_inline_markdown_with_fallback(inline, true, allow_fallback);
    parsed
        .core_ranges
        .first()
        .map(|range| parsed.text[range.clone()].chars().count())
}

fn select_core_highlight_line(lines: &[&str]) -> Option<usize> {
    let mut in_core_section = false;
    let mut section_has_markers = false;
    for line in lines {
        if let Some(is_core_heading) = core_heading_state(line) {
            in_core_section = is_core_heading;
        }
        if in_core_section && contains_core_marker_pair(line) {
            section_has_markers = true;
        }
    }

    let mut in_core_section = false;
    let mut best_line = None;
    let mut best_length = usize::MAX;
    for (index, line) in lines.iter().enumerate() {
        if let Some(is_core_heading) = core_heading_state(line) {
            in_core_section = is_core_heading;
        }
        if in_core_section
            && let Some(length) = core_highlight_candidate_length(line, !section_has_markers)
            && length < best_length
        {
            best_line = Some(index);
            best_length = length;
        }
    }
    best_line
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct InlineMarkdownStyle {
    bold: bool,
    italic: bool,
    code: bool,
    core: bool,
}

#[derive(Debug, Default)]
struct ParsedInlineMarkdown {
    text: String,
    runs: Vec<(std::ops::Range<usize>, InlineMarkdownStyle)>,
    core_ranges: Vec<std::ops::Range<usize>>,
}

fn parse_inline_markdown(source: &str, allow_core_highlight: bool) -> ParsedInlineMarkdown {
    parse_inline_markdown_with_fallback(source, allow_core_highlight, true)
}

fn parse_inline_markdown_with_fallback(
    source: &str,
    allow_core_highlight: bool,
    allow_fallback: bool,
) -> ParsedInlineMarkdown {
    let mut parsed = ParsedInlineMarkdown::default();
    parse_inline_markdown_into(
        source,
        InlineMarkdownStyle::default(),
        allow_core_highlight,
        &mut parsed,
    );
    if allow_core_highlight {
        keep_most_concise_core_highlight(&mut parsed);
        if allow_fallback && parsed.core_ranges.is_empty() && !contains_core_marker_pair(source) {
            if let Some(range) = fallback_core_highlight_range(&parsed.text) {
                apply_core_run_style(&mut parsed, range);
            }
        }
    }
    parsed
}

fn contains_core_marker_pair(source: &str) -> bool {
    let mut in_code = false;
    let mut marker_count = 0;
    let mut offset = 0;
    while offset < source.len() {
        let remaining = &source[offset..];
        let character = remaining.chars().next().unwrap();
        if character == '`' {
            if in_code || remaining[1..].contains('`') {
                in_code = !in_code;
            }
            offset += character.len_utf8();
            continue;
        }
        if !in_code && remaining.starts_with("==") {
            marker_count += 1;
            offset += 2;
            continue;
        }
        offset += character.len_utf8();
    }
    marker_count >= 2
}

fn fallback_core_highlight_range(text: &str) -> Option<std::ops::Range<usize>> {
    const LEAD_INS: [&str; 21] = [
        "核心义项是",
        "核心义项为",
        "核心含义是",
        "核心意思是",
        "核心义为",
        "核心义是",
        "核心是",
        "意思是",
        "意为",
        "意味着",
        "表示",
        "是指",
        "指的是",
        "可指",
        "常指",
        "泛指",
        "多指",
        "本义是",
        "其义为",
        "其义是",
        "含义是",
    ];
    const MAX_PHRASE_LENGTH: usize = 24;

    let trimmed = text.trim_start_matches(is_core_edge_punctuation);
    if let Some((lead_in, index)) = LEAD_INS
        .iter()
        .find_map(|lead_in| trimmed.find(lead_in).map(|index| (*lead_in, index)))
    {
        let after_lead_in = &trimmed[index + lead_in.len()..];
        let candidate = after_lead_in.trim_start_matches(|character: char| {
            character.is_whitespace()
                || matches!(character, '：' | ':' | '“' | '「' | '『' | '"' | '\'')
        });
        let candidate_start = text.len().saturating_sub(candidate.len());
        if !candidate.is_empty()
            && let Some(range) =
                bounded_core_phrase_range(text, candidate_start..text.len(), MAX_PHRASE_LENGTH)
        {
            return Some(range);
        }
    }

    if let Some(range) = quoted_core_phrase(text)
        && text[range.clone()].chars().count() <= MAX_PHRASE_LENGTH
    {
        return Some(range);
    }

    trailing_core_phrase_range(text, MAX_PHRASE_LENGTH)
}

fn trailing_core_phrase_range(text: &str, max_chars: usize) -> Option<std::ops::Range<usize>> {
    let sentence_end = text
        .char_indices()
        .find(|(_, character)| {
            matches!(
                character,
                '。' | '.' | '！' | '!' | '？' | '?' | '；' | ';' | '（' | '('
            )
        })
        .map_or(text.len(), |(index, _)| index);
    let sentence = &text[..sentence_end];
    let clause_start = sentence
        .char_indices()
        .filter(|(_, character)| matches!(character, '，' | '、' | ',' | '：' | ':'))
        .map(|(index, character)| index + character.len_utf8())
        .last()
        .unwrap_or(0);
    let clause = &sentence[clause_start..];
    let leading_trimmed = clause.trim_start_matches(is_core_edge_punctuation);
    let start = clause_start + clause.len() - leading_trimmed.len();
    let phrase = leading_trimmed.trim_end_matches(is_core_edge_punctuation);
    if phrase.is_empty() {
        return None;
    }
    let (start, phrase) = if phrase.chars().count() > max_chars {
        let skip = phrase.chars().count() - max_chars;
        let byte_skip = phrase.char_indices().nth(skip)?.0;
        (start + byte_skip, &phrase[byte_skip..])
    } else {
        (start, phrase)
    };
    Some(start..start + phrase.len())
}

fn bounded_core_phrase_range(
    text: &str,
    range: std::ops::Range<usize>,
    max_chars: usize,
) -> Option<std::ops::Range<usize>> {
    let original = text.get(range.clone())?;
    let mut candidate = original.trim_start_matches(is_core_edge_punctuation);
    let mut start = range.start + original.len() - candidate.len();
    if candidate
        .chars()
        .next()
        .and_then(core_parenthetical_close)
        .is_some()
    {
        candidate = skip_leading_core_parenthetical(candidate)?
            .trim_start_matches(is_core_edge_punctuation);
        start = text.len() - candidate.len();
    }
    let end = candidate
        .char_indices()
        .find(|(_, character)| {
            matches!(
                character,
                '，' | ','
                    | '；'
                    | ';'
                    | '。'
                    | '.'
                    | '！'
                    | '!'
                    | '？'
                    | '?'
                    | '：'
                    | ':'
                    | '（'
                    | '('
            ) || matches!(character, '”' | '」' | '』' | '"' | '\'')
        })
        .map_or(candidate.len(), |(index, _)| index);
    let phrase = candidate[..end].trim_end_matches(is_core_edge_punctuation);
    if phrase.is_empty() {
        return None;
    }
    let phrase_end = if phrase.chars().count() > max_chars {
        phrase.char_indices().nth(max_chars)?.0
    } else {
        phrase.len()
    };
    (phrase_end > 0).then(|| start..start + phrase_end)
}

fn quoted_core_phrase(text: &str) -> Option<std::ops::Range<usize>> {
    let pairs = [
        ('“', '”'),
        ('「', '」'),
        ('『', '』'),
        ('"', '"'),
        ('\'', '\''),
    ];
    for (start, opening) in text.char_indices() {
        let Some((_, closing)) = pairs.iter().find(|(candidate, _)| *candidate == opening) else {
            continue;
        };
        let contents_start = start + opening.len_utf8();
        let Some(relative_end) = text[contents_start..].find(*closing) else {
            continue;
        };
        let end = contents_start + relative_end;
        if end > contents_start {
            return Some(contents_start..end);
        }
    }
    None
}

fn apply_core_run_style(parsed: &mut ParsedInlineMarkdown, range: std::ops::Range<usize>) {
    let mut boundaries = vec![range.start, range.end];
    for (existing, _) in &parsed.runs {
        boundaries.push(existing.start);
        boundaries.push(existing.end);
    }
    boundaries.sort_unstable();
    boundaries.dedup();

    let mut runs = Vec::new();
    for pair in boundaries.windows(2) {
        let segment = pair[0]..pair[1];
        let mut style = parsed
            .runs
            .iter()
            .find(|(existing, _)| existing.start <= segment.start && segment.end <= existing.end)
            .map_or(InlineMarkdownStyle::default(), |(_, style)| *style);
        if range.start <= segment.start && segment.end <= range.end {
            style.core = true;
        }
        if style != InlineMarkdownStyle::default() {
            runs.push((segment, style));
        }
    }
    parsed.runs = runs;
    parsed.core_ranges.push(range);
}

fn keep_most_concise_core_highlight(parsed: &mut ParsedInlineMarkdown) {
    let selected = parsed
        .core_ranges
        .iter()
        .filter_map(|range| normalize_core_highlight_range(&parsed.text, range))
        .min_by_key(|range| parsed.text[range.clone()].chars().count());
    let Some(selected) = selected else {
        parsed.core_ranges.clear();
        clear_core_run_styles(parsed, None);
        return;
    };

    parsed.core_ranges.clear();
    parsed.core_ranges.push(selected.clone());
    clear_core_run_styles(parsed, Some(&selected));
}

fn normalize_core_highlight_range(
    text: &str,
    range: &std::ops::Range<usize>,
) -> Option<std::ops::Range<usize>> {
    const LEAD_INS: [&str; 21] = [
        "核心义项是",
        "核心义项为",
        "核心含义是",
        "核心意思是",
        "核心义为",
        "核心义是",
        "核心是",
        "意思是",
        "意为",
        "意味着",
        "表示",
        "是指",
        "指的是",
        "可指",
        "常指",
        "泛指",
        "多指",
        "本义是",
        "其义为",
        "其义是",
        "含义是",
    ];
    const MAX_PHRASE_LENGTH: usize = 24;
    let mut remaining = text.get(range.clone())?;
    loop {
        remaining = remaining.trim_start_matches(is_core_edge_punctuation);
        if let Some(lead_in) = LEAD_INS
            .iter()
            .find(|lead_in| remaining.starts_with(*lead_in))
        {
            remaining = &remaining[lead_in.len()..];
        } else if remaining
            .chars()
            .next()
            .and_then(core_parenthetical_close)
            .is_some()
        {
            remaining = skip_leading_core_parenthetical(remaining)?;
        } else {
            break;
        }
    }

    let start = range.end - remaining.len();
    let mut phrase = remaining
        .split(|character| {
            matches!(
                character,
                '，' | ',' | '；' | ';' | '。' | '.' | '！' | '!' | '？' | '?' | '：' | ':'
            ) || core_parenthetical_close(character).is_some()
        })
        .next()?
        .trim_end_matches(is_core_edge_punctuation);
    if phrase.chars().count() > MAX_PHRASE_LENGTH {
        phrase = phrase
            .split_once('、')?
            .0
            .trim_end_matches(is_core_edge_punctuation);
    }
    (!phrase.is_empty() && phrase.chars().count() <= MAX_PHRASE_LENGTH)
        .then(|| start..start + phrase.len())
}

fn core_parenthetical_close(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '（' => Some('）'),
        '[' => Some(']'),
        '【' => Some('】'),
        _ => None,
    }
}

fn skip_leading_core_parenthetical(text: &str) -> Option<&str> {
    let mut pending_closings = Vec::new();
    for (index, character) in text.char_indices() {
        if let Some(close) = core_parenthetical_close(character) {
            pending_closings.push(close);
        } else if matches!(character, ')' | '）' | ']' | '】') {
            if pending_closings.pop() != Some(character) {
                return None;
            }
            if pending_closings.is_empty() {
                return Some(&text[index + character.len_utf8()..]);
            }
        }
    }
    None
}

fn is_core_edge_punctuation(character: char) -> bool {
    character.is_whitespace()
        || matches!(
            character,
            '“' | '”'
                | '‘'
                | '’'
                | '「'
                | '」'
                | '『'
                | '』'
                | '\''
                | '"'
                | '，'
                | ','
                | '、'
                | '；'
                | ';'
                | '。'
                | '.'
                | '！'
                | '!'
                | '？'
                | '?'
                | '：'
                | ':'
                | '）'
                | ')'
                | ']'
                | '】'
        )
}

fn clear_core_run_styles(
    parsed: &mut ParsedInlineMarkdown,
    selected: Option<&std::ops::Range<usize>>,
) {
    let mut runs = Vec::new();
    for (range, style) in parsed.runs.drain(..) {
        if !style.core {
            runs.push((range, style));
            continue;
        }

        let mut points = vec![range.start, range.end];
        if let Some(selected) = selected {
            for point in [selected.start, selected.end] {
                if range.start < point && point < range.end {
                    points.push(point);
                }
            }
        }
        points.sort_unstable();
        for pair in points.windows(2) {
            let mut segment_style = style;
            segment_style.core = selected
                .is_some_and(|selected| selected.start <= pair[0] && pair[1] <= selected.end);
            runs.push((pair[0]..pair[1], segment_style));
        }
    }
    parsed.runs = runs;
}

fn parse_inline_markdown_into(
    mut source: &str,
    style: InlineMarkdownStyle,
    allow_core_highlight: bool,
    parsed: &mut ParsedInlineMarkdown,
) {
    while !source.is_empty() {
        let code_start = source.find('`');
        let marker = ["**", "==", "*"]
            .into_iter()
            .filter_map(|marker| find_inline_marker(source, marker).map(|index| (index, marker)))
            .min_by_key(|(index, _)| *index);
        if code_start.is_some_and(|code_start| {
            marker.is_none_or(|(marker_start, _)| code_start <= marker_start)
        }) {
            let code_start = code_start.unwrap();
            if code_start == 0 {
                let contents = &source[1..];
                if let Some(code_end) = contents.find('`') {
                    let mut code_style = style;
                    code_style.code = true;
                    code_style.bold = !allow_core_highlight;
                    append_inline_markdown_text(&contents[..code_end], code_style, parsed);
                    source = &contents[code_end + 1..];
                    continue;
                }
                append_inline_markdown_text("`", style, parsed);
                source = contents;
                continue;
            }
            append_inline_markdown_text(&source[..code_start], style, parsed);
            source = &source[code_start..];
            continue;
        }

        let Some((marker_start, marker)) = marker else {
            append_inline_markdown_text(source, style, parsed);
            break;
        };

        append_inline_markdown_text(&source[..marker_start], style, parsed);
        let contents = &source[marker_start + marker.len()..];
        let closing = find_inline_closing_marker(contents, marker);
        let Some(closing_start) = closing else {
            if marker == "==" && allow_core_highlight {
                source = contents;
                continue;
            }
            append_inline_markdown_text(marker, style, parsed);
            source = contents;
            continue;
        };

        let mut nested_style = style;
        match marker {
            "**" => nested_style.bold = true,
            "==" => {
                nested_style.core = allow_core_highlight;
                nested_style.bold |= !allow_core_highlight;
            }
            "*" => nested_style.italic = true,
            _ => unreachable!(),
        }
        let start = parsed.text.len();
        parse_inline_markdown_into(
            &contents[..closing_start],
            nested_style,
            allow_core_highlight,
            parsed,
        );
        if marker == "==" && allow_core_highlight && start < parsed.text.len() {
            parsed.core_ranges.push(start..parsed.text.len());
        }
        source = &contents[closing_start + marker.len()..];
    }
}

fn find_inline_marker(source: &str, marker: &str) -> Option<usize> {
    if marker != "*" {
        return source.find(marker);
    }
    source.match_indices('*').find_map(|(index, _)| {
        let bytes = source.as_bytes();
        let previous_is_star = index > 0 && bytes[index - 1] == b'*';
        let next_is_star = bytes.get(index + 1) == Some(&b'*');
        (!previous_is_star && !next_is_star).then_some(index)
    })
}

fn find_inline_closing_marker(source: &str, marker: &str) -> Option<usize> {
    let mut offset = 0;
    while offset < source.len() {
        let remaining = &source[offset..];
        if let Some(code_start) = remaining.find('`') {
            let marker_start = find_inline_marker(remaining, marker);
            if marker_start.is_some_and(|marker_start| marker_start < code_start) {
                return marker_start.map(|marker_start| offset + marker_start);
            }
            let code_contents = &remaining[code_start + 1..];
            if let Some(code_end) = code_contents.find('`') {
                offset += code_start + code_end + 2;
                continue;
            }
            return None;
        }
        return find_inline_marker(remaining, marker).map(|marker_start| offset + marker_start);
    }
    None
}

fn append_inline_markdown_text(
    text: &str,
    style: InlineMarkdownStyle,
    parsed: &mut ParsedInlineMarkdown,
) {
    if text.is_empty() {
        return;
    }
    let start = parsed.text.len();
    parsed.text.push_str(text);
    let range = start..parsed.text.len();
    if style != InlineMarkdownStyle::default() {
        if let Some((previous, previous_style)) = parsed.runs.last_mut()
            && *previous_style == style
            && previous.end == range.start
        {
            previous.end = range.end;
        } else {
            parsed.runs.push((range, style));
        }
    }
}

fn styled_markdown_line(
    markdown: &str,
    base_color: u32,
    in_core_section: bool,
    paint_core_highlight: bool,
    legacy_highlight_section: Option<LegacyHighlightSection>,
    id: ElementId,
    focus: &FocusHandle,
) -> impl IntoElement {
    let mut parsed = parse_inline_markdown_with_legacy_fallback(
        markdown,
        in_core_section,
        legacy_highlight_section,
    );
    if in_core_section && !paint_core_highlight {
        parsed.core_ranges.clear();
        clear_core_run_styles(&mut parsed, None);
    }
    let highlights = parsed
        .runs
        .iter()
        .map(|(range, style)| (range.clone(), inline_highlight_style(*style)))
        .collect::<Vec<_>>();
    let styled_text = dictionary_result_text(id, parsed.text, focus).highlights(highlights);
    let text_layout = styled_text.layout().clone();
    let highlight_background = (!parsed.core_ranges.is_empty()).then(|| {
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                paint_core_highlights(&text_layout, &parsed.core_ranges, window);
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    });

    div()
        .relative()
        .text_color(gpui::rgb(base_color))
        .children(highlight_background)
        .child(styled_text)
}

fn parse_inline_markdown_with_legacy_fallback(
    markdown: &str,
    allow_core_highlight: bool,
    section: Option<LegacyHighlightSection>,
) -> ParsedInlineMarkdown {
    let mut parsed = parse_inline_markdown(markdown, allow_core_highlight);
    if section.is_some() && !contains_inline_markers(markdown) {
        apply_legacy_highlights(&mut parsed, section.unwrap());
    }
    parsed
}

fn contains_inline_markers(text: &str) -> bool {
    text.contains("**") || text.contains('`') || text.contains("==") || text.contains('*')
}

fn apply_legacy_highlights(parsed: &mut ParsedInlineMarkdown, section: LegacyHighlightSection) {
    if !matches!(section, LegacyHighlightSection::Collocations)
        && looks_like_english_example_sentence(&parsed.text)
    {
        return;
    }

    let ranges = match section {
        LegacyHighlightSection::Collocations => leading_collocation_range(&parsed.text)
            .into_iter()
            .collect(),
        LegacyHighlightSection::Exam | LegacyHighlightSection::Synonyms => {
            embedded_english_ranges(&parsed.text)
        }
    };
    for range in ranges {
        append_highlight_run(parsed, range);
    }
}

fn leading_collocation_range(text: &str) -> Option<std::ops::Range<usize>> {
    let end = text
        .char_indices()
        .find(|(_, character)| matches!(character, '（' | '(' | '—'))
        .map_or(text.len(), |(index, _)| index);
    let prefix = &text[..end];
    let trimmed_start = prefix.len() - prefix.trim_start().len();
    let trimmed_end = prefix.trim_end().len();
    let candidate = &prefix[trimmed_start..trimmed_end];
    is_reasonable_english_phrase(candidate).then_some(trimmed_start..trimmed_end)
}

fn embedded_english_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = None;
    for (index, character) in text.char_indices() {
        let allowed = character.is_ascii_alphanumeric()
            || matches!(character, '\'' | '/' | '-')
            || (character.is_ascii_whitespace() && start.is_some());
        if allowed {
            if start.is_none() && character.is_ascii_alphanumeric() {
                start = Some(index);
            }
            continue;
        }
        if let Some(begin) = start.take() {
            let end = index;
            let candidate = text[begin..end].trim_end();
            let candidate_end = begin + candidate.len();
            if is_embedded_english_phrase(text, begin..candidate_end) {
                ranges.push(begin..candidate_end);
            }
        }
    }
    if let Some(begin) = start {
        let candidate = text[begin..].trim_end();
        let end = begin + candidate.len();
        if is_embedded_english_phrase(text, begin..end) {
            ranges.push(begin..end);
        }
    }
    ranges
}

fn is_embedded_english_phrase(text: &str, range: std::ops::Range<usize>) -> bool {
    let candidate = &text[range.clone()];
    if !is_reasonable_english_phrase(candidate) {
        return false;
    }
    let words = candidate.split_whitespace().count();
    if words > 6 {
        return false;
    }
    let has_non_ascii_context = text[..range.start]
        .chars()
        .any(|character| !character.is_ascii())
        || text[range.end..]
            .chars()
            .any(|character| !character.is_ascii());
    has_non_ascii_context
}

fn is_reasonable_english_phrase(candidate: &str) -> bool {
    let candidate = candidate.trim();
    !candidate.is_empty()
        && candidate
            .chars()
            .any(|character| character.is_ascii_alphabetic())
        && candidate.chars().all(|character| {
            character.is_ascii_alphanumeric()
                || character.is_ascii_whitespace()
                || matches!(character, '\'' | '/' | '-')
        })
        && !candidate.ends_with('.')
        && !candidate.ends_with('!')
        && !candidate.ends_with('?')
}

fn looks_like_english_example_sentence(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    let pronoun = ["she", "he", "they", "i", "we", "it", "this"];
    lower
        .split(|character: char| !character.is_ascii_alphabetic())
        .any(|word| pronoun.contains(&word))
        && lower.contains('.')
        && lower.split_whitespace().count() >= 5
}

fn append_highlight_run(parsed: &mut ParsedInlineMarkdown, range: std::ops::Range<usize>) {
    if parsed
        .runs
        .iter()
        .any(|(existing, _)| existing.start <= range.start && range.end <= existing.end)
    {
        return;
    }
    parsed.runs.push((
        range,
        InlineMarkdownStyle {
            bold: true,
            ..InlineMarkdownStyle::default()
        },
    ));
    parsed.runs.sort_by_key(|(existing, _)| existing.start);
}

fn inline_highlight_style(style: InlineMarkdownStyle) -> gpui::HighlightStyle {
    if style.code {
        return gpui::HighlightStyle {
            color: Some(gpui::rgb(0x315c85).into()),
            font_weight: (!style.core).then_some(gpui::FontWeight(650.)),
            ..Default::default()
        };
    }
    gpui::HighlightStyle {
        color: Some(gpui::rgb(if style.core { 0x244b70 } else { 0x315c85 }).into()),
        font_weight: style.bold.then_some(if style.core {
            gpui::FontWeight::BOLD
        } else {
            gpui::FontWeight(650.)
        }),
        font_style: style.italic.then_some(gpui::FontStyle::Italic),
        ..Default::default()
    }
}

#[cfg(test)]
mod inline_markdown_tests {
    use super::explanation_plain_text;
    use super::{
        LegacyHighlightSection, cached_chinese_explanation_matches_headword, clear_core_run_styles,
        core_heading_state, dictionary_speech_text, inline_highlight_style, normalized_pos_label,
        parse_inline_markdown, parse_inline_markdown_with_legacy_fallback,
        select_core_highlight_line, translation_target_language,
    };

    fn range_text<'a>(text: &'a str, range: &std::ops::Range<usize>) -> &'a str {
        &text[range.clone()]
    }

    #[test]
    fn copies_explanation_as_plain_text_with_sections_and_paragraphs() {
        let markdown = concat!(
            "### **核心画面 / 一句话释义**\r\n",
            "**==take off==** 表示飞机起飞。\r\n\r\n",
            "也可表示==**脱下**==衣物。\r\n",
            "### 常见搭配\r\n",
            "- `take off your coat` 脱下外套\r\n",
            "- **take off** 起飞\r\n",
        );
        let expected = concat!(
            "核心画面 / 一句话释义\n",
            "take off 表示飞机起飞。\n\n",
            "也可表示脱下衣物。\n\n",
            "常见搭配\n",
            "• take off your coat 脱下外套\n",
            "• take off 起飞",
        );
        assert_eq!(explanation_plain_text(markdown), expected);
    }

    #[test]
    fn copies_long_explanation_without_truncating_the_last_paragraph() {
        let body = "The plane took off. 飞机起飞了。".repeat(4096);
        let markdown = format!("### 例句\n{body}\n\n**最后一段**");
        let expected = format!("例句\n{body}\n\n最后一段");
        assert_eq!(explanation_plain_text(&markdown), expected);
    }

    #[test]
    fn parses_core_highlight_nested_inside_bold() {
        let parsed = parse_inline_markdown("**==核心义项==**", true);

        assert_eq!(parsed.text, "核心义项");
        assert_eq!(parsed.core_ranges.len(), 1);
        assert_eq!(range_text(&parsed.text, &parsed.core_ranges[0]), "核心义项");
        assert!(parsed.runs[0].1.bold);
        assert!(parsed.runs[0].1.core);
    }

    #[test]
    fn parses_bold_nested_inside_core_highlight() {
        let parsed = parse_inline_markdown("==**核心义项**==", true);

        assert_eq!(parsed.text, "核心义项");
        assert_eq!(parsed.core_ranges.len(), 1);
        assert_eq!(range_text(&parsed.text, &parsed.core_ranges[0]), "核心义项");
        assert!(parsed.runs[0].1.bold);
        assert!(parsed.runs[0].1.core);
    }

    #[test]
    fn keeps_chinese_quotes_and_punctuation_around_core_highlight() {
        let parsed = parse_inline_markdown("“==核心义项==”，后续说明。", true);

        assert_eq!(parsed.text, "“核心义项”，后续说明。");
        assert_eq!(range_text(&parsed.text, &parsed.core_ranges[0]), "核心义项");
    }

    #[test]
    fn keeps_only_the_most_concise_core_marker() {
        let parsed =
            parse_inline_markdown("==可指一段较长的解释内容==，也可说==核心词义==。", true);

        assert_eq!(parsed.text, "可指一段较长的解释内容，也可说核心词义。");
        assert_eq!(parsed.core_ranges.len(), 1);
        assert_eq!(range_text(&parsed.text, &parsed.core_ranges[0]), "核心词义");
    }

    #[test]
    fn keeps_adjacent_core_markers_separate_while_preserving_nested_styles() {
        let parsed = parse_inline_markdown("==比较长的核心释义====耗**尽**==。", true);

        assert_eq!(parsed.text, "比较长的核心释义耗尽。");
        assert_eq!(parsed.core_ranges.len(), 1);
        assert_eq!(range_text(&parsed.text, &parsed.core_ranges[0]), "耗尽");
        assert!(parsed.runs.iter().any(|(range, style)| {
            range_text(&parsed.text, range) == "尽" && style.core && style.bold
        }));
    }

    #[test]
    fn selects_the_shortest_core_candidate_across_section_lines() {
        let lines = [
            "### 核心画面 / 一句话释义",
            "核心是==可指一段较长的解释内容==。",
            "进一步说，也就是==核心词义==。",
            "### 考试解析",
            "==非核心短词==不会加入候选。",
        ];
        let selected_line = select_core_highlight_line(&lines);

        assert_eq!(selected_line, Some(2));
        let first_line = parse_inline_markdown(lines[1], true);
        let selected = parse_inline_markdown(lines[2], true);
        let non_core = parse_inline_markdown(lines[4], false);
        let mut first_line = first_line;
        first_line.core_ranges.clear();
        clear_core_run_styles(&mut first_line, None);

        assert!(first_line.core_ranges.is_empty());
        assert_eq!(selected.core_ranges.len(), 1);
        assert_eq!(
            range_text(&selected.text, &selected.core_ranges[0]),
            "核心词义"
        );
        assert!(non_core.core_ranges.is_empty());
        assert!(!non_core.text.contains("=="));
    }

    #[test]
    fn removes_core_lead_ins_and_edge_punctuation_from_highlight() {
        for (source, expected) in [
            ("==可指令人愉快的、好的==。", "令人愉快的、好的"),
            ("==核心是：令人愉快的、好的！==。", "令人愉快的、好的"),
            ("==是指“令人愉快的、好的”==。", "令人愉快的、好的"),
            ("==、令人愉快的、好的、==。", "令人愉快的、好的"),
        ] {
            let parsed = parse_inline_markdown(source, true);

            assert_eq!(parsed.core_ranges.len(), 1);
            assert_eq!(range_text(&parsed.text, &parsed.core_ranges[0]), expected);
        }
    }

    #[test]
    fn excludes_parenthetical_asides_from_core_highlight() {
        let parsed = parse_inline_markdown("==消耗（燃料、时间、金钱）==。", true);

        assert_eq!(parsed.core_ranges.len(), 1);
        assert_eq!(range_text(&parsed.text, &parsed.core_ranges[0]), "消耗");
    }

    #[test]
    fn skips_leading_parentheticals_without_removing_visible_text() {
        let parsed = parse_inline_markdown("==可指（以燃料(汽油)为例）消耗（资源）==。", true);

        assert_eq!(parsed.text, "可指（以燃料(汽油)为例）消耗（资源）。");
        assert_eq!(parsed.core_ranges.len(), 1);
        assert_eq!(range_text(&parsed.text, &parsed.core_ranges[0]), "消耗");

        for text in ["（仅为举例）", "（缺少右括号之后也不是义项"] {
            let parsed = parse_inline_markdown(&format!("=={text}=="), true);
            assert_eq!(parsed.text, text);
            assert!(parsed.core_ranges.is_empty());
        }
    }

    #[test]
    fn applies_the_length_limit_at_a_meaning_boundary() {
        let long_clause = "这是一处超出核心义项高亮长度限制且没有可用分隔点的说明文字";
        let rejected = parse_inline_markdown(&format!("=={long_clause}=="), true);
        let shortened = parse_inline_markdown(&format!("==消耗、{long_clause}=="), true);

        assert_eq!(rejected.text, long_clause);
        assert!(rejected.core_ranges.is_empty());
        assert_eq!(shortened.text, format!("消耗、{long_clause}"));
        assert_eq!(shortened.core_ranges.len(), 1);
        assert_eq!(
            range_text(&shortened.text, &shortened.core_ranges[0]),
            "消耗"
        );
    }

    #[test]
    fn keeps_a_short_core_meaning_phrase_intact() {
        let parsed = parse_inline_markdown("==令人愉快的、好的==。", true);

        assert_eq!(parsed.core_ranges.len(), 1);
        assert_eq!(
            range_text(&parsed.text, &parsed.core_ranges[0]),
            "令人愉快的、好的"
        );
    }

    #[test]
    fn applies_local_fallback_after_core_meaning_lead_in() {
        let parsed = parse_inline_markdown(
            "核心义为删去、去除书面或电子内容；还可以指删除其他东西。",
            true,
        );

        assert_eq!(
            parsed.text,
            "核心义为删去、去除书面或电子内容；还可以指删除其他东西。"
        );
        assert_eq!(parsed.core_ranges.len(), 1);
        assert_eq!(
            range_text(&parsed.text, &parsed.core_ranges[0]),
            "删去、去除书面或电子内容"
        );
    }

    #[test]
    fn treats_an_unmatched_core_marker_as_missing_and_falls_back() {
        let parsed = parse_inline_markdown("核心义为==删去、去除书面或电子内容", true);

        assert_eq!(parsed.text, "核心义为删去、去除书面或电子内容");
        assert_eq!(parsed.core_ranges.len(), 1);
        assert_eq!(
            range_text(&parsed.text, &parsed.core_ranges[0]),
            "删去、去除书面或电子内容"
        );
    }

    #[test]
    fn applies_local_fallback_to_quoted_core_meaning_after_lead_in() {
        let parsed = parse_inline_markdown("核心是“令人愉快的、好的”：还可以表示友善。", true);

        assert_eq!(parsed.text, "核心是“令人愉快的、好的”：还可以表示友善。");
        assert_eq!(parsed.core_ranges.len(), 1);
        assert_eq!(
            range_text(&parsed.text, &parsed.core_ranges[0]),
            "令人愉快的、好的"
        );
    }

    #[test]
    fn applies_local_fallback_to_a_short_tail_phrase_without_a_lead_in() {
        let parsed = parse_inline_markdown(
            "这个词用于描述一种令人愉快、让人满意的状态。后面是其他内容。",
            true,
        );

        assert_eq!(parsed.core_ranges.len(), 1);
        assert_eq!(
            range_text(&parsed.text, &parsed.core_ranges[0]),
            "让人满意的状态"
        );
    }

    #[test]
    fn uses_only_one_unmarked_fallback_across_the_core_section() {
        let lines = [
            "### 核心画面 / 一句话释义",
            "核心义为删去、去除书面或电子内容；还可以指其他事情。",
            "核心是“删除”：也可以表示取消。",
            "### 考试解析",
            "**run out of** 表示用完。",
        ];
        let selected_line = select_core_highlight_line(&lines);

        assert_eq!(selected_line, Some(2));
        let selected = parse_inline_markdown(lines[2], true);
        let non_core = parse_inline_markdown(lines[4], false);
        assert_eq!(range_text(&selected.text, &selected.core_ranges[0]), "删除");
        assert!(non_core.core_ranges.is_empty());
        assert_eq!(
            range_text(&non_core.text, &non_core.runs[0].0),
            "run out of"
        );
        assert_deep_blue_bold_without_background(non_core.runs[0].1);
    }

    #[test]
    fn explicit_marker_in_section_disables_unmarked_fallback_candidates() {
        let lines = [
            "### 核心画面 / 一句话释义",
            "核心义为删去、去除书面或电子内容；还可以指其他事情。",
            "核心是==短义==，补充解释。",
        ];

        assert_eq!(select_core_highlight_line(&lines), Some(2));
    }

    #[test]
    fn leaves_unmarked_quoted_paragraph_without_inferred_highlight() {
        let parsed = parse_inline_markdown("核心义项是“令人愉快、友善”的意思。", false);

        assert_eq!(parsed.text, "核心义项是“令人愉快、友善”的意思。");
        assert!(parsed.core_ranges.is_empty());
        assert!(parsed.runs.is_empty());
    }

    #[test]
    fn removes_code_delimiters_and_keeps_markdown_symbols_inside_code_literal() {
        let backtick = char::from(96);
        let source = format!("用 {backtick}**hello==world**{backtick} 表示代码。");
        let parsed = parse_inline_markdown(&source, false);

        assert_eq!(parsed.text, "用 **hello==world** 表示代码。");
        assert!(parsed.core_ranges.is_empty());
        assert_eq!(parsed.runs.len(), 1);
        assert_eq!(
            range_text(&parsed.text, &parsed.runs[0].0),
            "**hello==world**"
        );
        assert!(parsed.runs[0].1.code);
    }

    #[test]
    fn preserves_unmatched_markdown_delimiters_as_text() {
        let parsed = parse_inline_markdown("未闭合 **加粗 和 ==高亮", false);

        assert_eq!(parsed.text, "未闭合 **加粗 和 ==高亮");
        assert!(parsed.core_ranges.is_empty());
        assert!(parsed.runs.is_empty());
    }

    #[test]
    fn parses_core_highlight_adjacent_to_chinese_punctuation() {
        let parsed = parse_inline_markdown("核心是==令人满意==：除此之外。", true);

        assert_eq!(parsed.text, "核心是令人满意：除此之外。");
        assert_eq!(range_text(&parsed.text, &parsed.core_ranges[0]), "令人满意");
    }

    #[test]
    fn restricts_core_background_to_the_core_meaning_section() {
        let core = "### 核心画面 / 一句话释义";
        let exam = "### 考试解析";

        assert_eq!(core_heading_state(core), Some(true));
        assert_eq!(core_heading_state(exam), Some(false));

        let core_text = parse_inline_markdown("==令人愉快的、好的；友好的==。", true);
        assert_eq!(core_text.text, "令人愉快的、好的；友好的。");
        assert_eq!(core_text.core_ranges.len(), 1);

        let exam_text = parse_inline_markdown("==run out of==", false);
        assert_eq!(exam_text.text, "run out of");
        assert!(exam_text.core_ranges.is_empty());
        assert_eq!(exam_text.runs.len(), 1);
        assert_eq!(
            range_text(&exam_text.text, &exam_text.runs[0].0),
            "run out of"
        );
        assert_deep_blue_bold_without_background(exam_text.runs[0].1);
    }

    #[test]
    fn accepts_only_chinese_explanation_cache_with_resolved_english_core_highlight() {
        let current = "### 核心画面 / 一句话释义\n==running== 指慢跑或跑步。\n\n### 考试解析\n**run** 的现在分词。";
        let stale = "### 核心画面 / 一句话释义\n==跑步== 指身体移动。\n\n### 考试解析\n**running** 是现在分词。";

        assert!(cached_chinese_explanation_matches_headword(
            current, "running"
        ));
        assert!(!cached_chinese_explanation_matches_headword(
            stale, "running"
        ));
        assert!(!cached_chinese_explanation_matches_headword(
            "### 核心画面 / 一句话释义\n==canister== 指罐子。",
            "can"
        ));
        assert!(cached_chinese_explanation_matches_headword(
            "### 核心画面 / 一句话释义\n**==Natural language processing==** 指自然语言处理。",
            "natural language processing"
        ));
    }

    #[test]
    fn resolves_translation_target_from_direction_and_input_language() {
        assert_eq!(
            translation_target_language("英汉互译", true, "中文（简体）"),
            "英语"
        );
        assert_eq!(
            translation_target_language("英汉互译", false, "英语"),
            "中文（简体）"
        );
        assert_eq!(
            translation_target_language("汉译英", true, "中文（简体）"),
            "英语"
        );
        assert_eq!(
            translation_target_language("英译汉", false, "英语"),
            "中文（简体）"
        );
    }

    #[test]
    fn prefers_english_speech_targets_for_chinese_input() {
        assert_eq!(
            dictionary_speech_text("跑步", "run / go running", false, false, Some("running")),
            "running"
        );
        assert_eq!(
            dictionary_speech_text(
                "好好学起,天天向上.",
                "Study hard and make progress every day.",
                true,
                true,
                None,
            ),
            "Study hard and make progress every day."
        );
        assert_eq!(
            dictionary_speech_text(
                "好好学起,天天向上.",
                "学习努力,天天向上。",
                true,
                true,
                None
            ),
            "好好学起,天天向上."
        );
        assert_eq!(
            dictionary_speech_text("Run every day.", "每天跑步。", false, true, None),
            "Run every day."
        );
    }

    #[test]
    fn preserves_existing_pos_labels_and_maps_localized_pos() {
        assert_eq!(normalized_pos_label("v."), "v.");
        assert_eq!(normalized_pos_label("名词"), "n.");
        assert_eq!(normalized_pos_label("  "), "");
    }

    #[test]
    fn strips_exam_code_ticks_without_adding_a_background() {
        let parsed = parse_inline_markdown("`run out of`；`run a company`。", false);

        assert_eq!(parsed.text, "run out of；run a company。");
        assert!(parsed.core_ranges.is_empty());
        assert_eq!(parsed.runs.len(), 2);
        let expected_text = ["run out of", "run a company"];
        for (index, (range, style)) in parsed.runs.iter().enumerate() {
            assert!(style.code);
            assert!(style.bold);
            assert_eq!(range_text(&parsed.text, range), expected_text[index]);
            assert_deep_blue_bold_without_background(*style);
        }
    }

    #[test]
    fn restores_legacy_unmarked_dictionary_terms_without_coloring_example_sentences() {
        let collocation = parse_inline_markdown_with_legacy_fallback(
            "delete sth from sth（从某处删除某物）—She deleted his number from her phone.",
            false,
            Some(LegacyHighlightSection::Collocations),
        );
        assert_eq!(collocation.runs.len(), 1);
        assert_eq!(
            range_text(&collocation.text, &collocation.runs[0].0),
            "delete sth from sth"
        );
        assert_deep_blue_bold_without_background(collocation.runs[0].1);
        assert!(
            collocation
                .text
                .contains("She deleted his number from her phone.")
        );
        assert!(
            !collocation
                .runs
                .iter()
                .any(|(range, _)| { range_text(&collocation.text, range).contains("She deleted") })
        );

        for source in [
            "press/hit delete（按下 delete 键）",
            "delete sth from sth（删除）",
        ] {
            let parsed = parse_inline_markdown_with_legacy_fallback(
                source,
                false,
                Some(LegacyHighlightSection::Collocations),
            );
            assert!(parsed.runs.iter().any(|(range, style)| {
                style.bold
                    && !style.core
                    && range_text(&parsed.text, range) == source.split('（').next().unwrap()
            }));
        }

        let exam = parse_inline_markdown_with_legacy_fallback(
            "可与 delete → deletion、deleted、erase、remove 搭配。",
            false,
            Some(LegacyHighlightSection::Exam),
        );
        for term in ["delete", "deletion", "deleted", "erase", "remove"] {
            assert!(
                exam.runs.iter().any(|(range, style)| {
                    style.bold && !style.core && range_text(&exam.text, range) == term
                }),
                "missing highlighted term {term}"
            );
        }

        let synonyms = parse_inline_markdown_with_legacy_fallback(
            "erase、remove、the deletion of data。",
            false,
            Some(LegacyHighlightSection::Synonyms),
        );
        for term in ["erase", "remove", "the deletion of data"] {
            assert!(
                synonyms.runs.iter().any(|(range, style)| {
                    style.bold && !style.core && range_text(&synonyms.text, range) == term
                }),
                "missing highlighted synonym {term}"
            );
        }

        let example = parse_inline_markdown_with_legacy_fallback(
            "例句：She deleted his number from her phone.",
            false,
            Some(LegacyHighlightSection::Exam),
        );
        assert!(example.runs.is_empty());
        assert_eq!(example.text, "例句：She deleted his number from her phone.");
    }

    #[test]
    fn keeps_existing_marked_terms_unchanged_and_does_not_add_fallback_runs() {
        let parsed = parse_inline_markdown_with_legacy_fallback(
            "**delete sth from sth**（删除）",
            false,
            Some(LegacyHighlightSection::Collocations),
        );

        assert_eq!(parsed.runs.len(), 1);
        assert_eq!(
            range_text(&parsed.text, &parsed.runs[0].0),
            "delete sth from sth"
        );
        assert_deep_blue_bold_without_background(parsed.runs[0].1);
    }

    #[test]
    fn renders_strong_terms_as_deep_blue_bold_without_background() {
        let parsed = parse_inline_markdown("**run out of**", false);

        assert_eq!(parsed.text, "run out of");
        assert!(parsed.core_ranges.is_empty());
        assert_eq!(parsed.runs.len(), 1);
        assert_eq!(range_text(&parsed.text, &parsed.runs[0].0), "run out of");
        assert_deep_blue_bold_without_background(parsed.runs[0].1);
    }

    #[test]
    fn strips_non_core_markers_and_renders_them_as_deep_blue_bold_text() {
        let parsed = parse_inline_markdown("==run out of==", false);

        assert_eq!(parsed.text, "run out of");
        assert!(parsed.core_ranges.is_empty());
        assert_eq!(parsed.runs.len(), 1);
        assert_eq!(range_text(&parsed.text, &parsed.runs[0].0), "run out of");
        assert_deep_blue_bold_without_background(parsed.runs[0].1);
    }

    fn assert_deep_blue_bold_without_background(style: super::InlineMarkdownStyle) {
        let rendered = inline_highlight_style(style);

        assert_eq!(rendered.color, Some(gpui::rgb(0x315c85).into()));
        assert_eq!(rendered.font_weight, Some(gpui::FontWeight(650.)));
        assert!(rendered.background_color.is_none());
    }
}

fn paint_core_highlights(
    layout: &TextLayout,
    ranges: &[std::ops::Range<usize>],
    window: &mut Window,
) {
    let line_layouts = layout.line_layouts();
    let Some(line) = line_layouts.first() else {
        return;
    };
    let bounds = layout.bounds();
    let line_height = layout.line_height();
    let mut row_start = 0;
    let row_ends = line
        .wrap_boundaries()
        .iter()
        .map(|boundary| line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index)
        .chain([line.len()]);

    for (row, row_end) in row_ends.enumerate() {
        let row_end_x = line
            .position_for_index(row_end, line_height)
            .map_or(px(0.), |position| position.x);
        for range in ranges {
            let start = range.start.max(row_start);
            let end = range.end.min(row_end);
            if start >= end {
                continue;
            }

            let left = if start == row_start {
                px(0.)
            } else {
                line.position_for_index(start, line_height)
                    .map_or(px(0.), |position| position.x)
            };
            let right = if end == row_end {
                row_end_x
            } else {
                line.position_for_index(end, line_height)
                    .map_or(row_end_x, |position| position.x)
            };
            if right > left {
                window.paint_quad(quad(
                    Bounds::new(
                        bounds.origin + point(left - px(5.), line_height * row as f32 + px(1.)),
                        size(right - left + px(10.), (line_height - px(2.)).max(px(1.))),
                    ),
                    px(4.),
                    gpui::rgb(0xe8f3ff),
                    px(0.),
                    gpui::transparent_black(),
                    BorderStyle::Solid,
                ));
            }
        }
        row_start = row_end;
    }
}

fn word_headword_meaning(pos_metadata: &str, translation: &str) -> String {
    // Match the legacy ECDICT shortDef selection before applying visual truncation.
    let Some(meaning) = translation
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
    else {
        return String::new();
    };
    let recognized_pos = |pos: &str| {
        matches!(
            pos,
            "n" | "v"
                | "vt"
                | "vi"
                | "adj"
                | "adv"
                | "pron"
                | "prep"
                | "conj"
                | "interj"
                | "int"
                | "aux"
                | "art"
                | "num"
        )
    };
    let first_token = meaning.split_whitespace().next().unwrap_or_default();
    if let Some(pos) = first_token.strip_suffix('.') {
        let pos = pos.to_ascii_lowercase();
        if recognized_pos(&pos) || matches!(pos.as_str(), "a" | "j" | "ad" | "r") {
            return meaning.to_owned();
        }
    }

    let metadata = pos_metadata.split_whitespace().next().unwrap_or_default();
    let pos = metadata.split(':').next().unwrap_or_default();
    let pos = pos.trim_end_matches('.').to_ascii_lowercase();
    if recognized_pos(&pos) {
        format!("{pos}. {meaning}")
    } else {
        meaning.to_owned()
    }
}

fn explanation_pos_definitions(markdown: &str) -> Vec<(&'static str, String)> {
    // The legacy card uses the first paragraph before a heading as a fallback.
    let mut paragraph_end = 0;
    for line in markdown.split_inclusive('\n') {
        let hashes = line.bytes().take_while(|&byte| byte == b'#').count();
        let heading = (1..=6).contains(&hashes) && line[hashes..].starts_with(char::is_whitespace);
        let blank_line = paragraph_end > 0 && line.ends_with('\n') && line.trim().is_empty();
        if heading || blank_line {
            break;
        }
        paragraph_end += line.len();
    }

    let mut definitions = Vec::new();
    let mut remaining = &markdown[..paragraph_end];
    let mut at_start = true;
    while !remaining.is_empty() {
        if !at_start {
            let Some((_, after_separator)) = remaining.split_once(['；', ';', '，']) else {
                break;
            };
            remaining = after_separator.trim_start();
        }
        at_start = false;

        let label_end = remaining
            .bytes()
            .take_while(u8::is_ascii_alphabetic)
            .count();
        let Some(after_label) = remaining[label_end..].strip_prefix('.') else {
            continue;
        };
        let pos = match remaining[..label_end].to_ascii_lowercase().as_str() {
            "v" => "v.",
            "vt" => "vt.",
            "vi" => "vi.",
            "n" => "n.",
            "adj" | "a" => "adj.",
            "adv" | "ad" | "r" => "adv.",
            "prep" => "prep.",
            "conj" => "conj.",
            "pron" => "pron.",
            "interj" | "int" => "interj.",
            "aux" => "aux.",
            "art" => "art.",
            "num" => "num.",
            _ => continue,
        };
        let text = after_label.trim_start();
        let end = text.find(['；', ';', '\n', '。']).unwrap_or(text.len());
        let meaning = text[..end].trim().trim_end_matches(['，', ',']);
        remaining = &text[end..];
        let definition = (pos, meaning.to_owned());
        if !meaning.is_empty() && !definitions.contains(&definition) {
            definitions.push(definition);
        }
    }
    definitions
}

fn single_line(value: &str) -> String {
    value.lines().collect::<Vec<_>>().join(" ")
}

fn submitted_query<'a>(main: &'a str, mini: Option<&'a str>) -> &'a str {
    // The single-line view can show a multiline draft inherited from the main window.
    mini.filter(|draft| *draft != single_line(main)).unwrap_or(main)
}

#[cfg(test)]
mod shared_submit_tests {
    use super::{single_line, submitted_query};
    use crate::query_routing::{QueryKind, QueryPlan, plan};

    #[test]
    fn main_and_mini_route_an_inherited_multiline_query_as_a_sentence() {
        let han = char::from_u32(0x4e00).unwrap();
        let source = format!("{han}\n{han}");
        let mini = single_line(&source);
        for input in [None, Some(mini.as_str())] {
            let text = submitted_query(&source, input);
            assert_eq!(text, source);
            let route = plan(text, false);
            assert_eq!(route, QueryPlan::Sentence);
            assert!(!route.known_kind().is_some_and(QueryKind::allows_word_effects));
        }
    }

    #[test]
    fn editing_the_mini_draft_uses_the_same_route_as_direct_input() {
        let han = char::from_u32(0x4e00).unwrap();
        let mini = han.to_string().repeat(4);
        let source = format!("{han}\n{han}");
        let main_text = submitted_query(&mini, None);
        let mini_text = submitted_query(&source, Some(&mini));
        assert_eq!(main_text, mini_text);
        for text in [main_text, mini_text] {
            let route = plan(text, false);
            assert_eq!(route, QueryPlan::Classify);
            assert!(!route.known_kind().is_some_and(QueryKind::allows_word_effects));
        }
    }
}

fn query_in_progress_status(kind: Option<QueryKind>, mini_mode: bool) -> &'static str {
    match kind {
        None => "正在判断词句…",
        Some(QueryKind::Sentence) => "正在翻译…",
        Some(QueryKind::Word) if mini_mode => "正在查词…",
        Some(QueryKind::Word) => "正在请求 AI 讲解…",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SentenceCardBody {
    Translating,
    Translation,
    Status,
}

fn sentence_card_body(
    kind: Option<QueryKind>,
    pending: bool,
    has_translation: bool,
) -> Option<SentenceCardBody> {
    match kind {
        Some(QueryKind::Word) => None,
        Some(QueryKind::Sentence) if has_translation => Some(SentenceCardBody::Translation),
        _ if pending => Some(SentenceCardBody::Translating),
        _ => Some(SentenceCardBody::Status),
    }
}

fn should_auto_pronounce(
    kind: Option<QueryKind>,
    requested_generation: Option<u64>,
    result_generation: u64,
) -> bool {
    kind == Some(QueryKind::Word) && requested_generation == Some(result_generation)
}

#[cfg(test)]
mod sentence_result_tests {
    use super::{QueryKind, SentenceCardBody, sentence_card_body, should_auto_pronounce};

    #[test]
    fn classification_and_sentence_loading_share_the_translation_skeleton() {
        let sentence = Some(QueryKind::Sentence);
        for (kind, pending, has_translation, expected) in [
            (None, true, false, Some(SentenceCardBody::Translating)),
            (None, true, true, Some(SentenceCardBody::Translating)),
            (sentence, true, false, Some(SentenceCardBody::Translating)),
            (sentence, true, true, Some(SentenceCardBody::Translation)),
            (sentence, false, false, Some(SentenceCardBody::Status)),
            (Some(QueryKind::Word), true, false, None),
        ] {
            assert_eq!(sentence_card_body(kind, pending, has_translation), expected);
        }
    }

    #[test]
    fn only_the_requested_word_result_can_auto_pronounce() {
        let generation = 42;
        let word = Some(QueryKind::Word);
        for (kind, requested, expected) in [
            (None, Some(generation), false),
            (Some(QueryKind::Sentence), Some(generation), false),
            (word, None, false),
            (word, Some(generation - 1), false),
            (word, Some(generation), true),
        ] {
            assert_eq!(should_auto_pronounce(kind, requested, generation), expected);
        }
    }
}

fn translation_target_language(
    direction: &str,
    source_has_chinese: bool,
    configured_target: &str,
) -> String {
    match direction {
        "英汉互译" => {
            if source_has_chinese {
                "英语".to_string()
            } else {
                "中文（简体）".to_string()
            }
        }
        "汉译英" => "英语".to_string(),
        "英译汉" => "中文（简体）".to_string(),
        _ if configured_target != "自动检测" => configured_target.to_string(),
        _ if source_has_chinese => "英语".to_string(),
        _ => "中文（简体）".to_string(),
    }
}

fn valid_english_translation<'a>(text: &'a str, enabled: bool) -> Option<&'a str> {
    let trimmed = text.trim();
    (enabled
        && !trimmed.is_empty()
        && !has_chinese_characters(trimmed)
        && trimmed.bytes().any(|byte| byte.is_ascii_alphabetic()))
    .then_some(trimmed)
}

fn dictionary_speech_text<'a>(
    source: &'a str,
    translated: &'a str,
    english_translation: bool,
    sentence_mode: bool,
    chinese_headword: Option<&'a str>,
) -> &'a str {
    if sentence_mode {
        return valid_english_translation(translated, english_translation).unwrap_or(source);
    }
    if has_chinese_characters(source)
        && let Some(headword) = chinese_headword.filter(|headword| !headword.trim().is_empty())
    {
        return headword.trim();
    }
    source
}

fn normalized_pos_label(pos: &str) -> String {
    match pos.trim() {
        "动词" => "v.".to_string(),
        "名词" => "n.".to_string(),
        "形容词" => "adj.".to_string(),
        "副词" => "adv.".to_string(),
        "介词" => "prep.".to_string(),
        "连词" => "conj.".to_string(),
        "代词" => "pron.".to_string(),
        "感叹词" => "interj.".to_string(),
        "助动词" => "aux.".to_string(),
        "冠词" => "art.".to_string(),
        "数词" => "num.".to_string(),
        pos => pos.to_string(),
    }
}

const PAGES: [&str; 7] = [
    "词典翻译",
    "翻译服务",
    "提示词",
    "常规偏好",
    "外观与动效",
    "缓存管理",
    "关于",
];
const ABOUT_PAGE: usize = PAGES.len() - 1;
const API_MODES: [&str; 5] = [
    "OpenAI Chat Completions 兼容",
    "OpenAI Responses API 兼容",
    "Claude Messages API 兼容",
    "Google Gemini API 兼容",
    "有道智云翻译 API",
];
const MODEL_SUGGESTIONS: [&str; 7] = [
    "选择模型",
    "gpt-4o-mini",
    "gpt-4.1-mini",
    "claude-3-5-sonnet-latest",
    "gemini-2.5-flash",
    "deepseek-ai/DeepSeek-V3.2",
    "自定义模型",
];
const RECOMMENDED_TERMS: [&str; 11] = [
    "brave",
    "address",
    "come across",
    "cozy",
    "take off",
    "figure out",
    "serendipity",
    "take care of",
    "make a difference",
    "nuance",
    "deal with",
];

type HeroCopy = (&'static str, &'static str);

const HERO_MORNING_COPY: [HeroCopy; 5] = [
    ("早安，先从一个词开始 ☕", "Shift+Enter 可换行翻译整段"),
    ("今天的大脑已上线 67%", "试试 serendipity，给今天一点小惊喜"),
    ("早餐吃词，记忆更有料 🍞", "短语也能查，整句也能翻"),
    ("新的一天，词汇先热身", "点标题换一句，点卡片让它们换班"),
    ("早起的单词有答案 🌤", "别怕长句，Shift+Enter 可以换行"),
];

const HERO_NOON_COPY: [HeroCopy; 5] = [
    (
        "午饭前，先把这个词拿下 🍜",
        "试试搜 serendipity，心情会变好",
    ),
    ("今天的词汇套餐，加点短语？", "Shift+Enter 可换行翻译整段"),
    ("吃饱之前，先懂一个表达", "单词、短语、整句都能查"),
    ("午间小测：这个词你拿准了吗？", "点标题继续抽一句小提示"),
    ("词典今天也没午休 😌", "来个冷门词，给大脑换换口味"),
];

const HERO_AFTERNOON_COPY: [HeroCopy; 5] = [
    (
        "下午的灵感，差一个好词 🌤",
        "试试搜 serendipity，找点意外之喜",
    ),
    ("咖啡续杯，词汇也续杯 ☕", "Shift+Enter 可换行翻译整段"),
    ("困意先等等，这个词先懂", "整句翻译也支持手动换行"),
    ("来个短语，叫醒下午三点", "点标题换一句，点卡片让它们换边"),
    ("摸鱼五分钟，学词三十秒", "查单词，也顺便看看它怎么用"),
];

const HERO_EVENING_COPY: [HeroCopy; 5] = [
    ("收工前再偷学一个表达 ✨", "Shift+Enter 可换行翻译整段"),
    ("今晚的灵感，可能藏在词里", "试试搜 serendipity，心情会变好"),
    ("一天快结束，词汇还在线", "短语和整句也可以放心查"),
    ("把今天没懂的，今晚弄懂 🌆", "点标题换一句轻松小提示"),
    ("下班脑别关机，词典还亮着", "让两个语言小卡片再换次班"),
];

const HERO_LATE_COPY: [HeroCopy; 5] = [
    ("夜猫子词典值班中 🌙", "Shift+Enter 可换行翻译整段"),
    ("这么晚还查词？懂你 😴", "试试搜 serendipity，做个好梦"),
    ("夜色很深，词汇很清醒", "点标题抽个小提示再收工"),
    ("最后一个词，然后真的睡觉", "短语、整句都能查，别熬太久"),
    ("单词不会困，建议你会", "把不确定的词留给我就好"),
];

const HERO_GLOW_SVG: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" width="480" height="190" viewBox="0 0 480 190">
  <defs>
    <radialGradient id="hero" cx="50%" cy="50%" r="50%">
      <stop offset="0%" stop-color="#bfdbfe" stop-opacity="0.32" />
      <stop offset="58%" stop-color="#dbeafe" stop-opacity="0.15" />
      <stop offset="100%" stop-color="#eff6ff" stop-opacity="0" />
    </radialGradient>
  </defs>
  <ellipse cx="240" cy="95" rx="240" ry="95" fill="url(#hero)" />
</svg>"##;

fn hero_copy(hour: u16, index: usize) -> HeroCopy {
    let copy = match hour {
        5..=10 => &HERO_MORNING_COPY,
        11..=12 => &HERO_NOON_COPY,
        13..=17 => &HERO_AFTERNOON_COPY,
        18..=21 => &HERO_EVENING_COPY,
        _ => &HERO_LATE_COPY,
    };
    copy[index % copy.len()]
}

fn hero_floating_symbol(
    label: &'static str,
    left: f32,
    top: f32,
    phase: f32,
    motion_level: usize,
    id: &'static str,
) -> gpui::AnyElement {
    let symbol = div()
        .absolute()
        .left(px(left))
        .top(px(top))
        .text_size(px(if label == "·" { 18. } else { 13. }))
        .font_medium()
        .text_color(gpui::rgb(0x7da9df))
        .opacity(0.14)
        .child(label);
    if motion_level == 0 {
        return symbol.into_any_element();
    }

    symbol
        .with_animation(
            format!("welcome-hero-float-{id}"),
            Animation::new(std::time::Duration::from_millis(6800)).repeat(),
            move |symbol, progress| {
                let wave = (progress * std::f32::consts::TAU + phase).sin();
                symbol
                    .left(px(left + wave * 5.))
                    .top(px(top + wave * 4.))
                    .opacity(0.08 + (wave + 1.) * 0.035)
            },
        )
        .into_any_element()
}
type ChoiceState = SelectState<SearchableVec<&'static str>>;

fn selected_option_index<T>(
    state: &ChoiceState,
    options: &[(T, &'static str)],
    default: usize,
) -> usize {
    state
        .selected_value()
        .and_then(|value| options.iter().position(|(_, label)| label == value))
        .unwrap_or(default)
}
type ModelChoiceState = SelectState<SearchableVec<String>>;

fn welcome_card(
    label: &'static str,
    translation: bool,
    motion_level: usize,
    hovered: bool,
    swap_generation: u64,
) -> gpui::AnyElement {
    let foreground = if translation {
        gpui::rgb(0x3478e5)
    } else {
        gpui::rgb(0x315b8d)
    };
    let fill = if translation {
        gpui::rgb(0xe6f0ff)
    } else {
        gpui::rgb(0xffffff)
    };
    let stroke = if hovered {
        if translation {
            gpui::rgb(0x78aef5)
        } else {
            gpui::rgb(0x9db9d8)
        }
    } else if translation {
        gpui::rgb(0xb5d2f5)
    } else {
        gpui::rgb(0xcbd5e1)
    };
    let card = div()
        .absolute()
        .left(px(2.))
        .top(px(8.))
        .w(px(54.))
        .h(px(52.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(12.))
        .border_1()
        .border_color(stroke)
        .bg(fill)
        .shadow(vec![gpui::BoxShadow {
            color: gpui::rgb(0x71839b).opacity(0.18).into(),
            offset: gpui::point(px(0.), px(3.)),
            blur_radius: px(8.),
            spread_radius: px(0.),
            inset: false,
        }])
        .text_size(px(if translation { 22. } else { 24. }))
        .font_bold()
        .text_color(foreground)
        .child(label);

    if motion_level == 0 {
        return card.into_any_element();
    }

    let (period, amplitude) = match motion_level {
        1 => (std::time::Duration::from_millis(4000), 2.0),
        3 => (std::time::Duration::from_millis(2600), 4.5),
        _ => (std::time::Duration::from_millis(3200), 3.5),
    };
    let phase = if translation {
        0.85 * std::f32::consts::PI
    } else {
        0.0
    };
    let animation_id = if translation {
        format!("welcome-translation-card-float-{swap_generation}")
    } else {
        format!("welcome-latin-card-float-{swap_generation}")
    };

    card.with_animation(
        animation_id,
        Animation::new(period).repeat(),
        move |element, progress| {
            let offset = (progress * 2.0 * std::f32::consts::PI + phase).sin() * amplitude;
            element.top(px(6. + offset))
        },
    )
    .into_any_element()
}

fn hero_card_slot(
    content: gpui::AnyElement,
    side: f32,
    hovered: bool,
    swap_generation: u64,
    motion_level: usize,
) -> gpui::AnyElement {
    let slot = div().relative().w(px(58.)).h(px(68.)).child(content);
    if motion_level == 0 {
        return slot.into_any_element();
    }

    let nudge = if hovered { -side * 3. } else { 0. };
    slot.with_animation(
        format!("welcome-hero-slot-{side}-{hovered}-{swap_generation}"),
        Animation::new(std::time::Duration::from_millis(420))
            .with_easing(|progress| 1. - (1. - progress).powi(3)),
        move |slot, progress| {
            let rebound = (progress * std::f32::consts::PI).sin() * 5.;
            slot.left(px(nudge * progress + side * rebound))
                .top(px(if hovered { -2. * progress } else { 0. } - rebound))
        },
    )
    .into_any_element()
}

#[cfg(target_os = "windows")]
fn local_hour() -> u16 {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;

    let mut local_time: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut local_time) };
    local_time.wHour
}

#[cfg(target_os = "windows")]
fn has_saved_api_key(mode: &str) -> bool {
    use windows_sys::Win32::Security::Credentials::{
        CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW,
    };

    let target = format!("api-key:{mode}.com.minitrans.desktop");
    let target = target.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    let mut credential: *mut CREDENTIALW = std::ptr::null_mut();
    let found = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) };
    if found == 0 || credential.is_null() {
        return false;
    }
    unsafe { CredFree(credential.cast()) };
    true
}

#[cfg(not(target_os = "windows"))]
fn has_saved_api_key(_: &str) -> bool {
    false
}

#[cfg(not(target_os = "windows"))]
fn local_hour() -> u16 {
    ((std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() / 3600)
        .unwrap_or(12))
        % 24) as u16
}

struct MiniTrans {
    cache_page: cache_page::CachePage,
    update_state: update_check::UpdateState,
    install_state: about::InstallState,
    release_history: about::ReleaseHistory,
    page: usize,
    collapsed: bool,
    sidebar: sidebar::SidebarState,
    query: gpui::Entity<TextareaState>,
    mini_mode: Option<gpui::Entity<InputState>>,
    dictionary_result_focus: FocusHandle,
    prompt: gpui::Entity<TextareaState>,
    saved_prompt: String,
    prompt_dirty: bool,
    prompt_saving: bool,
    service: gpui::Entity<InputState>,
    model: gpui::Entity<InputState>,
    host: gpui::Entity<InputState>,
    path: gpui::Entity<InputState>,
    api_mode: gpui::Entity<ChoiceState>,
    model_suggestions: gpui::Entity<ModelChoiceState>,
    active_api_mode: String,
    saved_api: settings_store::ApiSettings,
    saved_api_key_configured: bool,
    applied_model_suggestion: String,
    reasoning_enabled: bool,
    key_configured: bool,
    settings_dirty: bool,
    settings_status: String,
    settings_saving: bool,
    key_clear_pending: bool,
    model_fetching: bool,
    model_fetch_input_revision: u64,
    available_models: Vec<String>,
    target_language: gpui::Entity<ChoiceState>,
    reading_engine: gpui::Entity<ChoiceState>,
    dictionary_ai_mode: gpui::Entity<ChoiceState>,
    tts_base_url: gpui::Entity<InputState>,
    tts_model: gpui::Entity<InputState>,
    tts_api_key: gpui::Entity<InputState>,
    tts_api_key_configured: bool,
    tts_key_clear_pending: bool,
    tts_voice_us: gpui::Entity<InputState>,
    tts_voice_uk: gpui::Entity<InputState>,
    tts_rate: gpui::Entity<ChoiceState>,
    tts_accent: gpui::Entity<ChoiceState>,
    tts_auto_pronounce: bool,
    saved_reading: settings_store::GeneralPreferences,
    speech: Option<ActiveSpeech>,
    speech_message: String,
    auto_speech_generation: Option<u64>,
    hover_speech: Option<gpui::Task<()>>,
    dictionary_path_input: gpui::Entity<InputState>,
    dictionary_status: String,
    dictionary_path: String,
    dictionary_cache_available: bool,
    dictionary_job: Option<DictionaryJob>,
    dictionary_progress: String,
    dictionary_percent: Option<u8>,
    direction: gpui::Entity<ChoiceState>,
    recommendations: Vec<String>,
    recommendations_refreshing: bool,
    recommendations_refresh_generation: u64,
    hero_copy_index: usize,
    hero_swapped: bool,
    hero_click_count: usize,
    hero_easter_egg: bool,
    hero_hovered: bool,
    hero_swap_generation: u64,
    query_clearing: bool,
    query_clear_generation: u64,
    dictionary: Option<dictionary::Dictionary>,
    dictionary_error: Option<String>,
    font_family: gpui::Entity<ChoiceState>,
    font_size: gpui::Entity<ChoiceState>,
    text_reveal_style: gpui::Entity<ChoiceState>,
    loading_style: gpui::Entity<ChoiceState>,
    motion_level: usize,
    saved_appearance: AppearancePreferences,
    appearance_status: String,
    appearance_saving: bool,
    appearance_preview_epoch: Option<u64>,
    status: String,
    result: bool,
    dictionary_stage_generation: u64,
    composer_layout: dictionary_composer::ComposerLayout,
    result_query: String,
    counted_generation: Option<u64>,
    lookup_count: u32,
    result_kind: Option<QueryKind>,
    sentence_tool_panel: Option<SentenceToolPanel>,
    sentence_tool_copy_feedback: Option<gpui::Task<()>>,
    correction: Option<expression_correction::ExpressionCorrection>,
    correction_cancelled: Option<Arc<AtomicBool>>,
    correction_copy_feedback: Option<gpui::Task<()>>,
    ai_status: String,
    ai_text: String,
    chinese_headword: Option<dictionary::ChineseHeadwordLookup>,
    ai_cache_hit: bool,
    ai_generation: u64,
    ai_request_cancelled: Option<Arc<AtomicBool>>,
    copied: bool,
    dictionary_copy_feedback: Option<gpui::Task<()>>,
    explanation_copy_feedback: Option<gpui::Task<()>>,
    sentence_copy_feedback: Option<gpui::Task<()>>,
    style: usize,
    pinned: bool,
    selection_toolbar: bool,
    hover_pronounce: bool,
}

pub(crate) struct SentenceToolPanel {
    kind: SentenceToolKind,
    state: SentenceToolState,
    copied_upgrade: Option<usize>,
}

pub(crate) enum SentenceToolState {
    Loading(Arc<AtomicBool>),
    Error(String),
    Ready(SentenceToolResult),
}

enum DictionaryJob {
    Downloading(Arc<AtomicBool>),
    Importing,
}

enum AiStreamEvent {
    Routed(QueryKind),
    ChineseHeadword(dictionary::ChineseHeadwordLookup),
    Delta(String),
    Cached(String),
    Done(Result<(), String>),
}

#[derive(Clone)]
struct DictionaryCardEntry {
    word: String,
    phonetic: String,
    us_phonetic: String,
    pos: String,
    translation: String,
    exchange: String,
    source_chinese: Option<String>,
    short_definition: Option<String>,
    definitions: Option<Vec<(String, String)>>,
    word_forms: Option<Vec<String>>,
}

impl From<dictionary::WordEntry> for DictionaryCardEntry {
    fn from(entry: dictionary::WordEntry) -> Self {
        Self {
            word: entry.word,
            phonetic: entry.phonetic,
            us_phonetic: String::new(),
            pos: entry.pos,
            translation: entry.translation,
            exchange: entry.exchange,
            source_chinese: None,
            short_definition: None,
            definitions: None,
            word_forms: None,
        }
    }
}

impl DictionaryCardEntry {
    fn definitions(&self, explanation: &str) -> Vec<(String, String)> {
        let mut definitions = self
            .definitions
            .clone()
            .unwrap_or_else(|| dictionary::format_definitions(&self.pos, &self.translation))
            .into_iter()
            .map(|(pos, meaning)| (normalized_pos_label(&pos), meaning))
            .collect::<Vec<_>>();
        if self.word.split_whitespace().count() == 1 && definitions.is_empty() {
            definitions = explanation_pos_definitions(explanation)
                .into_iter()
                .map(|(pos, meaning)| (pos.to_string(), meaning))
                .collect();
        }
        if definitions.is_empty()
            && let Some(short_definition) = &self.short_definition
        {
            definitions.push((String::new(), short_definition.clone()));
        }
        definitions
    }

    fn word_forms(&self) -> Vec<String> {
        self.word_forms
            .clone()
            .unwrap_or_else(|| dictionary::format_exchange_items(&self.exchange))
    }

    fn from_chinese_lookup(
        entry: dictionary::ChineseHeadwordLookup,
        source_chinese: String,
    ) -> Self {
        Self {
            word: entry.word,
            phonetic: entry.uk_phonetic,
            us_phonetic: entry.us_phonetic,
            pos: String::new(),
            translation: String::new(),
            exchange: String::new(),
            source_chinese: Some(source_chinese),
            short_definition: (!entry.short_def.is_empty()).then_some(entry.short_def),
            definitions: Some(
                entry
                    .definitions
                    .into_iter()
                    .map(|definition| (definition.pos, definition.meaning))
                    .collect(),
            ),
            word_forms: Some(entry.word_forms),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SpeechSource {
    Preview,
    Dictionary,
    Composer,
    Correction,
    Selection,
}

struct ActiveSpeech {
    report_error: bool,
    key: speech_playback::PlaybackKey,
    cancelled: Arc<AtomicBool>,
    playing: bool,
}

impl Drop for MiniTrans {
    fn drop(&mut self) {
        self.cancel_ai_request();
        self.reset_correction();
        if let Some(DictionaryJob::Downloading(cancelled)) = &self.dictionary_job {
            dictionary_manager::cancel(cancelled);
        }
        self.reset_sentence_tool();
        self.stop_speech();
    }
}

impl MiniTrans {
    fn sentence_mode(&self) -> bool {
        self.result_kind == Some(QueryKind::Sentence)
    }

    fn word_effects_allowed(&self) -> bool {
        self.result_kind.is_some_and(QueryKind::allows_word_effects)
    }

    fn cancel_ai_request(&mut self) {
        if let Some(cancelled) = self.ai_request_cancelled.take() {
            cancelled.store(true, Ordering::Release);
        }
    }

    pub(crate) fn navigate_to(&mut self, page: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != page {
            self.clear_pending_speech();
            self.reset_settings_draft(self.page, window, cx);
            self.page = page;
            self.reset_settings_draft(page, window, cx);
        } else {
            self.page = page;
        }
        self.status.clear();
        cx.notify();
    }

    fn dismiss_settings_menus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for select in [
            &self.api_mode,
            &self.target_language,
            &self.reading_engine,
            &self.dictionary_ai_mode,
            &self.tts_rate,
            &self.tts_accent,
            &self.font_family,
            &self.font_size,
            &self.text_reveal_style,
            &self.loading_style,
        ] {
            select.update(cx, |state, cx| state.dismiss(window, cx));
        }
        self.model_suggestions
            .update(cx, |state, cx| state.dismiss(window, cx));
    }

    fn reset_settings_draft(&mut self, page: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_settings_menus(window, cx);
        if self.settings_saving
            || (page == 2 && self.prompt_saving)
            || (page == 4 && self.appearance_saving)
        {
            return;
        }
        match page {
            1 => {
                self.model_fetch_input_revision = self.model_fetch_input_revision.wrapping_add(1);
                self.model_fetching = false;
                self.api_mode.update(cx, |state, cx| {
                    state.set_selected_index(
                        Some(gpui_component::IndexPath::new(Self::api_mode_index(
                            &self.saved_api.mode,
                        ))),
                        window,
                        cx,
                    );
                });
                self.host.update(cx, |state, cx| {
                    state.set_value(&self.saved_api.host, window, cx)
                });
                self.path.update(cx, |state, cx| {
                    state.set_value(&self.saved_api.path, window, cx)
                });
                self.model.update(cx, |state, cx| {
                    state.set_value(&self.saved_api.model, window, cx)
                });
                self.reasoning_enabled = self.saved_api.reasoning_enabled;
                let mut model_options = vec![MODEL_SUGGESTIONS[0].to_string()];
                model_options.extend(self.saved_api.models.clone());
                self.available_models = self.saved_api.models.clone();
                if !model_options
                    .iter()
                    .any(|model| model == &self.saved_api.model)
                {
                    model_options.push(self.saved_api.model.clone());
                }
                model_options.push(MODEL_SUGGESTIONS[6].to_string());
                self.model_suggestions.update(cx, |state, cx| {
                    state.set_items(SearchableVec::new(model_options), window, cx);
                    state.set_selected_value(&self.saved_api.model, window, cx);
                });
                self.service.update(cx, |state, cx| {
                    state.set_value("", window, cx);
                    state.set_masked(true, window, cx);
                });
                self.active_api_mode = self.saved_api.mode.clone();
                self.key_configured = self.saved_api_key_configured;
                self.key_clear_pending = false;
                self.settings_dirty = false;
                self.settings_status.clear();
            }
            2 => {
                self.prompt.update(cx, |state, cx| {
                    state.set_value(&self.saved_prompt, window, cx)
                });
                self.prompt_dirty = false;
                self.settings_status.clear();
            }
            3 => {
                let saved = &self.saved_reading;
                self.selection_toolbar = saved.selection_toolbar;
                self.target_language.update(cx, |state, cx| {
                    let target = ["自动检测", "中文（简体）", "English", "日本語", "한국어"]
                        .into_iter()
                        .find(|value| *value == saved.target_language)
                        .unwrap_or("中文（简体）");
                    state.set_selected_value(&target, window, cx);
                });
                self.dictionary_ai_mode.update(cx, |state, cx| {
                    let mode = if saved.dictionary_ai_mode == "manual" {
                        "手动触发"
                    } else {
                        "自动讲解"
                    };
                    state.set_selected_value(&mode, window, cx);
                });
                self.reading_engine.update(cx, |state, cx| {
                    let engine = if saved.reading_engine == "tts-api" {
                        "TTS API"
                    } else {
                        "系统离线"
                    };
                    state.set_selected_value(&engine, window, cx);
                });
                self.tts_base_url.update(cx, |state, cx| {
                    state.set_value(&saved.tts_base_url, window, cx)
                });
                self.tts_model.update(cx, |state, cx| {
                    state.set_value(&saved.tts_model, window, cx)
                });
                self.tts_voice_us.update(cx, |state, cx| {
                    state.set_value(&saved.tts_voice_us, window, cx)
                });
                self.tts_voice_uk.update(cx, |state, cx| {
                    state.set_value(&saved.tts_voice_uk, window, cx)
                });
                self.tts_rate.update(cx, |state, cx| {
                    let rate = match saved.tts_rate {
                        0.5 => "0.5x",
                        1.5 => "1.5x",
                        _ => "1.0x",
                    };
                    state.set_selected_value(&rate, window, cx);
                });
                self.tts_accent.update(cx, |state, cx| {
                    let accent = if saved.tts_accent == "uk" {
                        "英音"
                    } else {
                        "美音"
                    };
                    state.set_selected_value(&accent, window, cx);
                });
                self.tts_auto_pronounce = saved.tts_auto_pronounce;
                self.hover_pronounce = saved.tts_hover_pronounce;
                self.tts_api_key.update(cx, |state, cx| {
                    state.set_value("", window, cx);
                    state.set_masked(true, window, cx);
                    state.set_placeholder(
                        if self.tts_api_key_configured {
                            "已安全保存，留空保持不变"
                        } else {
                            "输入 API Key"
                        },
                        window,
                        cx,
                    );
                });
                self.tts_key_clear_pending = false;
                self.settings_dirty = false;
                self.settings_status.clear();
            }
            4 => {
                let saved = self.saved_appearance;
                self.motion_level = saved.motion_level;
                self.font_family.update(cx, |state, cx| {
                    state.set_selected_value(&FONT_FAMILY_OPTIONS[saved.font_family].1, window, cx);
                });
                self.font_size.update(cx, |state, cx| {
                    state.set_selected_value(&FONT_SIZE_OPTIONS[saved.font_size].1, window, cx);
                });
                self.text_reveal_style.update(cx, |state, cx| {
                    state.set_selected_value(
                        &TEXT_REVEAL_OPTIONS[saved.text_reveal_style].1,
                        window,
                        cx,
                    );
                });
                self.loading_style.update(cx, |state, cx| {
                    state.set_selected_value(&LOADING_OPTIONS[saved.loading_style].1, window, cx);
                });
                self.appearance_preview_epoch = None;
                self.appearance_status.clear();
            }
            _ => {}
        }
    }

    pub(crate) fn open_selection_in_dictionary(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.navigate_to(0, window, cx);
        self.update_query(text, window, cx);
        self.submit(cx);
    }

    pub(crate) fn play_selection_speech(&mut self, text: String, cx: &mut Context<Self>) {
        self.toggle_speech(text, SpeechSource::Selection, cx);
    }

    pub(crate) fn selection_speech_active(&self, text: &str) -> bool {
        self.speech_active(text, SpeechSource::Selection)
    }

    pub(crate) fn speech_playing(&self) -> bool {
        self.speech.as_ref().is_some_and(|active| active.playing)
    }

    pub(crate) fn speech_motion_level(&self) -> usize {
        self.saved_appearance.motion_level
    }

    pub(crate) fn selection_popup_preferences(&self, _: &App) -> (AppearancePreferences, String) {
        (
            self.saved_appearance,
            self.saved_reading.target_language.clone(),
        )
    }

    fn clear_pending_speech(&mut self) {
        self.hover_speech = None;
        self.auto_speech_generation = None;
        self.speech_message.clear();
        if let Some(active) = self.speech.as_mut() {
            // Playback can outlive the page or settings that requested it.
            active.report_error = false;
        }
    }

    fn stop_speech(&mut self) {
        if let Some(active) = self.speech.take() {
            active.cancelled.store(true, Ordering::Release);
        }
        self.clear_pending_speech();
    }

    fn speech_sentence_generation(&self, source: SpeechSource) -> Option<u64> {
        (source == SpeechSource::Dictionary && self.sentence_mode()).then_some(self.ai_generation)
    }

    fn speech_active(&self, text: &str, source: SpeechSource) -> bool {
        speech_playback::toggle_playback(
            self.speech.as_ref().map(|active| &active.key),
            text,
            self.speech_sentence_generation(source),
        ) == speech_playback::TogglePlayback::Stopped
    }

    fn toggle_speech(&mut self, text: String, source: SpeechSource, cx: &mut Context<Self>) {
        if self.speech_active(&text, source) {
            self.stop_speech();
            cx.notify();
            return;
        }
        self.play_speech(text, source, cx);
    }

    fn play_speech(&mut self, text: String, source: SpeechSource, cx: &mut Context<Self>) {
        if text.trim().is_empty() {
            return;
        }
        let preview = source == SpeechSource::Preview;
        let preferences = if preview {
            self.general_preferences(cx)
        } else {
            self.saved_reading.clone()
        };
        let system_engine = preferences.reading_engine == "system";
        let entered_key = if preview && !system_engine {
            let value = self.tts_api_key.read(cx).value().trim().to_owned();
            if self.tts_key_clear_pending && value.is_empty() {
                self.clear_pending_speech();
                self.speech_message =
                    "朗读失败：已标记清除 TTS API Key，请填写新密钥后试听。".into();
                cx.notify();
                return;
            }
            Some(value).filter(|value| !value.is_empty())
        } else {
            None
        };
        let british = preferences.tts_accent == "uk";
        let voice = if british && !preferences.tts_voice_uk.trim().is_empty() {
            preferences.tts_voice_uk
        } else {
            preferences.tts_voice_us
        };
        self.stop_speech();
        let cancelled = Arc::new(AtomicBool::new(false));
        self.speech = Some(ActiveSpeech {
            report_error: true,
            key: speech_playback::PlaybackKey {
                text: text.trim().to_owned(),
                sentence_generation: self.speech_sentence_generation(source),
            },
            cancelled: cancelled.clone(),
            playing: false,
        });
        let requested_at = std::time::Instant::now();
        let worker_cancelled = cancelled.clone();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let task = cx.background_executor().spawn(async move {
            let audio = if system_engine {
                None
            } else {
                Some(tts::synthesize(
                    &text,
                    &preferences.tts_base_url,
                    entered_key.as_deref(),
                    &preferences.tts_model,
                    &voice,
                    preferences.tts_rate,
                    &worker_cancelled,
                )?)
            };
            if worker_cancelled.load(Ordering::Acquire) {
                return Ok(());
            }
            let started = move || {
                let _ = started_tx.send(());
            };
            match audio {
                Some(audio) => {
                    speech_playback::play_mp3(audio, &worker_cancelled, requested_at, started)
                }
                None => speech_playback::speak_system(
                    &text,
                    british,
                    preferences.tts_rate,
                    &worker_cancelled,
                    requested_at,
                    started,
                ),
            }
        });
        cx.spawn(async move |entity, cx| {
            if started_rx.await.is_ok() {
                let _ = entity.update(cx, |this, cx| {
                    if let Some(active) = this.speech.as_mut()
                        && Arc::ptr_eq(&active.cancelled, &cancelled)
                    {
                        active.playing = true;
                        cx.notify();
                    }
                });
            }
            let result = task.await;
            let _ = entity.update(cx, |this, cx| {
                if let Some(active) = this.speech.as_ref()
                    && Arc::ptr_eq(&active.cancelled, &cancelled)
                {
                    if active.report_error && let Err(error) = result {
                        this.speech_message = format!("朗读失败：{error}");
                    }
                    this.speech = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn general_preferences(&self, cx: &Context<Self>) -> settings_store::GeneralPreferences {
        let value = |entity: &gpui::Entity<ChoiceState>, cx: &Context<Self>, default: &str| {
            entity
                .read(cx)
                .selected_value()
                .copied()
                .unwrap_or(default)
                .to_string()
        };
        let rate = value(&self.tts_rate, cx, "1.0x")
            .trim_end_matches('x')
            .parse::<f32>()
            .unwrap_or(1.0);
        let dictionary_ai_mode = if value(&self.dictionary_ai_mode, cx, "自动讲解") == "手动触发"
        {
            "manual"
        } else {
            "auto"
        };
        let reading_engine = if value(&self.reading_engine, cx, "系统离线") == "TTS API" {
            "tts-api"
        } else {
            "system"
        };
        settings_store::GeneralPreferences {
            selection_toolbar: self.selection_toolbar,
            target_language: value(&self.target_language, cx, "中文（简体）"),
            dictionary_ai_mode: dictionary_ai_mode.into(),
            reading_engine: reading_engine.into(),
            tts_base_url: self.tts_base_url.read(cx).value().to_string(),
            tts_model: self.tts_model.read(cx).value().to_string(),
            tts_voice_us: self.tts_voice_us.read(cx).value().to_string(),
            tts_voice_uk: self.tts_voice_uk.read(cx).value().to_string(),
            tts_accent: if value(&self.tts_accent, cx, "美音") == "英音" {
                "uk"
            } else {
                "us"
            }
            .into(),
            tts_rate: rate,
            tts_auto_pronounce: self.tts_auto_pronounce,
            tts_hover_pronounce: self.hover_pronounce,
        }
    }

    fn save_general_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_saving {
            return;
        }
        self.clear_pending_speech();
        let preferences = self.general_preferences(cx);
        let saved_reading = preferences.clone();
        let entered_key = self.tts_api_key.read(cx).value().to_string();
        let key_change = if !entered_key.trim().is_empty() {
            settings_store::TtsKeyChange::Set(entered_key)
        } else if self.tts_key_clear_pending {
            settings_store::TtsKeyChange::Clear
        } else {
            settings_store::TtsKeyChange::Keep
        };
        let set_key = matches!(key_change, settings_store::TtsKeyChange::Set(_));
        let clear_key = matches!(key_change, settings_store::TtsKeyChange::Clear);
        self.settings_saving = true;
        self.settings_status = "正在保存设置…".into();
        let task = cx.background_executor().spawn(async move {
            settings_store::save_general_preferences(&preferences, key_change)
        });
        cx.spawn_in(window, async move |entity, cx| {
            let result = task.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                this.settings_saving = false;
                match result {
                    Ok(()) => {
                        let selection_enabled = saved_reading.selection_toolbar;
                        cx.defer(move |cx| selection_windows::set_enabled(selection_enabled, cx));
                        this.saved_reading = saved_reading;
                        this.tts_api_key_configured = if set_key {
                            true
                        } else if clear_key {
                            false
                        } else {
                            this.tts_api_key_configured
                        };
                        this.tts_key_clear_pending = false;
                        let placeholder = if this.tts_api_key_configured {
                            "已安全保存，留空保持不变"
                        } else {
                            "输入 API Key"
                        };
                        this.tts_api_key.update(cx, |state, cx| {
                            state.set_value("", window, cx);
                            state.set_masked(true, window, cx);
                            state.set_placeholder(placeholder, window, cx);
                        });
                        this.settings_dirty = false;
                        this.settings_status = "常规偏好已保存".into();
                    }
                    Err(error) => this.settings_status = format!("保存失败：{error}"),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn appearance_preferences(&self, cx: &Context<Self>) -> AppearancePreferences {
        AppearancePreferences {
            motion_level: self.motion_level,
            font_family: selected_option_index(
                self.font_family.read(cx),
                &FONT_FAMILY_OPTIONS,
                self.saved_appearance.font_family,
            ),
            font_size: selected_option_index(
                self.font_size.read(cx),
                &FONT_SIZE_OPTIONS,
                self.saved_appearance.font_size,
            ),
            text_reveal_style: selected_option_index(
                self.text_reveal_style.read(cx),
                &TEXT_REVEAL_OPTIONS,
                self.saved_appearance.text_reveal_style,
            ),
            loading_style: selected_option_index(
                self.loading_style.read(cx),
                &LOADING_OPTIONS,
                self.saved_appearance.loading_style,
            ),
        }
    }

    fn save_appearance_preferences(&mut self, cx: &mut Context<Self>) {
        if self.appearance_saving {
            return;
        }
        let preferences = self.appearance_preferences(cx);
        self.appearance_saving = true;
        self.appearance_status = "正在保存设置…".into();
        let save = cx
            .background_executor()
            .spawn(async move { settings_store::save_appearance_preferences(&preferences) });
        cx.spawn(async move |entity, cx| {
            let result = save.await;
            let _ = entity.update(cx, |this, cx| {
                this.appearance_saving = false;
                this.appearance_status = match result {
                    Ok(()) => {
                        this.saved_appearance = preferences;
                        "外观与动效已保存".into()
                    }
                    Err(error) => format!("保存失败：{error}"),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save_system_prompt(&mut self, cx: &mut Context<Self>) {
        if self.prompt_saving {
            return;
        }
        let prompt = self.prompt.read(cx).value().to_string();
        let saved_prompt = prompt.clone();
        self.prompt_saving = true;
        self.settings_status = "正在保存设置…".into();
        let task = cx
            .background_executor()
            .spawn(async move { settings_store::save_system_prompt(&prompt) });
        cx.spawn(async move |entity, cx| {
            let result = task.await;
            let _ = entity.update(cx, |this, cx| {
                this.prompt_saving = false;
                match result {
                    Ok(()) => {
                        this.saved_prompt = saved_prompt;
                        this.prompt_dirty = false;
                        this.settings_status = "提示词已保存到本机".into();
                    }
                    Err(error) => this.settings_status = format!("保存失败：{error}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reset_system_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt.update(cx, |state, cx| {
            state.set_value(settings_store::DEFAULT_SYSTEM_PROMPT, window, cx);
        });
        self.prompt_dirty = true;
        self.settings_status = "已恢复默认提示词，保存后写入本机".into();
        cx.notify();
    }

    fn apply_api_mode(&mut self, mode: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (host, path, model) = match mode {
            "openai-responses" => ("https://api.openai.com/v1", "/responses", "gpt-4o-mini"),
            "claude" => (
                "https://api.anthropic.com/v1",
                "/messages",
                "claude-3-5-sonnet-latest",
            ),
            "gemini" => (
                "https://generativelanguage.googleapis.com/v1beta",
                "/models/{model}:generateContent",
                "gemini-2.5-flash",
            ),
            "youdao" => ("https://openapi.youdao.com", "/api", "有道智云翻译 API"),
            _ => (
                "https://api.openai.com/v1",
                "/chat/completions",
                "gpt-4o-mini",
            ),
        };
        self.host
            .update(cx, |state, cx| state.set_value(host, window, cx));
        self.path
            .update(cx, |state, cx| state.set_value(path, window, cx));
        self.model
            .update(cx, |state, cx| state.set_value(model, window, cx));
        self.service
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.model_fetch_input_revision = self.model_fetch_input_revision.wrapping_add(1);
        self.active_api_mode = mode.to_string();
        self.key_configured = has_saved_api_key(mode);
        self.key_clear_pending = false;
        self.settings_dirty = true;
        self.status = "已切换接口模式，待保存设置尚未写入".into();
        self.settings_status = self.status.clone();
    }

    fn save_api_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_saving || self.model_fetching {
            return;
        }
        let settings = settings_store::ApiSettings {
            mode: self.active_api_mode.clone(),
            host: self.host.read(cx).value().to_string(),
            path: self.path.read(cx).value().to_string(),
            model: self.model.read(cx).value().to_string(),
            reasoning_enabled: self.reasoning_enabled,
            models: self.available_models.clone(),
        };
        let saved_settings = settings.clone();
        let key = self.service.read(cx).value().to_string();
        let change = if !key.trim().is_empty() {
            settings_store::KeyChange::Set(key)
        } else if self.key_clear_pending {
            settings_store::KeyChange::Clear
        } else {
            settings_store::KeyChange::Keep
        };
        self.settings_saving = true;
        self.settings_status = "正在保存设置…".into();
        let is_set = matches!(change, settings_store::KeyChange::Set(_));
        let is_clear = matches!(change, settings_store::KeyChange::Clear);
        let saved_key_configured = self.key_configured;
        let task = cx
            .background_executor()
            .spawn(async move { settings_store::save(&settings, change) });
        cx.spawn_in(window, async move |entity, cx| {
            let result = task.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                this.settings_saving = false;
                match result {
                    Ok(()) => {
                        this.key_configured = if is_set {
                            true
                        } else if is_clear {
                            false
                        } else {
                            this.key_configured
                        };
                        this.service.update(cx, |state, cx| {
                            state.set_value("", window, cx);
                            state.set_masked(true, window, cx);
                        });
                        this.key_clear_pending = false;
                        this.settings_dirty = false;
                        this.saved_api = saved_settings;
                        this.saved_api_key_configured = if is_set {
                            true
                        } else if is_clear {
                            false
                        } else {
                            saved_key_configured
                        };
                        this.settings_status = if is_set {
                            "设置已保存，API 密钥已写入 Windows 凭据管理器"
                        } else if is_clear {
                            "设置已保存，API 密钥已清除"
                        } else {
                            "设置已保存"
                        }
                        .into();
                    }
                    Err(error) => this.settings_status = format!("保存失败：{error}"),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn fetch_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        const FETCHING_STATUS: &str = "正在获取模型列表…";
        if self.model_fetching || self.settings_saving {
            return;
        }
        let mode = self.active_api_mode.clone();
        let host = self.host.read(cx).value().to_string();
        let path = self.path.read(cx).value().to_string();
        let entered = self.service.read(cx).value().to_string();
        let clear_pending = self.key_clear_pending;
        let key = if entered.trim().is_empty() && !clear_pending {
            settings_store::read_key(&mode)
                .ok()
                .flatten()
                .unwrap_or_default()
        } else {
            entered
        };
        if key.trim().is_empty() {
            self.settings_status = "请先填写或保存 API 密钥".into();
            cx.notify();
            return;
        }
        let input_revision = self.model_fetch_input_revision;
        self.model_fetching = true;
        self.settings_status = FETCHING_STATUS.into();
        let task = cx.background_executor().spawn(async move {
            let result = model_client::fetch_models(&mode, &host, &path, &key);
            (mode, result)
        });
        cx.spawn_in(window, async move |entity, cx| {
            let (mode, result) = task.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                this.model_fetching = false;
                if this.api_mode_id(cx) != mode || this.model_fetch_input_revision != input_revision
                {
                    if this.settings_status == FETCHING_STATUS {
                        this.settings_status = "连接设置已更改，请重新获取模型列表。".into();
                    }
                    cx.notify();
                    return;
                }
                match result {
                    Ok(models) => {
                        let count = models.len();
                        this.available_models = models.clone();
                        this.model_suggestions.update(cx, |state, cx| {
                            state.set_items(SearchableVec::new(models), window, cx);
                        });
                        this.settings_dirty = true;
                        this.settings_status = format!("已获取 {count} 个模型");
                    }
                    Err(error) => this.settings_status = error,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn api_mode_id(&self, cx: &Context<Self>) -> &'static str {
        match self
            .api_mode
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or(API_MODES[0])
        {
            label if label == API_MODES[1] => "openai-responses",
            label if label == API_MODES[2] => "claude",
            label if label == API_MODES[3] => "gemini",
            label if label == API_MODES[4] => "youdao",
            _ => "openai-chat",
        }
    }

    fn api_mode_index(mode: &str) -> usize {
        match mode {
            "openai-responses" => 1,
            "claude" => 2,
            "gemini" => 3,
            "youdao" => 4,
            _ => 0,
        }
    }

    fn read_saved_api_settings() -> (String, String, String, String, bool, Vec<String>) {
        let config_path = std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .map(|path| path.join("MiniTrans").join("config.json"));
        let Some(config_path) = config_path else {
            return (
                "openai-chat".into(),
                "https://api.openai.com/v1".into(),
                "/chat/completions".into(),
                "gpt-4o-mini".into(),
                false,
                MODEL_SUGGESTIONS[1..6]
                    .iter()
                    .map(|model| (*model).to_string())
                    .collect(),
            );
        };
        let saved = std::fs::read(config_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
        let Some(saved) = saved else {
            return (
                "openai-chat".into(),
                "https://api.openai.com/v1".into(),
                "/chat/completions".into(),
                "gpt-4o-mini".into(),
                false,
                MODEL_SUGGESTIONS[1..6]
                    .iter()
                    .map(|model| (*model).to_string())
                    .collect(),
            );
        };
        let string = |key: &str, default: &str| {
            saved
                .get(key)
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .unwrap_or(default)
                .to_string()
        };
        let mode = string("apiMode", "openai-chat");
        let profile = saved
            .get("apiProfiles")
            .and_then(|profiles| profiles.get(&mode));
        let profile_string = |key: &str, default: &str| {
            profile
                .and_then(|profile| profile.get(key))
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| {
                    saved
                        .get(key)
                        .and_then(serde_json::Value::as_str)
                        .filter(|value| !value.trim().is_empty())
                        .unwrap_or(default)
                })
                .to_string()
        };
        let (default_host, default_path, default_model) = match mode.as_str() {
            "openai-responses" => ("https://api.openai.com/v1", "/responses", "gpt-4o-mini"),
            "claude" => (
                "https://api.anthropic.com/v1",
                "/messages",
                "claude-3-5-sonnet-latest",
            ),
            "gemini" => (
                "https://generativelanguage.googleapis.com/v1beta",
                "/models/{model}:generateContent",
                "gemini-2.5-flash",
            ),
            "youdao" => ("https://openapi.youdao.com", "/api", "有道智云翻译 API"),
            _ => (
                "https://api.openai.com/v1",
                "/chat/completions",
                "gpt-4o-mini",
            ),
        };
        let mut models = profile
            .and_then(|profile| profile.get("models"))
            .and_then(serde_json::Value::as_array)
            .map(|models| {
                models
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| {
                MODEL_SUGGESTIONS[1..6]
                    .iter()
                    .map(|model| (*model).to_string())
                    .collect()
            });
        let model = profile_string("model", default_model);
        if !models.iter().any(|candidate| candidate == &model) {
            models.insert(0, model.clone());
        }
        (
            mode,
            profile_string("apiHost", default_host),
            profile_string("apiPath", default_path),
            model,
            saved
                .get("reasoningEnabled")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            models,
        )
    }

    fn update_query(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_pending_speech();
        self.query
            .update(cx, |query, cx| query.set_value(value, window, cx));
        if let Some(input) = &self.mini_mode {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        if value.trim().is_empty() {
            self.reset_search();
        } else {
            self.reset_sentence_tool();
            self.reset_correction();
            self.cancel_ai_request();
            self.ai_generation = self.ai_generation.wrapping_add(1);
            self.explanation_copy_feedback = None;
            self.sentence_copy_feedback = None;
            self.ai_status.clear();
            self.ai_text.clear();
            self.ai_cache_hit = false;
            self.set_dictionary_result_state(false);
            self.result_kind = None;
            self.result_query.clear();
            self.status.clear();
        }
        cx.notify();
    }

    fn set_dictionary_result_state(&mut self, result: bool) {
        if self.result != result {
            self.result = result;
            self.dictionary_stage_generation = self.dictionary_stage_generation.wrapping_add(1);
        }
    }

    fn refresh_recommendations(&mut self) {
        let excluded = self.recommendations.clone();
        let database_words = self
            .dictionary
            .as_ref()
            .map(|database| database.random_words(&excluded, 3))
            .unwrap_or_default();
        self.recommendations = if database_words.len() == 3 {
            database_words
        } else {
            let start = (std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.subsec_nanos() as usize)
                .unwrap_or(0))
                % RECOMMENDED_TERMS.len();
            (0..3)
                .map(|offset| {
                    RECOMMENDED_TERMS[(start + offset) % RECOMMENDED_TERMS.len()].to_string()
                })
                .collect()
        };
    }

    fn refresh_recommendations_with_feedback(&mut self, cx: &mut Context<Self>) {
        self.refresh_recommendations();
        if self.motion_level == 0 {
            self.recommendations_refreshing = false;
            cx.notify();
            return;
        }

        self.recommendations_refresh_generation =
            self.recommendations_refresh_generation.wrapping_add(1);
        self.recommendations_refreshing = true;
        let generation = self.recommendations_refresh_generation;
        let timer = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(540));
        cx.spawn(async move |entity, cx| {
            timer.await;
            let _ = entity.update(cx, |this, cx| {
                if this.recommendations_refresh_generation == generation {
                    this.recommendations_refreshing = false;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn clear_query_with_feedback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query_clear_generation = self.query_clear_generation.wrapping_add(1);
        self.query_clearing = self.motion_level != 0;
        let generation = self.query_clear_generation;
        self.update_query("", window, cx);

        if self.query_clearing {
            let timer = cx
                .background_executor()
                .timer(std::time::Duration::from_millis(160));
            cx.spawn(async move |entity, cx| {
                timer.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.query_clear_generation == generation {
                        this.query_clearing = false;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn reset_search(&mut self) {
        self.clear_pending_speech();
        self.cancel_ai_request();
        self.ai_generation = self.ai_generation.wrapping_add(1);
        self.explanation_copy_feedback = None;
        self.sentence_copy_feedback = None;
        self.ai_status.clear();
        self.ai_text.clear();
        self.chinese_headword = None;
        self.ai_cache_hit = false;
        self.set_dictionary_result_state(false);
        self.result_kind = None;
        self.reset_sentence_tool();
        self.reset_correction();
        self.result_query.clear();
        self.status.clear();
        self.copied = false;
        self.dictionary_copy_feedback = None;
        self.refresh_recommendations();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        self.close_sentence_tool(cx);
        self.submit_explanation(false, true, cx);
    }

    fn submit_mini(&mut self, cx: &mut Context<Self>) {
        if self.mini_mode.is_some() {
            self.submit(cx);
        }
    }

    fn reset_correction(&mut self) {
        if let Some(cancelled) = self.correction_cancelled.take() {
            cancelled.store(true, Ordering::Release);
        }
        self.correction = None;
        self.correction_copy_feedback = None;
    }

    fn check_expression(&mut self, cx: &mut Context<Self>) {
        let text = self.result_query.clone();
        let mode = self.saved_api.mode.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        self.correction_cancelled = Some(cancelled.clone());
        let worker_cancelled = cancelled.clone();
        let request = cx
            .background_executor()
            .spawn(async move { expression_correction::run(&text, &mode, &worker_cancelled) });
        cx.spawn(async move |entity, cx| {
            let correction = request.await;
            let _ = entity.update(cx, |this, cx| {
                // Style changes restart translation while the same correction is still valid.
                if let Some(active) = &this.correction_cancelled
                    && Arc::ptr_eq(active, &cancelled)
                {
                    this.correction_cancelled = None;
                    this.correction = correction;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn reset_sentence_tool(&mut self) -> bool {
        let Some(panel) = self.sentence_tool_panel.take() else {
            return false;
        };
        if let SentenceToolState::Loading(cancelled) = panel.state {
            cancelled.store(true, Ordering::Release);
        }
        self.sentence_tool_copy_feedback = None;
        true
    }

    fn close_sentence_tool(&mut self, cx: &mut Context<Self>) {
        if self.reset_sentence_tool() {
            cx.notify();
        }
    }

    fn toggle_sentence_tool(&mut self, kind: SentenceToolKind, cx: &mut Context<Self>) {
        if !self.result || !self.sentence_mode() || self.result_query.is_empty() {
            return;
        }
        if self.sentence_tool_panel.as_ref().is_some_and(|panel| {
            panel.kind == kind && !matches!(&panel.state, SentenceToolState::Error(_))
        }) {
            self.close_sentence_tool(cx);
            return;
        }
        self.reset_sentence_tool();

        let cancelled = Arc::new(AtomicBool::new(false));
        self.sentence_tool_panel = Some(SentenceToolPanel {
            kind,
            state: SentenceToolState::Loading(cancelled.clone()),
            copied_upgrade: None,
        });
        cx.notify();

        let text = self.result_query.clone();
        let mode = self.saved_api.mode.clone();
        let worker_cancelled = cancelled.clone();
        let request = cx
            .background_executor()
            .spawn(async move { sentence_tools::run(kind, &text, &mode, &worker_cancelled) });
        cx.spawn(async move |entity, cx| {
            let result = request.await;
            let _ = entity.update(cx, |this, cx| {
                let Some(panel) = &mut this.sentence_tool_panel else {
                    return;
                };
                if !matches!(
                    &panel.state,
                    SentenceToolState::Loading(active) if Arc::ptr_eq(active, &cancelled)
                ) {
                    return;
                }
                panel.state = match result {
                    Ok(result) => SentenceToolState::Ready(result),
                    Err(error) => SentenceToolState::Error(error),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_sentence_upgrade(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(SentenceToolPanel {
            state: SentenceToolState::Ready(SentenceToolResult::Upgrade(versions)),
            copied_upgrade,
            ..
        }) = &mut self.sentence_tool_panel
        else {
            return;
        };
        let Some(version) = versions.get(index) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(version.text.clone()));
        *copied_upgrade = Some(index);
        let timer = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(1200));
        self.sentence_tool_copy_feedback = Some(cx.spawn(async move |entity, cx| {
            timer.await;
            let _ = entity.update(cx, |this, cx| {
                if let Some(panel) = &mut this.sentence_tool_panel {
                    panel.copied_upgrade = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn sentence_speech_text(&self, cx: &Context<Self>) -> &str {
        let has_chinese = has_chinese_characters(&self.result_query);
        let target_language = translation_target_language(
            &self.dictionary_cache_direction(cx),
            has_chinese,
            &self.saved_reading.target_language,
        );
        dictionary_speech_text(
            &self.result_query,
            &self.ai_text,
            has_chinese && matches!(target_language.as_str(), "英语" | "English"),
            true,
            None,
        )
    }

    fn pronounce_result(&mut self, generation: u64, text: String, cx: &mut Context<Self>) {
        if self.page == 0
            && should_auto_pronounce(self.result_kind, self.auto_speech_generation, generation)
        {
            self.auto_speech_generation = None;
            if self.speech.is_none() {
                self.play_speech(text, SpeechSource::Dictionary, cx);
            }
        }
    }

    fn pronounce_dictionary_explanation(&mut self, generation: u64, cx: &mut Context<Self>) {
        if self.ai_text.trim().is_empty() {
            return;
        }
        let text = dictionary_speech_text(
            &self.result_query,
            &self.ai_text,
            false,
            false,
            self.chinese_headword
                .as_ref()
                .map(|entry| entry.word.as_str()),
        )
        .to_string();
        self.pronounce_result(generation, text, cx);
    }

    fn record_lookup(&mut self, cx: &mut Context<Self>) {
        if !self.word_effects_allowed() || self.counted_generation.is_some() {
            return;
        }
        // A refresh can change ai_generation while the same lookup is being saved.
        let generation = self.ai_generation;
        self.counted_generation = Some(generation);
        let count = lookup_counts::record(&self.result_query, cx);
        cx.spawn(async move |entity, cx| {
            let count = count.await;
            if count >= 2 {
                let _ = entity.update(cx, |this, cx| {
                    if this.result
                        && this.word_effects_allowed()
                        && this.counted_generation == Some(generation)
                    {
                        this.lookup_count = count;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn copy_explanation(&mut self, cx: &mut Context<Self>) {
        if !self.word_effects_allowed()
            || matches!(self.ai_status.as_str(), "请求中" | "流式输出中")
        {
            return;
        }
        let text = explanation_plain_text(&self.ai_text);
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let timer = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(1500));
        self.explanation_copy_feedback = Some(cx.spawn(async move |entity, cx| {
            timer.await;
            let _ = entity.update(cx, |this, cx| {
                this.explanation_copy_feedback = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn copy_sentence_translation(&mut self, cx: &mut Context<Self>) {
        if !self.sentence_mode()
            || self.ai_status != "已完成"
            || self.ai_text.trim().is_empty()
        {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(self.ai_text.clone()));
        let generation = self.ai_generation;
        let timer = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(1500));
        self.sentence_copy_feedback = Some(cx.spawn(async move |entity, cx| {
            timer.await;
            let _ = entity.update(cx, |this, cx| {
                if this.ai_generation == generation {
                    this.sentence_copy_feedback = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn submit_explanation(
        &mut self,
        force_refresh: bool,
        user_submit: bool,
        cx: &mut Context<Self>,
    ) {
        let mini_mode = self.mini_mode.is_some();
        let main_draft = self.query.read(cx).value();
        let mini_draft = self.mini_mode.as_ref().map(|input| input.read(cx).value());
        let trimmed = submitted_query(&main_draft, mini_draft.as_deref()).trim();
        if trimmed.is_empty() {
            return;
        }
        if !force_refresh
            && self.result_query == trimmed
            && matches!(self.ai_status.as_str(), "请求中" | "流式输出中")
        {
            return;
        }
        self.clear_pending_speech();
        let same_query = self.result_query == trimmed;
        if user_submit || !same_query {
            self.counted_generation = None;
            self.lookup_count = 0;
        }
        self.result_query = trimmed.to_string();
        self.cancel_ai_request();
        self.ai_generation = self.ai_generation.wrapping_add(1);
        self.explanation_copy_feedback = None;
        self.sentence_copy_feedback = None;
        let cancelled = Arc::new(AtomicBool::new(false));
        self.ai_request_cancelled = Some(cancelled.clone());
        self.chinese_headword = None;
        let generation = self.ai_generation;
        let text = trimmed.to_string();
        let mode = self.saved_api.mode.clone();
        let has_chinese = has_chinese_characters(trimmed);
        let local_entry = if has_chinese {
            None
        } else {
            self.dictionary
                .as_ref()
                .and_then(|database| database.lookup(trimmed).ok().flatten())
        };
        let local_phrase_hit = local_entry.is_some();
        // Style changes and explanation refreshes keep the established route for this query.
        let previous_kind = if same_query && !user_submit {
            self.result_kind
        } else {
            None
        };
        let input_plan = query_routing::plan(trimmed, local_phrase_hit);
        let plan = match previous_kind {
            Some(QueryKind::Word) => QueryPlan::Word,
            Some(QueryKind::Sentence) => QueryPlan::Sentence,
            None => input_plan,
        };
        self.result_kind = plan.known_kind();
        let sentence_mode = self.sentence_mode();
        self.auto_speech_generation = (user_submit
            && !sentence_mode
            && self.saved_reading.tts_auto_pronounce
            && self.speech.is_none())
        .then_some(generation);
        if user_submit || !same_query || !sentence_mode {
            self.reset_correction();
            if sentence_mode && !has_chinese && !mini_mode {
                self.check_expression(cx);
            }
        }
        if !sentence_mode || !same_query {
            self.close_sentence_tool(cx);
        }
        if self.word_effects_allowed()
            && let Some(entry) = local_entry
        {
            self.record_lookup(cx);
            self.pronounce_result(generation, entry.word, cx);
        }
        let manual_dictionary_ai = self.saved_reading.dictionary_ai_mode == "manual";
        if !force_refresh
            && self.word_effects_allowed()
            && !has_chinese
            && local_phrase_hit
            && (manual_dictionary_ai || mini_mode)
        {
            self.set_dictionary_result_state(true);
            self.result_query = trimmed.to_string();
            self.ai_text.clear();
            self.ai_status.clear();
            self.ai_cache_hit = false;
            self.status.clear();
            self.cancel_ai_request();
            cx.notify();
            return;
        }
        let style = self.style;
        self.status = query_in_progress_status(self.result_kind, mini_mode).into();
        self.ai_status = "请求中".into();
        self.ai_text.clear();
        self.ai_cache_hit = false;
        self.set_dictionary_result_state(true);
        cx.notify();
        let direction = self.dictionary_cache_direction(cx);
        let target_language = translation_target_language(
            &direction,
            has_chinese,
            self.saved_reading.target_language.as_str(),
        );
        let style_name = ["通用", "口语化", "专业的", "友好的"][style.min(3)];
        let mut translation_prompt = format!(
            "将用户输入翻译成{target_language}。风格要求：{style_name}。只输出译文，不输出解释、标题、Markdown、引号或前后缀。"
        );
        if input_plan == QueryPlan::Classify {
            translation_prompt.push_str("翻译完整输入，保留原有主语、谓语及完整语义。");
        }
        let sentence_cache_mode = "gpui-sentence-v1:translation";
        let legacy_target_language = self.saved_reading.target_language.clone();
        let events = std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
        let worker_events = events.clone();
        let worker_cancelled = cancelled.clone();
        cx.background_executor()
            .spawn(async move {
                let push_event = |event| {
                    if worker_cancelled.load(Ordering::Acquire) {
                        return;
                    }
                    if let Ok(mut queue) = worker_events.lock()
                        && !worker_cancelled.load(Ordering::Acquire)
                    {
                        queue.push_back(event);
                    }
                };
                let result = (|| {
                    if worker_cancelled.load(Ordering::Acquire) {
                        return Err("AI 请求已取消。".to_string());
                    }
                    let settings = settings_store::load(Some(&mode)).and_then(|settings| {
                        settings.ok_or_else(|| "当前 API 模式没有已保存的连接设置。".to_string())
                    });
                    let kind = match &settings {
                        Ok(settings) => {
                            query_routing::resolve(plan, &text, settings, &worker_cancelled)?
                        }
                        Err(_) => plan.known_kind().unwrap_or(QueryKind::Sentence),
                    };
                    push_event(AiStreamEvent::Routed(kind));
                    let settings = settings?;
                    let word_effects = kind.allows_word_effects();
                    let endpoint = explanation_cache::endpoint(&settings)?;
                    let mut resolved_headword = None;
                    let read_key = || {
                        settings_store::read_key(&mode)
                            .map(|value| value.filter(|key| !key.trim().is_empty()))
                    };
                    // A failed optional lookup must still allow a local cache hit.
                    let lookup_key = (has_chinese && word_effects).then(read_key);
                    if let Some(Ok(Some(api_key))) = lookup_key.as_ref() {
                        let mut lookup_response = String::new();
                        let lookup_result = model_client::stream_translation_with_cancel(
                            &mode,
                            &settings.host,
                            &settings.path,
                            &settings.model,
                            settings.reasoning_enabled,
                            dictionary::chinese_headword_lookup_prompt(),
                            &text,
                            api_key,
                            || {
                                if worker_cancelled.load(Ordering::Acquire) {
                                    Err("AI 请求已取消。".to_string())
                                } else {
                                    Ok(())
                                }
                            },
                            |delta| {
                                if !worker_cancelled.load(Ordering::Acquire) {
                                    lookup_response.push_str(&delta);
                                }
                            },
                        );
                        if worker_cancelled.load(Ordering::Acquire) {
                            return Err("AI 请求已取消。".to_string());
                        }
                        if lookup_result.is_ok()
                            && let Ok(headword) =
                                dictionary::parse_chinese_headword_lookup(&lookup_response)
                        {
                            resolved_headword = Some(headword.clone());
                            push_event(AiStreamEvent::ChineseHeadword(headword));
                        }
                    }
                    if worker_cancelled.load(Ordering::Acquire) {
                        return Err("AI 请求已取消。".to_string());
                    }
                    let cache_key = if !word_effects {
                        explanation_cache::sentence_cache_key(
                            &mode,
                            &target_language,
                            sentence_cache_mode,
                            &settings.model,
                            &endpoint,
                            &translation_prompt,
                            &text,
                        )
                    } else {
                        explanation_cache::cache_key(
                            &mode,
                            &direction,
                            "high",
                            &settings.model,
                            &endpoint,
                            &text,
                        )
                    };
                    if !force_refresh {
                        let cached = if !word_effects {
                            explanation_cache::cached_explanation(&cache_key)?
                        } else {
                            explanation_cache::cached_dictionary_explanation(
                                &mode,
                                &direction,
                                &legacy_target_language,
                                &settings.model,
                                &endpoint,
                                &text,
                            )?
                        };
                        if worker_cancelled.load(Ordering::Acquire) {
                            return Err("AI 请求已取消。".to_string());
                        }
                        if let Some(cached) = cached {
                            let cache_matches_resolved_headword = !word_effects
                                || !has_chinese
                                || resolved_headword.as_ref().is_none_or(|headword| {
                                    cached_chinese_explanation_matches_headword(
                                        &cached,
                                        &headword.word,
                                    )
                                });
                            if cache_matches_resolved_headword {
                                push_event(AiStreamEvent::Cached(cached));
                                return Ok(());
                            }
                        }
                    }
                    if mini_mode && word_effects {
                        return if resolved_headword.is_some() {
                            Ok(())
                        } else {
                            Err("未找到基础释义。".to_string())
                        };
                    }
                    let api_key = lookup_key
                        .unwrap_or_else(read_key)?
                        .ok_or_else(|| "请先在「翻译服务」中配置 API 密钥。".to_string())?;
                    let prompt = if !word_effects {
                        translation_prompt
                    } else {
                        dictionary::explanation_prompt_for_headword(
                            has_chinese,
                            resolved_headword.as_ref().map(|entry| entry.word.as_str()),
                        )
                    };
                    let mut full_text = String::new();
                    let mut accept_delta = |delta: String| {
                        if !worker_cancelled.load(Ordering::Acquire) {
                            full_text.push_str(&delta);
                            push_event(AiStreamEvent::Delta(delta));
                        }
                    };
                    let result = if !word_effects && mode == "youdao" {
                        if worker_cancelled.load(Ordering::Acquire) {
                            return Err("AI 请求已取消。".to_string());
                        }
                        selection_translation::translate_youdao_sentence(
                            &settings,
                            &text,
                            &target_language,
                            &api_key,
                        )
                        .map(&mut accept_delta)
                    } else {
                        model_client::stream_translation_with_cancel(
                            &mode,
                            &settings.host,
                            &settings.path,
                            &settings.model,
                            settings.reasoning_enabled,
                            &prompt,
                            &text,
                            &api_key,
                            || {
                                if worker_cancelled.load(Ordering::Acquire) {
                                    Err("AI 请求已取消。".to_string())
                                } else {
                                    Ok(())
                                }
                            },
                            &mut accept_delta,
                        )
                    };
                    if worker_cancelled.load(Ordering::Acquire) {
                        return Err("AI 请求已取消。".to_string());
                    }
                    if result.is_ok() && !full_text.trim().is_empty() {
                        explanation_cache::save_explanation(&cache_key, &text, &full_text)?;
                    }
                    result
                })();
                if !worker_cancelled.load(Ordering::Acquire) {
                    push_event(AiStreamEvent::Done(result));
                }
            })
            .detach();

        let poll_events = events.clone();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |entity, cx| {
            loop {
                executor.timer(std::time::Duration::from_millis(40)).await;
                let batch = poll_events
                    .lock()
                    .map(|mut queue| queue.drain(..).collect::<Vec<_>>())
                    .unwrap_or_default();
                let keep_polling = entity.update(cx, |this, cx| {
                    if this.ai_generation != generation {
                        return false;
                    }
                    if batch.is_empty() {
                        return true;
                    }
                    let mut finished = false;
                    for event in batch {
                        match event {
                            AiStreamEvent::Routed(kind) => {
                                this.result_kind = Some(kind);
                                if kind == QueryKind::Sentence {
                                    this.auto_speech_generation = None;
                                }
                                this.status = query_in_progress_status(Some(kind), mini_mode).into();
                            }
                            AiStreamEvent::ChineseHeadword(headword) => {
                                if this.word_effects_allowed() {
                                    this.chinese_headword = Some(headword);
                                }
                            }
                            AiStreamEvent::Delta(delta) => {
                                if this.ai_status == "请求中" {
                                    this.ai_status = "流式输出中".into();
                                }
                                this.ai_text.push_str(&delta);
                            }
                            AiStreamEvent::Cached(cached) => {
                                if this.word_effects_allowed()
                                    && mini_mode
                                    && has_chinese
                                    && this.chinese_headword.is_none()
                                {
                                    this.chinese_headword = cached_chinese_basic_headword(&cached);
                                }
                                this.ai_text = cached;
                                this.ai_cache_hit = true;
                            }
                            AiStreamEvent::Done(Ok(())) => {
                                this.ai_status = "已完成".into();
                                this.ai_request_cancelled = None;
                                this.status = match (
                                    this.sentence_mode(),
                                    mini_mode,
                                    this.ai_cache_hit,
                                ) {
                                    (true, _, true) => "翻译缓存命中",
                                    (true, _, false) => "翻译完成",
                                    (false, true, true) => "词典缓存命中",
                                    (false, true, false) => "查词完成",
                                    (false, false, true) => "AI 深度讲解缓存命中",
                                    (false, false, false) => "AI 翻译与讲解已完成",
                                }
                                .into();
                                if this.word_effects_allowed() {
                                    if mini_mode && let Some(entry) = &this.chinese_headword {
                                        this.pronounce_result(generation, entry.word.clone(), cx);
                                    } else {
                                        this.pronounce_dictionary_explanation(generation, cx);
                                    }
                                }
                                finished = true;
                            }
                            AiStreamEvent::Done(Err(error)) => {
                                this.auto_speech_generation = None;
                                this.ai_status = format!("请求失败：{error}");
                                this.ai_request_cancelled = None;
                                this.status = this.ai_status.clone();
                                finished = true;
                            }
                        }
                    }
                    if this.chinese_headword.is_some() || !this.ai_text.trim().is_empty() {
                        this.record_lookup(cx);
                    }
                    cx.notify();
                    !finished
                });
                if !matches!(keep_polling, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn dictionary_cache_direction(&self, cx: &Context<Self>) -> String {
        self.direction
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or("英汉互译")
            .to_string()
    }

    fn setting_card(
        title: &'static str,
        description: &'static str,
        body: impl IntoElement,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(gpui::rgb(0xe5e7eb))
            .bg(gpui::rgb(0xffffff))
            .when(!title.is_empty(), |this| {
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .font_semibold()
                                .text_color(gpui::rgb(0x1e293b))
                                .child(title),
                        )
                        .when(!description.is_empty(), |this| {
                            this.child(
                                div()
                                    .text_sm()
                                    .text_color(gpui::rgb(0x64748b))
                                    .child(description),
                            )
                        }),
                )
            })
            .child(body)
    }

    fn setting_row(label: &'static str, control: impl IntoElement) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .py_3()
            .child(
                div()
                    .w(gpui::relative(0.25))
                    .min_w(px(120.))
                    .max_w(px(150.))
                    .flex_shrink_0()
                    .text_sm()
                    .font_medium()
                    .text_color(gpui::rgb(0x334155))
                    .child(label),
            )
            .child(div().flex_1().min_w(px(0.)).child(control))
    }

    fn settings_separator() -> impl IntoElement {
        div().h(px(1.)).w_full().bg(gpui::rgb(0xf0f1f3))
    }

    fn download_dictionary(&mut self, cx: &mut Context<Self>) {
        if self.dictionary_job.is_some() || self.cache_page.relocating() {
            return;
        }

        let cancelled = Arc::new(AtomicBool::new(false));
        self.dictionary_job = Some(DictionaryJob::Downloading(cancelled.clone()));
        self.dictionary_progress = "正在连接 ECDICT 下载源…".into();
        self.dictionary_percent = None;
        let previous_path = self
            .dictionary
            .as_ref()
            .map(|database| database.path().to_owned());
        // Release the read connection before Windows can replace the file.
        self.dictionary = None;

        // Keep only the newest progress event between UI updates.
        let progress = Arc::new(std::sync::Mutex::new(None));
        let worker_progress = progress.clone();
        let worker_cancelled = cancelled.clone();
        let executor = cx.background_executor().clone();
        let task = executor.spawn(async move {
            dictionary_manager::download_import(
                worker_cancelled,
                move |stage, percent, downloaded, total| {
                    let message = match stage {
                        "downloading" => match total.filter(|size| *size > 0) {
                            Some(total) => format!(
                                "正在下载 ECDICT… {:.1} / {:.1} MiB",
                                downloaded as f64 / 1_048_576.,
                                total as f64 / 1_048_576.,
                            ),
                            None => format!(
                                "正在下载 ECDICT… 已下载 {:.1} MiB",
                                downloaded as f64 / 1_048_576.
                            ),
                        },
                        "extracting" => "下载完成，正在解压数据库…".into(),
                        "validating" => "数据库已解压，正在校验表结构…".into(),
                        "installing" => "校验通过，正在安装词库…".into(),
                        _ => return,
                    };
                    let fraction = (stage != "downloading" || total.is_some_and(|size| size > 0))
                        .then_some(percent);
                    if let Ok(mut progress) = worker_progress.lock() {
                        *progress = Some((message, fraction));
                    }
                },
            )
        });
        cx.spawn(async move |entity, cx| {
            while !task.is_ready() {
                executor.timer(std::time::Duration::from_millis(100)).await;
                if !cancelled.load(Ordering::Acquire)
                    && let Some((message, percent)) =
                        progress.lock().ok().and_then(|mut latest| latest.take())
                    && entity
                        .update(cx, |this, cx| {
                            this.dictionary_progress = message;
                            this.dictionary_percent = percent;
                            cx.notify();
                        })
                        .is_err()
                {
                    dictionary_manager::cancel(&cancelled);
                    break;
                }
            }
            let result = task.await;
            let _ = entity.update(cx, |this, cx| {
                this.finish_dictionary_job(result, previous_path, true, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn import_dictionary(&mut self, cx: &mut Context<Self>) {
        if self.dictionary_job.is_some() || self.cache_page.relocating() {
            return;
        }
        let path = self.dictionary_path_input.read(cx).value().to_string();
        self.dictionary_job = Some(DictionaryJob::Importing);
        self.dictionary_progress = "正在校验并导入本地词库…".into();
        let previous_path = self
            .dictionary
            .as_ref()
            .map(|database| database.path().to_owned());
        self.dictionary = None;

        let task = cx
            .background_executor()
            .spawn(async move { dictionary_manager::import(&path) });
        cx.spawn(async move |entity, cx| {
            let result = task.await;
            let _ = entity.update(cx, |this, cx| {
                this.finish_dictionary_job(result, previous_path, false, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_dictionary_job(
        &mut self,
        result: Result<dictionary_manager::Status, String>,
        previous_path: Option<std::path::PathBuf>,
        downloaded: bool,
        cx: &mut Context<Self>,
    ) {
        self.dictionary_job = None;
        self.dictionary_percent = None;
        let connection = match result {
            Ok(status) => {
                self.dictionary_cache_available = status.cache_available;
                self.dictionary_progress = if downloaded {
                    "ECDICT 已导入，可以开始本地查词。".into()
                } else {
                    "词库导入完成。".into()
                };
                let connection = dictionary::open_at(std::path::Path::new(&status.path));
                self.dictionary_path = status.path;
                if let Err(error) = &connection {
                    self.dictionary_progress = format!("词库已安装，但查询连接打开失败：{error}");
                }
                connection
            }
            Err(error) => {
                self.dictionary_progress = if error == "下载已取消。" {
                    "下载已取消，临时文件已清理。".into()
                } else if downloaded {
                    format!("ECDICT 下载或安装失败：{error}")
                } else {
                    format!("导入失败：{error}")
                };
                previous_path
                    .as_deref()
                    .map_or_else(dictionary::open_default, dictionary::open_at)
            }
        };
        match connection {
            Ok(database) => {
                self.dictionary_status = "已导入".into();
                self.dictionary_path = database.path().display().to_string();
                self.dictionary = Some(database);
                self.dictionary_error = None;
                self.refresh_recommendations();
            }
            Err(error) => {
                self.dictionary_status = "未导入词库".into();
                self.dictionary_error = Some(error);
            }
        }
        cx.notify();
    }

    fn render_dictionary_settings(
        &self,
        cx: &Context<Self>,
        compact: bool,
    ) -> impl IntoElement + use<> {
        let downloading = matches!(&self.dictionary_job, Some(DictionaryJob::Downloading(_)));
        let importing = matches!(&self.dictionary_job, Some(DictionaryJob::Importing));
        let cancelling = matches!(&self.dictionary_job, Some(DictionaryJob::Downloading(flag)) if flag.load(Ordering::Acquire));
        let imported = self.dictionary_status == "已导入";
        let cache_status = if self.dictionary_cache_available {
            "可用"
        } else {
            "不可用"
        };
        let status = div()
            .text_xs()
            .font_medium()
            .text_color(gpui::rgb(if imported { 0x15803d } else { 0xb45309 }))
            .when(compact, |status| {
                status
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(gpui::rgb(if imported { 0xe7f5ec } else { 0xfff5e5 }))
                    .px_2()
                    .py_0p5()
            })
            .child(self.dictionary_status.clone());

        let body = div()
            .flex()
            .flex_col()
            .when(compact, |body| body.gap_2())
            .when(!compact, |body| body.gap_3())
            .child(if compact {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .size(px(32.))
                                    .flex_shrink_0()
                                    .items_center()
                                    .justify_center()
                                    .rounded_lg()
                                    .bg(gpui::rgb(0xe7f1ff))
                                    .child(
                                        Icon::new(gpui_kit_assets::IconName::Database)
                                            .size(px(16.))
                                            .text_color(gpui::rgb(0x1670ce)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div().text_sm().font_semibold().child("本地词库（ECDICT）"),
                                    )
                                    .child(div().text_xs().text_color(gpui::rgb(0x64748b)).child(
                                        if imported {
                                            "本地查询已启用"
                                        } else {
                                            "管理本地英语词典数据库"
                                        },
                                    )),
                            ),
                    )
                    .child(status)
            } else {
                status.text_sm().font_semibold()
            })
            .when(compact, |body| body.child(Self::settings_separator()))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap_2()
                    .text_color(gpui::rgb(0x64748b))
                    .when(compact, |row| row.text_xs())
                    .when(!compact, |row| row.text_sm())
                    .child("词库路径")
                    .child(format!("AI 缓存{cache_status}")),
            )
            .child(
                div()
                    .min_w(px(0.))
                    .whitespace_normal()
                    .text_xs()
                    .text_color(gpui::rgb(0x64748b))
                    .child(self.dictionary_path.clone()),
            )
            .when(!self.dictionary_progress.is_empty(), |this| {
                this.child(appearance_motion::subtle_reveal(
                    div()
                        .text_sm()
                        .text_color(gpui::rgb(0x2563eb))
                        .child(self.dictionary_progress.clone())
                        .into_any_element(),
                    gpui::ElementId::from(format!(
                        "dictionary-operation-hint-{}",
                        self.dictionary_progress
                    )),
                    self.motion_level,
                ))
            })
            .when(downloading && !cancelling, |this| {
                this.child(
                    Progress::new("ecdict-download-progress")
                        .accessibility_label("ECDICT 下载和安装进度")
                        .color(gpui::rgb(0x2563eb))
                        .loading(self.dictionary_percent.is_none())
                        .value(self.dictionary_percent.unwrap_or_default().into()),
                )
            })
            .child(
                feedback_button("download-ecdict")
                    .label(if cancelling {
                        "正在取消…"
                    } else if downloading {
                        "取消下载"
                    } else if compact {
                        "更新 / 重新下载 ECDICT（约 207 MB）"
                    } else {
                        "更新 / 重新下载 ECDICT"
                    })
                    .when(compact, |button| button.bg(gpui::rgb(0xf0f0f5)))
                    .when(compact && !downloading, |button| {
                        button.icon(Icon::new(gpui_kit_assets::IconName::Download))
                    })
                    .disabled(cancelling || importing)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(DictionaryJob::Downloading(flag)) = &this.dictionary_job {
                            dictionary_manager::cancel(flag);
                            this.dictionary_progress = "正在取消下载并清理临时文件…".into();
                            cx.notify();
                        } else {
                            this.download_dictionary(cx);
                        }
                    })),
            )
            .when(compact, |body| {
                body.child(Self::settings_separator()).child(
                    div()
                        .text_xs()
                        .text_color(gpui::rgb(0x64748b))
                        .child("手动导入数据库"),
                )
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div().flex_1().min_w(px(0.)).child(
                            Input::new(&self.dictionary_path_input)
                                .w_full()
                                .aria_label("手动导入数据库"),
                        ),
                    )
                    .child(
                        feedback_button("import-ecdict")
                            .flex_shrink_0()
                            .label(if importing {
                                "导入中…"
                            } else {
                                "导入词库"
                            })
                            .when(compact, |button| {
                                button
                                    .bg(gpui::rgb(0xf1f5fc))
                                    .text_color(gpui::rgb(0x2563eb))
                            })
                            .disabled(self.dictionary_job.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.import_dictionary(cx))),
                    ),
            );

        if compact {
            body.p_3()
                .rounded_lg()
                .border_1()
                .border_color(gpui::rgb(0xe5e7eb))
                .bg(gpui::rgb(0xf9f9fb))
                .into_any_element()
        } else {
            Self::setting_card(
                "本地词库（ECDICT）",
                "管理本地英语词典数据库与 AI 讲解缓存。",
                body,
            )
            .into_any_element()
        }
    }

    fn preference_row(
        title: &'static str,
        description: &'static str,
        control: impl IntoElement,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .px_4()
            .py_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_sm()
                    .text_color(gpui::rgb(0x334155))
                    .child(div().font_medium().child(title))
                    .when(!description.is_empty(), |row| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(gpui::rgb(0x737780))
                                .child(description),
                        )
                    }),
            )
            .child(div().ml_auto().flex_shrink_0().child(control))
    }

    fn preference_segments(
        id: &'static str,
        options: &[&'static str],
        state: &gpui::Entity<ChoiceState>,
        motion_level: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let selected = state.read(cx).selected_value().copied();
        let selected_index =
            selected.and_then(|value| options.iter().position(|option| *option == value));
        div()
            .flex()
            .gap_0p5()
            .p_0p5()
            .rounded_lg()
            .border_1()
            .border_color(gpui::rgb(0xdcdde3))
            .bg(gpui::rgb(0xf0f0f5))
            .children(options.iter().copied().enumerate().map(|(index, option)| {
                let active = selected == Some(option);
                let state = state.clone();
                let button = feedback_button((id, index))
                    .ghost()
                    .small()
                    .px_3()
                    .rounded_md()
                    .label(option)
                    .toggled(active)
                    .text_color(gpui::rgb(if active { 0x1e293b } else { 0x666b75 }))
                    .when(active, |button| button.bg(gpui::rgb(0xffffff)).shadow_xs())
                    .on_click(cx.listener(move |_, _, window, cx| {
                        state.update(cx, |state, cx| {
                            state.set_selected_value(&option, window, cx);
                            cx.emit(gpui_component::select::SelectEvent::<
                                SearchableVec<&'static str>,
                            >::Confirm(Some(option)));
                        });
                        cx.notify();
                    }));
                if active && motion_level != 0 {
                    button
                        .with_animation(
                            format!("{id}-selection-{index}-{}", selected_index.unwrap_or(index)),
                            Animation::new(std::time::Duration::from_millis(150))
                                .with_easing(|progress| 1. - (1. - progress).powi(3)),
                            |button, progress| button.opacity(0.76 + 0.24 * progress),
                        )
                        .into_any_element()
                } else {
                    button.into_any_element()
                }
            }))
    }

    fn render_appearance_preferences(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let appearance = self.appearance_preferences(cx);
        let motion_level = appearance.motion_level;
        let motion_segments = div()
            .flex()
            .gap_0p5()
            .p_0p5()
            .rounded_lg()
            .border_1()
            .border_color(gpui::rgb(0xdcdde3))
            .bg(gpui::rgb(0xf0f0f5))
            .children(
                MOTION_OPTIONS
                    .iter()
                    .enumerate()
                    .map(|(index, &(_, label))| {
                        let active = index == motion_level;
                        feedback_button(("appearance-motion", index))
                            .ghost()
                            .small()
                            .min_w(px(44.))
                            .rounded_md()
                            .label(label)
                            .toggled(active)
                            .text_color(gpui::rgb(if active { 0x1e293b } else { 0x666b75 }))
                            .when(active, |button| button.bg(gpui::rgb(0xffffff)).shadow_xs())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.motion_level != index {
                                    this.motion_level = index;
                                    if !this.appearance_saving {
                                        this.appearance_status.clear();
                                    }
                                    cx.notify();
                                }
                            }))
                    }),
            );

        let preview_color = gpui::rgb(0x007aff);
        let preview_label = "译文预览";
        let preview = feedback_button("appearance-reveal-preview")
            .outline()
            .w(px(96.))
            .rounded_md()
            .bg(gpui::rgb(0xf9f9fb))
            .border_color(gpui::rgb(0xdcdde3))
            .accessibility_label("重播译文动效预览")
            .tooltip("重播译文动效预览")
            .child(div().text_color(preview_color).child(preview_label))
            .on_click(cx.listener(|this, _, _, cx| {
                this.appearance_preview_epoch = Some(
                    this.appearance_preview_epoch
                        .map_or(0, |epoch| epoch.wrapping_add(1)),
                );
                cx.notify();
            }));

        let settings_card = div()
            .flex()
            .flex_col()
            .rounded_lg()
            .border_1()
            .border_color(gpui::rgb(0xe5e7eb))
            .bg(gpui::rgb(0xffffff))
            .child(Self::preference_row("动效强度", "", motion_segments))
            .child(Self::settings_separator())
            .child(Self::preference_row(
                "字体",
                "",
                Select::new(&self.font_family)
                    .accessibility_label("字体")
                    .w(px(160.)),
            ))
            .child(Self::settings_separator())
            .child(Self::preference_row(
                "字号",
                "",
                Select::new(&self.font_size)
                    .accessibility_label("字号")
                    .w(px(160.)),
            ))
            .child(Self::settings_separator())
            .child(Self::preference_row(
                "译文动效",
                "译文到达后的段落入场效果",
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Select::new(&self.text_reveal_style)
                            .accessibility_label("译文动效")
                            .w(px(160.)),
                    )
                    .child(preview),
            ))
            .child(Self::settings_separator())
            .child(Self::preference_row(
                "加载动画",
                "等待译文期间的流式文字效果",
                Select::new(&self.loading_style)
                    .accessibility_label("加载动画")
                    .w(px(160.)),
            ));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(settings_card)
            .when_some(self.appearance_preview_epoch, |layout, epoch| {
                let (font, size) = reading_typography(appearance, cx);
                layout.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_4()
                        .rounded_lg()
                        .border_1()
                        .border_color(gpui::rgb(0xe5e7eb))
                        .bg(gpui::rgb(0xffffff))
                        .child(div().text_sm().font_medium().child("示例译文"))
                        .child(div().font(font).text_size(size).child(render_ai_output(
                            "雨停后，街灯照亮了湿漉漉的石板路。\n她合上书，沿着河岸慢慢走回家。",
                            None,
                            false,
                            "appearance-preview",
                            epoch,
                            appearance,
                        ))),
                )
            })
    }

    fn render_general_preferences(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        const PREVIEW_TEXT: &str = "Hello! This is a pronunciation preview.";
        let preview_active = self.speech_active(PREVIEW_TEXT, SpeechSource::Preview);
        let preview = feedback_button("test-tts")
            .ghost()
            .rounded_md()
            .bg(gpui::rgb(0xeaf2ff))
            .text_color(gpui::rgb(0x2563eb))
            .icon(Icon::new(gpui_kit_assets::IconName::Volume2))
            .label(if preview_active { "停止" } else { "试听" })
            .disabled(self.settings_saving)
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_speech(PREVIEW_TEXT.into(), SpeechSource::Preview, cx);
            }));
        let clear_key = feedback_button("clear-tts-key")
            .ghost()
            .xsmall()
            .text_color(gpui::rgb(0x64748b))
            .label("清除")
            .accessibility_label("清除 TTS API Key")
            .on_click(cx.listener(|this, _, window, cx| {
                this.tts_api_key.update(cx, |state, cx| {
                    state.set_value("", window, cx);
                    state.set_placeholder("保存设置后清除密钥", window, cx);
                });
                this.clear_pending_speech();
                this.tts_key_clear_pending = true;
                this.settings_dirty = true;
                cx.notify();
            }));
        let tts_config = div()
            .mx_4()
            .mb_3()
            .px_4()
            .flex()
            .flex_col()
            .rounded_lg()
            .bg(gpui::rgb(0xf8f9fb))
            .child(Self::setting_row(
                "API Base / Host",
                Input::new(&self.tts_base_url).w_full(),
            ))
            .child(Self::settings_separator())
            .child(Self::setting_row(
                "API Key",
                Input::new(&self.tts_api_key).w_full().suffix(clear_key),
            ))
            .child(Self::settings_separator())
            .child(Self::setting_row(
                "模型名",
                Input::new(&self.tts_model).w_full(),
            ))
            .child(Self::settings_separator())
            .child(Self::setting_row(
                "美音音色 ID",
                Input::new(&self.tts_voice_us).w_full(),
            ))
            .child(Self::settings_separator())
            .child(Self::setting_row(
                "英音音色 ID",
                Input::new(&self.tts_voice_uk).w_full(),
            ))
            .child(Self::settings_separator())
            .child(
                div()
                    .py_3()
                    .text_xs()
                    .text_color(gpui::rgb(0x737780))
                    .child("密钥保存在 Windows 凭据管理器中，config.json 不保存密钥明文。"),
            );

        div()
            .flex()
            .flex_col()
            .rounded_xl()
            .border_1()
            .border_color(gpui::rgb(0xe7e8eb))
            .bg(gpui::rgb(0xffffff))
            .child(Self::preference_row(
                "显示划词工具条",
                "选择文本后显示快捷翻译按钮",
                Switch::new("selection-toolbar")
                    .accessibility_label("显示划词工具条")
                    .color(gpui::rgb(0x22c55e))
                    .checked(self.selection_toolbar)
                    .on_change(cx.listener(|this, value, _, cx| {
                        this.selection_toolbar = *value;
                        this.settings_dirty = true;
                        cx.notify();
                    })),
            ))
            .child(Self::settings_separator())
            .child(Self::preference_row(
                "朗读引擎",
                "",
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Select::new(&self.reading_engine).w(px(160.)))
                    .child(preview),
            ))
            .when(!preview_active && !self.speech_message.is_empty(), |card| {
                card.child(
                    div()
                        .px_4()
                        .pb_2()
                        .text_xs()
                        .text_color(gpui::rgb(0xb91c1c))
                        .child(self.speech_message.clone()),
                )
            })
            .child(tts_config)
            .child(Self::settings_separator())
            .child(Self::preference_row(
                "发音速度",
                "全局朗读速度",
                Self::preference_segments(
                    "tts-rate",
                    &["0.5x", "1.0x", "1.5x"],
                    &self.tts_rate,
                    self.motion_level,
                    cx,
                ),
            ))
            .child(Self::settings_separator())
            .child(Self::preference_row(
                "默认发音",
                "英音优先使用英音 ID，留空回退美音",
                Self::preference_segments(
                    "tts-accent",
                    &["英音", "美音"],
                    &self.tts_accent,
                    self.motion_level,
                    cx,
                ),
            ))
            .child(Self::settings_separator())
            .child(Self::preference_row(
                "自动发音",
                "按回车或点击查询后朗读结果，英文优先",
                Switch::new("auto-pronounce")
                    .accessibility_label("自动发音")
                    .color(gpui::rgb(0x22c55e))
                    .checked(self.tts_auto_pronounce)
                    .on_change(cx.listener(|this, value, _, cx| {
                        this.tts_auto_pronounce = *value;
                        this.clear_pending_speech();
                        this.settings_dirty = true;
                        cx.notify();
                    })),
            ))
            .child(Self::settings_separator())
            .child(Self::preference_row(
                "鼠标悬停发音",
                "悬停朗读图标 200ms 后播放一次",
                Switch::new("hover-pronounce")
                    .accessibility_label("鼠标悬停发音")
                    .color(gpui::rgb(0x22c55e))
                    .checked(self.hover_pronounce)
                    .on_change(cx.listener(|this, value, _, cx| {
                        this.hover_pronounce = *value;
                        this.clear_pending_speech();
                        this.settings_dirty = true;
                        cx.notify();
                    })),
            ))
            .child(Self::settings_separator())
            .child(Self::preference_row(
                "默认目标语言",
                "",
                Select::new(&self.target_language).w(px(160.)),
            ))
            .child(Self::settings_separator())
            .child(Self::preference_row(
                "AI 词典讲解",
                "本地词条命中后的讲解方式",
                Self::preference_segments(
                    "dictionary-ai-mode",
                    &["自动讲解", "手动触发"],
                    &self.dictionary_ai_mode,
                    self.motion_level,
                    cx,
                ),
            ))
    }

    fn render_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected_mode = self.api_mode_id(cx).to_string();
        if selected_mode != self.active_api_mode {
            self.apply_api_mode(&selected_mode, window, cx);
        }
        if let Some(selected_model) = self.model_suggestions.read(cx).selected_value().cloned()
            && selected_model != MODEL_SUGGESTIONS[0]
            && selected_model != MODEL_SUGGESTIONS[6]
            && selected_model != self.applied_model_suggestion
        {
            self.model
                .update(cx, |state, cx| state.set_value(&selected_model, window, cx));
            self.applied_model_suggestion = selected_model.to_string();
            self.settings_dirty = true;
        }
        let page = self.page;
        let motion_level = self.appearance_preferences(cx).motion_level;
        let content: gpui::AnyElement = match page {
            1 => {
                let host = self.host.read(cx).value().to_string();
                let path = self.path.read(cx).value().to_string();
                let preview = format!(
                    "{}{}",
                    host.trim().trim_end_matches('/'),
                    if path.trim().starts_with('/') {
                        path.trim().to_string()
                    } else {
                        format!("/{}", path.trim())
                    }
                );
                let key_control = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div().flex_1().min_w(px(0.)).child(
                                    Input::new(&self.service)
                                        .w_full()
                                        .mask_toggle()
                                        .disabled(self.settings_saving),
                                ),
                            )
                            .when(
                                self.key_configured || !self.service.read(cx).value().is_empty(),
                                |this| {
                                    this.child(
                                        feedback_button("clear-api-key")
                                            .label("清除")
                                            .disabled(self.settings_saving)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.service.update(cx, |state, cx| {
                                                    state.set_value("", window, cx);
                                                    state.set_masked(true, window, cx);
                                                });
                                                this.model_fetch_input_revision =
                                                    this.model_fetch_input_revision.wrapping_add(1);
                                                this.key_clear_pending = this.key_configured;
                                                this.settings_dirty = true;
                                                this.settings_status = if this.key_clear_pending {
                                                    "点击「保存设置」确认删除本机已保存的 API 密钥"
                                                } else {
                                                    "已清空密钥输入"
                                                }
                                                .into();
                                                cx.notify();
                                            })),
                                    )
                                },
                            ),
                    )
                    .child(div().text_xs().text_color(gpui::rgb(0x94a3b8)).child(
                        if self.key_clear_pending {
                            "待删除已保存的 API 密钥"
                        } else if self.key_configured {
                            "已安全保存，留空保持不变"
                        } else {
                            "尚未检测到已保存密钥，请填写密钥"
                        },
                    ));
                let model_control = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(Select::new(&self.model_suggestions).w_full().min_w(px(0.)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div().flex_1().min_w(px(0.)).child(Input::new(&self.model).w_full()),
                            )
                            .child(
                                feedback_button("fetch-models")
                                    .flex_shrink_0()
                                    .icon(Icon::new(gpui_kit_assets::IconName::RefreshCw))
                                    .label(if self.model_fetching {
                                        "获取中…"
                                    } else {
                                        "获取"
                                    })
                                    .loading(self.model_fetching)
                                    .disabled(self.model_fetching || self.settings_saving)
                                    .text_color(gpui::rgb(0x3478e5))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.fetch_models(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(gpui::rgb(0x94a3b8))
                            .child("手动输入模型名称，或从上方列表选择"),
                    );
                let reasoning_control = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .py_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(gpui::rgb(0x334155))
                                    .child("思考模式（深度推理）"),
                            )
                            .child(div().text_xs().text_color(gpui::rgb(0x64748b)).child(
                                "关闭可加快翻译与查词响应并节省 Token；仅对支持该参数的模型生效。",
                            )),
                    )
                    .child(
                        Switch::new("reasoning-enabled")
                            .checked(self.reasoning_enabled)
                            .on_change(cx.listener(|this, value, _, cx| {
                                this.reasoning_enabled = *value;
                                this.settings_dirty = true;
                                cx.notify();
                            })),
                    );
                Self::setting_card(
                    "接口配置",
                    "API 密钥保存在 Windows 凭据管理器中。",
                    div().flex().flex_col()
                        .child(Self::setting_row("API 模式", div().flex().flex_col().gap_1()
                            .child(Select::new(&self.api_mode).w_full())
                            .child(div().text_xs().text_color(gpui::rgb(0x64748b)).child(
                                "切换模式会填入对应默认值并清空待保存的密钥。保存前请核对地址。",
                            ))))
                        .child(Self::settings_separator())
                        .child(Self::setting_row("API 密钥", key_control))
                        .child(Self::settings_separator())
                        .child(Self::setting_row("API 主机", Input::new(&self.host).w_full()))
                        .child(Self::settings_separator())
                        .child(Self::setting_row("API 路径", div().flex().flex_col().gap_1()
                            .child(Input::new(&self.path).w_full())
                            .child(div().min_w(px(0.)).whitespace_normal().text_xs()
                                .text_color(gpui::rgb(0x94a3b8)).child(format!("预览：{preview}")))))
                        .child(Self::settings_separator())
                        .child(Self::setting_row("模型名称", model_control))
                        .child(Self::settings_separator())
                        .child(reasoning_control)
                        .into_any_element()
                ).into_any_element()
            }
            2 => Self::setting_card(
                "",
                "",
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .font_semibold()
                                    .text_color(gpui::rgb(0x1e293b))
                                    .child("System Prompt（系统提示词）"),
                            )
                            .child(
                                feedback_button("reset-system-prompt")
                                    .ghost()
                                    .icon(Icon::new(gpui_kit_assets::IconName::RefreshCw))
                                    .label("恢复默认")
                                    .text_color(gpui::rgb(0x2563eb))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.reset_system_prompt(window, cx);
                                    })),
                            ),
                    )
                    .child(Textarea::new(&self.prompt).h(px(360.)).p_3().pb(px(20.)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(gpui::rgb(0x94a3b8))
                            .child("支持使用 {target_lang} 占位符代表目标语言"),
                    )
                    .into_any_element(),
            )
            .into_any_element(),
            3 => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(self.render_general_preferences(cx))
                .child(self.render_dictionary_settings(cx, true))
                .into_any_element(),
            4 => self.render_appearance_preferences(cx).into_any_element(),
            _ => self.render_cache_settings(motion_level, cx),
        };
        let footer_status = if page == 4 {
            if self.appearance_saving || self.appearance_status.starts_with("保存失败") {
                self.appearance_status.clone()
            } else if self.appearance_preferences(cx) != self.saved_appearance {
                "有未保存修改".to_string()
            } else if self.appearance_status.is_empty() {
                "设置仅保存在本机".to_string()
            } else {
                self.appearance_status.clone()
            }
        } else if page == 1 && !self.settings_status.is_empty() {
            self.settings_status.clone()
        } else if page == 2 && self.prompt_dirty {
            "提示词有未保存修改".to_string()
        } else if page == 2 && !self.settings_status.is_empty() {
            self.settings_status.clone()
        } else if self.status.is_empty() {
            if self.settings_dirty {
                "有未保存修改（当前仅编辑预览）".to_string()
            } else {
                "设置仅保存在本机".to_string()
            }
        } else {
            self.status.clone()
        };
        let footer_status_element = appearance_motion::subtle_reveal(
            div()
                .text_sm()
                .text_color(gpui::rgb(0x64748b))
                .child(footer_status.clone())
                .into_any_element(),
            gpui::ElementId::from(format!("settings-hint-{page}-{footer_status}")),
            motion_level,
        );
        div()
            .flex()
            .flex_col()
            .h_full()
            .min_h(px(0.))
            .on_any_mouse_down(|_, window, cx| {
                if !window.default_prevented() {
                    window.blur(cx);
                }
            })
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_3()
                    .pb_4()
                    .when(self.collapsed, |this| {
                        this.child(self.sidebar_button("expand-sidebar-settings", true, cx))
                    })
                    .child(
                        div()
                            .size(px(36.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_lg()
                            .bg(gpui::rgb(0xeaf2ff))
                            .text_color(gpui::rgb(0x3478e5))
                            .child(match page {
                                1 => Icon::new(gpui_kit_assets::IconName::Languages),
                                2 => Icon::new(gpui_kit_assets::IconName::MessageCircle),
                                4 => crate::sidebar::appearance_icon(19.),
                                5 => Icon::new(gpui_kit_assets::IconName::Database),
                                _ => Icon::new(gpui_kit_assets::IconName::Settings2),
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_xl()
                                    .font_semibold()
                                    .text_color(gpui::rgb(0x0f172a))
                                    .child(PAGES[page]),
                            )
                            .child(
                                div()
                                    .pt_1()
                                    .text_sm()
                                    .text_color(gpui::rgb(0x64748b))
                                    .child(match page {
                                        1 => "选择翻译接口并配置连接信息",
                                        2 => "自定义翻译与词典回复方式",
                                        3 => "调整划词翻译的常规行为",
                                        4 => "选择界面动效及译文出现方式",
                                        _ => "管理本机 AI 缓存与批量词条讲解",
                                    }),
                            ),
                    ),
            )
            .child(main_scroll::vertical(
                format!("settings-scroll-{page}"),
                div().flex_none().w_full().min_w(px(0.)).child(content),
                window,
                cx,
            ))
            .when(page != 5, |this| {
                this.child(
                    div()
                        .mt_3()
                        .pt_3()
                        .border_t_1()
                        .border_color(gpui::rgb(0xe2e8f0))
                        .flex()
                        .flex_shrink_0()
                        .gap_3()
                        .items_center()
                        .justify_between()
                        .child(div().flex_1().min_w(px(0.)).child(footer_status_element))
                        .child(
                            feedback_button("save")
                                .flex_shrink_0()
                                .label(
                                    if (page == 1 && self.settings_saving)
                                        || (page == 2 && self.prompt_saving)
                                        || (page == 4 && self.appearance_saving)
                                    {
                                        "保存中…"
                                    } else {
                                        "保存设置"
                                    },
                                )
                                .disabled(
                                    (page == 1 && (self.settings_saving || self.model_fetching))
                                        || (page == 2 && self.prompt_saving)
                                        || (page == 4 && self.appearance_saving),
                                )
                                .rounded_lg()
                                .bg(gpui::rgb(0x3478e5))
                                .text_color(gpui::rgb(0xffffff))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if this.page == 1 {
                                        this.save_api_settings(window, cx);
                                    } else if this.page == 2 {
                                        this.save_system_prompt(cx);
                                    } else if this.page == 3 {
                                        this.save_general_preferences(window, cx);
                                    } else if this.page == 4 {
                                        this.save_appearance_preferences(cx);
                                    } else {
                                        this.status = "设置仅保存在本机".into();
                                        cx.notify();
                                    }
                                })),
                        ),
                )
            })
    }

    fn dictionary_card_result(&self) -> Option<Result<Option<DictionaryCardEntry>, String>> {
        if !self.result || !self.word_effects_allowed() {
            return None;
        }
        if has_chinese_characters(&self.result_query) {
            return Some(Ok(self.chinese_headword.clone().map(|entry| {
                DictionaryCardEntry::from_chinese_lookup(entry, self.result_query.clone())
            })));
        }
        Some(match &self.dictionary {
            Some(database) => database
                .lookup(&self.result_query)
                .map(|entry| entry.map(DictionaryCardEntry::from)),
            None => Err(self
                .dictionary_error
                .clone()
                .unwrap_or_else(|| "本地词库不可用".to_string())),
        })
    }

    fn mini_dictionary_entry(&self, _: &Context<Self>) -> Option<DictionaryCardEntry> {
        let local = self.dictionary_card_result()?.ok().flatten();
        if local.is_some() || self.ai_status != "已完成" {
            return local;
        }
        if has_chinese_characters(&self.result_query) {
            return cached_chinese_basic_headword(&self.ai_text).map(|entry| {
                DictionaryCardEntry::from_chinese_lookup(entry, self.result_query.clone())
            });
        }
        let definitions = explanation_pos_definitions(&self.ai_text)
            .into_iter()
            .map(|(pos, meaning)| (pos.to_owned(), meaning))
            .collect::<Vec<_>>();
        let short_definition = cached_dictionary_core(&self.ai_text)
            .filter(|meaning| has_chinese_characters(meaning));
        if definitions.is_empty() && short_definition.is_none() {
            return None;
        }
        Some(DictionaryCardEntry {
            word: self.result_query.clone(),
            phonetic: String::new(),
            us_phonetic: String::new(),
            pos: String::new(),
            translation: String::new(),
            exchange: String::new(),
            source_chinese: None,
            short_definition,
            definitions: Some(definitions),
            word_forms: None,
        })
    }

    fn render_dictionary(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let card = self.render_dictionary_composer(window, cx);
        let sentence_mode = self.sentence_mode();
        let word_mode = self.word_effects_allowed();
        let result_query = self.result_query.clone();
        let result_has_chinese = has_chinese_characters(&result_query);
        let translation_only_mode = sentence_mode && result_has_chinese;
        let show_grammar_tool = sentence_mode && !result_has_chinese;
        let show_writing_upgrade_tool = sentence_mode;
        let appearance = self.saved_appearance;
        let (reading_font, reading_size) = reading_typography(appearance, cx);
        let ai_pending = matches!(self.ai_status.as_str(), "请求中" | "流式输出中");
        let has_ai_text = !self.ai_text.trim().is_empty();
        let explanation_copied = self.explanation_copy_feedback.is_some();
        let can_copy_sentence = has_ai_text && self.ai_status == "已完成";
        let show_loading = ai_pending && !has_ai_text;
        let sentence_body = sentence_card_body(self.result_kind, ai_pending, has_ai_text);
        let loading = || {
            appearance_motion::loading(
                appearance.loading_style,
                appearance.motion_level,
                gpui::ElementId::from(format!(
                    "translation-loading-{}-{}-{}",
                    self.ai_generation, appearance.loading_style, appearance.motion_level,
                )),
            )
        };
        let speech_button = |id: &'static str, active: bool| {
            feedback_button(id)
                .ghost()
                .icon(
                    Icon::new(gpui_kit_assets::IconName::Volume2).text_color(gpui::rgb(
                        if active { 0x007aff } else { 0x94a3b8 },
                    )),
                )
                .when(active, |button| button.bg(gpui::rgba(0x007aff14)))
        };
        let animate_speech_button = |button: Button, id: &'static str, active: bool| {
            speech_wave::render(
                button,
                id,
                active && self.speech_playing(),
                self.speech_motion_level(),
            )
        };
        let (greeting, hero_tip) = if self.hero_easter_egg {
            (
                "别点啦，单词都要被你晃晕了 😵",
                "再点一次卡片，它们就乖乖排好队。",
            )
        } else {
            hero_copy(local_hour(), self.hero_copy_index)
        };
        let hero_title = div()
            .relative()
            .mt(px(1.))
            .text_size(px(26.))
            .line_height(gpui::relative(1.35))
            .font_semibold()
            .text_color(gpui::rgb(0x1f2937))
            .cursor_pointer()
            .child(greeting)
            .id("welcome-hero-title")
            .on_click(cx.listener(|this, _, _, cx| {
                this.hero_copy_index = this.hero_copy_index.wrapping_add(1) % 5;
                cx.notify();
            }));
        let hero_title = if appearance.motion_level == 0 {
            hero_title.into_any_element()
        } else {
            hero_title
                .with_animation(
                    format!(
                        "welcome-hero-copy-{}-{}",
                        self.hero_easter_egg, self.hero_copy_index
                    ),
                    Animation::new(std::time::Duration::from_millis(260))
                        .with_easing(|progress| 1. - (1. - progress).powi(3)),
                    |title, progress| {
                        title
                            .opacity(0.68 + progress * 0.32)
                            .top(px((1. - progress) * 4.))
                    },
                )
                .into_any_element()
        };
        let left_is_translation = self.hero_swapped;
        let right_is_translation = !self.hero_swapped;
        let hero_cards = div()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(7.))
            .mb(px(2.))
            .cursor_pointer()
            .child(hero_card_slot(
                welcome_card(
                    if left_is_translation { "译" } else { "A" },
                    left_is_translation,
                    appearance.motion_level,
                    self.hero_hovered,
                    self.hero_swap_generation,
                ),
                -1.,
                self.hero_hovered,
                self.hero_swap_generation,
                appearance.motion_level,
            ))
            .child({
                let arrow = Icon::new(gpui_kit_assets::IconName::ArrowLeftRight)
                    .size(px(22.))
                    .text_color(if self.hero_hovered {
                        gpui::rgb(0x3b82f6)
                    } else {
                        gpui::rgb(0x94a3b8)
                    });
                if appearance.motion_level == 0 {
                    arrow.into_any_element()
                } else {
                    let hover_turn = if self.hero_hovered { 0.12 } else { 0. };
                    arrow
                        .with_animation(
                            format!(
                                "welcome-hero-arrow-{}-{}",
                                self.hero_hovered, self.hero_swap_generation
                            ),
                            Animation::new(std::time::Duration::from_millis(300))
                                .with_easing(|progress| 1. - (1. - progress).powi(3)),
                            move |arrow, progress| {
                                arrow.rotate(gpui::Radians(hover_turn * progress))
                            },
                        )
                        .into_any_element()
                }
            })
            .child(hero_card_slot(
                welcome_card(
                    if right_is_translation { "译" } else { "A" },
                    right_is_translation,
                    appearance.motion_level,
                    self.hero_hovered,
                    self.hero_swap_generation,
                ),
                1.,
                self.hero_hovered,
                self.hero_swap_generation,
                appearance.motion_level,
            ))
            .id("welcome-hero-cards")
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if this.hero_hovered != *hovered {
                    this.hero_hovered = *hovered;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                this.hero_swapped = !this.hero_swapped;
                this.hero_swap_generation = this.hero_swap_generation.wrapping_add(1);
                if this.hero_easter_egg {
                    this.hero_easter_egg = false;
                    this.hero_click_count = 0;
                } else {
                    this.hero_click_count += 1;
                    if this.hero_click_count == 5 {
                        this.hero_easter_egg = true;
                        this.hero_click_count = 0;
                    }
                }
                cx.notify();
            }));
        let hero = div()
            .relative()
            .flex()
            .w_full()
            .max_w(px(520.))
            .flex_col()
            .items_center()
            .gap(px(8.))
            .child(
                gpui::svg()
                    .data(HERO_GLOW_SVG)
                    .absolute()
                    .inset_0()
                    .size_full()
                    .opacity(0.82),
            )
            .child(hero_floating_symbol(
                "A",
                30.,
                18.,
                0.2,
                appearance.motion_level,
                "latin",
            ))
            .child(hero_floating_symbol(
                "?",
                84.,
                105.,
                1.6,
                appearance.motion_level,
                "question",
            ))
            .child(hero_floating_symbol(
                "✦",
                145.,
                12.,
                2.7,
                appearance.motion_level,
                "spark",
            ))
            .child(hero_floating_symbol(
                "译",
                395.,
                23.,
                3.9,
                appearance.motion_level,
                "han",
            ))
            .child(hero_floating_symbol(
                "·",
                430.,
                96.,
                5.1,
                appearance.motion_level,
                "dot",
            ))
            .child(hero_floating_symbol(
                "?",
                350.,
                112.,
                4.4,
                appearance.motion_level,
                "question-right",
            ))
            .child(hero_cards)
            .child(hero_title)
            .child(
                div()
                    .text_sm()
                    .line_height(gpui::relative(1.55))
                    .text_color(gpui::rgb(0x64748b))
                    .child(hero_tip),
            );
        let guide = div()
            .flex()
            .w_full()
            .max_w(px(672.))
            .flex_col()
            .items_center()
            .gap(px(8.))
            .text_center()
            .child(hero)
            .child(
                div()
                    .flex()
                    .max_w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .flex_wrap()
                    .justify_center()
                    .mt(px(5.))
                    .child(
                        div()
                            .text_sm()
                            .text_color(gpui::rgb(0x64748b))
                            .child("试试查"),
                    )
                    .children(self.recommendations.iter().map(|word| {
                        let entity = cx.entity().downgrade();
                        let word = word.clone();
                        feedback_button(format!("recommended-{word}"))
                            .outline()
                            .accessibility_label(word.as_str())
                            .child(div().text_size(px(15.)).child(word.clone()))
                            .h(px(28.))
                            .px(px(9.))
                            .border_color(gpui::rgba(0xcbd5e1e6))
                            .bg(gpui::rgba(0xffffffed))
                            .text_color(gpui::rgb(0x475569))
                            .rounded_full()
                            .hover(|style| style.bg(gpui::rgb(0xeaf2ff)))
                            .active(|style| style.bg(gpui::rgb(0xdbeafe)).opacity(0.88))
                            .on_click(move |_, window, app| {
                                let _ = entity.update(app, |this, cx| {
                                    this.update_query(&word, window, cx);
                                    this.submit(cx);
                                });
                            })
                    }))
                    .child(
                        feedback_button("refresh-recommendations")
                            .ghost()
                            .size(px(28.))
                            .px_0()
                            .child(rotating_icon(
                                Icon::new(gpui_kit_assets::IconName::RefreshCw)
                                    .size(px(16.))
                                    .text_color(gpui::rgb(0x475569)),
                                format!(
                                    "recommendations-refresh-{}",
                                    self.recommendations_refresh_generation
                                ),
                                appearance.motion_level,
                                self.recommendations_refreshing,
                            ))
                            .hover(|style| style.bg(gpui::rgb(0xeaf2ff)))
                            .active(|style| style.bg(gpui::rgb(0xdbeafe)).opacity(0.88))
                            .tooltip("刷新推荐词")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_recommendations_with_feedback(cx);
                            })),
                    ),
            );

        let dictionary_result = self.dictionary_card_result();
        let sentence_tool_label = |kind: SentenceToolKind| {
            let Some(panel) = self
                .sentence_tool_panel
                .as_ref()
                .filter(|panel| panel.kind == kind)
            else {
                return kind.title();
            };
            let failed = matches!(&panel.state, SentenceToolState::Error(_));
            match (kind, failed) {
                (SentenceToolKind::Grammar, true) => "重试语法拆解",
                (SentenceToolKind::Grammar, false) => "收起语法拆解",
                (SentenceToolKind::Upgrade, true) => "重试写作升级",
                (SentenceToolKind::Upgrade, false) => "收起写作升级",
            }
        };
        let translation_tabs = || {
            let entity = cx.entity().downgrade();
            div()
                .id("translation-style-tabs")
                .relative()
                .flex()
                .gap(px(22.))
                .h(px(43.))
                .role(gpui::accesskit::Role::TabList)
                .aria_label("译文风格")
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .w_full()
                        .h(px(1.))
                        .bg(gpui::rgba(0x00000011)),
                )
                .children(
                    ["通用", "口语化", "专业的", "友好的"]
                        .into_iter()
                        .enumerate()
                        .map(|(index, label)| {
                            let active = self.style == index;
                            let entity = entity.clone();
                            div()
                                .relative()
                                .child(
                                    feedback_button(format!("translation-style-{index}"))
                                        .ghost()
                                        .role(gpui::accesskit::Role::Tab)
                                        .aria_selected(active)
                                        .accessibility_label(label)
                                        .h_full()
                                        .px(px(2.))
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(gpui::rgb(if active {
                                                    0x2474d2
                                                } else {
                                                    0x737782
                                                }))
                                                .when(active, |this| this.font_semibold())
                                                .child(label),
                                        )
                                        .on_click(move |_, _, app| {
                                            let _ = entity.update(app, |this, cx| {
                                                this.style = index;
                                                this.status = format!("已切换到{label}风格");
                                                this.submit_explanation(false, false, cx);
                                            });
                                        }),
                                )
                                .when(active, |this| {
                                    this.child(
                                        div()
                                            .absolute()
                                            .bottom_0()
                                            .w_full()
                                            .h(px(2.))
                                            .rounded_t(px(2.))
                                            .bg(gpui::rgb(0x3787ed)),
                                    )
                                })
                        }),
                )
        };
        let result_text = |id: &'static str, text: String| {
            dictionary_result_text((id, self.ai_generation), text, &self.dictionary_result_focus)
        };
        let results = div()
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .min_w(px(0.))
            .gap_3()
            .when_some(sentence_body, |this, body| {
                let content = match body {
                    SentenceCardBody::Translating => loading(),
                    SentenceCardBody::Translation => {
                        let translation = result_text("sentence-translation", self.ai_text.clone())
                            .into_any_element();
                        let reveal_id = gpui::ElementId::from(format!(
                            "sentence-translation-reveal-{}-{}-{}",
                            self.ai_generation, appearance.text_reveal_style, appearance.motion_level,
                        ));
                        let translation = if appearance.text_reveal_style == 1 {
                            appearance_motion::scramble_reveal(
                                translation,
                                &self.ai_text,
                                reveal_id,
                                appearance.motion_level,
                                gpui::rgb(0x3f4854).into(),
                            )
                        } else {
                            appearance_motion::reveal(
                                translation,
                                reveal_id,
                                appearance.text_reveal_style,
                                appearance.motion_level,
                                false,
                            )
                        };
                        div()
                            .id("sentence-result-focus")
                            .track_focus(&self.dictionary_result_focus)
                            .w_full()
                            .min_w(px(0.))
                            .cursor_text()
                            .text_color(gpui::rgb(0x1d1d1f))
                            .child(translation)
                            .contain_text_selection("sentence-translation-result")
                            .into_any_element()
                    }
                    SentenceCardBody::Status => div()
                        .text_color(gpui::rgb(0x64748b))
                        .child(if self.ai_status.is_empty() {
                            "等待译文…".to_string()
                        } else {
                            self.ai_status.clone()
                        })
                        .into_any_element(),
                };
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_shrink_0()
                        .px(px(15.))
                        .pb(px(14.))
                        .rounded_2xl()
                        .border_1()
                        .border_color(gpui::rgba(0xcbd5e1b3))
                        .bg(gpui::rgb(0xffffff))
                        .shadow(vec![gpui::BoxShadow {
                            color: gpui::rgb(0x0f172a).opacity(0.045).into(),
                            offset: gpui::point(px(0.), px(5.)),
                            blur_radius: px(22.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                        .when(sentence_mode && !translation_only_mode, |card| card.child(translation_tabs()))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .pt(px(15.))
                                .px(px(2.))
                                .pb(px(2.))
                                .font(reading_font.clone())
                                .text_size(reading_size)
                                .line_height(reading_size * 1.7)
                                .child(content),
                        )
                        .when(sentence_mode || body == SentenceCardBody::Translating, |card| {
                            card.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(7.))
                                    .mt(px(12.))
                                    .pt(px(10.))
                                    .border_t_1()
                                    .border_color(gpui::rgba(0x0000000f))
                                    .when(show_grammar_tool, |row| {
                                        row.child(
                                            sentence_tool_view::action_button(
                                                "sentence-grammar-analysis",
                                                sentence_tool_label(SentenceToolKind::Grammar),
                                                cx,
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_sentence_tool(SentenceToolKind::Grammar, cx);
                                            })),
                                        )
                                    })
                                    .child(
                                        sentence_tool_view::action_button(
                                            "sentence-writing-upgrade",
                                            sentence_tool_label(SentenceToolKind::Upgrade),
                                            cx,
                                        )
                                        .disabled(!sentence_mode)
                                        .when(!sentence_mode, |button| {
                                            button.text_color(gpui::rgb(0x007aff))
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_sentence_tool(SentenceToolKind::Upgrade, cx);
                                        })),
                                    )
                                    .when(can_copy_sentence, |row| {
                                        row.child(
                                            sentence_tool_view::action_button(
                                                "copy-sentence-translation",
                                                if self.sentence_copy_feedback.is_some() { "已复制" } else { "复制" },
                                                cx,
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.copy_sentence_translation(cx);
                                            })),
                                        )
                                    }),
                            )
                        }),
                )
            })
            .when(word_mode && (!result_has_chinese || self.chinese_headword.is_some()), |this| this.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .rounded_2xl()
                    .border_1()
                    .border_color(gpui::rgb(0xe2e8f0))
                    .bg(gpui::rgb(0xffffff))
                    .p_3()
                .when_some(
                    dictionary_result
                        .as_ref()
                        .and_then(|result| result.as_ref().ok())
                        .and_then(|entry| entry.as_ref()),
                    |this, entry| {
                        let single_word = entry.word.split_whitespace().count() == 1;
                        let definitions = entry.definitions(&self.ai_text);
                        let word_forms = entry.word_forms();
                        let has_definitions = !definitions.is_empty();
                        let compact = single_word && !has_definitions && word_forms.is_empty();
                        let phonetic = entry.phonetic.trim().trim_matches('/');
                        let has_phonetic = if single_word {
                            !matches!(phonetic, "" | "—" | "-")
                        } else {
                            !entry.phonetic.trim().is_empty()
                        };
                        let spoken_word = entry.word.clone();
                        let hover_word = spoken_word.clone();
                        let speech_active = self.speech_active(&spoken_word, SpeechSource::Dictionary);
                        this.when(compact, |this| this.py(px(8.)).px(px(15.)))
                        .when(single_word && !compact, |this| this.py(px(13.)).px(px(15.)))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_x(px(14.))
                                .gap_y(px(6.))
                                .when(single_word, |row| row.w_full().min_w(px(0.)))
                                .child(
                                    div()
                                        .font(reading_font.clone())
                                        .text_size(reading_size + px(4.))
                                        .font_bold()
                                        .text_color(gpui::rgb(0x0f172a))
                                        .when(compact, |word| {
                                            word.min_w(px(0.))
                                                .truncate()
                                                .line_height((reading_size + px(4.)) * 1.24)
                                        })
                                        .child(result_text("dictionary-headword", entry.word.clone())),
                                )
                                .child(animate_speech_button(
                                    speech_button("read-word", speech_active)
                                        .when(single_word, |button| button.with_size(px(27.)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.toggle_speech(spoken_word.clone(), SpeechSource::Dictionary, cx);
                                        }))
                                        .on_hover(cx.listener(move |this, hovered, _, cx| {
                                            this.hover_speech = None;
                                            if *hovered && this.saved_reading.tts_hover_pronounce && this.speech.is_none() {
                                                let text = hover_word.clone();
                                                let generation = this.ai_generation;
                                                let timer = cx.background_executor().timer(std::time::Duration::from_millis(200));
                                                this.hover_speech = Some(cx.spawn(async move |entity, cx| {
                                                    timer.await;
                                                    let _ = entity.update(cx, |this, cx| {
                                                        if this.page == 0 && this.word_effects_allowed() && this.ai_generation == generation && this.speech.is_none() {
                                                            this.play_speech(text, SpeechSource::Dictionary, cx);
                                                        }
                                                    });
                                                }));
                                            }
                                        })),
                                    "read-word",
                                    speech_active,
                                ))
                                .when_some(entry.source_chinese.clone(), |row, source| {
                                    row.child(
                                        div()
                                            .font(reading_font.clone())
                                            .text_size(reading_size)
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(gpui::rgb(0x64748b))
                                            .child(result_text("dictionary-source", format!("中文：{source}"))),
                                    )
                                })
                                .when(single_word && !has_definitions, |row| {
                                    let meaning = word_headword_meaning(&entry.pos, &entry.translation);
                                    row.child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .ml(px(14.))
                                            .mr(px(8.))
                                            .font(reading_font.clone())
                                            .text_size(reading_size)
                                            .line_height(reading_size * 1.24)
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(gpui::rgb(0x334155))
                                            .truncate()
                                            .id("word-headword-meaning")
                                            .when(!meaning.is_empty(), |brief| {
                                                let tooltip = meaning.clone();
                                                brief
                                                    .tooltip(move |window, cx| {
                                                        gpui_component::tooltip::Tooltip::new(tooltip.clone())
                                                            .build(window, cx)
                                                    })
                                                    .child(result_text("dictionary-short-meaning", meaning))
                                            }),
                                    )
                                })
                                .when(has_phonetic, |this| {
                                    this.child(
                                        div()
                                            .font(reading_font.clone())
                                            .text_size(reading_size)
                                            .text_color(gpui::rgb(0x94a3b8))
                                            .when(single_word && !has_definitions, |pronunciation| {
                                                pronunciation.flex_shrink_0()
                                                    .min_w(px(0.))
                                                    .max_w(gpui::relative(0.4))
                                                    .text_right()
                                                    .truncate()
                                                    .line_height(reading_size * 1.24)
                                                    .text_color(gpui::rgb(0x44444a))
                                            })
                                            .child(result_text("dictionary-uk-phonetic", format!("英 /{phonetic}/"))),
                                    )
                                })
                                .when(!entry.us_phonetic.trim().is_empty(), |this| {
                                    let phonetic = entry.us_phonetic.trim().trim_matches('/');
                                    this.child(
                                        div()
                                            .font(reading_font.clone())
                                            .text_size(reading_size)
                                            .text_color(gpui::rgb(0x94a3b8))
                                            .child(result_text("dictionary-us-phonetic", format!("美 /{phonetic}/"))),
                                    )
                                }),
                        )
                        .when(!single_word, |this| {
                            this.child(div().h(px(1.)).w_full().bg(gpui::rgb(0xe5e7eb)))
                        })
                        .when(has_definitions, |this| {
                            let rows = definitions.into_iter().enumerate().map(|(index, (pos, meaning))| {
                                div()
                                    .flex()
                                    .min_w(px(0.))
                                    .gap_2()
                                    .font(reading_font.clone())
                                    .text_size(reading_size)
                                    .text_color(gpui::rgb(0x334155))
                                    .when(single_word, |row| row.line_height(reading_size * 1.24))
                                    .when(!pos.trim().is_empty(), |row| {
                                        row.child(
                                            div()
                                                .w(px(48.))
                                                .flex_shrink_0()
                                                .text_color(gpui::rgb(0x94a3b8))
                                                .when(single_word, |label| label.italic())
                                                .child(dictionary_result_text(
                                                    format!("dictionary-pos-{}-{index}", self.ai_generation),
                                                    pos.clone(),
                                                    &self.dictionary_result_focus,
                                                )),
                                        )
                                    })
                                    .child(div().flex_1().min_w(px(0.)).child(dictionary_result_text(
                                        format!("dictionary-definition-{}-{index}", self.ai_generation),
                                        meaning,
                                        &self.dictionary_result_focus,
                                    )))
                            });
                            if single_word {
                                this.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .mt(px(4.))
                                        .pt(px(10.))
                                        .border_t_1()
                                        .border_color(gpui::rgb(0xe5e7eb))
                                        .children(rows),
                                )
                            } else {
                                this.children(rows)
                            }
                        })
                        .when(!single_word && !has_definitions && !entry.translation.trim().is_empty(), |this| {
                            this.child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .font(reading_font.clone())
                                    .text_size(reading_size)
                                    .text_color(gpui::rgb(0x334155))
                                    .child(result_text("dictionary-translation", entry.translation.trim().to_string())),
                            )
                        })
                        .when(!word_forms.is_empty(), |this| {
                            this.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_x_4()
                                    .gap_y_2()
                                    .when(single_word, |forms| {
                                        forms.mt(px(2.)).gap_x(px(20.)).gap_y(px(6.))
                                    })
                                    .children(word_forms.into_iter().enumerate().map(|(index, form)| {
                                        let (label, value) = form.split_once(' ').unwrap_or((&form, ""));
                                        div()
                                            .flex()
                                            .gap_1()
                                            .when(single_word, |form| form.gap(px(6.)))
                                            .font(reading_font.clone())
                                            .text_size(reading_size)
                                            .child(div().text_color(gpui::rgb(0x94a3b8)).child(dictionary_result_text(
                                                format!("dictionary-form-label-{}-{index}", self.ai_generation),
                                                label.to_string(),
                                                &self.dictionary_result_focus,
                                            )))
                                            .when(!value.is_empty(), |form| form.child(
                                                div().font_semibold().text_color(gpui::rgb(0x334155)).child(dictionary_result_text(
                                                    format!("dictionary-form-value-{}-{index}", self.ai_generation),
                                                    value.to_string(),
                                                    &self.dictionary_result_focus,
                                                )),
                                            ))
                                    })),
                            )
                        })
                    },
                )
                .when(
                    dictionary_result
                        .as_ref()
                        .is_some_and(|result| result.as_ref().ok().is_some_and(Option::is_none)),
                    |this| {
                        this.child(
                            div()
                                .text_sm()
                                .text_color(gpui::rgb(0x64748b))
                                .child(format!("未找到“{}”的本地词条。", result_query)),
                        )
                    },
                )
                .when_some(
                    dictionary_result.as_ref().and_then(|result| result.as_ref().err()),
                    |this, error| {
                        this.child(
                            div()
                                .text_sm()
                                .text_color(gpui::rgb(0x64748b))
                                .child(format!("本地词库查询失败：{error}")),
                        )
                    },
                ),
            ))
            .when_some(
                self.correction.as_ref().filter(|_| sentence_mode && has_ai_text),
                |this, correction| this.child(correction_card::render(self, correction, cx)),
            )
            .when_some(
                self.sentence_tool_panel.as_ref().filter(|panel| {
                    self.result
                        && match panel.kind {
                            SentenceToolKind::Grammar => show_grammar_tool,
                            SentenceToolKind::Upgrade => show_writing_upgrade_tool,
                        }
                }),
                |this, panel| {
                    this.child(sentence_tool_view::render(
                        panel,
                        reading_font.clone(),
                        reading_size,
                        appearance,
                        cx,
                    ))
                },
            )
            .when(word_mode, |this| this.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .rounded_xl()
                    .border_1()
                    .border_color(gpui::rgb(0xe2e8f0))
                    .bg(gpui::rgb(0xffffff))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .font_semibold()
                                            .text_color(gpui::rgb(0x1e293b))
                                            .child(result_text("dictionary-explanation-title", "AI 深度讲解".into())),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(gpui::rgb(0x64748b))
                                            .child(result_text("dictionary-explanation-subtitle", "释义、搭配与语境辨析".into())),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .min_w(px(0.))
                                    .gap_2()
                                    .when(self.ai_cache_hit, |this| {
                                        this.child(
                                            div()
                                                .flex_shrink_0()
                                                .text_xs()
                                                .text_color(gpui::rgb(0x4b8c66))
                                                .child("缓存命中"),
                                        )
                                    })
                                    .when(self.lookup_count >= 2, |this| {
                                        this.child(lookup_counts::badge(self.lookup_count))
                                    })
                                    .child(
                                        feedback_button("copy-ai-explanation")
                                            .ghost()
                                            .size(px(30.))
                                            .flex_shrink_0()
                                            .rounded(px(10.))
                                            .icon(
                                                Icon::new(if explanation_copied {
                                                    gpui_kit_assets::IconName::CopyCheck
                                                } else {
                                                    gpui_kit_assets::IconName::Copy
                                                })
                                                .text_color(gpui::rgb(0x7b8492)),
                                            )
                                            .accessibility_label("复制完整讲解")
                                            .tooltip(if explanation_copied { "已复制讲解" } else { "复制完整讲解" })
                                            .disabled(ai_pending || !has_ai_text)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.copy_explanation(cx);
                                            })),
                                    )
                                    .child(
                                        feedback_button("refresh-ai-explanation")
                                            .flex_shrink_0()
                                            .accessibility_label(if self.ai_text.is_empty() && self.ai_status.is_empty() { "AI 深度讲解" } else { "重新讲解" })
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(rotating_icon(
                                                        Icon::new(gpui_kit_assets::IconName::RefreshCw),
                                                        format!("ai-explanation-refresh-{}", self.ai_generation),
                                                        appearance.motion_level,
                                                        ai_pending,
                                                    ))
                                                    .child(if self.ai_text.is_empty() && self.ai_status.is_empty() { "AI 深度讲解" } else { "重新讲解" }),
                                            )
                                            .small()
                                            .rounded_md()
                                            .bg(gpui::rgb(0xeaf2ff))
                                            .text_color(gpui::rgb(0x2563eb))
                                            .disabled(matches!(
                                                self.ai_status.as_str(),
                                                "请求中" | "流式输出中"
                                            ))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.submit_explanation(true, false, cx);
                                            })),
                                    ),
                            ),
                    )
                    .when(!ai_pending && !has_ai_text, |this| {
                        this.child(
                            div()
                                .text_sm()
                                .text_color(gpui::rgb(0x64748b))
                                .child(if self.ai_status.is_empty() {
                                    "提交查询后显示 AI 深度讲解。".to_string()
                                } else {
                                    format!("{}…", self.ai_status)
                                }),
                        )
                    })
                    .when(has_ai_text || show_loading, |this| {
                        this.child(div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .font(reading_font.clone())
                            .text_size(reading_size)
                            .when(has_ai_text, |this| {
                                this.child(render_ai_output(
                                    &self.ai_text,
                                    Some(&self.dictionary_result_focus),
                                    self.ai_status == "流式输出中",
                                    "explanation",
                                    self.ai_generation,
                                    appearance,
                                ))
                            })
                            .when(show_loading, |this| this.child(loading())))
                    }),
            ));

        let composer = div().w_full().flex_shrink_0().child(card);
        let composer_stage_id = gpui::ElementId::from(format!(
            "dictionary-stage-{}-{}",
            if self.result { "result" } else { "welcome" },
            self.dictionary_stage_generation,
        ));
        let composer_stage = if self.result {
            appearance_motion::state_reveal(
                composer.pb_1().into_any_element(),
                composer_stage_id,
                appearance.motion_level,
                false,
                0.65,
            )
        } else {
            appearance_motion::state_reveal(
                main_scroll::vertical(
                    "dictionary-welcome-scroll",
                    div()
                        .flex_none()
                        .w_full()
                        .min_w(px(0.))
                        .min_h_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(28.))
                        .py(px(4.))
                        .child(guide.flex_shrink_0())
                        .child(composer.max_w(px(672.))),
                    window,
                    cx,
                )
                .into_any_element(),
                composer_stage_id,
                appearance.motion_level,
                true,
                0.42,
            )
        };
        let page_body = div()
            .flex()
            .flex_col()
            .h_full()
            .min_h(px(0.))
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .gap(px(7.))
                    .px(px(2.))
                    .pt(px(2.))
                    .pb(px(6.))
                    .border_b_1()
                    .border_color(gpui::rgba(0x0000000f))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .when(self.collapsed, |this| {
                                this.child(self.sidebar_button(
                                    "expand-sidebar-dictionary",
                                    true,
                                    cx,
                                ))
                            })
                            .child(
                                div()
                                    .size(px(29.))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(9.))
                                    .bg(gpui::rgb(0xeaf3ff))
                                    .child(
                                        Icon::new(gpui_kit_assets::IconName::BookOpen)
                                            .size(px(20.))
                                            .text_color(gpui::rgb(0x007aff)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(px(16.))
                                            .line_height(px(19.))
                                            .font_semibold()
                                            .text_color(gpui::rgb(0x0f172a))
                                            .child("MiniTrans 词典"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .line_height(px(12.5))
                                            .text_color(gpui::rgb(0x86868b))
                                            .child("释义、搭配与语境辨析"),
                                    ),
                            ),
                    )
                    .child(
                        feedback_button("window-always-on-top")
                            .size(px(32.))
                            .border_1()
                            .border_color(gpui::rgba(if self.pinned {
                                0x007aff2e
                            } else {
                                0x00000014
                            }))
                            .icon(
                                Icon::new(if self.pinned {
                                    gpui_kit_assets::IconName::Pin
                                } else {
                                    gpui_kit_assets::IconName::PinOff
                                })
                                .text_color(gpui::rgb(
                                    if self.pinned { 0x007aff } else { 0x7b8089 },
                                )),
                            )
                            .rounded(px(9.))
                            .bg(gpui::rgb(if self.pinned { 0xeaf3ff } else { 0xffffff }))
                            .tooltip(if self.pinned {
                                "取消置顶"
                            } else {
                                "置顶窗口"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                let pinned = !this.pinned;
                                if set_window_always_on_top(window, pinned) {
                                    this.pinned = pinned;
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .child(
                div()
                    .when(self.result, |slot| slot.flex_shrink_0())
                    .when(!self.result, |slot| {
                        slot.flex_1().min_h(px(0.)).flex().flex_col()
                    })
                    .child(composer_stage),
            )
            .when(!self.speech_message.is_empty(), |this| {
                this.child(appearance_motion::subtle_reveal(
                    div()
                        .text_sm()
                        .text_color(gpui::rgb(0xb91c1c))
                        .child("朗读失败，请重试。")
                        .into_any_element(),
                    gpui::ElementId::from(format!("speech-error-{}", self.speech_message)),
                    self.motion_level,
                ))
            })
            .when(self.result, |this| {
                let results = if word_mode {
                    results
                        .id("dictionary-result-focus")
                        .track_focus(&self.dictionary_result_focus)
                        .contain_text_selection("dictionary-word-results")
                        .into_any_element()
                } else {
                    results.into_any_element()
                };
                this.child(main_scroll::vertical(
                    "dictionary-results-scroll",
                    results,
                    window,
                    cx,
                ))
            });
        page_body
    }
}

impl Render for MiniTrans {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        gpui_base::GlobalState::set_app_motion_enabled(cx, self.saved_appearance.motion_level != 0);
        if self.mini_mode.is_some() {
            return self.render_mini_mode(window, cx);
        }
        if self.page != 5 {
            self.cache_page.entered = false;
        }
        let sidebar = self.render_sidebar(window, cx);
        let body: gpui::AnyElement = if self.page == 0 {
            self.render_dictionary(window, cx).into_any_element()
        } else if self.page == ABOUT_PAGE {
            self.ensure_release_history(cx);
            div()
                .flex()
                .flex_col()
                .h_full()
                .min_h(px(0.))
                .child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap_3()
                        .pb_4()
                        .when(self.collapsed, |header| {
                            header.child(self.sidebar_button("expand-sidebar-about", true, cx))
                        })
                        .text_xl()
                        .font_semibold()
                        .text_color(gpui::rgb(0x1d1d1f))
                        .child(PAGES[ABOUT_PAGE]),
                )
                .child(main_scroll::vertical(
                    "about-scroll",
                    div()
                        .flex_none()
                        .w_full()
                        .min_w(px(0.))
                        .child(self.render_about(cx)),
                    window,
                    cx,
                ))
                .into_any_element()
        } else {
            self.render_settings(window, cx).into_any_element()
        };
        let body = appearance_motion::page_reveal(
            body,
            gpui::ElementId::from(format!("main-page-{}", self.page)),
            self.motion_level,
        );
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(gpui::rgb(0xf5f5f7))
            .text_color(gpui::rgb(0x1e293b))
            .child(self.render_main_titlebar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .child(sidebar)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .min_h(px(0.))
                            .flex()
                            .flex_col()
                            .p_4()
                            .child(body),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(target_os = "windows")]
fn set_window_always_on_top(window: &Window, pinned: bool) -> bool {
    use raw_window_handle::RawWindowHandle;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
    };

    let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(window) else {
        return false;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return false;
    };
    let insert_after = if pinned { HWND_TOPMOST } else { HWND_NOTOPMOST };
    unsafe {
        SetWindowPos(
            handle.hwnd.get() as *mut std::ffi::c_void,
            insert_after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        ) != 0
    }
}

#[cfg(not(target_os = "windows"))]
fn set_window_always_on_top(_: &Window, _: bool) -> bool {
    false
}

fn install_crash_panic_hook() {
    std::panic::set_hook(Box::new(|panic_info| {
        let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") else {
            return;
        };
        let directory = std::path::PathBuf::from(local_app_data).join("MiniTrans_GPUI");
        if std::fs::create_dir_all(&directory).is_err() {
            return;
        }
        let path = directory.join("crash.log");
        let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        else {
            return;
        };

        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or_default();
        let payload = if let Some(message) = panic_info.payload().downcast_ref::<&'static str>() {
            *message
        } else if panic_info.payload().is::<String>() {
            "<redacted owned string panic payload>"
        } else {
            "<redacted non-string panic payload>"
        };
        let location = panic_info.location();
        let (file_name, line, column) = location.map_or(("unknown", 0, 0), |location| {
            (location.file(), location.line(), location.column())
        });
        let backtrace = std::backtrace::Backtrace::force_capture();
        let _ = writeln!(
            file,
            "timestamp_unix_seconds={timestamp}\npayload={payload}\nlocation={file_name}:{line}:{column}\nbacktrace:\n{backtrace}\n"
        );
    }));
}

fn main() {
    install_crash_panic_hook();

    #[cfg(target_os = "windows")]
    let _instance_guard = match single_instance::acquire() {
        Ok(Some(guard)) => guard,
        Ok(None) => return,
        Err(error) => {
            eprintln!("单实例初始化失败：{error}");
            return;
        }
    };

    gpui_platform::application()
        .with_assets(gpui_kit_assets::AllAssets)
        .run(|cx: &mut App| {
            #[cfg(windows)]
            {
                let mut output = Some(speech_playback::start_output());
                cx.on_app_quit(move |_| {
                    drop(output.take());
                    std::future::ready(())
                })
                .detach();
            }
            gpui_component::init(cx);
            gpui_component::Theme::update(cx, |theme| {
                theme.ring = gpui::rgb(0x2563eb).into();
                theme.scrollbar_mode = gpui_component::scroll::ScrollbarMode::Always;
                theme.tokens.scrollbar_thumb = gpui::Hsla::from(gpui::rgb(0xd1d5db)).into();
                theme.tokens.scrollbar_thumb_hover = gpui::Hsla::from(gpui::rgb(0xbfc5ce)).into();
            });
            let bounds = Bounds::centered(None, size(px(800.0), px(620.0)), cx);
            let startup_view = std::rc::Rc::new(std::cell::OnceCell::new());
            let main_view = startup_view.clone();
            let main = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(760.0), px(560.0))),
                    titlebar: Some(gpui::TitlebarOptions {
                        title: Some("MiniTrans".into()),
                        ..gpui_component::TitleBar::title_bar_options()
                    }),
                    ..gpui_component::TitleBar::window_options()
                },
                move |window, cx| {
                    #[cfg(target_os = "windows")]
                    main_window_icon::set(window);
                    #[cfg(target_os = "windows")]
                    window.on_window_should_close(cx, |window, _cx| {
                        if tray::is_quitting() || !tray::is_installed() {
                            true
                        } else {
                            tray::hide(window);
                            false
                        }
                    });
                    let view = cx.new(|cx| {
                        let (
                            api_mode,
                            api_host,
                            api_path,
                            api_model,
                            reasoning_enabled,
                            saved_models,
                        ) = MiniTrans::read_saved_api_settings();
                        let saved_prompt = settings_store::load_system_prompt()
                            .unwrap_or_else(|_| settings_store::DEFAULT_SYSTEM_PROMPT.to_string());
                        let general =
                            settings_store::load_general_preferences().unwrap_or_else(|_| {
                                settings_store::LoadedGeneralPreferences {
                                    preferences: settings_store::GeneralPreferences {
                                        selection_toolbar: true,
                                        target_language: "中文（简体）".into(),
                                        dictionary_ai_mode: "auto".into(),
                                        reading_engine: "system".into(),
                                        tts_base_url: "https://api.openai.com/v1".into(),
                                        tts_model: "tts-1".into(),
                                        tts_voice_us: "Beth_v3.1".into(),
                                        tts_voice_uk: String::new(),
                                        tts_accent: "us".into(),
                                        tts_rate: 1.0,
                                        tts_auto_pronounce: false,
                                        tts_hover_pronounce: false,
                                    },
                                    tts_api_key_configured: false,
                                }
                            });
                        let (appearance, appearance_status) =
                            match settings_store::load_appearance_preferences() {
                                Ok(preferences) => (preferences, String::new()),
                                Err(error) => (
                                    AppearancePreferences::default(),
                                    format!("读取外观设置失败：{error}"),
                                ),
                            };
                        let appearance_select =
                            |labels: Vec<&'static str>,
                             index,
                             window: &mut Window,
                             cx: &mut Context<MiniTrans>| {
                                cx.new(|cx| {
                                    SelectState::new(
                                        SearchableVec::new(labels),
                                        Some(gpui_component::IndexPath::new(index)),
                                        window,
                                        cx,
                                    )
                                })
                            };
                        let query = cx.new(|cx| {
                            TextareaState::new(window, cx)
                                .placeholder(
                                    "输入单词、短语或句子...（Enter 翻译，Shift+Enter 换行）",
                                )
                                .submit_on_enter(true)
                        });
                        let prompt = cx.new(|cx| {
                            TextareaState::new(window, cx).default_value(saved_prompt.clone())
                        });
                        cx.subscribe(
                            &prompt,
                            |this: &mut MiniTrans, _, event: &InputEvent, cx| {
                                if matches!(event, InputEvent::Change) {
                                    this.prompt_dirty = true;
                                    this.settings_status.clear();
                                    cx.notify();
                                }
                            },
                        )
                        .detach();
                        cx.subscribe(
                            &query,
                            |this: &mut MiniTrans, query, event: &InputEvent, cx| match event {
                                InputEvent::PressEnter {
                                    shift: false,
                                    secondary: false,
                                } => this.submit(cx),
                                InputEvent::Change => {
                                    let input = query.read(cx);
                                    if this.result && !input.is_composing() {
                                        let value = input.value();
                                        let draft = value.trim();
                                        if draft.is_empty() {
                                            this.reset_search();
                                        } else if draft != this.result_query {
                                            this.close_sentence_tool(cx);
                                        }
                                    }
                                    cx.notify();
                                }
                                _ => {}
                            },
                        )
                        .detach();
                        let api_mode_state = cx.new(|cx| {
                            SelectState::new(
                                SearchableVec::new(API_MODES.to_vec()),
                                Some(gpui_component::IndexPath::new(MiniTrans::api_mode_index(
                                    &api_mode,
                                ))),
                                window,
                                cx,
                            )
                        });
                        cx.subscribe(
                            &api_mode_state,
                            |_,
                             _,
                             _: &gpui_component::select::SelectEvent<
                                SearchableVec<&'static str>,
                            >,
                             cx| cx.notify(),
                        )
                        .detach();
                        let mut model_options = vec![MODEL_SUGGESTIONS[0].to_string()];
                        model_options.extend(saved_models.clone());
                        model_options.push(MODEL_SUGGESTIONS[6].to_string());
                        let model_suggestions = cx.new(|cx| {
                            SelectState::new(
                                SearchableVec::new(model_options),
                                Some(gpui_component::IndexPath::new(1)),
                                window,
                                cx,
                            )
                        });
                        cx.subscribe(
                            &model_suggestions,
                            |_,
                             _,
                             _: &gpui_component::select::SelectEvent<SearchableVec<String>>,
                             cx| cx.notify(),
                        )
                        .detach();
                        let host = cx
                            .new(|cx| InputState::new(window, cx).default_value(api_host.clone()));
                        let path = cx
                            .new(|cx| InputState::new(window, cx).default_value(api_path.clone()));
                        let model = cx
                            .new(|cx| InputState::new(window, cx).default_value(api_model.clone()));
                        let service = cx.new(|cx| InputState::new(window, cx));
                        let key_configured = has_saved_api_key(&api_mode);
                        let saved_api = settings_store::ApiSettings {
                            mode: api_mode.clone(),
                            host: api_host.clone(),
                            path: api_path.clone(),
                            model: api_model.clone(),
                            reasoning_enabled,
                            models: saved_models.clone(),
                        };
                        for (input, affects_model_fetch) in [
                            (&host, true),
                            (&path, true),
                            (&model, false),
                            (&service, true),
                        ] {
                            cx.subscribe(
                                input,
                                move |this: &mut MiniTrans, _, event: &InputEvent, cx| {
                                    if matches!(event, InputEvent::Change) {
                                        if affects_model_fetch {
                                            this.model_fetch_input_revision =
                                                this.model_fetch_input_revision.wrapping_add(1);
                                        }
                                        this.settings_dirty = true;
                                        cx.notify();
                                    }
                                },
                            )
                            .detach();
                        }
                        let target_index =
                            ["自动检测", "中文（简体）", "English", "日本語", "한국어"]
                                .iter()
                                .position(|value| *value == general.preferences.target_language)
                                .unwrap_or(1);
                        let mut state = MiniTrans {
                            cache_page: cache_page::CachePage::new(window, cx),
                            update_state: update_check::initial_state(),
                            install_state: about::InstallState::Idle,
                            release_history: about::ReleaseHistory::default(),
                            page: 0,
                            collapsed: settings_store::load_sidebar_collapsed(),
                            sidebar: sidebar::SidebarState::new(cx),
                            query,
                            mini_mode: None,
                            dictionary_result_focus: cx.focus_handle(),
                            prompt,
                            saved_prompt,
                            prompt_dirty: false,
                            prompt_saving: false,
                            service,
                            model,
                            host,
                            path,
                            api_mode: api_mode_state,
                            model_suggestions,
                            active_api_mode: api_mode,
                            saved_api,
                            saved_api_key_configured: key_configured,
                            applied_model_suggestion: api_model,
                            reasoning_enabled,
                            key_configured,
                            settings_dirty: false,
                            settings_status: String::new(),
                            settings_saving: false,
                            key_clear_pending: false,
                            model_fetching: false,
                            model_fetch_input_revision: 0,
                            available_models: saved_models,
                            target_language: cx.new(|cx| {
                                SelectState::new(
                                    SearchableVec::new(vec![
                                        "自动检测",
                                        "中文（简体）",
                                        "English",
                                        "日本語",
                                        "한국어",
                                    ]),
                                    Some(gpui_component::IndexPath::new(target_index)),
                                    window,
                                    cx,
                                )
                            }),
                            reading_engine: cx.new(|cx| {
                                SelectState::new(
                                    SearchableVec::new(vec!["系统离线", "TTS API"]),
                                    Some(gpui_component::IndexPath::new(
                                        if general.preferences.reading_engine == "tts-api" {
                                            1
                                        } else {
                                            0
                                        },
                                    )),
                                    window,
                                    cx,
                                )
                            }),
                            dictionary_ai_mode: cx.new(|cx| {
                                SelectState::new(
                                    SearchableVec::new(vec!["自动讲解", "手动触发"]),
                                    Some(gpui_component::IndexPath::new(
                                        if general.preferences.dictionary_ai_mode == "manual" {
                                            1
                                        } else {
                                            0
                                        },
                                    )),
                                    window,
                                    cx,
                                )
                            }),
                            tts_base_url: cx.new(|cx| {
                                InputState::new(window, cx)
                                    .default_value(general.preferences.tts_base_url.clone())
                            }),
                            tts_model: cx.new(|cx| {
                                InputState::new(window, cx)
                                    .default_value(general.preferences.tts_model.clone())
                            }),
                            tts_api_key: cx.new(|cx| {
                                InputState::new(window, cx).masked(true).placeholder(
                                    if general.tts_api_key_configured {
                                        "已安全保存，留空保持不变"
                                    } else {
                                        "输入 API Key"
                                    },
                                )
                            }),
                            tts_api_key_configured: general.tts_api_key_configured,
                            tts_key_clear_pending: false,
                            tts_voice_us: cx.new(|cx| {
                                InputState::new(window, cx)
                                    .default_value(general.preferences.tts_voice_us.clone())
                            }),
                            tts_voice_uk: cx.new(|cx| {
                                InputState::new(window, cx)
                                    .default_value(general.preferences.tts_voice_uk.clone())
                            }),
                            tts_rate: cx.new(|cx| {
                                SelectState::new(
                                    SearchableVec::new(vec!["0.5x", "1.0x", "1.5x"]),
                                    Some(gpui_component::IndexPath::new(
                                        match general.preferences.tts_rate {
                                            0.5 => 0,
                                            1.5 => 2,
                                            _ => 1,
                                        },
                                    )),
                                    window,
                                    cx,
                                )
                            }),
                            tts_accent: cx.new(|cx| {
                                SelectState::new(
                                    SearchableVec::new(vec!["美音", "英音"]),
                                    Some(gpui_component::IndexPath::new(usize::from(
                                        general.preferences.tts_accent == "uk",
                                    ))),
                                    window,
                                    cx,
                                )
                            }),
                            tts_auto_pronounce: general.preferences.tts_auto_pronounce,
                            saved_reading: general.preferences.clone(),
                            speech: None,
                            speech_message: String::new(),
                            auto_speech_generation: None,
                            hover_speech: None,
                            dictionary_path_input: cx.new(|cx| {
                                InputState::new(window, cx).placeholder("粘贴 ecdict.db 完整路径")
                            }),
                            dictionary_status: "未导入词库".into(),
                            dictionary_path: dictionary::default_database_path()
                                .display()
                                .to_string(),
                            dictionary_cache_available: explanation_cache::cache_available(),
                            dictionary_job: None,
                            dictionary_progress: String::new(),
                            dictionary_percent: None,
                            direction: cx.new(|cx| {
                                SelectState::new(
                                    SearchableVec::new(vec!["英汉互译", "英译汉", "汉译英"]),
                                    Some(gpui_component::IndexPath::new(0)),
                                    window,
                                    cx,
                                )
                            }),
                            recommendations: Vec::new(),
                            recommendations_refreshing: false,
                            recommendations_refresh_generation: 0,
                            hero_copy_index: 0,
                            hero_swapped: false,
                            hero_click_count: 0,
                            hero_easter_egg: false,
                            hero_hovered: false,
                            hero_swap_generation: 0,
                            query_clearing: false,
                            query_clear_generation: 0,
                            dictionary: None,
                            dictionary_error: None,
                            font_family: appearance_select(
                                FONT_FAMILY_OPTIONS
                                    .iter()
                                    .map(|&(_, label)| label)
                                    .collect(),
                                appearance.font_family,
                                window,
                                cx,
                            ),
                            font_size: appearance_select(
                                FONT_SIZE_OPTIONS.iter().map(|&(_, label)| label).collect(),
                                appearance.font_size,
                                window,
                                cx,
                            ),
                            text_reveal_style: appearance_select(
                                TEXT_REVEAL_OPTIONS
                                    .iter()
                                    .map(|&(_, label)| label)
                                    .collect(),
                                appearance.text_reveal_style,
                                window,
                                cx,
                            ),
                            loading_style: appearance_select(
                                LOADING_OPTIONS.iter().map(|&(_, label)| label).collect(),
                                appearance.loading_style,
                                window,
                                cx,
                            ),
                            motion_level: appearance.motion_level,
                            saved_appearance: appearance,
                            appearance_status,
                            appearance_saving: false,
                            appearance_preview_epoch: None,
                            status: String::new(),
                            result: false,
                            dictionary_stage_generation: 0,
                            composer_layout: dictionary_composer::ComposerLayout::default(),
                            result_query: String::new(),
                            counted_generation: None,
                            lookup_count: 0,
                            result_kind: None,
                            sentence_tool_panel: None,
                            sentence_tool_copy_feedback: None,
                            correction: None,
                            correction_cancelled: None,
                            correction_copy_feedback: None,
                            ai_status: String::new(),
                            ai_text: String::new(),
                            chinese_headword: None,
                            ai_cache_hit: false,
                            ai_generation: 0,
                            ai_request_cancelled: None,
                            copied: false,
                            dictionary_copy_feedback: None,
                            explanation_copy_feedback: None,
                            sentence_copy_feedback: None,
                            style: 0,
                            pinned: false,
                            selection_toolbar: general.preferences.selection_toolbar,
                            hover_pronounce: general.preferences.tts_hover_pronounce,
                        };
                        for select in [
                            &state.font_family,
                            &state.font_size,
                            &state.text_reveal_style,
                            &state.loading_style,
                        ] {
                            cx.subscribe(
                                select,
                                |this: &mut MiniTrans,
                                 _,
                                 _: &SelectEvent<SearchableVec<&'static str>>,
                                 cx| {
                                    if !this.appearance_saving {
                                        this.appearance_status.clear();
                                    }
                                    cx.notify();
                                },
                            )
                            .detach();
                        }
                        for input in [
                            &state.tts_base_url,
                            &state.tts_model,
                            &state.tts_api_key,
                            &state.tts_voice_us,
                            &state.tts_voice_uk,
                        ] {
                            cx.subscribe(
                                input,
                                |this: &mut MiniTrans, _, event: &InputEvent, cx| {
                                    if matches!(event, InputEvent::Change) {
                                        this.clear_pending_speech();
                                        this.settings_dirty = true;
                                        cx.notify();
                                    }
                                },
                            )
                            .detach();
                        }
                        for select in [&state.reading_engine, &state.tts_rate, &state.tts_accent] {
                            cx.subscribe(
                                select,
                                |this: &mut MiniTrans,
                                 _,
                                 _: &gpui_component::select::SelectEvent<
                                    SearchableVec<&'static str>,
                                >,
                                 cx| {
                                    this.clear_pending_speech();
                                    this.settings_dirty = true;
                                    cx.notify();
                                },
                            )
                            .detach();
                        }
                        match dictionary::open_default() {
                            Ok(database) => {
                                state.dictionary_status = "已导入".into();
                                state.dictionary_path = database.path().display().to_string();
                                state.dictionary = Some(database);
                            }
                            Err(error) => state.dictionary_error = Some(error),
                        }
                        state.refresh_recommendations();
                        state
                    });
                    let _ = startup_view.set(view.clone());
                    cx.new(|cx| Root::new(view, window, cx))
                },
            );
            cx.spawn(async move |cx: &mut gpui::AsyncApp| {
                let main = match main.await {
                    Ok(main) => main,
                    Err(error) => {
                        eprintln!("打开 MiniTrans 主窗口失败：{error}");
                        return;
                    }
                };
                if let Some(view) = main_view.get().cloned() {
                    cx.update(|cx| {
                        let enabled = view.read(cx).saved_reading.selection_toolbar;
                        #[cfg(target_os = "windows")]
                        if let Err(error) =
                            main.update(cx, |_, window, _| tray::install(window, enabled))
                        {
                            eprintln!("初始化系统托盘失败：{error}");
                        } else if let Err(error) = single_instance::start_listener() {
                            eprintln!("初始化单实例唤起监听失败：{error}");
                        }
                        if let Err(error) = selection_windows::install(main, view, enabled, cx) {
                            eprintln!("初始化划词功能失败：{error}");
                        }
                        cx.activate(true);
                    });
                }
            })
            .detach();
        });
}
