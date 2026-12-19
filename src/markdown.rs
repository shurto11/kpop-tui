//! ブラウザ版のジャンルの説明（Markdown）を HTML にする。
//!
//! 返した HTML はブラウザでそのまま innerHTML に入れるので、ここで危ないものを落とす。
//! - 生の HTML（`<script>` や `<img onerror=…>` など）は書いた文字のまま出す
//! - リンク・画像の先は http / https / mailto と、スキームの無いもの（`#/genre/Pop` など）だけ。
//!   `javascript:` などはリンクにせず、文字だけ残す
//!
//! 改行1つでも改行する（GitHub のコメントと同じ。日本語の文章が空白でつながらないように）。

use pulldown_cmark::{html, CowStr, Event, Options, Parser, Tag, TagEnd};

/// Markdown を HTML にする
pub fn to_html(markdown: &str) -> String {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    // 落としたリンク・画像の閉じタグも落とす（リンクも画像も入れ子にならないので1つずつ覚えれば足りる）
    let mut dropped_link = false;
    let mut dropped_image = false;
    let events = Parser::new_ext(markdown, options).filter_map(|event| match event {
        Event::Html(raw) | Event::InlineHtml(raw) => Some(Event::Text(raw)),
        Event::SoftBreak => Some(Event::HardBreak),
        Event::Start(Tag::Link { ref dest_url, .. }) if !is_safe_url(dest_url) => {
            dropped_link = true;
            None
        }
        Event::End(TagEnd::Link) if dropped_link => {
            dropped_link = false;
            None
        }
        Event::Start(Tag::Image { ref dest_url, .. }) if !is_safe_url(dest_url) => {
            dropped_image = true;
            None
        }
        Event::End(TagEnd::Image) if dropped_image => {
            dropped_image = false;
            None
        }
        other => Some(other),
    });
    let mut out = String::new();
    html::push_html(&mut out, events);
    out
}

/// リンク・画像の先として出してよいか。スキームがあれば http / https / mailto だけ
fn is_safe_url(url: &CowStr) -> bool {
    // ブラウザは URL の中の空白・改行・制御文字を読み飛ばすので（`java\tscript:`）、除いてから見る
    let url: String = url.chars().filter(|c| !c.is_whitespace() && !c.is_control()).collect();
    let scheme_end = url.find(':');
    let path_start = url.find(['/', '?', '#']);
    match scheme_end {
        // `:` が `/` `?` `#` より前にあればスキーム
        Some(colon) if path_start.is_none_or(|p| colon < p) => {
            matches!(url[..colon].to_ascii_lowercase().as_str(), "http" | "https" | "mailto")
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_common_markdown() {
        let html = to_html("# Pop\n\n**明るい**曲。\n\n- a\n- b\n\n| x | y |\n|---|---|\n| 1 | 2 |\n\n~~古い~~");
        assert!(html.contains("<h1>Pop</h1>"));
        assert!(html.contains("<strong>明るい</strong>"));
        assert!(html.contains("<li>a</li>"));
        assert!(html.contains("<table>"));
        assert!(html.contains("<del>古い</del>"));
    }

    #[test]
    fn a_single_newline_breaks_the_line() {
        assert_eq!(to_html("1行目\n2行目"), "<p>1行目<br />\n2行目</p>\n");
    }

    #[test]
    fn raw_html_is_shown_as_text() {
        let html = to_html("<script>alert(1)</script>\n\nあ<img src=x onerror=alert(1)>い");
        assert!(!html.contains("<script"), "{html}");
        assert!(!html.contains("<img"), "{html}");
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"), "{html}");
        assert!(html.contains("&lt;img src=x onerror=alert(1)&gt;"), "{html}");
    }

    #[test]
    fn only_safe_links_are_kept() {
        let html = to_html(
            "[web](https://example.com) [mail](mailto:a@example.com) [genre](#/genre/Pop) \
             [x](javascript:alert(1)) [y](<java\tscript:alert(1)>) [z](JAVASCRIPT:alert(1)) \
             [d](data:text/html,hi) ![img](javascript:alert(1))",
        );
        assert!(html.contains(r#"<a href="https://example.com">web</a>"#), "{html}");
        assert!(html.contains(r#"<a href="mailto:a@example.com">mail</a>"#), "{html}");
        assert!(html.contains(r##"<a href="#/genre/Pop">genre</a>"##), "{html}");
        assert!(!html.to_lowercase().contains("script:"), "{html}");
        assert!(!html.contains("data:"), "{html}");
        // 落としたリンク・画像も文字は残る
        assert!(html.contains(" x ") && html.contains(" y ") && html.contains(" z ") && html.contains(" d "), "{html}");
        assert!(html.contains("img"), "{html}");
    }

    #[test]
    fn link_after_a_dropped_one_still_closes() {
        let html = to_html("[bad](javascript:x) and [ok](https://example.com)");
        assert_eq!(html.matches("<a ").count(), 1, "{html}");
        assert_eq!(html.matches("</a>").count(), 1, "{html}");
    }
}
