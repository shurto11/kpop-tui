//! ジャンルの説明（ブラウザ版で書く Markdown）を TUI の文字にする。
//!
//! ブラウザ版（`crate::markdown::to_html`）に合わせて、改行1つでも改行し、生の HTML は書いた文字のまま出す。
//! 見出し・太字・斜体・打ち消し線・コードは文字の飾りで、箇条書き・引用は行頭の記号で、表は列をそろえて出す。
//! リンクは押せないので、文字のあとに飛び先を薄く書く。

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
};
use unicode_width::UnicodeWidthStr;

/// Markdown を TUI の文字にする
pub fn to_text(markdown: &str) -> Text<'static> {
    let mut r = Renderer::default();
    for event in Parser::new_ext(markdown, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH) {
        r.event(event);
    }
    r.finish()
}

const DIM: Style = Style::new().fg(Color::DarkGray);
const CODE: Style = Style::new().fg(Color::LightMagenta);
const LINK: Style = Style::new().fg(Color::Blue).add_modifier(Modifier::UNDERLINED);

#[derive(Default)]
struct Renderer {
    lines: Vec<Line<'static>>,
    /// 書いている途中の行
    spans: Vec<Span<'static>>,
    /// 入れ子の飾り（太字の中の斜体など）
    styles: Vec<Style>,
    /// 入れ子の箇条書き。番号付きなら次の番号
    lists: Vec<Option<u64>>,
    /// 項目の最初の行に付ける記号（`• ` や `1. `）
    bullet: Option<String>,
    /// 項目に入ったばかり（最初の段落の前に空行を入れない）
    item_fresh: bool,
    quote: usize,
    in_code_block: bool,
    /// 次のブロックの前に空行を入れる
    need_blank: bool,
    /// リンク・画像の (飛び先, 文字)
    links: Vec<(String, String)>,
    table: Option<TableBuf>,
}

#[derive(Default)]
struct TableBuf {
    head: Vec<String>,
    rows: Vec<Vec<String>>,
    row: Vec<String>,
    cell: String,
}

impl Renderer {
    fn style(&self) -> Style {
        self.styles.last().copied().unwrap_or_default()
    }

