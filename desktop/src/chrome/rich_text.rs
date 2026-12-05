//! Lightweight rich-text parser & GPUI renderer for series synopses (Markdown, HTML, and RTL).

use crate::{CLR_ACCENT_FG, CLR_TEXT, u};
use gpui::{
    FontStyle, FontWeight, HighlightStyle, InteractiveText, IntoElement, ParentElement, SharedString, Styled, StyledText,
    UnderlineStyle, div, prelude::FluentBuilder, px,
};
use std::ops::Range;

#[derive(Debug, Default, PartialEq)]
pub struct RichBlock {
    pub text: String,
    pub bullet: bool,
    pub gap: bool,
    pub bold: Vec<Range<usize>>,
    pub italic: Vec<Range<usize>>,
    pub links: Vec<(Range<usize>, String)>,
}

fn contains_html_markup(src: &str) -> bool {
    let lower = src.to_ascii_lowercase();
    ["<br", "<p", "<b>", "<i>", "<a ", "<div", "<li", "<strong", "<em", "</"]
        .iter()
        .any(|tag| lower.contains(tag))
}

fn decode_entities(raw: String) -> String {
    const ENTITIES: &[(&str, &str)] = &[
        ("&nbsp;", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&#x27;", "'"),
        ("&amp;", "&"),
    ];
    ENTITIES
        .iter()
        .fold(raw, |acc, &(pat, rep)| acc.replace(pat, rep))
}

fn extract_href(tag: &str) -> String {
    let Some(rhs) = tag.split("href=").nth(1) else {
        return String::new();
    };
    let clean = rhs.trim_start_matches(['"', '\'']);
    let stop = clean.find(['"', '\'', ' ']).unwrap_or(clean.len());
    clean[..stop].to_owned()
}

fn normalize_html(src: &str) -> String {
    let mut buf = String::with_capacity(src.len());
    let mut link_stack: Vec<String> = Vec::new();
    let mut rest = src;

    while let Some(lt) = rest.find('<') {
        buf.push_str(&rest[..lt]);
        let after_lt = &rest[lt + 1..];
        let is_tag = after_lt.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '/' || ch == '!');
        let Some(gt) = after_lt.find('>').filter(|_| is_tag) else {
            buf.push('<');
            rest = after_lt;
            continue;
        };

        let raw_inner = &after_lt[..gt];
        let closing = raw_inner.starts_with('/');
        let name = raw_inner
            .trim_start_matches('/')
            .split(|ch: char| ch.is_whitespace() || ch == '/')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();

        match (name.as_str(), closing) {
            ("br" | "p" | "div" | "ul" | "ol" | "h1" | "h2" | "h3" | "h4", _) => buf.push('\n'),
            ("li", false) => buf.push_str("\n- "),
            ("b" | "strong", _) => buf.push_str("**"),
            ("i" | "em", _) => buf.push('*'),
            ("a", false) => {
                link_stack.push(extract_href(raw_inner));
                buf.push('[');
            }
            ("a", true) => {
                let target = link_stack.pop().unwrap_or_default();
                buf.push_str(&format!("]({target})"));
            }
            _ => {}
        }
        rest = &after_lt[gt + 1..];
    }

    buf.push_str(rest);
    decode_entities(buf)
}

fn parse_markdown_link(s: &str) -> Option<(&str, &str, usize)> {
    let label_end = s.strip_prefix('[')?.find("](")? + 1;
    let url_start = label_end + 2;
    let url_end = s[url_start..].find(')')? + url_start;
    Some((&s[1..label_end], &s[url_start..url_end], url_end + 1))
}

fn parse_inline(line: &str, block: &mut RichBlock) {
    let mut bold_start: Option<usize> = None;
    let mut italic_start: Option<usize> = None;
    let mut pos = 0;

    while pos < line.len() {
        let rest = &line[pos..];
        if rest.starts_with('\\') && rest.len() > 1 {
            let ch = rest[1..].chars().next().unwrap();
            block.text.push(ch);
            pos += 1 + ch.len_utf8();
        } else if rest.starts_with("**") || rest.starts_with("__") {
            match bold_start.take() {
                Some(start) => block.bold.push(start..block.text.len()),
                None => bold_start = Some(block.text.len()),
            }
            pos += 2;
        } else if rest.starts_with('*') && (italic_start.is_some() || !rest[1..].starts_with(' ')) {
            match italic_start.take() {
                Some(start) => block.italic.push(start..block.text.len()),
                None => italic_start = Some(block.text.len()),
            }
            pos += 1;
        } else if let Some((label, url, consumed)) = parse_markdown_link(rest) {
            let start = block.text.len();
            block.text.push_str(label);
            block.links.push((start..block.text.len(), url.to_string()));
            pos += consumed;
        } else if rest.starts_with("http://") || rest.starts_with("https://") {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let url = rest[..end].trim_end_matches(['.', ',', ')', ';']);
            let start = block.text.len();
            block.text.push_str(url);
            block.links.push((start..block.text.len(), url.to_string()));
            pos += url.len();
        } else {
            let ch = rest.chars().next().unwrap();
            block.text.push(ch);
            pos += ch.len_utf8();
        }
    }

    if let Some(start) = bold_start.filter(|&s| s < block.text.len()) {
        block.bold.push(start..block.text.len());
    }
    if let Some(start) = italic_start.filter(|&s| s < block.text.len()) {
        block.italic.push(start..block.text.len());
    }
}

