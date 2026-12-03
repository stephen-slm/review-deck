//! GitHub-flavoured Markdown rendered as GPUI elements.
//!
//! Source is parsed once into a small [`MdBlock`] tree (with code blocks highlighted), which
//! render functions turn into elements each frame. Styling follows the React app's
//! `markdownComponents.tsx`: links open in the browser, images are bordered and rounded, and
//! `<details>` is a bordered disclosure. Other raw HTML is stripped to its text, except `<br>`,
//! `<img>` and simple inline formatting tags.

use std::sync::Arc;

use gpui::{
    App, Div, ElementId, FontStyle, FontWeight, InteractiveText, SharedString, StrikethroughStyle,
    StyledText, TextRun, UnderlineStyle, Window, div, font, img, prelude::*, px, rgb,
};
use gpui_component::{Icon, IconName, Sizable};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::syntax::{self, Span};
use crate::theme::{ActiveTheme, CODE_FONT, CODE_TEXT_SIZE, ColorTheme, Palette, UI_FONT_FAMILY};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MdInline {
    /// Hard breaks are `\n` inside the text.
    Text {
        text: String,
        style: InlineStyle,
    },
    Image {
        url: String,
        alt: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MdAlign {
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MdListItem {
    /// `Some` for task-list items.
    pub checked: Option<bool>,
    pub blocks: Vec<MdBlock>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MdBlock {
    Heading {
        level: u8,
        content: Vec<MdInline>,
    },
    Paragraph(Vec<MdInline>),
    Code {
        /// Index into [`Markdown`]'s highlights, assigned at parse time.
        index: usize,
        language: Option<String>,
        code: String,
    },
    List {
        /// The first number of an ordered list.
        start: Option<u64>,
        items: Vec<MdListItem>,
    },
    Quote(Vec<MdBlock>),
    Table {
        alignments: Vec<MdAlign>,
        header: Vec<Vec<MdInline>>,
        rows: Vec<Vec<Vec<MdInline>>>,
    },
    Rule,
    Details {
        /// Stable identity for the open/closed state, assigned at parse time.
        id: usize,
        summary: Vec<MdInline>,
        body: Vec<MdBlock>,
    },
}

/// Parsed, highlighted Markdown, cheap to clone and render.
#[derive(Clone, Default)]
pub struct Markdown {
    blocks: Arc<Vec<MdBlock>>,
    /// Highlights of each code block, indexed by `MdBlock::Code::index`.
    code: Arc<Vec<Vec<Vec<Span>>>>,
}

impl Markdown {
    pub fn parse(source: &str) -> Self {
        let blocks = parse(source);
        let mut code = Vec::new();
        collect_code(&blocks, &mut code);
        code.sort_by_key(|(index, _)| *index);
        let code = code.into_iter().map(|(_, spans)| spans).collect();
        Self {
            blocks: Arc::new(blocks),
            code: Arc::new(code),
        }
    }

    pub fn blocks(&self) -> &[MdBlock] {
        &self.blocks
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}

fn collect_code(blocks: &[MdBlock], out: &mut Vec<(usize, Vec<Vec<Span>>)>) {
    for block in blocks {
        match block {
            MdBlock::Code {
                index,
                language,
                code,
            } => {
                let hint = language.as_deref().unwrap_or("txt");
                out.push((*index, syntax::highlight_lines(hint, code.split('\n'))));
            }
            MdBlock::List { items, .. } => {
                for item in items {
                    collect_code(&item.blocks, out);
                }
            }
            MdBlock::Quote(blocks) | MdBlock::Details { body: blocks, .. } => {
                collect_code(blocks, out)
            }
            _ => {}
        }
    }
}

pub fn parse(source: &str) -> Vec<MdBlock> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_FOOTNOTES;
    let mut builder = Builder::default();
    for event in Parser::new_ext(source, options) {
        builder.event(event);
    }
    builder.finish()
}

// ---------------------------------------------------------------------------------------------
// Parsing

enum Frame {
    Root(Vec<MdBlock>),
    Quote(Vec<MdBlock>),
    List {
        start: Option<u64>,
        items: Vec<MdListItem>,
    },
    Item {
        checked: Option<bool>,
        blocks: Vec<MdBlock>,
    },
    Details {
        id: usize,
        summary: Vec<MdInline>,
        blocks: Vec<MdBlock>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InlineTarget {
    Paragraph,
    /// Text outside a paragraph, such as a tight list item's or raw HTML's.
    Implicit,
    Heading(u8),
    Cell,
    Summary,
}

#[derive(Default)]
struct TableBuilder {
    alignments: Vec<MdAlign>,
    header: Vec<Vec<MdInline>>,
    rows: Vec<Vec<Vec<MdInline>>>,
    row: Vec<Vec<MdInline>>,
}

struct Builder {
    frames: Vec<Frame>,
    target: Option<InlineTarget>,
    inlines: Vec<MdInline>,
    bold: usize,
    italic: usize,
    strike: usize,
    code: usize,
    links: Vec<String>,
    image: Option<(String, String)>,
    code_block: Option<(Option<String>, String)>,
    table: Option<TableBuilder>,
    html_block: Option<String>,
    code_count: usize,
    details_count: usize,
}

impl Default for Builder {
    fn default() -> Self {
        Self {
            frames: vec![Frame::Root(Vec::new())],
            target: None,
            inlines: Vec::new(),
            bold: 0,
            italic: 0,
            strike: 0,
            code: 0,
            links: Vec::new(),
            image: None,
            code_block: None,
            table: None,
            html_block: None,
            code_count: 0,
            details_count: 0,
        }
    }
}

impl Builder {
    fn event(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => {
                if let Some((_, code)) = &mut self.code_block {
                    code.push_str(&text);
                } else if let Some((_, alt)) = &mut self.image {
                    alt.push_str(&text);
                } else {
                    self.push_text(&text);
                }
            }
            Event::Code(text) => {
                self.code += 1;
                self.push_text(&text);
                self.code -= 1;
            }
            Event::SoftBreak => self.push_text(" "),
            Event::HardBreak => self.push_text("\n"),
            Event::Rule => self.push_block(MdBlock::Rule),
            Event::TaskListMarker(checked) => {
                if let Some(Frame::Item { checked: slot, .. }) = self.frames.last_mut() {
                    *slot = Some(checked);
                }
            }
            Event::Html(html) => match &mut self.html_block {
                Some(buffer) => buffer.push_str(&html),
                None => self.html(&html, true),
            },
            Event::InlineHtml(html) => self.html(&html, false),
            Event::FootnoteReference(label) => self.push_text(&format!("[{label}]")),
            Event::InlineMath(text) | Event::DisplayMath(text) => self.push_text(&text),
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph => {
                self.finish_inline();
                self.target = Some(InlineTarget::Paragraph);
            }
            Tag::Heading { level, .. } => {
                self.finish_inline();
                self.target = Some(InlineTarget::Heading(level as u8));
            }
            Tag::BlockQuote(_) => {
                self.finish_inline();
                self.frames.push(Frame::Quote(Vec::new()));
            }
            Tag::CodeBlock(kind) => {
                self.finish_inline();
                let language = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split(|c: char| c.is_whitespace() || c == ',' || c == '{')
                        .next()
                        .filter(|lang| !lang.is_empty())
                        .map(str::to_owned),
                    CodeBlockKind::Indented => None,
                };
                self.code_block = Some((language, String::new()));
            }
            Tag::HtmlBlock => {
                self.finish_inline();
                self.html_block = Some(String::new());
            }
            Tag::List(start) => {
                self.finish_inline();
                self.frames.push(Frame::List {
                    start,
                    items: Vec::new(),
                });
            }
            Tag::Item => {
                self.finish_inline();
                self.frames.push(Frame::Item {
                    checked: None,
                    blocks: Vec::new(),
                });
            }
            Tag::FootnoteDefinition(label) => {
                self.finish_inline();
                self.push_text(&format!("[{label}] "));
            }
            Tag::Table(alignments) => {
                self.finish_inline();
                self.table = Some(TableBuilder {
                    alignments: alignments
                        .into_iter()
                        .map(|alignment| match alignment {
                            Alignment::None => MdAlign::None,
                            Alignment::Left => MdAlign::Left,
                            Alignment::Center => MdAlign::Center,
                            Alignment::Right => MdAlign::Right,
                        })
                        .collect(),
                    ..Default::default()
                });
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(table) = &mut self.table {
                    table.row.clear();
                }
            }
            Tag::TableCell => {
                self.inlines.clear();
                self.target = Some(InlineTarget::Cell);
            }
            Tag::Emphasis => self.italic += 1,
            Tag::Strong => self.bold += 1,
            Tag::Strikethrough => self.strike += 1,
            Tag::Link { dest_url, .. } => self.links.push(dest_url.to_string()),
            Tag::Image { dest_url, .. } => self.image = Some((dest_url.to_string(), String::new())),
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Heading(_) => self.finish_inline(),
            TagEnd::BlockQuote(_) => {
                self.finish_inline();
                if let Some(Frame::Quote(blocks)) =
                    self.pop_frame_if(|f| matches!(f, Frame::Quote(_)))
                {
                    self.push_block(MdBlock::Quote(blocks));
                }
            }
            TagEnd::CodeBlock => {
                if let Some((language, mut code)) = self.code_block.take() {
                    if code.ends_with('\n') {
                        code.pop();
                    }
                    let index = self.code_count;
                    self.code_count += 1;
                    self.push_block(MdBlock::Code {
                        index,
                        language,
                        code,
                    });
                }
            }
            TagEnd::HtmlBlock => {
                if let Some(html) = self.html_block.take() {
                    self.html(&html, true);
                    self.finish_implicit();
                }
            }
            TagEnd::List(_) => {
                self.finish_inline();
                if let Some(Frame::List { start, items }) =
                    self.pop_frame_if(|f| matches!(f, Frame::List { .. }))
                {
                    self.push_block(MdBlock::List { start, items });
                }
            }
            TagEnd::Item => {
                self.finish_inline();
                // Unclosed `<details>` inside the item end with it.
                while matches!(self.frames.last(), Some(Frame::Details { .. })) {
                    self.close_details();
                }
                if let Some(Frame::Item { checked, blocks }) =
                    self.pop_frame_if(|f| matches!(f, Frame::Item { .. }))
                    && let Some(Frame::List { items, .. }) = self.frames.last_mut()
                {
                    items.push(MdListItem { checked, blocks });
                }
            }
            TagEnd::TableCell => {
                let cell = std::mem::take(&mut self.inlines);
                self.target = None;
                if let Some(table) = &mut self.table {
                    table.row.push(cell);
                }
            }
            TagEnd::TableHead => {
                if let Some(table) = &mut self.table {
                    table.header = std::mem::take(&mut table.row);
                }
            }
            TagEnd::TableRow => {
                if let Some(table) = &mut self.table {
                    let row = std::mem::take(&mut table.row);
                    table.rows.push(row);
                }
            }
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    self.push_block(MdBlock::Table {
                        alignments: table.alignments,
                        header: table.header,
                        rows: table.rows,
                    });
                }
            }
            TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
            TagEnd::Link => {
                self.links.pop();
            }
            TagEnd::Image => {
                if let Some((url, alt)) = self.image.take() {
                    self.push_inline(MdInline::Image { url, alt });
                }
            }
            TagEnd::FootnoteDefinition => self.finish_inline(),
            _ => {}
        }
    }

    fn finish(mut self) -> Vec<MdBlock> {
        self.finish_inline();
        while self.frames.len() > 1 {
            match self.frames.pop() {
                Some(Frame::Details {
                    id,
                    summary,
                    blocks,
                }) => self.push_block(MdBlock::Details {
                    id,
                    summary,
                    body: blocks,
                }),
                Some(Frame::Quote(blocks)) => self.push_block(MdBlock::Quote(blocks)),
                Some(Frame::Item { checked, blocks }) => {
                    if let Some(Frame::List { items, .. }) = self.frames.last_mut() {
                        items.push(MdListItem { checked, blocks });
                    }
                }
                Some(Frame::List { start, items }) => {
                    self.push_block(MdBlock::List { start, items })
                }
                Some(Frame::Root(_)) | None => {}
            }
        }
        match self.frames.pop() {
            Some(Frame::Root(blocks)) => blocks,
            _ => Vec::new(),
        }
    }

    fn pop_frame_if(&mut self, test: impl Fn(&Frame) -> bool) -> Option<Frame> {
        // Close `<details>` left open inside the container being closed.
        while matches!(self.frames.last(), Some(Frame::Details { .. }))
            && !self.frames.last().is_some_and(&test)
        {
            self.close_details();
        }
        if self.frames.last().is_some_and(test) {
            self.frames.pop()
        } else {
            None
        }
    }

    fn style(&self) -> InlineStyle {
        InlineStyle {
            bold: self.bold > 0,
            italic: self.italic > 0,
            strike: self.strike > 0,
            code: self.code > 0,
            link: self.links.last().cloned(),
        }
    }

    fn ensure_target(&mut self) {
        if self.target.is_none() {
            self.target = Some(InlineTarget::Implicit);
        }
    }

    fn push_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.ensure_target();
        let style = self.style();
        if let Some(MdInline::Text {
            text: last,
            style: last_style,
        }) = self.inlines.last_mut()
            && *last_style == style
        {
            last.push_str(text);
            return;
        }
        self.inlines.push(MdInline::Text {
            text: text.to_owned(),
            style,
        });
    }

    fn push_inline(&mut self, inline: MdInline) {
        self.ensure_target();
        self.inlines.push(inline);
    }

    fn push_block(&mut self, block: MdBlock) {
        self.finish_implicit();
        match self.frames.last_mut() {
            Some(
                Frame::Root(blocks)
                | Frame::Quote(blocks)
                | Frame::Item { blocks, .. }
                | Frame::Details { blocks, .. },
            ) => blocks.push(block),
            // Only items belong directly in a list; anything else starts one.
            Some(Frame::List { items, .. }) => items.push(MdListItem {
                checked: None,
                blocks: vec![block],
            }),
            None => {}
        }
    }

    fn finish_implicit(&mut self) {
        if self.target == Some(InlineTarget::Implicit) {
            self.finish_inline();
        }
    }

    /// Ends the open paragraph, heading or summary, emitting it if it has content.
    fn finish_inline(&mut self) {
        let Some(target) = self.target.take() else {
            return;
        };
        let mut content = std::mem::take(&mut self.inlines);
        trim_inlines(&mut content);
        match target {
            InlineTarget::Paragraph | InlineTarget::Implicit => {
                if !content.is_empty() {
                    self.push_block(MdBlock::Paragraph(content));
                }
            }
            InlineTarget::Heading(level) => self.push_block(MdBlock::Heading { level, content }),
            InlineTarget::Summary => self.set_summary(content),
            InlineTarget::Cell => self.inlines = content,
        }
    }

    fn set_summary(&mut self, content: Vec<MdInline>) {
        if let Some(Frame::Details { summary, .. }) = self.frames.last_mut() {
            summary.extend(content);
        }
    }

    fn close_details(&mut self) {
        self.finish_inline();
        if let Some(Frame::Details {
            id,
            summary,
            blocks,
        }) = self.frames.pop_if(|f| matches!(f, Frame::Details { .. }))
        {
            self.push_block(MdBlock::Details {
                id,
                summary,
                body: blocks,
            });
        }
    }

    /// Raw HTML: keeps text and `<br>`/`<img>`/`<details>`, strips every other tag.
    fn html(&mut self, html: &str, block: bool) {
        let mut rest = html;
        while !rest.is_empty() {
            if let Some(comment) = rest.strip_prefix("<!--") {
                rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
                continue;
            }
            if rest.starts_with('<')
                && let Some(end) = rest.find('>')
            {
                self.html_tag(&rest[1..end], block);
                rest = &rest[end + 1..];
                continue;
            }
            let end = rest
                .char_indices()
                .skip(1)
                .find(|(_, c)| *c == '<')
                .map_or(rest.len(), |(i, _)| i);
            let text = &rest[..end];
            rest = &rest[end..];
            let mut text = decode_entities(text);
            if block {
                text = collapse_whitespace(&text);
                if self.target.is_none() || self.inlines.is_empty() {
                    text = text.trim_start().to_owned();
                }
            }
            if !text.is_empty() {
                self.push_text(&text);
            }
        }
    }

    fn html_tag(&mut self, tag: &str, block: bool) {
        let closing = tag.starts_with('/');
        let tag = tag.trim_start_matches('/').trim_end_matches('/');
        let name_end = tag.find(|c: char| c.is_whitespace()).unwrap_or(tag.len());
        let name = tag[..name_end].to_ascii_lowercase();
        let attributes = &tag[name_end..];
        match (name.as_str(), closing) {
            ("br", _) => self.push_text("\n"),
            ("details", false) => {
                self.finish_inline();
                let id = self.details_count;
                self.details_count += 1;
                self.frames.push(Frame::Details {
                    id,
                    summary: Vec::new(),
                    blocks: Vec::new(),
                });
            }
            ("details", true) => {
                if matches!(self.frames.last(), Some(Frame::Details { .. })) {
                    self.close_details();
                }
            }
            ("summary", false) => {
                self.finish_inline();
                self.target = Some(InlineTarget::Summary);
            }
            ("summary", true) => {
                if self.target == Some(InlineTarget::Summary) {
                    self.finish_inline();
                }
            }
            ("img", false) => {
                if let Some(url) = attribute(attributes, "src") {
                    let alt = attribute(attributes, "alt").unwrap_or_default();
                    self.push_inline(MdInline::Image { url, alt });
                }
            }
            ("a", false) => self
                .links
                .push(attribute(attributes, "href").unwrap_or_default()),
            ("a", true) => {
                self.links.pop();
            }
            ("b" | "strong", false) => self.bold += 1,
            ("b" | "strong", true) => self.bold = self.bold.saturating_sub(1),
            ("i" | "em", false) => self.italic += 1,
            ("i" | "em", true) => self.italic = self.italic.saturating_sub(1),
            ("s" | "del" | "strike", false) => self.strike += 1,
            ("s" | "del" | "strike", true) => self.strike = self.strike.saturating_sub(1),
            ("code" | "kbd", false) => self.code += 1,
            ("code" | "kbd", true) => self.code = self.code.saturating_sub(1),
            ("hr", _) if block => self.push_block(MdBlock::Rule),
            (
                "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "li"
                | "table" | "tr" | "blockquote" | "pre",
                _,
            ) if block => self.finish_implicit(),
            _ => {}
        }
    }
}

fn trim_inlines(content: &mut Vec<MdInline>) {
    if let Some(MdInline::Text { text, .. }) = content.first_mut() {
        *text = text.trim_start().to_owned();
    }
    if let Some(MdInline::Text { text, .. }) = content.last_mut() {
        *text = text.trim_end().to_owned();
    }
    content.retain(|inline| !matches!(inline, MdInline::Text { text, .. } if text.is_empty()));
}

fn attribute(attributes: &str, name: &str) -> Option<String> {
    let lower = attributes.to_ascii_lowercase();
    let mut search = 0;
    while let Some(found) = lower[search..].find(name) {
        let start = search + found;
        search = start + name.len();
        let before_ok = start == 0 || lower.as_bytes()[start - 1].is_ascii_whitespace();
        let after = lower[search..].trim_start();
        if !before_ok || !after.starts_with('=') {
            continue;
        }
        let value_start = attributes.len() - after.len() + 1;
        let value = attributes[value_start..].trim_start();
        let (quote, body) = match value.chars().next() {
            Some(q @ ('"' | '\'')) => (Some(q), &value[1..]),
            _ => (None, value),
        };
        let end = match quote {
            Some(q) => body.find(q).unwrap_or(body.len()),
            None => body.find(char::is_whitespace).unwrap_or(body.len()),
        };
        return Some(decode_entities(&body[..end]));
    }
    None
}

fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    text.replace("&nbsp;", "\u{a0}")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() && c != '\u{a0}' {
            space = true;
        } else {
            if space {
                out.push(' ');
                space = false;
            }
            out.push(c);
        }
    }
    if space {
        out.push(' ');
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Rendering

/// Renders `markdown`; `id` must be unique among the window's markdown views.
pub fn render_markdown(
    markdown: &Markdown,
    id: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let theme = cx
        .try_global::<ActiveTheme>()
        .copied()
        .unwrap_or_default()
        .0;
    let mut renderer = Renderer {
        markdown,
        id: id.into(),
        next_id: 0,
        p: Palette::new(theme),
        theme,
    };
    renderer.blocks(markdown.blocks(), window, cx)
}

struct Renderer<'a> {
    markdown: &'a Markdown,
    id: SharedString,
    next_id: u64,
    p: Palette,
    theme: ColorTheme,
}

