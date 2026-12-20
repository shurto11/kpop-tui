//! 文章の枠（Description など）の折り返し。
//!
//! ratatui の折り返し（`Wrap`）は空白でしか折り返さないので、空白の無い日本語の文が丸ごと次の行に送られ、
//! 行末が大きく空く。ここではブラウザに合わせて、英語などは空白で、日本語・韓国語など幅2の文字は
//! どこでも折り返す。句読点・閉じ括弧は行頭に来ないよう前の文字に付ける。
//! 枠より長い単語（URL など）は枠の幅で切る。

use ratatui::{
    style::Style,
    text::{Line, Span, Text},
};
use unicode_width::UnicodeWidthChar;

/// 行頭に置かない文字（前の文字と一緒に送る）
const NO_LINE_START: &str = "、。，．・：；？！ー…‥」』）］｝〕〉》】〟’”ぁぃぅぇぉっゃゅょゎァィゥェォッャュョヮヵヶ";

/// 行末に置かない文字（次の文字と一緒に送る）
const NO_LINE_END: &str = "「『（［｛〔〈《【〝‘“";

/// 折り返しの単位。空白の並び、幅1の文字の並び（単語）、幅2の文字1つ（と行頭・行末に置かない文字）
struct Token {
    chars: Vec<(char, Style)>,
    width: usize,
    space: bool,
}

/// text を width で折り返した行。width が 0 なら行をそのまま返す
pub fn wrap_text(text: &Text<'_>, width: u16) -> Vec<Line<'static>> {
    let width = width as usize;
    let mut out = Vec::new();
    for line in &text.lines {
        let chars: Vec<(char, Style)> = line
            .spans
            .iter()
            .flat_map(|span| {
                let style = line.style.patch(span.style);
                span.content.chars().map(move |c| (c, style))
            })
            .collect();
        if width == 0 {
            out.push(to_line(&chars));
        } else {
            wrap_line(&chars, width, &mut out);
        }
    }
    out
}

/// 1行を折り返す。折り返したところの空白は捨てる（元の行の頭の字下げは残す）
fn wrap_line(chars: &[(char, Style)], width: usize, out: &mut Vec<Line<'static>>) {
    let mut row: Vec<(char, Style)> = Vec::new();
    let mut row_width = 0;
    let mut wrapped = false;
    let mut break_row = |row: &mut Vec<(char, Style)>, row_width: &mut usize, wrapped: &mut bool| {
        while row.last().is_some_and(|(c, _)| is_space(*c)) {
            row.pop();
        }
        out.push(to_line(row));
        row.clear();
        *row_width = 0;
        *wrapped = true;
    };
    for token in tokens(chars) {
        if token.space {
            if wrapped && row.is_empty() {
                continue;
            }
            if row_width + token.width > width {
                break_row(&mut row, &mut row_width, &mut wrapped);
                continue;
            }
        } else if row_width + token.width > width && !row.is_empty() {
            break_row(&mut row, &mut row_width, &mut wrapped);
        }
        // 枠より長い単語は文字ごとに詰めて切る
        for (c, style) in token.chars {
            let w = c.width().unwrap_or(0);
            if row_width + w > width && !row.is_empty() {
                break_row(&mut row, &mut row_width, &mut wrapped);
            }
            row.push((c, style));
            row_width += w;
        }
    }
    out.push(to_line(&row));
}

fn is_space(c: char) -> bool {
    c.is_whitespace() && c != '\u{a0}'
}

fn tokens(chars: &[(char, Style)]) -> Vec<Token> {
    let mut tokens: Vec<Token> = Vec::new();
    for &(c, style) in chars {
        let w = c.width().unwrap_or(0);
        let space = is_space(c);
        let joins = tokens.last().is_some_and(|last| {
            let first_wide = last.chars.first().is_some_and(|(f, _)| f.width().unwrap_or(0) >= 2);
            let ends_open = last.chars.last().is_some_and(|(l, _)| NO_LINE_END.contains(*l));
            if last.space || space {
                last.space && space
            } else if w == 0 || NO_LINE_START.contains(c) || ends_open {
                true
            } else {
                // 幅1の文字は単語にまとめる。幅2の文字はそれぞれで折り返せる
                w < 2 && !first_wide
            }
        });
        match tokens.last_mut() {
            Some(last) if joins => {
                last.chars.push((c, style));
                last.width += w;
            }
            _ => tokens.push(Token { chars: vec![(c, style)], width: w, space }),
        }
    }
    tokens
}

/// 同じ飾りの文字をまとめて Span にする
fn to_line(chars: &[(char, Style)]) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut text = String::new();
    let mut current: Option<Style> = None;
    for &(c, style) in chars {
        if current.is_some_and(|s| s != style) {
            spans.push(Span::styled(std::mem::take(&mut text), current.unwrap()));
        }
        current = Some(style);
        text.push(c);
    }
    if let Some(style) = current {
        spans.push(Span::styled(text, style));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::{Color, Modifier};

    fn wrap(s: &str, width: u16) -> Vec<String> {
        wrap_text(&Text::from(s.to_string()), width)
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    #[test]
    fn english_breaks_at_spaces() {
        assert_eq!(wrap("Synthesizer by Ryan Jhun", 12), ["Synthesizer", "by Ryan Jhun"]);
    }

    #[test]
    fn japanese_breaks_anywhere() {
        // 空白の前で送らずに、行の幅いっぱいまで詰める
        assert_eq!(wrap("Midnight Sunの全曲制作に携わった", 16), ["Midnight Sunの全", "曲制作に携わった"]);
    }

    #[test]
    fn punctuation_does_not_start_a_line() {
        assert_eq!(wrap("あいうえ、かき", 8), ["あいう", "え、かき"]);
        assert_eq!(wrap("「曲」です。", 6), ["「曲」", "です。"]);
    }

    #[test]
    fn korean_breaks_anywhere() {
        assert_eq!(wrap("내가 가는 길에 확신을", 10), ["내가 가는", "길에 확신", "을"]);
    }

    #[test]
    fn long_words_are_cut_at_the_width() {
        assert_eq!(wrap("see https://example.com/abc", 10), ["see", "https://ex", "ample.com/", "abc"]);
    }

    #[test]
    fn leading_indent_and_blank_lines_stay() {
        assert_eq!(wrap("  • a b\n\nc", 20), ["  • a b", "", "c"]);
    }

    #[test]
    fn spaces_at_a_break_are_dropped() {
        assert_eq!(wrap("aaaa bbbb", 4), ["aaaa", "bbbb"]);
        assert_eq!(wrap("aa  bb", 4), ["aa", "bb"]);
    }

    #[test]
    fn styles_are_kept() {
        let bold = Style::default().add_modifier(Modifier::BOLD);
        let blue = Style::default().fg(Color::Blue);
        let text = Text::from(Line::from(vec![Span::styled("太字の", bold), Span::styled("リンク", blue)]));
        let lines = wrap_text(&text, 4);
        let spans: Vec<(String, Style)> =
            lines.iter().flat_map(|l| l.spans.iter().map(|s| (s.content.to_string(), s.style))).collect();
        assert_eq!(
            spans,
            [
                ("太字".to_string(), bold),
                ("の".to_string(), bold),
                ("リ".to_string(), blue),
                ("ンク".to_string(), blue),
            ]
        );
    }
}
