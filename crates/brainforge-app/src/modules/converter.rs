//! Format converter: rewrite Markdown from other apps (Bear, Roam, Zettelkasten tools,
//! plain Markdown editors) into Obsidian's dialect.
//!
//! Code blocks, inline code and frontmatter are never changed. Links are found with
//! the Markdown parser, so only real links are rewritten.

use std::ops::Range;

use brainforge_markdown::{
    Block, BlockKind, Destination, Inline, InlineKind, Link, LinkKind, Subpath, parse_document,
};

/// Which conversions to make.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Conversions {
    /// Bear `::text::` and Roam `^^text^^` to `==text==`.
    pub highlights: bool,
    /// Roam `{{[[TODO]]}}` and `{{[[DONE]]}}` to `- [ ]` and `- [x]`.
    pub roam_tasks: bool,
    /// Roam `#[[multi word tag]]` to `#multi-word-tag`.
    pub roam_tags: bool,
    /// `[text](Note.md)` links to vault files to `[[Note|text]]`.
    pub markdown_links: bool,
    /// Zettelkasten `[[202001011200]]` links to `[[202001011200 Full title]]`.
    pub zettelkasten: bool,
}

impl Conversions {
    /// True if at least one conversion is chosen.
    pub fn any(self) -> bool {
        self.highlights
            || self.roam_tasks
            || self.roam_tags
            || self.markdown_links
            || self.zettelkasten
    }
}

/// What the converter needs to know about the vault.
pub trait LinkLookup {
    /// The wikilink target for a Markdown link destination (decoded, as written, e.g.
    /// `Folder/Note.md`), if it points at a file in the vault.
    fn wikilink_target(&self, destination: &str) -> Option<String>;

    /// The full name of the one note whose name starts with this Zettelkasten ID.
    fn zettel_name(&self, id: &str) -> Option<String>;
}

/// A converted note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Converted {
    /// The new text.
    pub text: String,
    /// How many places changed.
    pub changes: usize,
}

/// Shortest run of digits treated as a Zettelkasten ID.
const MIN_ZETTEL_DIGITS: usize = 6;

/// Convert a note.
///
/// # Arguments
///
/// * `text` - The note's Markdown
/// * `conversions` - What to convert
/// * `links` - Vault lookups for link conversions
///
/// # Returns
///
/// The new text, or `None` if nothing changed
///
/// # Examples
///
/// ```
/// use brainforge_app::modules::converter::{Conversions, LinkLookup, convert};
///
/// struct NoLinks;
/// impl LinkLookup for NoLinks {
///     fn wikilink_target(&self, _: &str) -> Option<String> { None }
///     fn zettel_name(&self, _: &str) -> Option<String> { None }
/// }
///
/// let conversions = Conversions { highlights: true, ..Conversions::default() };
/// let converted = convert("a ::key:: point, `::code::`", conversions, &NoLinks);
/// assert_eq!(converted.map(|c| c.text).as_deref(), Some("a ==key== point, `::code::`"));
/// ```
pub fn convert(text: &str, conversions: Conversions, links: &dyn LinkLookup) -> Option<Converted> {
    if !conversions.any() {
        return None;
    }
    let document = parse_document(text);
    let mut scan = Scan {
        source: text,
        conversions,
        links,
        protected: Vec::new(),
        replacements: Vec::new(),
    };
    if let Some(span) = document.frontmatter_span() {
        scan.protected.push(span);
    }
    scan.blocks(document.blocks());
    // Everything the text conversions must skip, in order: code, frontmatter and the
    // links being replaced.
    let mut skipped: Vec<(Range<usize>, Option<String>)> = scan
        .protected
        .into_iter()
        .map(|range| (range, None))
        .chain(
            scan.replacements
                .into_iter()
                .map(|(range, text)| (range, Some(text))),
        )
        .collect();
    skipped.sort_by_key(|(range, _)| range.start);
    let mut output = String::with_capacity(text.len());
    let mut changes = 0;
    let mut position = 0;
    for (range, replacement) in skipped {
        if range.start < position {
            continue;
        }
        changes += convert_prose(&text[position..range.start], conversions, &mut output);
        match replacement {
            Some(new) => {
                output.push_str(&new);
                changes += 1;
            }
            None => output.push_str(&text[range.clone()]),
        }
        position = range.end;
    }
    changes += convert_prose(&text[position..], conversions, &mut output);
    (changes > 0).then_some(Converted {
        text: output,
        changes,
    })
}