impl<'a> Renderer<'a> {
    fn element_id(&mut self) -> ElementId {
        self.next_id += 1;
        ElementId::NamedInteger(self.id.clone(), self.next_id)
    }

    fn blocks(&mut self, blocks: &[MdBlock], window: &mut Window, cx: &mut App) -> Div {
        let mut container = div().flex().flex_col().gap(px(10.)).min_w_0();
        for block in blocks {
            container = container.child(self.block(block, window, cx));
        }
        container
    }

    fn block(&mut self, block: &MdBlock, window: &mut Window, cx: &mut App) -> Div {
        let p = self.p;
        match block {
            MdBlock::Paragraph(content) => self.inlines(content, FontWeight::NORMAL),
            MdBlock::Heading { level, content } => {
                let size = match level {
                    1 => 20.,
                    2 => 17.,
                    3 => 15.,
                    _ => 13.,
                };
                self.inlines(content, FontWeight::SEMIBOLD)
                    .text_size(px(size))
                    .when(*level <= 2, |el| {
                        el.pb(px(4.)).border_b_1().border_color(p.border_subtle)
                    })
            }
            MdBlock::Code { index, code, .. } => {
                let markdown: &'a Markdown = self.markdown;
                let highlights = markdown.code.get(*index).map(Vec::as_slice);
                let index = *index;
                self.code(code, highlights.unwrap_or(&[]))
                    .debug_selector(move || format!("md-code-{index}"))
            }
            MdBlock::List { start, items } => {
                let mut list = div().flex().flex_col().gap(px(4.));
                for (index, item) in items.iter().enumerate() {
                    let marker = match (item.checked, start) {
                        (Some(checked), _) => checkbox(checked, p),
                        (None, Some(start)) => div()
                            .text_color(p.muted)
                            .child(format!("{}.", start + index as u64)),
                        (None, None) => div().text_color(p.muted).child("•"),
                    };
                    list = list.child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(
                                div()
                                    .min_w(px(16.))
                                    .flex_shrink_0()
                                    .flex()
                                    .justify_end()
                                    .child(marker),
                            )
                            .child(div().flex_1().min_w_0().child(self.blocks(
                                &item.blocks,
                                window,
                                cx,
                            ))),
                    );
                }
                list
            }
            MdBlock::Quote(blocks) => div()
                .pl_3()
                .border_l_2()
                .border_color(p.border)
                .text_color(p.muted)
                .child(self.blocks(blocks, window, cx)),
            MdBlock::Table {
                alignments,
                header,
                rows,
            } => self.table(alignments, header, rows),
            MdBlock::Rule => div().h(px(1.)).my(px(4.)).bg(p.border_subtle),
            MdBlock::Details { id, summary, body } => self.details(*id, summary, body, window, cx),
        }
    }

    fn details(
        &mut self,
        details_id: usize,
        summary: &[MdInline],
        body: &[MdBlock],
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let p = self.p;
        // IDs inside a disclosure live in its own namespace, so opening or closing it never
        // shifts the identity of anything rendered after it.
        let scope = SharedString::from(format!("{}/details-{details_id}", self.id));
        let id = ElementId::Name(scope.clone());
        let open = window.use_keyed_state(id.clone(), cx, |_, _| false);
        let is_open = *open.read(cx);
        let outer = (std::mem::replace(&mut self.id, scope), self.next_id);
        self.next_id = 0;
        let summary = if summary.is_empty() {
            div().child("Details")
        } else {
            self.inlines(summary, FontWeight::MEDIUM)
        };
        let body = is_open.then(|| self.blocks(body, window, cx));
        (self.id, self.next_id) = outer;
        div()
            .rounded_md()
            .border_1()
            .border_color(p.border)
            .child(
                div()
                    .id(id)
                    .debug_selector(move || format!("md-details-{details_id}"))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .cursor_pointer()
                    .font_weight(FontWeight::MEDIUM)
                    .hover(move |style| style.bg(p.raised))
                    .on_click(move |_, _, cx| {
                        open.update(cx, |open, cx| {
                            *open = !*open;
                            cx.notify();
                        })
                    })
                    .child(
                        Icon::new(if is_open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .xsmall()
                        .text_color(p.muted),
                    )
                    .child(summary),
            )
            .when_some(body, |el, body| {
                el.child(
                    div()
                        .debug_selector(move || format!("md-details-body-{details_id}"))
                        .px_3()
                        .pb_2()
                        .child(body),
                )
            })
    }

    fn code(&mut self, code: &str, highlights: &[Vec<Span>]) -> Div {
        let p = self.p;
        let id = self.element_id();
        let lines = code.split('\n').enumerate().map(|(index, line)| {
            let spans = highlights.get(index).map(Vec::as_slice).unwrap_or(&[]);
            code_line(line, spans, p, self.theme)
        });
        div().child(
            div()
                .id(id)
                .overflow_x_scroll()
                .rounded_md()
                .border_1()
                .border_color(p.border_subtle)
                .bg(p.canvas)
                .p_3()
                .font_family(CODE_FONT.family.clone())
                .text_size(px(CODE_TEXT_SIZE))
                .line_height(px(18.))
                .whitespace_nowrap()
                .flex()
                .flex_col()
                .children(lines),
        )
    }

    fn table(
        &mut self,
        alignments: &[MdAlign],
        header: &[Vec<MdInline>],
        rows: &[Vec<Vec<MdInline>>],
    ) -> Div {
        let p = self.p;
        let mut table = div()
            .flex()
            .flex_col()
            .rounded_md()
            .border_1()
            .border_color(p.border)
            .overflow_hidden();
        let header_row = self.table_row(header, alignments, FontWeight::SEMIBOLD);
        table = table.child(header_row.bg(p.raised));
        for row in rows {
            let row = self.table_row(row, alignments, FontWeight::NORMAL);
            table = table.child(row.border_t_1().border_color(p.border_subtle));
        }
        table
    }

    fn table_row(
        &mut self,
        cells: &[Vec<MdInline>],
        alignments: &[MdAlign],
        weight: FontWeight,
    ) -> Div {
        let p = self.p;
        let mut row = div().flex();
        for (index, cell) in cells.iter().enumerate() {
            let content = self.inlines(cell, weight);
            let content = match alignments.get(index) {
                Some(MdAlign::Center) => content.text_center(),
                Some(MdAlign::Right) => content.text_right(),
                _ => content,
            };
            row = row.child(
                div()
                    .flex_1()
                    .flex_basis(px(0.))
                    .min_w_0()
                    .px_2()
                    .py(px(6.))
                    .when(index > 0, |el| {
                        el.border_l_1().border_color(p.border_subtle)
                    })
                    .child(content),
            );
        }
        row
    }

    /// Text runs as one wrapping, clickable block; images break the text into a wrapping row.
    fn inlines(&mut self, content: &[MdInline], weight: FontWeight) -> Div {
        let p = self.p;
        let mut segments: Vec<Div> = Vec::new();
        let mut text_run: Vec<(&str, &InlineStyle)> = Vec::new();
        let has_images = content.iter().any(|i| matches!(i, MdInline::Image { .. }));
        for inline in content {
            match inline {
                MdInline::Text { text, style } => text_run.push((text, style)),
                MdInline::Image { url, alt } => {
                    if !text_run.is_empty() {
                        let id = self.element_id();
                        segments.push(div().child(styled_text(id, &text_run, weight, p)));
                        text_run.clear();
                    }
                    segments.push(image(url, alt, p));
                }
            }
        }
        if !text_run.is_empty() {
            let id = self.element_id();
            segments.push(div().child(styled_text(id, &text_run, weight, p)));
        }
        if has_images {
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .gap(px(4.))
                .children(segments)
        } else {
            div().children(segments)
        }
    }
}

