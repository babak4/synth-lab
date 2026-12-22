//! Draws parsed help Markdown (ports `src/ui/help/render.tsx`, plan R6.1): headings, paragraphs,
//! lists, quotes, bold, italic, code, links between entries, glossary terms with a hover tooltip,
//! and `::diagram{}` blocks.
//!
//! Inline text is laid out with `horizontal_wrapped`: each run of same-styled text is one label
//! that wraps on from where the previous one ended, so a paragraph reads as one flow while links
//! and terms stay separate widgets.

use egui::{Frame, Margin, RichText, Role, Sense, Stroke, TextWrapMode, Ui, WidgetInfo};
use synth_content::{Block, Glossary, Inline};

use super::diagrams;
use crate::theme;

/// A run of inline text with one style.
#[derive(Debug, Clone, PartialEq)]
pub struct Run<'a> {
    pub text: String,
    pub strong: bool,
    pub em: bool,
    pub code: bool,
    /// The link target: `help:<id>` or `term:<key>`.
    pub href: Option<&'a str>,
}

/// Arrow characters egui's bundled fonts cannot draw, and the words used instead. The help files
/// are shared with the JS app, so they keep the arrows.
const SPELLED_OUT: [(char, &str); 4] = [('←', "Left"), ('→', "Right"), ('↑', "Up"), ('↓', "Down")];

/// `text` with the characters in [`SPELLED_OUT`] replaced by their words.
pub fn displayable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match SPELLED_OUT.iter().find(|(a, _)| *a == c) {
            Some((_, word)) => out.push_str(word),
            None => out.push(c),
        }
    }
    out
}

/// Flattens nested inline nodes into styled runs, merging neighbours with the same style.
pub fn runs(nodes: &[Inline]) -> Vec<Run<'_>> {
    fn walk<'a>(nodes: &'a [Inline], style: &Run<'a>, out: &mut Vec<Run<'a>>) {
        for n in nodes {
            match n {
                Inline::Text(t) => push(out, Run { text: displayable(t), ..style.clone() }),
                Inline::Code(t) => push(out, Run { text: displayable(t), code: true, ..style.clone() }),
                Inline::Strong(c) => walk(c, &Run { strong: true, ..style.clone() }, out),
                Inline::Em(c) => walk(c, &Run { em: true, ..style.clone() }, out),
                Inline::Link { href, children } => {
                    // Each link is its own run, even next to another link to the same place.
                    out.push(Run { text: String::new(), href: Some(href), ..style.clone() });
                    walk(children, &Run { href: Some(href), ..style.clone() }, out);
                    out.push(Run { text: String::new(), ..style.clone() });
                }
            }
        }
    }
    fn push<'a>(out: &mut Vec<Run<'a>>, run: Run<'a>) {
        match out.last_mut() {
            Some(last) if same_style(last, &run) => last.text.push_str(&run.text),
            _ => out.push(run),
        }
    }
    let mut out = Vec::new();
    walk(nodes, &Run { text: String::new(), strong: false, em: false, code: false, href: None }, &mut out);
    out.retain(|r| !r.text.is_empty());
    out
}

fn same_style(a: &Run<'_>, b: &Run<'_>) -> bool {
    (a.strong, a.em, a.code, a.href) == (b.strong, b.em, b.code, b.href)
}

/// The entry a `help:` link opens, or `None` for other links.
pub fn help_target(href: &str) -> Option<&str> {
    href.strip_prefix("help:")
}

fn styled(run: &Run<'_>, size: f32) -> RichText {
    let mut text = RichText::new(&run.text).size(size);
    if run.strong {
        text = text.strong();
    }
    if run.em {
        text = text.italics();
    }
    if run.code {
        text = text.code();
    }
    text
}

/// Draws inline nodes; returns the entry a clicked `help:` link asks to open.
pub fn inline(ui: &mut Ui, nodes: &[Inline], glossary: &Glossary) -> Option<String> {
    let mut open = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let p = theme::palette(ui.ctx());
        for run in runs(nodes) {
            let text = styled(&run, theme::font::BODY);
            match run.href {
                Some(href) if href.starts_with("term:") => {
                    let key = &href["term:".len()..];
                    match glossary.get(key) {
                        Some(term) => {
                            // Kept on one line: egui makes each further line of a label that
                            // wraps a widget of its own, which would be a Tab stop with no name.
                            let label = egui::Label::new(text.underline())
                                .wrap_mode(TextWrapMode::Extend)
                                .sense(Sense::click());
                            let response = ui.add(label);
                            let tip = format!("{}. {}", term.term, term.definition);
                            response.widget_info(|| {
                                let mut info = WidgetInfo::labeled(Role::Button, true, &run.text);
                                info.current_text_value = Some(tip.clone());
                                info
                            });
                            // The definition shows for the keyboard as it does for the pointer.
                            if response.has_focus() {
                                response.show_tooltip_text(tip.as_str());
                            }
                            response.on_hover_text(tip);
                        }
                        // A term missing from the glossary reads as plain text, as in the JS app.
                        None => {
                            ui.label(text);
                        }
                    }
                }
                Some(href) => {
                    let response = ui.add(egui::Link::new(text.color(p.accent)));
                    if response.clicked() {
                        open = help_target(href).map(str::to_owned);
                    }
                }
                None => {
                    ui.label(text);
                }
            }
        }
    });
    open
}