pub fn parse(src: &str) -> Vec<RichBlock> {
    let normalized = if contains_html_markup(src) {
        normalize_html(src)
    } else {
        src.replace("\r\n", "\n")
    };

    let mut blocks = Vec::new();
    let mut pending_gap = false;

    for raw in normalized.lines().map(str::trim) {
        if raw.is_empty() {
            pending_gap = !blocks.is_empty();
            continue;
        }

        let (bullet, content) = match raw
            .strip_prefix("- ")
            .or_else(|| raw.strip_prefix("* "))
            .or_else(|| raw.strip_prefix("• "))
        {
            Some(item) => (true, item),
            None => (false, raw.trim_start_matches('#').trim_start()),
        };

        let mut block = RichBlock {
            bullet,
            gap: pending_gap,
            ..Default::default()
        };
        parse_inline(content, &mut block);
        if raw.starts_with('#') {
            block.bold.push(0..block.text.len());
        }
        pending_gap = false;
        if !block.text.trim().is_empty() {
            blocks.push(block);
        }
    }
    blocks
}

fn compute_highlights(block: &RichBlock) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut bounds: Vec<usize> = block
        .bold
        .iter()
        .chain(block.italic.iter())
        .chain(block.links.iter().map(|(r, _)| r))
        .flat_map(|r| [r.start, r.end])
        .collect();
    bounds.sort_unstable();
    bounds.dedup();

    let contains = |ranges: &[Range<usize>], pos: usize| ranges.iter().any(|r| r.start <= pos && pos < r.end);

    bounds
        .windows(2)
        .filter_map(|pair| {
            let (start, end) = (pair[0], pair[1]);
            let is_bold = contains(&block.bold, start);
            let is_italic = contains(&block.italic, start);
            let is_link = block.links.iter().any(|(r, _)| r.start <= start && start < r.end);
            (is_bold || is_italic || is_link).then(|| {
                let mut style = HighlightStyle::default();
                if is_bold {
                    style.font_weight = Some(FontWeight::SEMIBOLD);
                    style.color = Some(crate::rgb(CLR_TEXT).into());
                }
                if is_italic {
                    style.font_style = Some(FontStyle::Italic);
                }
                if is_link {
                    let accent: gpui::Hsla = crate::rgb(CLR_ACCENT_FG).into();
                    style.color = Some(accent);
                    style.underline = Some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(accent),
                        wavy: false,
                    });
                }
                (start..end, style)
            })
        })
        .collect()
}

fn is_rtl_codepoint(ch: char) -> bool {
    matches!(ch as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF)
}

fn has_rtl_run(text: &str) -> bool {
    let mut rtl = 0usize;
    let mut ltr = 0usize;
    for ch in text.chars().filter(|c| c.is_alphabetic()) {
        if is_rtl_codepoint(ch) {
            rtl += 1;
        } else {
            ltr += 1;
        }
    }
    rtl > 0 && rtl >= ltr
}

fn split_rtl_tokens(text: &str) -> Vec<Range<usize>> {
    let mut spans = Vec::new();
    let mut token_start = None;
    for (idx, ch) in text.char_indices() {
        if ch.is_whitespace() {
            if let Some(start) = token_start.take() {
                spans.push(start..idx);
            }
        } else if token_start.is_none() {
            token_start = Some(idx);
        }
    }
    if let Some(start) = token_start {
        spans.push(start..text.len());
    }

    let is_latin = |span: &Range<usize>| {
        let slice = &text[span.clone()];
        slice.chars().any(|c| c.is_ascii_alphanumeric()) && !slice.chars().any(is_rtl_codepoint)
    };

    let mut merged: Vec<Range<usize>> = Vec::with_capacity(spans.len());
    let mut prev_latin = false;
    for span in spans {
        let latin = is_latin(&span);
        if latin && prev_latin {
            merged.last_mut().unwrap().end = span.end;
        } else {
            merged.push(span);
        }
        prev_latin = latin;
    }
    merged
}

