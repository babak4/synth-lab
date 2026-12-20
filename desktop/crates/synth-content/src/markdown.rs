//! A deliberately small Markdown subset for help content (ports `src/content/markdown.ts`), parsed
//! to a typed tree and never to HTML, so the drawer can render links, glossary terms and diagrams as
//! real widgets and nothing can inject markup.
//!
//! Blocks: `##` headings (levels 2 to 4), paragraphs, `-` bullet lists, `1.` numbered lists, `>`
//! quotes and `::diagram{name="harmonics"}` directives.
//! Inline: `**bold**`, `*italic*`, `` `code` ``, `[text](help:entry-id)`, `[text](term:glossary-term)`.
//!
//! The parser is hand-written rather than built on `pulldown-cmark`, because it has to produce exactly
//! the tree the TypeScript regex parser does (the help files are shared by both apps).

/// An inline node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inline {
    Text(String),
    Strong(Vec<Inline>),
    Em(Vec<Inline>),
    Code(String),
    Link { href: String, children: Vec<Inline> },
}

/// A block node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// Level 2, 3 or 4.
    Heading {
        level: u8,
        text: String,
    },
    Paragraph(Vec<Inline>),
    List {
        ordered: bool,
        items: Vec<Vec<Inline>>,
    },
    Quote(Vec<Inline>),
    Diagram {
        name: String,
    },
}

/// A link found in a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub href: String,
    pub text: String,
}

// Character classes as JavaScript regexes (without the `u` flag) define them.

/// `\w`: ASCII letters, digits and underscore.
fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `\s`.
pub(crate) fn is_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// The characters `.` refuses to match.
fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// JavaScript's `String.prototype.trim`.
pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(is_space)
}

fn prev_char(s: &str, at: usize) -> Option<char> {
    s[..at].chars().next_back()
}

fn next_char(s: &str, at: usize) -> Option<char> {
    s[at..].chars().next()
}

// ── inline ──────────────────────────────────────────────────────────────────────────────────

/// The lazy `(.+?)` group: the smallest non-empty run from `start`, without line terminators, after
/// which `ends_here` holds. Returns where the run ends.
fn lazy_run(s: &str, start: usize, ends_here: impl Fn(usize) -> bool) -> Option<usize> {
    let mut chars = s[start..].char_indices();
    let (_, first) = chars.next()?;
    if is_line_terminator(first) {
        return None;
    }
    for (k, c) in chars {
        if ends_here(start + k) {
            return Some(start + k);
        }
        if is_line_terminator(c) {
            return None;
        }
    }
    ends_here(s.len()).then_some(s.len())
}

/// `*italic*` or `_italic_` at `i`, with the TS regex's flanking rules: the opening mark is not
/// preceded by a word character or the mark, is followed by non-space, and the closing mark is
/// preceded by non-space and not followed by a word character or the mark.
fn match_emphasis(s: &str, i: usize, mark: char) -> Option<(usize, usize)> {
    let flank = |c: Option<char>| c.is_some_and(|c| is_word(c) || c == mark);
    if next_char(s, i) != Some(mark) || flank(prev_char(s, i)) {
        return None;
    }
    let start = i + 1;
    if next_char(s, start).is_none_or(is_space) {
        return None;
    }
    let end = lazy_run(s, start, |j| {
        next_char(s, j) == Some(mark) && !prev_char(s, j).is_some_and(is_space) && !flank(next_char(s, j + 1))
    })?;
    Some((end, end + 1))
}