/// What [`blocks`] draws after the blocks of a level-2 heading: called with the heading's text (curly
/// apostrophes made straight) once that heading's section ends.
pub trait AfterSection {
    fn after(&mut self, ui: &mut Ui, heading: &str);
}

impl AfterSection for () {
    fn after(&mut self, _ui: &mut Ui, _heading: &str) {}
}

/// Draws parsed blocks; returns the entry a clicked link asks to open.
pub fn blocks(
    ui: &mut Ui,
    blocks: &[Block],
    glossary: &Glossary,
    after: &mut dyn AfterSection,
) -> Option<String> {
    let mut open = None;
    let mut current_h2 = String::new();
    for block in blocks {
        match block {
            Block::Heading { level, text } => {
                if *level == 2 {
                    after.after(ui, &current_h2);
                    current_h2 = text.replace('’', "'");
                }
                let size = match level {
                    2 => theme::font::HEADING - 2.0,
                    3 => theme::font::BODY + 1.0,
                    _ => theme::font::BODY,
                };
                ui.add_space(theme::space::XS);
                let text = displayable(text);
                let response = ui.label(RichText::new(&text).size(size).strong());
                response.widget_info(|| WidgetInfo::labeled(Role::Heading, true, &text));
            }
            Block::Paragraph(nodes) => {
                open = inline(ui, nodes, glossary).or(open);
            }
            Block::Quote(nodes) => {
                let p = theme::palette(ui.ctx());
                Frame::new()
                    .inner_margin(Margin { left: 10, right: 4, top: 2, bottom: 2 })
                    .stroke(Stroke::NONE)
                    .show(ui, |ui| {
                        let rect = ui.max_rect();
                        ui.painter().vline(rect.left() - 6.0, rect.y_range(), Stroke::new(3.0, p.border));
                        open = inline(ui, nodes, glossary).or(open.take());
                    });
            }
            Block::List { ordered, items } => {
                for (i, item) in items.iter().enumerate() {
                    ui.horizontal_top(|ui| {
                        let marker = if *ordered { format!("{}.", i + 1) } else { "•".to_owned() };
                        ui.label(RichText::new(marker).size(theme::font::BODY));
                        ui.vertical(|ui| {
                            open = inline(ui, item, glossary).or(open.take());
                        });
                    });
                }
            }
            Block::Diagram { name } => {
                ui.push_id(name, |ui| diagrams::diagram(ui, name));
            }
        }
    }
    after.after(ui, &current_h2);
    open
}

#[cfg(test)]
mod tests {
    use synth_content::parse_inline;

    use super::*;

    #[test]
    fn runs_flatten_nesting_and_keep_links_separate() {
        let nodes = parse_inline("a **bold [cut](help:filter-cutoff)** and *it* `x` [t](term:harmonic)");
        let r = runs(&nodes);
        let summary: Vec<(&str, bool, bool, bool, Option<&str>)> =
            r.iter().map(|r| (r.text.as_str(), r.strong, r.em, r.code, r.href)).collect();
        assert_eq!(
            summary,
            vec![
                ("a ", false, false, false, None),
                ("bold ", true, false, false, None),
                ("cut", true, false, false, Some("help:filter-cutoff")),
                (" and ", false, false, false, None),
                ("it", false, true, false, None),
                (" ", false, false, false, None),
                ("x", false, false, true, None),
                (" ", false, false, false, None),
                ("t", false, false, false, Some("term:harmonic")),
            ]
        );
    }

    #[test]
    fn arrows_the_fonts_lack_are_spelled_out() {
        assert_eq!(displayable("Press ← and → or ↑ and ↓."), "Press Left and Right or Up and Down.");
    }

    #[test]
    fn only_help_links_open_entries() {
        assert_eq!(help_target("help:lfo"), Some("lfo"));
        assert_eq!(help_target("term:lfo"), None);
    }
}