fn slice_ranges(ranges: &[Range<usize>], window: &Range<usize>) -> Vec<Range<usize>> {
    ranges
        .iter()
        .filter_map(|r| {
            let s = r.start.max(window.start);
            let e = r.end.min(window.end);
            (s < e).then(|| s - window.start..e - window.start)
        })
        .collect()
}

fn render_interactive(id: (&'static str, usize), block: &RichBlock) -> InteractiveText {
    let urls: Vec<String> = block.links.iter().map(|(_, u)| u.clone()).collect();
    let ranges: Vec<Range<usize>> = block.links.iter().map(|(r, _)| r.clone()).collect();
    let styled = StyledText::new(SharedString::from(block.text.clone())).with_highlights(compute_highlights(block));
    InteractiveText::new(id, styled).on_click(ranges, move |idx, _, cx| {
        if let Some(url) = urls.get(idx).filter(|u| u.starts_with("https://") || u.starts_with("http://")) {
            cx.open_url(url);
        }
    })
}

fn render_rtl_paragraph(block_idx: usize, block: &RichBlock) -> impl IntoElement {
    let tokens = split_rtl_tokens(&block.text).into_iter().enumerate().map(|(tok_idx, span)| {
        let sub = RichBlock {
            text: block.text[span.clone()].to_string(),
            bold: slice_ranges(&block.bold, &span),
            italic: slice_ranges(&block.italic, &span),
            links: block
                .links
                .iter()
                .filter_map(|(r, url)| {
                    let s = r.start.max(span.start);
                    let e = r.end.min(span.end);
                    (s < e).then(|| (s - span.start..e - span.start, url.clone()))
                })
                .collect(),
            ..Default::default()
        };
        div().child(render_interactive(("desc-rtl", (block_idx << 16) | tok_idx), &sub))
    });

    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_wrap()
        .flex_row_reverse()
        .gap_x(u(4.))
        .children(tokens)
}

pub fn paint_blocks(blocks: &[RichBlock]) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(u(2.))
        .children(blocks.iter().enumerate().map(|(idx, block)| {
            let row = div().w_full().flex().when(block.gap, |d| d.mt(u(12.)));
            if has_rtl_run(&block.text) {
                let rtl = render_rtl_paragraph(idx, block);
                return if block.bullet {
                    row.flex_row_reverse().gap(u(8.)).pr(u(4.)).child("•").child(rtl).into_any_element()
                } else {
                    row.child(rtl).into_any_element()
                };
            }
            let text = render_interactive(("desc", idx), block);
            if block.bullet {
                row.gap(u(8.))
                    .pl(u(4.))
                    .child("•")
                    .child(div().flex_1().min_w_0().child(text))
                    .into_any_element()
            } else {
                row.child(div().flex_1().min_w_0().child(text)).into_any_element()
            }
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rtl_script_detection() {
        assert!(has_rtl_run("رحلة المسافر عبر الصحراء."));
        assert!(has_rtl_run("مغامرة Ocean Drive في الصيف"));
        assert!(!has_rtl_run("A storm hits the coastal town at dawn."));
    }

    #[test]
    fn test_bidi_latin_runs() {
        let sample = "مغامرة Ocean Drive (2022) في";
        let tokens: Vec<&str> = split_rtl_tokens(sample).into_iter().map(|r| &sample[r]).collect();
        assert_eq!(tokens, ["مغامرة", "Ocean Drive (2022)", "في"]);
    }

    #[test]
    fn test_rich_markdown_parse() {
        let blocks = parse("Lead *gentle* prose.\n\n**Notes:**\n- [Catalog](https://kuroha.test/cat) plus https://d.e/f.");
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0].text, "Lead gentle prose.");
        assert_eq!(blocks[0].italic, vec![5..11]);
        assert!(blocks[1].gap && blocks[1].text == "Notes:" && blocks[1].bold == vec![0..6]);
        assert!(blocks[2].bullet && blocks[2].text == "Catalog plus https://d.e/f.");
        assert_eq!(
            blocks[2].links,
            vec![(0..7, "https://kuroha.test/cat".into()), (13..26, "https://d.e/f".into())]
        );
        assert_eq!(parse("4 * 5 = 20")[0].text, "4 * 5 = 20");
    }

    #[test]
    fn test_rich_html_parse() {
        let blocks = parse("<p>X &amp; <b>Y</b><br>Open <a href=\"https://kuroha.dev\">docs</a></p><ul><li>alpha</li></ul>");
        assert_eq!(
            blocks.iter().map(|b| b.text.as_str()).collect::<Vec<_>>(),
            ["X & Y", "Open docs", "alpha"]
        );
        assert_eq!(blocks[0].bold, vec![4..5]);
        assert_eq!(blocks[1].links, vec![(5..9, "https://kuroha.dev".into())]);
        assert!(blocks[2].bullet);
    }
}