/// Collects code to protect and links to replace.
struct Scan<'a> {
    source: &'a str,
    conversions: Conversions,
    links: &'a dyn LinkLookup,
    protected: Vec<Range<usize>>,
    replacements: Vec<(Range<usize>, String)>,
}

impl Scan<'_> {
    fn blocks(&mut self, blocks: &[Block]) {
        for block in blocks {
            match block.kind() {
                BlockKind::Paragraph(inlines)
                | BlockKind::Heading {
                    content: inlines, ..
                } => {
                    self.inlines(inlines);
                }
                BlockKind::Quote(children)
                | BlockKind::Footnote {
                    blocks: children, ..
                } => {
                    self.blocks(children);
                }
                BlockKind::Callout(callout) => {
                    self.inlines(callout.title());
                    self.blocks(callout.body());
                }
                BlockKind::List { items, .. } => {
                    for item in items {
                        self.blocks(item.blocks());
                    }
                }
                BlockKind::Table(table) => {
                    for cell in table.header().iter().chain(table.rows().iter().flatten()) {
                        self.inlines(cell);
                    }
                }
                BlockKind::Code { .. } | BlockKind::Html(_) => self.protected.push(block.span()),
                BlockKind::Rule => {}
            }
        }
    }

    fn inlines(&mut self, inlines: &[Inline]) {
        for inline in inlines {
            match inline.kind() {
                InlineKind::Code(_) | InlineKind::Math { .. } | InlineKind::Html(_) => {
                    self.protected.push(inline.span());
                }
                InlineKind::Emphasis(children)
                | InlineKind::Strong(children)
                | InlineKind::Strikethrough(children)
                | InlineKind::Highlight(children) => self.inlines(children),
                InlineKind::Link(link) => {
                    if let Some(new) = self.link(link, inline.span()) {
                        self.replacements.push((inline.span(), new));
                    }
                }
                InlineKind::Text(_)
                | InlineKind::Tag(_)
                | InlineKind::FootnoteRef(_)
                | InlineKind::SoftBreak
                | InlineKind::HardBreak => {}
            }
        }
    }

    /// The new text of a link, if a conversion applies to it.
    fn link(&self, link: &Link, span: Range<usize>) -> Option<String> {
        let Destination::Internal {
            kind,
            target,
            subpath,
        } = link.destination()
        else {
            return None;
        };
        let written = self.source.get(span)?;
        match kind {
            LinkKind::Markdown if self.conversions.markdown_links => {
                let wikilink = self.links.wikilink_target(target)?;
                let subpath = match subpath {
                    Some(Subpath::Heading(heading)) => format!("#{heading}"),
                    Some(Subpath::Block(block)) => format!("#^{block}"),
                    None => String::new(),
                };
                if link.is_embed() {
                    return Some(format!("![[{wikilink}{subpath}]]"));
                }
                // The link text as written (formatting kept), if it differs.
                let label = match (link.content().first(), link.content().last()) {
                    (Some(first), Some(last)) => self
                        .source
                        .get(first.span().start..last.span().end)
                        .unwrap_or(""),
                    _ => "",
                };
                Some(if label.is_empty() || label == wikilink {
                    format!("[[{wikilink}{subpath}]]")
                } else {
                    format!("[[{wikilink}{subpath}|{label}]]")
                })
            }
            LinkKind::Wiki
                if self.conversions.zettelkasten
                    && target.len() >= MIN_ZETTEL_DIGITS
                    && target.bytes().all(|byte| byte.is_ascii_digit()) =>
            {
                let name = self.links.zettel_name(target)?;
                Some(written.replacen(&format!("[[{target}"), &format!("[[{name}"), 1))
            }
            LinkKind::Markdown | LinkKind::Wiki => None,
        }
    }
}