/// Tries each inline form at `i` in the TS regex's order. Returns the node and the end of the match.
fn match_at(s: &str, i: usize) -> Option<(Inline, usize)> {
    let rest = &s[i..];
    // **bold**
    if rest.starts_with("**")
        && let Some(end) = lazy_run(s, i + 2, |j| s[j..].starts_with("**"))
    {
        return Some((Inline::Strong(parse_inline(&s[i + 2..end])), end + 2));
    }
    // `code`
    if let Some(after) = rest.strip_prefix('`')
        && let Some(close) = after.find('`')
        && close > 0
    {
        return Some((Inline::Code(after[..close].to_owned()), i + 1 + close + 1));
    }
    // [text](href)
    if let Some(after) = rest.strip_prefix('[')
        && let Some(close) = after.find(']')
        && close > 0
        && let Some(target) = after[close + 1..].strip_prefix('(')
        && let Some(stop) = target.find(|c: char| c == ')' || is_space(c))
        && stop > 0
        && target[stop..].starts_with(')')
    {
        let link = Inline::Link { href: target[..stop].to_owned(), children: parse_inline(&after[..close]) };
        let end = i + 1 + close + 2 + stop + 1;
        return Some((link, end));
    }
    for mark in ['*', '_'] {
        if let Some((close, end)) = match_emphasis(s, i, mark) {
            return Some((Inline::Em(parse_inline(&s[i + 1..close])), end));
        }
    }
    None
}

/// Parses inline markup. Anything that is not a complete construct stays text.
pub fn parse_inline(src: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    let mut rest = src;
    while !rest.is_empty() {
        let found =
            rest.char_indices().find_map(|(i, _)| match_at(rest, i).map(|(node, end)| (i, node, end)));
        let Some((start, node, end)) = found else {
            out.push(Inline::Text(rest.to_owned()));
            break;
        };
        if start > 0 {
            out.push(Inline::Text(rest[..start].to_owned()));
        }
        out.push(node);
        rest = &rest[end..];
    }
    out
}

// ── blocks ──────────────────────────────────────────────────────────────────────────────────

/// Bytes of leading `\s` in `line`.
fn leading_space(line: &str) -> usize {
    line.len() - line.trim_start_matches(is_space).len()
}

/// Length of a run of `#` of 2 to 4 followed by a space, as in `#{2,4}\s`.
fn heading_marker(line: &str) -> Option<usize> {
    let hashes = line.len() - line.trim_start_matches('#').len();
    ((2..=4).contains(&hashes) && next_char(line, hashes).is_some_and(is_space)).then_some(hashes)
}

/// `^\s*[-*]\s+` (unordered) or `^\s*\d+\.\s+` (ordered): the marker's length in bytes.
fn list_marker(line: &str, ordered: bool) -> Option<usize> {
    let mut at = leading_space(line);
    if ordered {
        let digits = line[at..].len() - line[at..].trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits == 0 || !line[at + digits..].starts_with('.') {
            return None;
        }
        at += digits + 1;
    } else {
        if !line[at..].starts_with(['-', '*']) {
            return None;
        }
        at += 1;
    }
    let space = leading_space(&line[at..]);
    (space > 0).then_some(at + space)
}

fn parse_heading(line: &str) -> Option<Block> {
    let hashes = heading_marker(line)?;
    let text = js_trim(&line[hashes..]);
    (!text.is_empty()).then(|| Block::Heading { level: hashes as u8, text: text.to_owned() })
}

fn parse_directive(line: &str) -> Option<Block> {
    let rest = line.strip_prefix("::diagram{name=\"")?;
    let len = rest.len() - rest.trim_start_matches(|c: char| is_word(c) || c == '-').len();
    let tail = rest[len..].strip_prefix("\"}")?;
    (len > 0 && tail.chars().all(is_space)).then(|| Block::Diagram { name: rest[..len].to_owned() })
}

/// Lines that end a paragraph: `^(#{2,4}\s|::diagram|>|\s*[-*]\s|\s*\d+\.\s)`.
fn starts_block(line: &str) -> bool {
    heading_marker(line).is_some()
        || line.starts_with("::diagram")
        || line.starts_with('>')
        || list_marker(line, false).is_some()
        || list_marker(line, true).is_some()
}

/// `^\s{2,}\S`: an indented list continuation line.
fn is_continuation(line: &str) -> bool {
    line.chars().take_while(|c| is_space(*c)).count() >= 2 && !js_trim(line).is_empty()
}

