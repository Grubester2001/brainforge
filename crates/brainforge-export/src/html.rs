//! Standalone HTML export: one file with its styles inline, images as data URIs and
//! Mermaid diagrams as SVG images, so it opens anywhere without the vault.

use std::collections::HashMap;
use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use brainforge_markdown::{
    Alignment, Block, BlockKind, CodeTheme, Destination, Document, Inline, InlineKind, Link,
    Subpath, highlight_code, parse_document, render_mermaid, sanitize_html,
};

use crate::{
    MAX_EMBED_DEPTH, Resolver, image_format_of, lone_embed, plain_text, property_text, slug,
    target_text,
};

/// Styles of the exported page: light, readable, print-friendly.
const STYLE: &str = "\
body{margin:0;background:#fff;color:#222;font:16px/1.6 system-ui,-apple-system,'Segoe UI',\
Ubuntu,sans-serif}\
article{max-width:46rem;margin:0 auto;padding:2rem 1.5rem}\
h1,h2,h3,h4,h5,h6{line-height:1.25;margin:1.6em 0 .5em}\
h1.title{margin-top:0}\
a{color:#5a49d6}\
.internal-link{color:#5a49d6}\
.tag{color:#5a49d6;background:#efecfd;border-radius:1em;padding:0 .45em}\
code,pre{font-family:ui-monospace,Menlo,Consolas,'Hack',monospace;font-size:.9em}\
code{background:#f3f3f3;border-radius:3px;padding:.1em .3em}\
pre{background:#f6f6f6;border-radius:6px;padding:.8em 1em;overflow:auto}\
pre code{background:none;padding:0}\
mark{background:#fff3a3}\
blockquote{margin:1em 0;padding:0 1em;border-left:3px solid #ccc;color:#555}\
table{border-collapse:collapse;margin:1em 0}\
th,td{border:1px solid #ddd;padding:.35em .7em}\
th{background:#f6f6f6}\
img{max-width:100%}\
.properties{font-size:.9em;color:#555;margin-bottom:1.5em}\
.properties th{text-align:left;background:none;font-weight:600}\
.callout{margin:1em 0;padding:.6em 1em;border-left:4px solid #448aff;background:#eef4ff;\
border-radius:4px}\
.callout-title{font-weight:600;margin-bottom:.3em}\
.callout-warning,.callout-caution,.callout-attention{border-color:#ff9100;background:#fff4e5}\
.callout-danger,.callout-error,.callout-bug,.callout-failure{border-color:#ff5252;\
background:#ffeded}\
.callout-tip,.callout-success,.callout-check,.callout-done{border-color:#00bfa5;\
background:#e6f8f5}\
.callout-question,.callout-help,.callout-faq{border-color:#c09000;background:#fdf6dd}\
.callout-quote,.callout-cite{border-color:#9e9e9e;background:#f4f4f4}\
li.task{list-style:none;margin-left:-1.3em}\
.embed{border-left:3px solid #ddd;padding-left:1em;margin:1em 0}\
.math{font-family:ui-monospace,Consolas,monospace}\
.footnote{font-size:.9em;color:#555}\
.diagram{text-align:center}";

/// Export a note as a standalone HTML page.
///
/// # Arguments
///
/// * `title` - The note's name, shown as the page title and first heading
/// * `markdown` - The note's text
/// * `resolver` - Finds embedded images and notes
///
/// # Returns
///
/// The whole HTML document
///
/// # Examples
///
/// ```
/// use brainforge_export::{NoResolver, html::to_html};
///
/// let page = to_html("Plan", "Some **bold** text", &NoResolver);
/// assert!(page.contains("<strong>bold</strong>"));
/// ```
pub fn to_html(title: &str, markdown: &str, resolver: &dyn Resolver) -> String {
    let document = parse_document(markdown);
    let mut writer = HtmlWriter {
        resolver,
        out: String::with_capacity(markdown.len() * 2 + STYLE.len() + 256),
        slugs: HashMap::new(),
        depth: 0,
    };
    let title = escape(title);
    let _ = write!(
        writer.out,
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>{title}</title>\n<style>{STYLE}</style>\n</head>\n<body>\n<article>\n\
         <h1 class=\"title\">{title}</h1>\n"
    );
    writer.properties(&document);
    writer.blocks(document.blocks());
    writer.out.push_str("</article>\n</body>\n</html>\n");
    writer.out
}