    fn push_style(&mut self, style: Style) {
        let style = self.style().patch(style);
        self.styles.push(style);
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.text(&text, None),
            Event::Code(code) => self.text(&code, Some(CODE)),
            // 生の HTML は書いた文字のまま（ブラウザ版と同じ）
            Event::Html(raw) | Event::InlineHtml(raw) => self.text(&raw, None),
            Event::SoftBreak | Event::HardBreak => self.break_line(),
            Event::Rule => {
                self.start_block();
                self.lines.push(Line::from(Span::styled("─".repeat(24), DIM)));
                self.need_blank = true;
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph => {
                if self.item_fresh {
                    self.item_fresh = false;
                } else {
                    self.start_block();
                }
            }
            Tag::Heading { level, .. } => {
                self.start_block();
                let style = match level {
                    HeadingLevel::H1 => Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                    HeadingLevel::H2 => Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                    _ => Style::new().add_modifier(Modifier::BOLD),
                };
                self.push_style(style);
            }
            Tag::BlockQuote(_) => {
                self.start_block();
                self.quote += 1;
            }
            Tag::CodeBlock(kind) => {
                self.start_block();
                if let CodeBlockKind::Fenced(lang) = kind {
                    if !lang.is_empty() {
                        self.lines.push(Line::from(Span::styled(format!("  {lang}"), DIM)));
                    }
                }
                self.in_code_block = true;
                self.push_style(CODE);
            }
            Tag::HtmlBlock => self.start_block(),
            Tag::List(start) => {
                if self.lists.is_empty() {
                    self.start_block();
                } else {
                    self.flush_line();
                }
                self.lists.push(start);
            }
            Tag::Item => {
                self.flush_line();
                if self.need_blank {
                    self.lines.push(Line::default());
                    self.need_blank = false;
                }
                let depth = self.lists.len().saturating_sub(1);
                let marker = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        let marker = format!("{n}. ");
                        *n += 1;
                        marker
                    }
                    _ => "• ".to_string(),
                };
                self.bullet = Some(format!("{}{marker}", "  ".repeat(depth)));
                self.item_fresh = true;
            }
            Tag::Emphasis => self.push_style(Style::new().add_modifier(Modifier::ITALIC)),
            Tag::Strong => self.push_style(Style::new().add_modifier(Modifier::BOLD)),
            Tag::Strikethrough => self.push_style(Style::new().add_modifier(Modifier::CROSSED_OUT)),
            Tag::Link { dest_url, .. } => {
                self.links.push((dest_url.to_string(), String::new()));
                self.push_style(LINK);
            }
            Tag::Image { dest_url, .. } => {
                self.text("[img] ", Some(DIM));
                self.links.push((dest_url.to_string(), String::new()));
                self.push_style(LINK);
            }
            Tag::Table(_) => {
                self.start_block();
                self.table = Some(TableBuf::default());
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::HtmlBlock => {
                self.flush_line();
                self.need_blank = true;
            }
            TagEnd::Heading(_) => {
                self.flush_line();
                self.styles.pop();
                self.need_blank = true;
            }
            TagEnd::BlockQuote(_) => {
                self.flush_line();
                self.quote = self.quote.saturating_sub(1);
                self.need_blank = true;
            }
            TagEnd::CodeBlock => {
                self.flush_line();
                self.in_code_block = false;
                self.styles.pop();
                self.need_blank = true;
            }
            TagEnd::List(_) => {
                self.flush_line();
                self.lists.pop();
                self.need_blank = true;
            }
            TagEnd::Item => {
                self.flush_line();
                self.bullet = None;
                self.item_fresh = false;
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                self.styles.pop();
            }
            TagEnd::Link | TagEnd::Image => {
                self.styles.pop();
                if let Some((url, text)) = self.links.pop() {
                    if !url.is_empty() && url != text {
                        self.text(&format!(" ({url})"), Some(DIM));
                    }
                }
            }
            TagEnd::TableHead => {
                if let Some(t) = &mut self.table {
                    t.head = std::mem::take(&mut t.row);
                }
            }
            TagEnd::TableRow => {
                if let Some(t) = &mut self.table {
                    let row = std::mem::take(&mut t.row);
                    t.rows.push(row);
                }
            }
            TagEnd::TableCell => {
                if let Some(t) = &mut self.table {
                    let cell = std::mem::take(&mut t.cell);
                    t.row.push(cell.trim().to_string());
                }
            }
            TagEnd::Table => {
                if let Some(t) = self.table.take() {
                    self.push_table(t);
                }
                self.need_blank = true;
            }
            _ => {}
        }
    }

    /// 文字を足す。改行（コードブロック・HTML の中）で行を分ける
    fn text(&mut self, text: &str, style: Option<Style>) {
        if let Some(t) = &mut self.table {
            t.cell.push_str(text);
            return;
        }
        if let Some((_, link_text)) = self.links.last_mut() {
            link_text.push_str(text);
        }
        let style = style.map_or(self.style(), |s| self.style().patch(s));
        for (i, part) in text.split('\n').enumerate() {
            if i > 0 {
                self.break_line();
            }
            if !part.is_empty() {
                self.line_prefix();
                self.spans.push(Span::styled(part.replace('\t', "    "), style));
            }
        }
    }

    /// 行の頭（引用の縦線、箇条書きの記号か字下げ、コードの字下げ）。行の最初の文字の前に1回だけ付ける
    fn line_prefix(&mut self) {
        if !self.spans.is_empty() {
            return;
        }
        if self.quote > 0 {
            self.spans.push(Span::styled("│ ".repeat(self.quote), DIM));
        }
        if let Some(bullet) = self.bullet.take() {
            self.spans.push(Span::styled(bullet, Style::new().fg(Color::Yellow)));
        } else if !self.lists.is_empty() {
            self.spans.push(Span::raw("  ".repeat(self.lists.len())));
        }
        if self.in_code_block {
            self.spans.push(Span::raw("  "));
        }
    }

    /// 改行。空の行でも行の頭は付ける（コードブロックの空行など）
    fn break_line(&mut self) {
        self.line_prefix();
        let spans = std::mem::take(&mut self.spans);
        self.lines.push(Line::from(spans));
    }

    fn flush_line(&mut self) {
        if !self.spans.is_empty() {
            let spans = std::mem::take(&mut self.spans);
            self.lines.push(Line::from(spans));
        }
    }

    /// ブロックの始まり。前のブロックとの間を1行空ける
    fn start_block(&mut self) {
        self.flush_line();
        if self.need_blank && !self.lines.is_empty() {
            let blank = if self.quote > 0 { Line::from(Span::styled("│ ".repeat(self.quote), DIM)) } else { Line::default() };
            self.lines.push(blank);
        }
        self.need_blank = false;
    }

    /// 表。列の幅をそろえ、見出しの下に線を引く
    fn push_table(&mut self, t: TableBuf) {
        let columns = std::iter::once(&t.head).chain(&t.rows).map(Vec::len).max().unwrap_or(0);
        let mut widths = vec![0; columns];
        for row in std::iter::once(&t.head).chain(&t.rows) {
            for (i, cell) in row.iter().enumerate() {
                widths[i] = widths[i].max(cell.width());
            }
        }
        let render = |row: &[String], style: Style| {
            let mut spans = Vec::new();
            for (i, width) in widths.iter().enumerate() {
                if i > 0 {
                    spans.push(Span::styled(" │ ", DIM));
                }
                let cell = row.get(i).map(String::as_str).unwrap_or("");
                let pad = width.saturating_sub(cell.width());
                spans.push(Span::styled(format!("{cell}{}", " ".repeat(pad)), style));
            }
            Line::from(spans)
        };
        if !t.head.is_empty() {
            self.lines.push(render(&t.head, Style::new().add_modifier(Modifier::BOLD)));
            let rule: Vec<String> = widths.iter().map(|w| "─".repeat(*w)).collect();
            self.lines.push(Line::from(Span::styled(rule.join("─┼─"), DIM)));
        }
        for row in &t.rows {
            self.lines.push(render(row, Style::new()));
        }
    }

    fn finish(mut self) -> Text<'static> {
        self.flush_line();
        while self.lines.last().is_some_and(|l| l.spans.iter().all(|s| s.content.trim().is_empty())) {
            self.lines.pop();
        }
        Text::from(self.lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 飾りを外した各行の文字
    fn plain(md: &str) -> Vec<String> {
        to_text(md)
            .lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>())
            .collect()
    }

    fn style_of(md: &str, needle: &str) -> Style {
        to_text(md)
            .lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .find(|s| s.content.contains(needle))
            .map(|s| s.style)
            .unwrap_or_else(|| panic!("{needle} not found"))
    }

    #[test]
    fn blocks_are_separated_by_a_blank_line_and_a_single_newline_breaks() {
        assert_eq!(plain("# Pop\n\n1行目\n2行目\n\n次の段落"), ["Pop", "", "1行目", "2行目", "", "次の段落"]);
    }

    #[test]
    fn inline_styles() {
        let md = "**太字** と *斜体* と ~~古い~~ と `code`";
        assert!(style_of(md, "太字").add_modifier.contains(Modifier::BOLD));
        assert!(style_of(md, "斜体").add_modifier.contains(Modifier::ITALIC));
        assert!(style_of(md, "古い").add_modifier.contains(Modifier::CROSSED_OUT));
        assert_eq!(style_of(md, "code").fg, Some(Color::LightMagenta));
        assert!(style_of("# 見出し", "見出し").add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn lists_get_markers_and_nesting() {
        assert_eq!(
            plain("前\n\n- a\n- b\n  - c\n\n1. x\n2. y\n\n後"),
            ["前", "", "• a", "• b", "  • c", "", "1. x", "2. y", "", "後"]
        );
    }

    #[test]
    fn links_show_where_they_go() {
        assert_eq!(plain("[公式](https://example.com) と <https://a.example>"), ["公式 (https://example.com) と https://a.example"]);
        assert_eq!(style_of("[公式](https://example.com)", "公式").fg, Some(Color::Blue));
    }

    #[test]
    fn raw_html_is_shown_as_written() {
        assert_eq!(plain("あ<b>い</b>う\n\n<div>x</div>"), ["あ<b>い</b>う", "", "<div>x</div>"]);
    }

    #[test]
    fn quotes_and_code_blocks() {
        assert_eq!(plain("> 引用\n> 2行目\n\n```\nlet a = 1;\n\nb\n```"), ["│ 引用", "│ 2行目", "", "  let a = 1;", "  ", "  b"]);
    }

    #[test]
    fn tables_line_up_columns() {
        assert_eq!(
            plain("| 曲 | BPM |\n|---|---|\n| Kitsch | 108 |\n| I AM | 122 |"),
            ["曲     │ BPM", "───────┼────", "Kitsch │ 108", "I AM   │ 122"]
        );
    }
}