/// Parses a document into blocks.
pub fn parse_markdown(src: &str) -> Vec<Block> {
    let normalised = src.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalised.split('\n').collect();
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if js_trim(line).is_empty() {
            i += 1;
            continue;
        }
        if let Some(block) = parse_heading(line).or_else(|| parse_directive(line)) {
            blocks.push(block);
            i += 1;
            continue;
        }
        let ordered = list_marker(line, true).is_some();
        if ordered || list_marker(line, false).is_some() {
            let mut items = Vec::new();
            while let Some(marker) = lines.get(i).and_then(|l| list_marker(l, ordered)) {
                let mut text = lines[i][marker..].to_owned();
                i += 1;
                while let Some(next) =
                    lines.get(i).filter(|l| is_continuation(l) && list_marker(l, ordered).is_none())
                {
                    text.push(' ');
                    text.push_str(js_trim(next));
                    i += 1;
                }
                items.push(parse_inline(&text));
            }
            blocks.push(Block::List { ordered, items });
            continue;
        }
        if line.starts_with('>') {
            let mut parts = Vec::new();
            while let Some(quoted) = lines.get(i).and_then(|l| l.strip_prefix('>')) {
                parts.push(quoted.strip_prefix(|c: char| is_space(c)).unwrap_or(quoted));
                i += 1;
            }
            blocks.push(Block::Quote(parse_inline(&parts.join(" "))));
            continue;
        }
        // The first line always belongs to the paragraph (the TS loop would spin forever on a line
        // such as `::diagram{bad}` that starts a block but does not parse as one).
        let mut para = vec![js_trim(line)];
        i += 1;
        while let Some(next) = lines.get(i).filter(|l| !js_trim(l).is_empty() && !starts_block(l)) {
            para.push(js_trim(next));
            i += 1;
        }
        blocks.push(Block::Paragraph(parse_inline(&para.join(" "))));
    }
    blocks
}

// ── helpers over the tree ───────────────────────────────────────────────────────────────────

/// The plain text of inline nodes.
pub fn inline_text(nodes: &[Inline]) -> String {
    let mut out = String::new();
    push_inline_text(nodes, &mut out);
    out
}

fn push_inline_text(nodes: &[Inline], out: &mut String) {
    for n in nodes {
        match n {
            Inline::Text(t) | Inline::Code(t) => out.push_str(t),
            Inline::Strong(c) | Inline::Em(c) | Inline::Link { children: c, .. } => push_inline_text(c, out),
        }
    }
}

/// The plain text of a block.
pub fn block_text(block: &Block) -> String {
    match block {
        Block::Heading { text, .. } => text.clone(),
        Block::Paragraph(c) | Block::Quote(c) => inline_text(c),
        Block::List { items, .. } => items.iter().map(|i| inline_text(i)).collect::<Vec<_>>().join(" "),
        Block::Diagram { .. } => String::new(),
    }
}

/// Every link in the document, in order.
pub fn collect_links(blocks: &[Block]) -> Vec<Link> {
    fn walk(nodes: &[Inline], out: &mut Vec<Link>) {
        for n in nodes {
            match n {
                Inline::Link { href, children } => {
                    out.push(Link { href: href.clone(), text: inline_text(children) });
                    walk(children, out);
                }
                Inline::Strong(c) | Inline::Em(c) => walk(c, out),
                Inline::Text(_) | Inline::Code(_) => {}
            }
        }
    }
    let mut out = Vec::new();
    for b in blocks {
        match b {
            Block::Paragraph(c) | Block::Quote(c) => walk(c, &mut out),
            Block::List { items, .. } => items.iter().for_each(|i| walk(i, &mut out)),
            Block::Heading { .. } | Block::Diagram { .. } => {}
        }
    }
    out
}