/// Apply the text conversions to prose (no code or links in it); returns the count.
fn convert_prose(text: &str, conversions: Conversions, output: &mut String) -> usize {
    let mut current = std::borrow::Cow::Borrowed(text);
    let mut changes = 0;
    if conversions.highlights {
        for delimiter in ["::", "^^"] {
            if let Some((new, count)) = replace_delimited(&current, delimiter, "==") {
                current = new.into();
                changes += count;
            }
        }
    }
    if conversions.roam_tasks
        && let Some((new, count)) = replace_roam_tasks(&current)
    {
        current = new.into();
        changes += count;
    }
    if conversions.roam_tags
        && let Some((new, count)) = replace_roam_tags(&current)
    {
        current = new.into();
        changes += count;
    }
    output.push_str(&current);
    changes
}

/// True for characters that may stand next to a delimiter on its outer side.
fn is_boundary(character: Option<char>) -> bool {
    character.is_none_or(|c| c.is_whitespace() || c.is_ascii_punctuation())
}

/// Replace `<delimiter>text<delimiter>` pairs with `replacement` delimiters. A pair
/// must stand at word boundaries, hug its text (no inner spaces at the ends) and stay on
/// one line, so `std::fs::read` or `2^^3` are left alone.
fn replace_delimited(text: &str, delimiter: &str, replacement: &str) -> Option<(String, usize)> {
    let mut output = String::new();
    let mut count = 0;
    let mut rest = text;
    let mut consumed = 0;
    while let Some(open) = rest.find(delimiter) {
        let before = text[..consumed + open].chars().next_back();
        let inner_start = open + delimiter.len();
        let first = rest[inner_start..].chars().next();
        let valid_open = is_boundary(before) && first.is_some_and(|c| !c.is_whitespace());
        let close = valid_open
            .then(|| {
                let line_end = rest[inner_start..]
                    .find('\n')
                    .map_or(rest.len(), |end| inner_start + end);
                rest[inner_start..line_end]
                    .find(delimiter)
                    .map(|offset| inner_start + offset)
            })
            .flatten()
            .filter(|&close| {
                let last = rest[..close].chars().next_back();
                let after = rest[close + delimiter.len()..].chars().next();
                close > inner_start
                    && last.is_some_and(|c| !c.is_whitespace())
                    && is_boundary(after)
            });
        match close {
            Some(close) => {
                output.push_str(&rest[..open]);
                output.push_str(replacement);
                output.push_str(&rest[inner_start..close]);
                output.push_str(replacement);
                count += 1;
                let next = close + delimiter.len();
                consumed += next;
                rest = &rest[next..];
            }
            None => {
                let next = inner_start;
                output.push_str(&rest[..next]);
                consumed += next;
                rest = &rest[next..];
            }
        }
    }
    output.push_str(rest);
    (count > 0).then_some((output, count))
}

/// Roam task markers to Markdown checkboxes; a marker that starts a line becomes a
/// list item.
fn replace_roam_tasks(text: &str) -> Option<(String, usize)> {
    const MARKERS: [(&str, &str); 4] = [
        ("{{[[TODO]]}}", "[ ]"),
        ("{{TODO}}", "[ ]"),
        ("{{[[DONE]]}}", "[x]"),
        ("{{DONE}}", "[x]"),
    ];
    if !text.contains("{{") {
        return None;
    }
    let mut count = 0;
    let lines: Vec<String> = text
        .split_inclusive('\n')
        .map(|line| {
            let mut line = line.to_owned();
            for (marker, checkbox) in MARKERS {
                while let Some(at) = line.find(marker) {
                    let before = &line[..at];
                    let starts_line = before.trim().is_empty();
                    let checkbox = if starts_line {
                        format!("- {checkbox}")
                    } else {
                        checkbox.to_owned()
                    };
                    line.replace_range(at..at + marker.len(), &checkbox);
                    count += 1;
                }
            }
            line
        })
        .collect();
    (count > 0).then(|| (lines.concat(), count))
}