fn styled_text(
    id: ElementId,
    runs: &[(&str, &InlineStyle)],
    weight: FontWeight,
    p: Palette,
) -> InteractiveText {
    let mut text = String::new();
    let mut text_runs = Vec::with_capacity(runs.len());
    let mut link_ranges: Vec<std::ops::Range<usize>> = Vec::new();
    let mut links = Vec::new();
    for (chunk, style) in runs {
        let start = text.len();
        text.push_str(chunk);
        let mut run_font = if style.code {
            CODE_FONT.clone()
        } else {
            font(UI_FONT_FAMILY)
        };
        run_font.weight = if style.bold {
            FontWeight::SEMIBOLD
        } else {
            weight
        };
        if style.italic {
            run_font.style = FontStyle::Italic;
        }
        text_runs.push(TextRun {
            len: chunk.len(),
            font: run_font,
            color: if style.link.is_some() {
                p.accent
            } else {
                p.text
            },
            background_color: style.code.then_some(p.raised),
            underline: style.link.as_ref().map(|_| UnderlineStyle {
                thickness: px(1.),
                color: None,
                wavy: false,
            }),
            strikethrough: style.strike.then_some(StrikethroughStyle {
                thickness: px(1.),
                color: None,
            }),
        });
        if let Some(link) = &style.link {
            match (link_ranges.last_mut(), links.last()) {
                (Some(range), Some(last)) if last == link && range.end == start => {
                    range.end = text.len();
                }
                _ => {
                    link_ranges.push(start..text.len());
                    links.push(link.clone());
                }
            }
        }
    }
    let styled = StyledText::new(text).with_runs(text_runs);
    InteractiveText::new(id, styled).on_click(link_ranges, move |index, _, cx| {
        if let Some(url) = links.get(index).filter(|url| is_openable_link(url)) {
            cx.open_url(url);
        }
    })
}