/// Plain prose of the document (headings excluded), for word counts and reading level.
pub fn prose_text(blocks: &[Block]) -> String {
    blocks
        .iter()
        .filter(|b| !matches!(b, Block::Heading { .. } | Block::Diagram { .. }))
        .map(block_text)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Counts `[A-Za-z0-9][A-Za-z0-9'’-]*` runs.
pub fn word_count(text: &str) -> usize {
    let mut count = 0;
    let mut in_word = false;
    for c in text.chars() {
        if in_word {
            in_word = c.is_ascii_alphanumeric() || matches!(c, '\'' | '’' | '-');
        } else if c.is_ascii_alphanumeric() {
            in_word = true;
            count += 1;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> Inline {
        Inline::Text(t.to_owned())
    }

    #[test]
    fn parses_bold_italic_code_and_links_nested_and_in_sequence() {
        assert_eq!(
            parse_inline("a **bold** and *italic* and `code`"),
            vec![
                text("a "),
                Inline::Strong(vec![text("bold")]),
                text(" and "),
                Inline::Em(vec![text("italic")]),
                text(" and "),
                Inline::Code("code".to_owned()),
            ]
        );
        assert_eq!(
            parse_inline("see [the filter](help:filter) now"),
            vec![
                text("see "),
                Inline::Link { href: "help:filter".to_owned(), children: vec![text("the filter")] },
                text(" now"),
            ]
        );
        assert_eq!(
            parse_inline("**[cutoff](help:filter-cutoff)**"),
            vec![Inline::Strong(vec![Inline::Link {
                href: "help:filter-cutoff".to_owned(),
                children: vec![text("cutoff")]
            }])]
        );
    }

    #[test]
    fn leaves_stray_asterisks_underscores_and_brackets_alone() {
        let src = "2 * 3 = 6 and snake_case_name and [not a link]";
        assert_eq!(inline_text(&parse_inline(src)), src);
        assert_eq!(parse_inline("_under_ score"), vec![Inline::Em(vec![text("under")]), text(" score")]);
    }

    #[test]
    fn never_produces_markup_from_angle_brackets() {
        let src = "<script>alert(1)</script>";
        assert_eq!(parse_inline(src), vec![text(src)]);
    }

    const DOC: &str = "## What it is

A short **intro** that
wraps over two lines.

- first [term](term:harmonic)
- second
  continues here

1. one
2. two

> a quote

::diagram{name=\"harmonics\"}

### Detail
";

    #[test]
    fn splits_into_headings_paragraphs_lists_quotes_and_diagrams() {
        let blocks = parse_markdown(DOC);
        let kinds: Vec<&str> = blocks
            .iter()
            .map(|b| match b {
                Block::Heading { .. } => "heading",
                Block::Paragraph(_) => "paragraph",
                Block::List { .. } => "list",
                Block::Quote(_) => "quote",
                Block::Diagram { .. } => "diagram",
            })
            .collect();
        assert_eq!(kinds, ["heading", "paragraph", "list", "list", "quote", "diagram", "heading"]);
        assert_eq!(blocks[0], Block::Heading { level: 2, text: "What it is".to_owned() });
        assert_eq!(blocks[5], Block::Diagram { name: "harmonics".to_owned() });
        assert_eq!(blocks[6], Block::Heading { level: 3, text: "Detail".to_owned() });
    }

    #[test]
    fn joins_wrapped_lines_and_list_continuations() {
        let blocks = parse_markdown(DOC);
        assert_eq!(prose_text(&blocks[1..2]), "A short intro that wraps over two lines.");
        let Block::List { ordered, items } = &blocks[2] else { panic!("expected a list") };
        assert!(!ordered);
        assert_eq!(items.len(), 2);
        assert_eq!(inline_text(&items[1]), "second continues here");
        assert!(matches!(blocks[3], Block::List { ordered: true, .. }));
    }

    #[test]
    fn collects_links_in_document_order() {
        assert_eq!(
            collect_links(&parse_markdown(DOC)),
            vec![Link { href: "term:harmonic".to_owned(), text: "term".to_owned() }]
        );
    }

    #[test]
    fn prose_text_leaves_out_headings_and_word_count_counts_words() {
        assert!(!prose_text(&parse_markdown(DOC)).contains("What it is"));
        assert_eq!(word_count("It's a well-known thing, 3 times."), 6);
    }

    #[test]
    fn handles_windows_line_endings_and_empty_input() {
        let blocks = parse_markdown("## A\r\n\r\ntext\r\n");
        assert!(matches!(blocks.as_slice(), [Block::Heading { .. }, Block::Paragraph(_)]));
        assert_eq!(parse_markdown(""), Vec::new());
    }

    #[test]
    fn a_broken_directive_becomes_a_paragraph_instead_of_hanging() {
        assert_eq!(parse_markdown("::diagram{bad}"), vec![Block::Paragraph(vec![text("::diagram{bad}")])]);
    }
}