/// Roam `#[[multi word tag]]` to `#multi-word-tag`.
fn replace_roam_tags(text: &str) -> Option<(String, usize)> {
    let mut output = String::new();
    let mut count = 0;
    let mut rest = text;
    while let Some(open) = rest.find("#[[") {
        let inner = &rest[open + 3..];
        let Some(close) = inner
            .find("]]")
            .filter(|&close| !inner[..close].contains('\n'))
        else {
            output.push_str(&rest[..open + 3]);
            rest = inner;
            continue;
        };
        output.push_str(&rest[..open]);
        output.push('#');
        output.push_str(
            &inner[..close]
                .split_whitespace()
                .collect::<Vec<_>>()
                .join("-"),
        );
        count += 1;
        rest = &inner[close + 2..];
    }
    output.push_str(rest);
    (count > 0).then_some((output, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A vault with `Notes/Plan.md`, `photo.png` and Zettelkasten note `202001011200 Idea`.
    struct Vault;

    impl LinkLookup for Vault {
        fn wikilink_target(&self, destination: &str) -> Option<String> {
            match destination {
                "Notes/Plan.md" | "Notes/Plan" => Some("Notes/Plan".to_owned()),
                "photo.png" => Some("photo.png".to_owned()),
                _ => None,
            }
        }

        fn zettel_name(&self, id: &str) -> Option<String> {
            (id == "202001011200").then(|| "202001011200 Idea".to_owned())
        }
    }

    fn all() -> Conversions {
        Conversions {
            highlights: true,
            roam_tasks: true,
            roam_tags: true,
            markdown_links: true,
            zettelkasten: true,
        }
    }

    fn converted(text: &str) -> String {
        convert(text, all(), &Vault).map_or_else(|| text.to_owned(), |done| done.text)
    }

    #[test]
    fn highlights_convert_only_at_word_boundaries() {
        assert_eq!(
            converted("a ::big:: and ^^bold idea^^."),
            "a ==big== and ==bold idea==."
        );
        assert_eq!(
            converted("std::fs::read and 2^^3^^4"),
            "std::fs::read and 2^^3^^4"
        );
        assert_eq!(
            converted(":: spaced :: and ::open\nline::"),
            ":: spaced :: and ::open\nline::"
        );
    }

    #[test]
    fn roam_tasks_and_tags_convert() {
        assert_eq!(
            converted("{{[[TODO]]}} call\n- {{[[DONE]]}} write #[[big  project]]\n"),
            "- [ ] call\n- [x] write #big-project\n"
        );
    }

    #[test]
    fn links_to_vault_files_become_wikilinks() {
        assert_eq!(
            converted(
                "[the plan](Notes/Plan.md#Goals), [Notes/Plan](Notes/Plan.md), ![x](photo.png), [web](https://a.b), [gone](Gone.md)"
            ),
            "[[Notes/Plan#Goals|the plan]], [[Notes/Plan]], ![[photo.png]], [web](https://a.b), [gone](Gone.md)"
        );
        assert_eq!(
            converted("see [[202001011200|this]] and [[2020]]"),
            "see [[202001011200 Idea|this]] and [[2020]]"
        );
    }

    #[test]
    fn code_and_frontmatter_are_left_alone() {
        // Arrange
        let text =
            "---\nnote: ::yaml::\n---\n`::x::` ::y::\n\n```\n::z:: [a](Notes/Plan.md)\n```\n";

        // Act
        let result = convert(text, all(), &Vault).expect("one change");

        // Assert
        assert_eq!(
            result.text,
            "---\nnote: ::yaml::\n---\n`::x::` ==y==\n\n```\n::z:: [a](Notes/Plan.md)\n```\n"
        );
        assert_eq!(result.changes, 1);
    }

    #[test]
    fn unchosen_conversions_change_nothing() {
        let only_tags = Conversions {
            roam_tags: true,
            ..Conversions::default()
        };
        assert_eq!(convert("::a:: [p](Notes/Plan.md)", only_tags, &Vault), None);
        assert_eq!(convert("::a::", Conversions::default(), &Vault), None);
    }
}