/// Escape text for HTML content and attribute values.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// A data URI holding `bytes`.
fn data_uri(mime: &str, bytes: &[u8]) -> String {
    format!("data:{mime};base64,{}", BASE64.encode(bytes))
}

/// Builds the page; embedded notes are written into the same output.
struct HtmlWriter<'a> {
    resolver: &'a dyn Resolver,
    out: String,
    /// Anchors used so far, to keep repeated headings' anchors unique.
    slugs: HashMap<String, usize>,
    /// How many embedded notes deep the writer is.
    depth: usize,
}

impl HtmlWriter<'_> {
    fn properties(&mut self, document: &Document) {
        let Some(frontmatter) = document.frontmatter() else {
            return;
        };
        let properties = frontmatter.properties();
        if properties.is_empty() {
            return;
        }
        self.out.push_str("<table class=\"properties\">\n");
        for property in properties {
            let value = property_text(property.value());
            let _ = writeln!(
                self.out,
                "<tr><th>{}</th><td>{}</td></tr>",
                escape(property.key()),
                escape(&value)
            );
        }
        self.out.push_str("</table>\n");
    }

    fn blocks(&mut self, blocks: &[Block]) {
        for block in blocks {
            self.block(block);
        }
    }

    fn block(&mut self, block: &Block) {
        match block.kind() {
            BlockKind::Paragraph(inlines) => match lone_embed(inlines) {
                Some(link) => self.block_embed(link),
                None => {
                    self.out.push_str("<p>");
                    self.inlines(inlines);
                    self.out.push_str("</p>\n");
                }
            },
            BlockKind::Heading { level, content } => {
                let anchor = self.unique_slug(&plain_text(content));
                let _ = write!(self.out, "<h{level} id=\"{}\">", escape(&anchor));
                self.inlines(content);
                let _ = writeln!(self.out, "</h{level}>");
            }
            BlockKind::Quote(children) => {
                self.out.push_str("<blockquote>\n");
                self.blocks(children);
                self.out.push_str("</blockquote>\n");
            }
            BlockKind::Callout(callout) => {
                // Only letters, digits and `-` reach the class name.
                let kind: String = callout
                    .kind()
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                    .collect();
                let _ = write!(
                    self.out,
                    "<div class=\"callout callout-{kind}\">\n<div class=\"callout-title\">"
                );
                if callout.title().is_empty() {
                    let mut name = kind.clone();
                    if let Some(first) = name.get_mut(0..1) {
                        first.make_ascii_uppercase();
                    }
                    self.out.push_str(&escape(&name));
                } else {
                    self.inlines(callout.title());
                }
                self.out.push_str("</div>\n");
                self.blocks(callout.body());
                self.out.push_str("</div>\n");
            }
            BlockKind::List { start, items } => {
                match start {
                    Some(1) => self.out.push_str("<ol>\n"),
                    Some(first) => {
                        let _ = writeln!(self.out, "<ol start=\"{first}\">");
                    }
                    None => self.out.push_str("<ul>\n"),
                }
                for item in items {
                    match item.checked() {
                        Some(done) => {
                            let checked = if done { " checked" } else { "" };
                            let _ = write!(
                                self.out,
                                "<li class=\"task\"><input type=\"checkbox\" disabled{checked}> "
                            );
                        }
                        None => self.out.push_str("<li>"),
                    }
                    // A tight item's single paragraph is written without `<p>`.
                    match item.blocks() {
                        [only] => match only.kind() {
                            BlockKind::Paragraph(inlines) if lone_embed(inlines).is_none() => {
                                self.inlines(inlines);
                            }
                            _ => self.block(only),
                        },
                        blocks => self.blocks(blocks),
                    }
                    self.out.push_str("</li>\n");
                }
                self.out.push_str(if start.is_some() {
                    "</ol>\n"
                } else {
                    "</ul>\n"
                });
            }
            BlockKind::Code { language, code } => self.code(language.as_deref(), code),
            BlockKind::Table(table) => {
                let align = |column: usize| match table.alignments().get(column) {
                    Some(Alignment::Left) => " style=\"text-align:left\"",
                    Some(Alignment::Center) => " style=\"text-align:center\"",
                    Some(Alignment::Right) => " style=\"text-align:right\"",
                    Some(Alignment::None) | None => "",
                };
                self.out.push_str("<table>\n<thead><tr>");
                for (column, cell) in table.header().iter().enumerate() {
                    let _ = write!(self.out, "<th{}>", align(column));
                    self.inlines(cell);
                    self.out.push_str("</th>");
                }
                self.out.push_str("</tr></thead>\n<tbody>\n");
                for row in table.rows() {
                    self.out.push_str("<tr>");
                    for (column, cell) in row.iter().enumerate() {
                        let _ = write!(self.out, "<td{}>", align(column));
                        self.inlines(cell);
                        self.out.push_str("</td>");
                    }
                    self.out.push_str("</tr>\n");
                }
                self.out.push_str("</tbody>\n</table>\n");
            }
            BlockKind::Rule => self.out.push_str("<hr>\n"),
            BlockKind::Html(html) => {
                self.out.push_str(&sanitize_html(html));
                self.out.push('\n');
            }
            BlockKind::Footnote { label, blocks } => {
                let _ = writeln!(
                    self.out,
                    "<div class=\"footnote\" id=\"fn-{}\"><sup>{}</sup>",
                    escape(&slug(label)),
                    escape(label)
                );
                self.blocks(blocks);
                self.out.push_str("</div>\n");
            }
        }
    }

    /// A heading's anchor, numbered if an earlier heading had the same one.
    fn unique_slug(&mut self, text: &str) -> String {
        let base = slug(text);
        let count = self.slugs.entry(base.clone()).or_insert(0);
        *count += 1;
        if *count == 1 {
            base
        } else {
            format!("{base}-{}", *count - 1)
        }
    }

    fn code(&mut self, language: Option<&str>, code: &str) {
        if language == Some("mermaid")
            && let Ok(svg) = render_mermaid(code, CodeTheme::Light)
        {
            // As an image, so nothing in the SVG can run as part of the page.
            let _ = writeln!(
                self.out,
                "<p class=\"diagram\"><img alt=\"Diagram\" src=\"{}\"></p>",
                data_uri("image/svg+xml", svg.as_bytes())
            );
            return;
        }
        self.out.push_str("<pre><code>");
        let spans = language.and_then(|language| highlight_code(code, language, CodeTheme::Light));
        match spans {
            Some(spans) => {
                for span in spans {
                    let Some(text) = code.get(span.range()) else {
                        continue;
                    };
                    let [red, green, blue, _] = span.color();
                    let _ = write!(
                        self.out,
                        "<span style=\"color:#{red:02x}{green:02x}{blue:02x}{}{}\">{}</span>",
                        if span.is_bold() {
                            ";font-weight:bold"
                        } else {
                            ""
                        },
                        if span.is_italic() {
                            ";font-style:italic"
                        } else {
                            ""
                        },
                        escape(text)
                    );
                }
            }
            None => self.out.push_str(&escape(code)),
        }
        self.out.push_str("</code></pre>\n");
    }

    /// An embed that stands alone in its paragraph: an image, or an embedded note
    /// written in place.
    fn block_embed(&mut self, link: &Link) {
        if let Destination::Internal {
            target, subpath, ..
        } = link.destination()
            && image_format_of(target).is_none()
            && self.depth < MAX_EMBED_DEPTH
            && let Some(markdown) = self.resolver.note(&target_text(target, subpath.as_ref()))
        {
            let document = parse_document(&markdown);
            self.out.push_str("<div class=\"embed\">\n");
            self.depth += 1;
            self.blocks(document.blocks());
            self.depth -= 1;
            self.out.push_str("</div>\n");
            return;
        }
        self.out.push_str("<p>");
        self.inline_link(link);
        self.out.push_str("</p>\n");
    }

    fn inlines(&mut self, inlines: &[Inline]) {
        for inline in inlines {
            self.inline(inline);
        }
    }

    fn wrapped(&mut self, tag: &str, children: &[Inline]) {
        let _ = write!(self.out, "<{tag}>");
        self.inlines(children);
        let _ = write!(self.out, "</{tag}>");
    }

    fn inline(&mut self, inline: &Inline) {
        match inline.kind() {
            InlineKind::Text(text) => self.out.push_str(&escape(text)),
            InlineKind::Code(code) => {
                let _ = write!(self.out, "<code>{}</code>", escape(code));
            }
            InlineKind::Emphasis(children) => self.wrapped("em", children),
            InlineKind::Strong(children) => self.wrapped("strong", children),
            InlineKind::Strikethrough(children) => self.wrapped("del", children),
            InlineKind::Highlight(children) => self.wrapped("mark", children),
            InlineKind::Link(link) => self.inline_link(link),
            InlineKind::Tag(tag) => {
                let _ = write!(self.out, "<span class=\"tag\">#{}</span>", escape(tag));
            }
            InlineKind::Math { tex, display } => {
                let tag = if *display { "div" } else { "span" };
                let _ = write!(self.out, "<{tag} class=\"math\">{}</{tag}>", escape(tex));
            }
            InlineKind::FootnoteRef(label) => {
                let _ = write!(
                    self.out,
                    "<sup><a href=\"#fn-{}\">{}</a></sup>",
                    escape(&slug(label)),
                    escape(label)
                );
            }
            InlineKind::SoftBreak => self.out.push('\n'),
            InlineKind::HardBreak => self.out.push_str("<br>\n"),
            InlineKind::Html(html) => self.out.push_str(&sanitize_html(html)),
        }
    }

    fn inline_link(&mut self, link: &Link) {
        match link.destination() {
            Destination::External(url) => {
                if link.is_embed() {
                    let _ = write!(
                        self.out,
                        "<img alt=\"{}\" src=\"{}\">",
                        escape(&plain_text(link.content())),
                        escape(url)
                    );
                    return;
                }
                let _ = write!(self.out, "<a href=\"{}\">", escape(url));
                self.inlines(link.content());
                self.out.push_str("</a>");
            }
            Destination::Internal {
                target, subpath, ..
            } => {
                if link.is_embed()
                    && let Some(format) = image_format_of(target)
                    && let Some(image) = self.resolver.image(target)
                {
                    let _ = write!(
                        self.out,
                        "<img alt=\"{}\" src=\"{}\">",
                        escape(target),
                        data_uri(format.mime(), &image.bytes)
                    );
                    return;
                }
                // A heading of this note is a working anchor; other notes are not in
                // the exported file, so their links stay as styled text.
                match (target.is_empty(), subpath) {
                    (true, Some(Subpath::Heading(heading))) => {
                        let _ = write!(
                            self.out,
                            "<a class=\"internal-link\" href=\"#{}\">",
                            escape(&slug(heading))
                        );
                        self.inlines(link.content());
                        self.out.push_str("</a>");
                    }
                    _ => {
                        self.out.push_str("<span class=\"internal-link\">");
                        self.inlines(link.content());
                        self.out.push_str("</span>");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Image, ImageFormat};

    /// A resolver with one image and one note.
    struct Vault;

    impl Resolver for Vault {
        fn image(&self, target: &str) -> Option<Image> {
            (target == "dot.png").then(|| Image {
                format: ImageFormat::Png,
                bytes: vec![1, 2, 3],
            })
        }

        fn note(&self, target: &str) -> Option<String> {
            match target {
                "Inner" => Some("Inner **text** ![[Inner]]".to_owned()),
                "Loop" => Some("![[Loop]]".to_owned()),
                _ => None,
            }
        }
    }

    #[test]
    fn blocks_and_inlines_become_html() {
        // Arrange
        let markdown = "---\ntags: [a, b]\n---\n## Intro\n\nSee [[#Intro|top]], \
                        [web](https://x.y/?a=1&b=2), [[Other]] and #tag.\n\n\
                        - [x] done\n- plain\n\n> [!tip]\n> Hint <script>bad()</script>\n\n\
                        | A | B |\n|:-|-:|\n| 1 | 2 |\n";

        // Act
        let page = to_html("My <Note>", markdown, &Vault);

        // Assert
        assert!(page.contains("<title>My &lt;Note&gt;</title>"));
        assert!(page.contains("<tr><th>tags</th><td>a, b</td></tr>"));
        assert!(page.contains("<h2 id=\"intro\">Intro</h2>"));
        assert!(page.contains("<a class=\"internal-link\" href=\"#intro\">top</a>"));
        assert!(page.contains("<a href=\"https://x.y/?a=1&amp;b=2\">web</a>"));
        assert!(page.contains("<span class=\"internal-link\">Other</span>"));
        assert!(page.contains("<span class=\"tag\">#tag</span>"));
        assert!(page.contains("<input type=\"checkbox\" disabled checked> done</li>"));
        assert!(page.contains("<div class=\"callout callout-tip\">"));
        assert!(page.contains("<div class=\"callout-title\">Tip</div>"));
        assert!(!page.contains("<script>"));
        assert!(page.contains("<th style=\"text-align:left\">A</th>"));
        assert!(page.contains("<td style=\"text-align:right\">2</td>"));
    }

    #[test]
    fn embeds_inline_images_and_notes_up_to_a_depth() {
        // Act
        let page = to_html(
            "N",
            "![[dot.png]]\n\n![[Inner]]\n\n![[Loop]]\n\n![[gone.png]]",
            &Vault,
        );

        // Assert
        assert!(page.contains("src=\"data:image/png;base64,AQID\""));
        assert!(page.contains("<div class=\"embed\">\n<p>Inner <strong>text</strong>"));
        // `Inner` embeds itself mid-sentence (shown as a link); `Loop` stops at the limit.
        assert_eq!(
            page.matches("<div class=\"embed\">").count(),
            1 + MAX_EMBED_DEPTH
        );
        assert!(page.contains("<span class=\"internal-link\">gone.png</span>"));
    }

    #[test]
    fn code_is_highlighted_and_repeated_headings_get_unique_anchors() {
        // Act
        let page = to_html(
            "N",
            "# A\n# A\n```rust\nfn main() {}\n```\n```\n<x>\n```",
            &Vault,
        );

        // Assert
        assert!(page.contains("<h1 id=\"a\">") && page.contains("<h1 id=\"a-1\">"));
        assert!(page.contains("<span style=\"color:#"));
        assert!(page.contains("<pre><code>&lt;x&gt;\n</code></pre>"));
    }

    #[test]
    fn mermaid_diagrams_become_svg_images() {
        // Act
        let page = to_html("N", "```mermaid\ngraph TD\nA-->B\n```", &Vault);

        // Assert
        assert!(page.contains("<img alt=\"Diagram\" src=\"data:image/svg+xml;base64,"));
    }
}