/// Only web and mail links leave the app; `file:`, `javascript:` and app schemes are ignored.
pub fn is_openable_link(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
}

fn code_line(line: &str, spans: &[Span], p: Palette, theme: ColorTheme) -> Div {
    if line.is_empty() {
        return div().child(" ");
    }
    let base = TextRun {
        len: 0,
        font: CODE_FONT.clone(),
        color: p.text,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let mut runs = Vec::new();
    let mut at = 0;
    for span in spans {
        // Highlights belong to this exact line; anything else must not split a character.
        if span.range.start < at
            || span.range.end > line.len()
            || !line.is_char_boundary(span.range.start)
            || !line.is_char_boundary(span.range.end)
        {
            continue;
        }
        if span.range.start > at {
            runs.push(TextRun {
                len: span.range.start - at,
                ..base.clone()
            });
        }
        runs.push(TextRun {
            len: span.range.len(),
            color: rgb(span.color(theme)).into(),
            ..base.clone()
        });
        at = span.range.end;
    }
    if at < line.len() {
        runs.push(TextRun {
            len: line.len() - at,
            ..base
        });
    }
    div().child(StyledText::new(line.to_owned()).with_runs(runs))
}

fn checkbox(checked: bool, p: Palette) -> Div {
    div()
        .mt(px(3.))
        .size(px(13.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .border_1()
        .border_color(if checked { p.accent } else { p.border })
        .when(checked, |el| {
            el.bg(p.accent)
                .child(Icon::new(IconName::Check).xsmall().text_color(p.background))
        })
}

/// The smallest a missing image's placeholder gets, so its label never wraps.
const IMAGE_PLACEHOLDER_MIN_W: f32 = 72.;

fn image(url: &str, alt: &str, p: Palette) -> Div {
    let url = SharedString::from(url.to_owned());
    let label = SharedString::from(if alt.trim().is_empty() {
        "image".to_owned()
    } else {
        alt.trim().to_owned()
    });
    let placeholder = move |loading: bool| {
        let label = label.clone();
        move || image_placeholder(label.clone(), loading, p).into_any_element()
    };
    // `flex_none`: in a wrapping row the image keeps its width instead of being squeezed
    // to nothing while it loads or after it fails.
    div().flex_none().max_w_full().child(
        img(url)
            .max_w_full()
            .rounded_md()
            .border_1()
            .border_color(p.border)
            .with_loading(placeholder(true))
            .with_fallback(placeholder(false)),
    )
}

/// The alt text (or "image") on one line beside an image icon, while an image loads or
/// after it failed.
fn image_placeholder(label: SharedString, loading: bool, p: Palette) -> Div {
    div()
        .debug_selector(move || {
            if loading {
                "md-image-loading".into()
            } else {
                "md-image-fallback".into()
            }
        })
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .min_w(px(IMAGE_PLACEHOLDER_MIN_W))
        .px_2()
        .py_1()
        .whitespace_nowrap()
        .overflow_hidden()
        .text_ellipsis()
        .text_color(p.muted)
        .text_size(px(12.))
        .child(
            Icon::new(IconName::Frame)
                .xsmall()
                .flex_none()
                .text_color(p.muted),
        )
        .child(div().min_w_0().truncate().child(label))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str) -> MdInline {
        MdInline::Text {
            text: value.into(),
            style: InlineStyle::default(),
        }
    }

    fn styled(value: &str, style: InlineStyle) -> MdInline {
        MdInline::Text {
            text: value.into(),
            style,
        }
    }

    #[test]
    fn github_flavoured_sample_parses_to_expected_blocks() {
        let source = "\
# Title

Some **bold**, _italic_, ~~gone~~ and `code` with a [link](https://example.com).

- one
- [x] done
  - nested
1. first

> quoted

```rust
fn main() {}
```

| A | B |
|:--|--:|
| 1 | 2 |

---

![alt text](https://img.example/a.png)
";
        let bold = InlineStyle {
            bold: true,
            ..Default::default()
        };
        let italic = InlineStyle {
            italic: true,
            ..Default::default()
        };
        let strike = InlineStyle {
            strike: true,
            ..Default::default()
        };
        let code = InlineStyle {
            code: true,
            ..Default::default()
        };
        let link = InlineStyle {
            link: Some("https://example.com".into()),
            ..Default::default()
        };
        assert_eq!(
            parse(source),
            vec![
                MdBlock::Heading {
                    level: 1,
                    content: vec![text("Title")]
                },
                MdBlock::Paragraph(vec![
                    text("Some "),
                    styled("bold", bold),
                    text(", "),
                    styled("italic", italic),
                    text(", "),
                    styled("gone", strike),
                    text(" and "),
                    styled("code", code),
                    text(" with a "),
                    styled("link", link),
                    text("."),
                ]),
                MdBlock::List {
                    start: None,
                    items: vec![
                        MdListItem {
                            checked: None,
                            blocks: vec![MdBlock::Paragraph(vec![text("one")])]
                        },
                        MdListItem {
                            checked: Some(true),
                            blocks: vec![
                                MdBlock::Paragraph(vec![text("done")]),
                                MdBlock::List {
                                    start: None,
                                    items: vec![MdListItem {
                                        checked: None,
                                        blocks: vec![MdBlock::Paragraph(vec![text("nested")])]
                                    }]
                                }
                            ]
                        },
                    ]
                },
                MdBlock::List {
                    start: Some(1),
                    items: vec![MdListItem {
                        checked: None,
                        blocks: vec![MdBlock::Paragraph(vec![text("first")])]
                    }]
                },
                MdBlock::Quote(vec![MdBlock::Paragraph(vec![text("quoted")])]),
                MdBlock::Code {
                    index: 0,
                    language: Some("rust".into()),
                    code: "fn main() {}".into()
                },
                MdBlock::Table {
                    alignments: vec![MdAlign::Left, MdAlign::Right],
                    header: vec![vec![text("A")], vec![text("B")]],
                    rows: vec![vec![vec![text("1")], vec![text("2")]]],
                },
                MdBlock::Rule,
                MdBlock::Paragraph(vec![MdInline::Image {
                    url: "https://img.example/a.png".into(),
                    alt: "alt text".into()
                }]),
            ]
        );
    }

    #[test]
    fn raw_html_keeps_breaks_details_and_images_and_strips_the_rest() {
        let source = "\
<!-- PR template
     comment -->
line one<br>line <span class=\"x\">two</span>

<details>
<summary>More &amp; more</summary>

Hidden **text**

</details>

<p align=\"center\"><img width=\"200\" src=\"https://img.example/b.png\" alt='logo'></p>
";
        let bold = InlineStyle {
            bold: true,
            ..Default::default()
        };
        assert_eq!(
            parse(source),
            vec![
                MdBlock::Paragraph(vec![text("line one\nline two")]),
                MdBlock::Details {
                    id: 0,
                    summary: vec![text("More & more")],
                    body: vec![MdBlock::Paragraph(vec![
                        text("Hidden "),
                        styled("text", bold)
                    ])],
                },
                MdBlock::Paragraph(vec![MdInline::Image {
                    url: "https://img.example/b.png".into(),
                    alt: "logo".into()
                }]),
            ]
        );
    }

    #[test]
    fn code_blocks_are_highlighted_in_render_order() {
        let markdown =
            Markdown::parse("- item\n\n  ```go\n  package main\n  ```\n\n```\nplain\n```\n");
        assert_eq!(markdown.code.len(), 2);
        assert!(!markdown.code[0][0].is_empty());
    }

    #[test]
    fn only_web_and_mail_links_open() {
        assert!(is_openable_link("https://github.com"));
        assert!(is_openable_link("HTTP://example.com"));
        assert!(is_openable_link("mailto:a@b.c"));
        assert!(!is_openable_link("file:///etc/passwd"));
        assert!(!is_openable_link("javascript:alert(1)"));
        assert!(!is_openable_link("vscode://open"));
        assert!(!is_openable_link("relative/path"));
    }

    struct Preview {
        markdown: Markdown,
    }

    impl Render for Preview {
        fn render(
            &mut self,
            window: &mut Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div()
                .size_full()
                .child(render_markdown(&self.markdown, "preview", window, cx))
        }
    }

    #[gpui::test]
    fn a_missing_image_shows_its_alt_text_on_one_line(cx: &mut gpui::TestAppContext) {
        // As GitHub's pasted pictures: HTML `<img>` in a paragraph, in a narrow column.
        let markdown = Markdown::parse(
            "Some text.\n\n<img width=\"1200\" alt=\"image\" src=\"https://github.com/user-attachments/assets/x\" />\n",
        );
        cx.update(crate::initialize_ui);
        let (_, cx) = cx.add_window_view(|_, _| Preview { markdown });
        cx.run_until_parked();
        // The test app has no HTTP client, so the image fails (or, until it does, loads).
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(500));
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let fallback = cx
            .debug_bounds("md-image-fallback")
            .or_else(|| cx.debug_bounds("md-image-loading"))
            .expect("the placeholder renders");
        assert!(
            fallback.size.width >= px(IMAGE_PLACEHOLDER_MIN_W),
            "{:?}",
            fallback.size
        );
        assert!(
            fallback.size.height < px(30.),
            "one line, not a character per line: {:?}",
            fallback.size
        );
    }

    #[gpui::test]
    fn toggling_details_keeps_later_code_highlights_and_state(cx: &mut gpui::TestAppContext) {
        let source = "\
<details>
<summary>First</summary>

```rust
let café = \"é—ü\";
```

</details>

```go
package main
```

<details>
<summary>Second</summary>

Body

</details>
";
        let markdown = Markdown::parse(source);
        let indices: Vec<_> = markdown
            .blocks()
            .iter()
            .filter_map(|block| match block {
                MdBlock::Details { id, body, .. } => Some((*id, body.len())),
                MdBlock::Code { index, .. } => Some((100 + *index, 0)),
                _ => None,
            })
            .collect();
        assert_eq!(indices, [(0, 1), (101, 0), (1, 1)]);
        // The Go block keeps its own highlights whichever disclosures are open.
        assert_eq!(markdown.code[1].len(), 1);
        assert!(
            markdown.code[1][0]
                .iter()
                .all(|span| span.range.end <= "package main".len())
        );

        cx.update(crate::initialize_ui);
        let (_, cx) = cx.add_window_view(|_, _| Preview { markdown });
        cx.run_until_parked();
        let first = cx.debug_bounds("md-details-0").unwrap();
        cx.simulate_click(first.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        // Opening the first disclosure renders its non-ASCII code and moves the second down,
        // but leaves the second closed.
        let second = cx.debug_bounds("md-details-1").unwrap();
        assert!(second.top() > first.bottom());
        cx.simulate_click(second.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        cx.simulate_click(first.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        let second_after = cx.debug_bounds("md-details-1").unwrap();
        assert!(
            second_after.top() < second.top(),
            "first closed again, second stays open"
        );
        // Debug bounds of unrendered elements linger, so check layout rather than absence:
        // the Go block sits right under the closed first header, the second body under its own.
        let go = cx.debug_bounds("md-code-1").unwrap();
        assert!(go.top() < first.bottom() + gpui::px(20.));
        let body = cx.debug_bounds("md-details-body-1").unwrap();
        assert_eq!(body.top(), second_after.bottom());
    }
}
