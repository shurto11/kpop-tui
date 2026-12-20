use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Cell, List, ListItem, Paragraph, Row, Table, Wrap, BarChart, Bar, BarGroup},
    Frame,
};
use unicode_width::UnicodeWidthChar;

use chrono::{Datelike, Local, NaiveDate};
use crate::tui::app::{App, AutoAddBpmStatus, AutoAddPhase, AutoAddRow, AutoAddStatus, Mode, NotePanel, Screen, AUTO_ADD_DETAIL_FIELDS, RELEASE_OPTIONS, TRACK_COLUMNS};
use crate::ranking::{RankBy, WriterRank, ROLES};

/// AOTY/SOTY用の金色
const GOLD: Color = Color::Rgb(255, 215, 0);

/// 誕生日文字列から年齢を計算
fn calc_age(birth: &str) -> Option<i32> {
    // "YYYY-M-D" or "YYYY-MM-DD"
    let parts: Vec<&str> = birth.split('-').collect();
    if parts.len() != 3 { return None; }
    let y: i32 = parts[0].parse().ok()?;
    let m: u32 = parts[1].parse().ok()?;
    let d: u32 = parts[2].parse().ok()?;
    let bd = NaiveDate::from_ymd_opt(y, m, d)?;
    let today = Local::now().date_naive();
    let mut age = today.year() - bd.year();
    if (today.month(), today.day()) < (bd.month(), bd.day()) {
        age -= 1;
    }
    Some(age)
}

/// 文字列の先頭からchar_count文字分の表示幅を計算
fn display_width_up_to(s: &str, char_count: usize) -> u16 {
    s.chars()
        .take(char_count)
        .map(|c| UnicodeWidthChar::width(c).unwrap_or(0))
        .sum::<usize>() as u16
}

/// ロール名に対応する色を返す
fn role_color(role: &str) -> Color {
    match role.to_lowercase().as_str() {
        "lyricist" => Color::Rgb(100, 200, 130),  // 落ち着いた緑
        "composer" => Color::Rgb(210, 180, 80),    // 柔らかい黄
        "arranger" => Color::Rgb(200, 100, 100),   // 落ち着いた赤
        "writer"   => Color::Rgb(170, 120, 200),   // 落ち着いた紫
        _ => Color::Reset,
    }
}

/// 行スタイルを決定（カーソル行 + 検索ハイライト）
fn row_style(app: &App, actual_index: usize) -> Style {
    let is_cursor = actual_index == app.list_index;
    let is_match = !app.search_query.is_empty() && app.search_match_indices.contains(&actual_index);

    if is_cursor && is_match {
        Style::default().fg(Color::Yellow).bg(Color::DarkGray).add_modifier(Modifier::BOLD)
    } else if is_cursor {
        Style::default().fg(Color::Yellow)
    } else if is_match {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default()
    }
}

/// メイン描画関数
pub fn draw(frame: &mut Frame, app: &mut App) {
    let is_searching = app.mode == Mode::Search;
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(if is_searching {
            vec![
                Constraint::Length(3), // ヘッダー
                Constraint::Min(0),    // メイン
                Constraint::Length(3), // 検索入力欄
                Constraint::Length(3), // フッター
            ]
        } else {
            vec![
                Constraint::Length(3), // ヘッダー
                Constraint::Min(0),    // メイン
                Constraint::Length(3), // フッター
            ]
        })
        .split(frame.area());

    // visible_rowsを更新（メインエリアの高さ - ボーダー2行 - ヘッダー1行）
    let main_height = chunks[1].height as usize;
    if main_height > 4 {
        app.visible_rows = main_height - 4;
    }

    // カーソルが見える範囲にlist_offsetを補正
    if app.list_index >= app.list_offset + app.visible_rows {
        app.list_offset = app.list_index - app.visible_rows + 1;
    }
    if app.list_index < app.list_offset {
        app.list_offset = app.list_index;
    }

    draw_header(frame, app, chunks[0]);
    draw_main(frame, app, chunks[1]);

    if is_searching {
        // 検索入力欄
        let search_input = Paragraph::new(Line::from(vec![
            Span::styled("/", Style::default().fg(Color::Yellow)),
            Span::raw(&app.input_buffer),
        ]))
        .block(Block::default().borders(Borders::ALL).title("Search"));

        frame.render_widget(search_input, chunks[2]);

        // カーソル表示
        let cursor_x = chunks[2].x + 1 + 1 + display_width_up_to(&app.input_buffer, app.input_cursor);
        let cursor_y = chunks[2].y + 1;
        frame.set_cursor_position((cursor_x, cursor_y));

        draw_footer(frame, app, chunks[3]);
    } else {
        draw_footer(frame, app, chunks[2]);
    }
}

/// ヘッダー
fn draw_header(frame: &mut Frame, app: &App, area: Rect) {
    let title = match &app.screen {
        Screen::MainMenu => "kpop-tui",
        Screen::InputMenu => "Input",
        Screen::InputAutoAdd => "Input > AutoAdd",
        Screen::InputCreditData => "Input > CreditData",
        Screen::InputTrackData => "Input > TrackData",
        Screen::InputArtistData => "Input > ArtistData",
        Screen::InputWriterData => "Input > WriterData",
        Screen::InputWriterAka => "Input > WriterAka",
        Screen::SearchMenu => "Search",
        Screen::SearchWriter => "Search > Writer",
        Screen::SearchWriterResult { name } => {
            return draw_header_with_name(frame, "Search > Writer", name, area);
        }
        Screen::SearchTrack => "Search > Track",
        Screen::SearchTrackResult { artist, track } => {
            return draw_header_with_song(frame, app, artist, track, area);
        }
        Screen::ViewMenu => "View",
        Screen::ViewLog => "View > Log",
        Screen::ViewCreditData => "View > CreditData",
        Screen::ViewTrackData => "View > TrackData",
        Screen::ViewGenre => "View > Genre",
        Screen::ViewGenreResult { genre } => {
            return draw_header_with_name(frame, "View > Genre", &format!("#{genre}"), area);
        }
        Screen::ViewArtistData => "View > ArtistData",
        Screen::ViewWriterData => "View > WriterData",
        Screen::RankingMenu => "Ranking",
        Screen::RankingWriter => "Ranking > Writer",
        Screen::Quiz => {
            let q = app.quiz_current + 1;
            let total = app.quiz_questions.len();
            let score = app.quiz_score;
            return draw_quiz_header(frame, q, total, score, app.mode, area);
        }
        Screen::QuizResult => {
            let q = app.quiz_current + 1;
            let total = app.quiz_questions.len();
            let score = app.quiz_score;
            return draw_quiz_header(frame, q, total, score, app.mode, area);
        }
        Screen::QuizFinal => "Quiz > Result",
    };

    let mode_str = match app.mode {
        Mode::Normal => "[NORMAL]",
        Mode::Insert => "[INSERT]",
        Mode::Search => "[SEARCH]",
        Mode::Visual => "[VISUAL]",
    };

    let mut spans = vec![
        Span::styled(title, Style::default().add_modifier(Modifier::BOLD)),
        Span::raw("  "),
        Span::styled(mode_str, Style::default().fg(Color::Yellow)),
    ];
    // サーバーから取り込めていないときだけ出す（写しを読んでいるだけで、書き込みは通らないかもしれない）
    if let Some(e) = &app.server_error {
        spans.push(Span::raw("  "));
        spans.push(Span::styled(format!("Server: {}", e), Style::default().fg(Color::Red)));
    }
    let header = Paragraph::new(Line::from(spans)).block(Block::default().borders(Borders::ALL));

    frame.render_widget(header, area);
}

fn draw_header_with_name(frame: &mut Frame, prefix: &str, name: &str, area: Rect) {
    let header = Paragraph::new(Line::from(vec![
        Span::styled(prefix, Style::default().add_modifier(Modifier::BOLD)),
        Span::raw(": "),
        Span::styled(name, Style::default().fg(Color::Cyan)),
    ]))
    .block(Block::default().borders(Borders::ALL));
    frame.render_widget(header, area);
}

fn draw_header_with_song(frame: &mut Frame, app: &App, artist: &str, track: &str, area: Rect) {
    let is_soty = app.search_track_data.as_ref().map_or(false, |td| td.is_soty);
    let track_color = if is_soty { GOLD } else { Color::Green };
    let header = Paragraph::new(Line::from(vec![
        Span::styled("Search > Track", Style::default().add_modifier(Modifier::BOLD)),
        Span::raw(": "),
        Span::styled(artist, Style::default().fg(Color::Cyan)),
        Span::raw(" - "),
        Span::styled(track, Style::default().fg(track_color)),
    ]))
        .block(Block::default().borders(Borders::ALL));
    frame.render_widget(header, area);
}

/// メインエリア
fn draw_main(frame: &mut Frame, app: &mut App, area: Rect) {
    match &app.screen {
        Screen::MainMenu | Screen::InputMenu | Screen::SearchMenu | Screen::ViewMenu | Screen::RankingMenu => {
            draw_main_menu(frame, app, area);
        }
        Screen::InputCreditData | Screen::InputArtistData | Screen::InputWriterData => {
            draw_form(frame, app, area);
        }
        Screen::InputWriterAka => {
            draw_writer_aka(frame, app, area);
        }
        Screen::InputAutoAdd => {
            draw_auto_add(frame, app, area);
        }
        Screen::InputTrackData => {
            // フォーム表示中はフォーム描画、それ以外はSuggestions選択
            if !app.form_fields.is_empty() {
                draw_song_add_form(frame, app, area);
            } else {
                draw_suggestions_only(frame, app, area);
            }
        }
        Screen::SearchTrack => {
            if !app.current_artist.is_empty() {
                // Track選択: 入力欄なし、Suggestionsのみ
                draw_suggestions_with_title(frame, app, area, &format!("{} > Track", app.current_artist));
            } else {
                draw_input_with_suggestions(frame, app, area);
            }
        }
        Screen::SearchWriter => {
            draw_simple_input(frame, app, area);
        }
        Screen::ViewLog | Screen::ViewCreditData => {
            draw_song_table(frame, app, area);
        }
        Screen::ViewArtistData => {
            draw_artist_table(frame, app, area);
        }
        Screen::ViewWriterData => {
            draw_writer_table(frame, app, area);
        }
        Screen::RankingWriter => {
            draw_writer_ranking(frame, app, area);
        }
        Screen::ViewTrackData => {
            draw_track_table(frame, app, area);
        }
        Screen::ViewGenre => {
            draw_genre_table(frame, app, area);
        }
        Screen::ViewGenreResult { .. } => {
            draw_genre_result(frame, app, area);
        }
        Screen::SearchWriterResult { .. } => {
            draw_writer_result(frame, app, area);
        }
        Screen::SearchTrackResult { .. } => {
            draw_song_result(frame, app, area);
        }
        Screen::Quiz => {
            if !app.current_artist.is_empty() {
                draw_suggestions_with_title(frame, app, area, &format!("{} > Track", app.current_artist));
            } else {
                draw_input_with_suggestions(frame, app, area);
            }
        }
        Screen::QuizResult => {
            draw_quiz_result(frame, app, area);
        }
        Screen::QuizFinal => {
            draw_quiz_final(frame, app, area);
        }
    }
}

/// フッター（キーヒント / ローディング / メッセージ / エラー）
fn draw_footer(frame: &mut Frame, app: &App, area: Rect) {
    // ローディング中（Spotify以外）
    if app.loading {
        let spinner = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
        let spinner_char = spinner[app.tick % spinner.len()];
        let text = format!("{} {}  [Esc] Cancel", spinner_char, app.loading_message);
        let footer = Paragraph::new(text)
            .style(Style::default().fg(Color::Yellow))
            .block(Block::default().borders(Borders::ALL));
        frame.render_widget(footer, area);
        return;
    }

    // エラー表示
    if let Some(ref err) = app.error {
        let footer = Paragraph::new(err.as_str())
            .style(Style::default().fg(Color::Red))
            .block(Block::default().borders(Borders::ALL).title("Error"));
        frame.render_widget(footer, area);
        return;
    }

    // InputTrackData: BPM検索用アーティスト名の入力欄
    if app.editing_bpm_artist {
        let footer = Paragraph::new(format!(">{}", app.edit_buffer))
            .style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD))
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title("BPM search artist (Enter: Search  Esc: Cancel)"),
            );
        frame.render_widget(footer, area);
        return;
    }

    // メッセージ表示
    if let Some(ref msg) = app.message {
        let footer = Paragraph::new(msg.as_str())
            .style(Style::default().fg(Color::Green))
            .block(Block::default().borders(Borders::ALL).title("Message"));
        frame.render_widget(footer, area);
        return;
    }

    // 通常のキーヒント
    let spotify_indicator = if app.spotify_receiver.is_some() {
        let spinner = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
        let ch = spinner[app.tick % spinner.len()];
        format!("  {} Spotify", ch)
    } else {
        String::new()
    };

    let hints = match app.mode {
        Mode::Normal => {
            match &app.screen {
                Screen::MainMenu => {
                    "j/k: Move  l/Enter: Select  c: Play  x: Pause  Q/^C: Quit"
                }
                Screen::InputMenu | Screen::SearchMenu | Screen::ViewMenu | Screen::RankingMenu => {
                    "j/k: Move  l/Enter: Select  h/Esc: Back  q: Menu  Q/^C: Quit"
                }
                Screen::InputCreditData | Screen::InputArtistData
                | Screen::InputWriterData | Screen::SearchWriter | Screen::SearchTrack => {
                    "i: Insert  h/Esc: Back  q: Menu  Q/^C: Quit"
                }
                Screen::InputTrackData => {
                    "l: Select  a: Next BPM  r/R: Refetch BPM (R: as artist)  i: Insert  h/Esc: Back  q: Menu  Q/^C: Quit"
                }
                Screen::InputWriterAka => {
                    "j/k: Move  Space: Toggle  h/Esc: Back  q: Menu  Q/^C: Quit"
                }
                Screen::InputAutoAdd => {
                    if app.auto_add_editing.is_some() {
                        "Enter: Save  Tab: Next Field  Esc: Cancel  ←→: Cursor  BS: Delete"
                    } else if app.auto_add_detail_focus {
                        "j/k: Field  h/l: Select  Tab/Esc: List  R: Refetch BPM  c: Play  Enter: Add All"
                    } else {
                        match app.auto_add_phase {
                            AutoAddPhase::Fetching => "Esc: Cancel",
                            AutoAddPhase::Checking => "j/k: Move  Tab: TrackData  c: Play  Esc: Cancel scan",
                            _ => "j/k: Move  Tab: TrackData  e: Edit  d: Delete  r: Reload  R: Refetch BPM  o: Open  c: Play  Enter: Add All",
                        }
                    }
                }
                Screen::ViewLog => {
                    if app.editing_log_album {
                        "Enter: Save  Esc: Cancel  ←→: Cursor  BS: Delete"
                    } else {
                        "j/k: Move  e: Edit Album  d: Delete Song  r: Rewind  l: Writer  /: Search  c: Play  h: Back"
                    }
                }
                Screen::ViewCreditData => {
                    "j/k: Move  l: Writer  /: Search  h: Back  q: Menu  Q/^C: Quit"
                }
                Screen::ViewTrackData => {
                    "j/k: Move  h/l: Column  s: Sort  S/A: SOTY/AOTY only  y: Toggle AOTY (Album) / SOTY (Track)  Enter: Detail  e: Edit  c: Play  /: Search  Esc: Back"
                }
                Screen::ViewGenre => {
                    "j/k: Move  l/Enter: Genre  /: Search  h: Back  q: Menu  Q/^C: Quit"
                }
                Screen::ViewGenreResult { .. } => {
                    "j/k: Move  l/Enter: Detail  c: Play  /: Search  h: Back  q: Menu  Q/^C: Quit"
                }
                Screen::ViewArtistData => {
                    "j/k: Move  v: Visual  e: Edit  u: Undo  Ctrl+r: Redo  /: Search  h: Back  q: Menu"
                }
                Screen::ViewWriterData => {
                    "j/k: Move  l: Songs  e: Edit  /: Search  h: Back  q: Menu  Q/^C: Quit"
                }
                Screen::RankingWriter => {
                    "j/k: Move  Tab: Songs/Plays  r/R: Role  l/Enter: Writer  c: Play Top Track  /: Search  h: Back  q: Menu"
                }
                Screen::SearchWriterResult { .. } => {
                    "j/k: Move  l: Detail  e: Edit Writer  c: Play  /: Search  h: Back  q: Menu  Q/^C: Quit"
                }
                Screen::SearchTrackResult { .. } => {
                    "j/k: Move  l: Writer  c: Play  x: Pause  /: Search  h: Back  q: Menu  Q/^C: Quit"
                }
                Screen::Quiz => {
                    "i: Insert  Tab: Suggestions  p: Pass  c: Play  h/Esc: Back  q: Menu"
                }
                Screen::QuizResult => {
                    "Enter/l: Next  Esc: Next  q: Menu"
                }
                Screen::QuizFinal => {
                    "Enter/Esc: Menu"
                }
            }
        }
        Mode::Insert => {
            if matches!(app.screen, Screen::ViewArtistData) && app.editing_field.is_some() {
                "Tab/↑↓: Switch field  jj: Save & Exit  Esc: Cancel"
            } else {
                "Esc: Normal  Tab: Suggestions  Enter: Confirm  Ctrl+C: Cancel"
            }
        }
        Mode::Search => "Esc: Cancel  Enter: Search  n/N: Next/Prev",
        Mode::Visual => "j/k: Move item  d: Delete  u: Undo  Ctrl+r: Redo  Esc/v: Exit",
    };

    let hints = match app.mode {
        Mode::Normal => note_hints(app, hints),
        _ => hints.to_string(),
    };

    let footer = Paragraph::new(Line::from(vec![
        Span::styled(hints, Style::default().fg(Color::DarkGray)),
        Span::styled(&spotify_indicator, Style::default().fg(Color::Yellow)),
    ]))
    .block(Block::default().borders(Borders::ALL));

    frame.render_widget(footer, area);
}

/// 文章の枠（Description など）のある画面のキーヒント。
/// 枠を選んでいればスクロールのキー、一覧を選んでいれば画面のキーの「j/k: Move」の次に Tab で選べる枠を足す
fn note_hints(app: &App, base: &str) -> String {
    let panels = app.note_panels();
    if panels.is_empty() {
        return base.to_string();
    }
    let toggle = if app.has_description_ja() { "  t: 原文/日本語" } else { "" };
    if app.focused_note().is_some() {
        return format!("j/k: Scroll  ^d/^u: Half page  gg/G: Top/Bottom  Tab: Next{toggle}  h: Back  q: Menu  Q/^C: Quit");
    }
    let names: Vec<&str> = panels.iter().map(|p| note_panel_name(*p)).collect();
    base.replacen("  ", &format!("  Tab: {}{toggle}  ", names.join("/")), 1)
}

fn note_panel_name(panel: NotePanel) -> &'static str {
    match panel {
        NotePanel::Description | NotePanel::GenreDescription => "Description",
        NotePanel::FullCredits => "Full Credits",
    }
}

/// メニュー描画
fn draw_menu(frame: &mut Frame, app: &App, area: Rect) {
    let items: Vec<ListItem> = app
        .menu_items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let style = if i == app.menu_index {
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let prefix = if i == app.menu_index { "> " } else { "  " };
            ListItem::new(format!("{}{}", prefix, item.label)).style(style)
        })
        .collect();

    let list = List::new(items).block(Block::default().borders(Borders::ALL).title("Menu"));

    frame.render_widget(list, area);
}

/// MainMenu描画（ランダム曲情報 + メニュー）
fn draw_main_menu(frame: &mut Frame, app: &mut App, area: Rect) {
    // ランダム曲データがあるかチェック
    let has_track = app.search_track_data.is_some() || !app.search_results.is_empty();

    if !has_track {
        // データがない場合は通常メニューのみ
        draw_menu(frame, app, area);
        return;
    }

    // 曲名バー(高さ3: ボーダー2+テキスト1) + Track情報(高さ13) + メニュー(残り)
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),   // Random Track タイトルバー
            Constraint::Length(13),  // Track情報(Art + TrackData + Around-The-Day)
            Constraint::Min(0),     // メニュー
        ])
        .split(area);

    // Random Track タイトルバー
    let (artist, track) = if let Some(ref td) = app.search_track_data {
        (td.artist.clone(), td.track.clone())
    } else if let Some(credit) = app.search_results.first() {
        (credit.artist.clone(), credit.track.clone())
    } else {
        (String::new(), String::new())
    };

    let is_soty = app.search_track_data.as_ref().map_or(false, |td| td.is_soty);
    let track_color = if is_soty { GOLD } else { Color::Green };
    let label = if app.is_random_fallback { "New Track: " } else { "Today's Drops: " };
    let title_bar = Paragraph::new(Line::from(vec![
        Span::styled(label, Style::default().fg(Color::DarkGray)),
        Span::styled(&artist, Style::default().fg(Color::Cyan)),
        Span::raw(" - "),
        Span::styled(&track, Style::default().fg(track_color)),
    ]))
    .block(Block::default().borders(Borders::ALL));
    frame.render_widget(title_bar, chunks[0]);

    // Track情報エリア: Art | TrackData | Around-The-Day Drops
    let top_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(22), // Album: 20文字 + ボーダー2
            Constraint::Fill(1),    // TrackData (均等)
            Constraint::Fill(1),    // Around-The-Day Drops (均等)
        ])
        .split(chunks[1]);

    // Album Art
    if let Some(ref art_lines) = app.album_art_current {
        let art_text: Vec<Line> = art_lines.iter().map(|row| {
            let spans: Vec<Span> = row.iter().map(|&(ch, r, g, b)| {
                Span::styled(
                    ch.to_string(),
                    Style::default().fg(Color::Indexed(rgb_to_256(r, g, b))),
                )
            }).collect();
            Line::from(spans)
        }).collect();
        let art = Paragraph::new(art_text)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title("Art")
                    .border_style(Style::default().fg(Color::DarkGray)),
            );
        frame.render_widget(art, top_chunks[0]);
    } else {
        draw_art_placeholder(frame, app, top_chunks[0]);
    }

    // TrackData
    if let Some(ref td) = app.search_track_data {
        draw_track_data_vertical(frame, td, app.search_results.first(), app.search_artist_label.as_deref(), top_chunks[1]);
    } else {
        let empty = Block::default()
            .borders(Borders::ALL)
            .title("TrackData")
            .border_style(Style::default().fg(Color::DarkGray));
        frame.render_widget(empty, top_chunks[1]);
    }

    // Around-The-Day Drops
    draw_around_day(frame, app, top_chunks[2], "Around-The-Day Drops");

    // メニュー。曲の Description・Full Credits があれば右に並べる（上の TrackData・Around-The-Day Drops と同じ幅）
    if app.note_panels().is_empty() {
        draw_menu(frame, app, chunks[2]);
    } else {
        let bottom = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(22), Constraint::Fill(2)])
            .split(chunks[2]);
        draw_menu(frame, app, bottom[0]);
        draw_song_notes(frame, app, bottom[1], Direction::Horizontal);
    }
}

/// フォーム描画
fn draw_form(frame: &mut Frame, app: &App, area: Rect) {
    let has_header = !app.form_header.is_empty();
    let header_len = if has_header { 1 } else { 0 };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(
            std::iter::repeat(Constraint::Length(3))
                .take(header_len)
                .chain(app.form_fields.iter().map(|_| Constraint::Length(3)))
                .chain(std::iter::once(Constraint::Min(0)))
                .collect::<Vec<_>>(),
        )
        .split(area);

    // ヘッダー（表示専用、選択不可）
    if has_header {
        let header = Paragraph::new(app.form_header.as_str())
            .style(Style::default().fg(Color::White))
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title("Track")
                    .border_style(Style::default().fg(Color::DarkGray)),
            );
        frame.render_widget(header, chunks[0]);
    }

    for (i, field) in app.form_fields.iter().enumerate() {
        let is_selected = i == app.form_index;
        let is_editing = is_selected && app.mode == Mode::Insert;

        // ノーマルモードでも選択中フィールドをハイライト
        let style = if is_selected {
            Style::default().fg(Color::Yellow)
        } else {
            Style::default()
        };

        let border_style = if is_editing {
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
        } else if is_selected {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default()
        };

        let cursor_pos = if is_editing { display_width_up_to(&field.value, field.cursor) } else { 0 };
        let display_value = if is_editing && field.value.is_empty() {
            "_".to_string()
        } else {
            field.value.clone()
        };

        // ノーマルモードで選択中は > を表示
        let title = if is_selected && app.mode == Mode::Normal {
            format!("> {}", field.label)
        } else {
            field.label.clone()
        };

        let input = Paragraph::new(display_value)
            .style(style)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(title)
                    .border_style(border_style),
            );

        let ci = i + header_len;
        frame.render_widget(input, chunks[ci]);

        // カーソル表示
        if is_editing {
            frame.set_cursor_position((
                chunks[ci].x + 1 + cursor_pos as u16,
                chunks[ci].y + 1,
            ));
        }
    }

    // 補完候補を表示（インサートモードまたはSuggestions選択中、かつサジェスチョン対象フィールド）
    if (app.mode == Mode::Insert || app.selecting_suggestion) && should_show_suggestions(app) {
        let remaining_area = chunks.last().copied().unwrap_or(area);
        draw_suggestions(frame, app, remaining_area);
    }
}

/// シンプル入力（SearchWriter）
fn draw_simple_input(frame: &mut Frame, app: &App, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(0)])
        .split(area);

    let style = if app.mode == Mode::Insert {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default()
    };

    let display = if app.input_buffer.is_empty() && app.mode == Mode::Insert {
        "_".to_string()
    } else {
        app.input_buffer.clone()
    };

    let input = Paragraph::new(display).style(style).block(
        Block::default()
            .borders(Borders::ALL)
            .title(app.input_label.as_str())
            .border_style(if app.mode == Mode::Insert {
                Style::default().fg(Color::Yellow)
            } else {
                Style::default()
            }),
    );

    frame.render_widget(input, chunks[0]);

    if app.mode == Mode::Insert {
        frame.set_cursor_position((
            chunks[0].x + 1 + display_width_up_to(&app.input_buffer, app.input_cursor),
            chunks[0].y + 1,
        ));
    }

    // 補完候補
    if !app.suggestions.is_empty() {
        draw_suggestions(frame, app, chunks[1]);
    }
}

/// 入力＋補完候補
fn draw_input_with_suggestions(frame: &mut Frame, app: &App, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(0)])
        .split(area);

    // 入力欄
    let label = if app.current_artist.is_empty() {
        &app.input_label
    } else {
        &format!("{} > Track", app.current_artist)
    };

    let display = if app.input_buffer.is_empty() && app.mode == Mode::Insert {
        "_".to_string()
    } else {
        app.input_buffer.clone()
    };

    let style = if app.mode == Mode::Insert {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default()
    };

    let input = Paragraph::new(display).style(style).block(
        Block::default()
            .borders(Borders::ALL)
            .title(label.as_str())
            .border_style(if app.mode == Mode::Insert {
                Style::default().fg(Color::Yellow)
            } else {
                Style::default()
            }),
    );

    frame.render_widget(input, chunks[0]);

    if app.mode == Mode::Insert {
        frame.set_cursor_position((
            chunks[0].x + 1 + display_width_up_to(&app.input_buffer, app.input_cursor),
            chunks[0].y + 1,
        ));
    }

    // 補完候補
    draw_suggestions(frame, app, chunks[1]);
}

/// 補完候補リスト
fn draw_suggestions(frame: &mut Frame, app: &App, area: Rect) {
    // 表示可能行数（ボーダー2行分を引く）
    let visible = area.height.saturating_sub(2) as usize;
    let total = app.suggestions.len();
    let idx = app.suggestion_index;

    // スクロールオフセットを計算
    let offset = if visible == 0 || total <= visible {
        0
    } else if idx < visible / 2 {
        0
    } else if idx + visible / 2 >= total {
        total - visible
    } else {
        idx - visible / 2
    };
    let end = (offset + visible).min(total);

    let items: Vec<ListItem> = app
        .suggestions[offset..end]
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let actual = offset + i;
            let style = if actual == idx {
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let prefix = if actual == idx { "> " } else { "  " };
            ListItem::new(format!("{}{}", prefix, s)).style(style)
        })
        .collect();

    // Suggestions選択中はボーダーをハイライト
    let (title, border_style) = if app.selecting_suggestion {
        (
            "Suggestions [j/k: move, l/Enter: select, h: cancel]",
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        )
    } else {
        ("Suggestions [Tab]", Style::default())
    };

    let list = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(border_style),
    );

    frame.render_widget(list, area);
}

/// Suggestionsのみ表示（InputTrackData用）
fn draw_suggestions_only(frame: &mut Frame, app: &App, area: Rect) {
    let title = if app.current_artist.is_empty() {
        format!("Select Artist [j/k: move, l/Enter: select]")
    } else {
        format!("{} > Select Track [j/k: move, l/Enter: select, h: back]", app.current_artist)
    };

    // 表示可能行数（ボーダー2行分を引く）
    let visible = area.height.saturating_sub(2) as usize;
    let total = app.suggestions.len();
    let idx = app.suggestion_index;

    let offset = if visible == 0 || total <= visible {
        0
    } else if idx < visible / 2 {
        0
    } else if idx + visible / 2 >= total {
        total - visible
    } else {
        idx - visible / 2
    };
    let end = (offset + visible).min(total);

    let items: Vec<ListItem> = app
        .suggestions[offset..end]
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let actual = offset + i;
            let style = if actual == idx {
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let prefix = if actual == idx { "> " } else { "  " };
            ListItem::new(format!("{}{}", prefix, s)).style(style)
        })
        .collect();

    let list = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(Style::default().fg(Color::Cyan)),
    );

    frame.render_widget(list, area);
}

/// タイトル付きSuggestions表示（SearchTrackのTrack選択用）
fn draw_suggestions_with_title(frame: &mut Frame, app: &App, area: Rect, title: &str) {
    let visible = area.height.saturating_sub(2) as usize;
    let total = app.suggestions.len();
    let idx = app.suggestion_index;

    let offset = if visible == 0 || total <= visible {
        0
    } else if idx < visible / 2 {
        0
    } else if idx + visible / 2 >= total {
        total - visible
    } else {
        idx - visible / 2
    };
    let end = (offset + visible).min(total);

    let items: Vec<ListItem> = app.suggestions[offset..end]
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let actual = offset + i;
            let style = if actual == idx {
                Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let prefix = if actual == idx { "> " } else { "  " };
            ListItem::new(format!("{}{}", prefix, s)).style(style)
        })
        .collect();

    let list = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .title(title.to_string())
            .border_style(Style::default().fg(Color::Cyan)),
    );

    frame.render_widget(list, area);
}

/// WriterAka画面描画（単語一致ペアの自動検出リスト）
fn draw_writer_aka(frame: &mut Frame, app: &App, area: Rect) {
    if app.aka_pairs.is_empty() {
        let empty = Paragraph::new("No word-matching pairs found")
            .style(Style::default().fg(Color::DarkGray))
            .block(Block::default().borders(Borders::ALL).title("Writer Aka"));
        frame.render_widget(empty, area);
        return;
    }

    let end = (app.list_offset + app.visible_rows).min(app.aka_pairs.len());
    let visible_pairs = &app.aka_pairs[app.list_offset..end];

    let items: Vec<ListItem> = visible_pairs
        .iter()
        .enumerate()
        .map(|(i, (name_a, name_b, is_aka))| {
            let actual_index = app.list_offset + i;
            let is_cursor = actual_index == app.list_index;
            let prefix = if is_cursor { "> " } else { "  " };
            let status = if *is_aka { "[Aka]" } else { "[ - ]" };
            let status_color = if *is_aka { Color::Green } else { Color::DarkGray };

            let line = Line::from(vec![
                Span::raw(prefix),
                Span::raw(name_a.as_str()),
                Span::styled(" ↔ ", Style::default().fg(Color::DarkGray)),
                Span::raw(name_b.as_str()),
                Span::raw("  "),
                Span::styled(status, Style::default().fg(status_color).add_modifier(Modifier::BOLD)),
            ]);

            let style = if is_cursor {
                Style::default().fg(Color::Yellow)
            } else {
                Style::default()
            };
            ListItem::new(line).style(style)
        })
        .collect();

    let list = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .title(format!("Writer Aka ({}) [Space: toggle, d: dismiss]", app.aka_pairs.len())),
    );

    frame.render_widget(list, area);
}

/// AutoAdd: Spotifyお気に入りからの追加候補一覧
fn draw_auto_add(frame: &mut Frame, app: &mut App, area: Rect) {
    let spinner = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
    let spin = spinner[app.tick % spinner.len()];

    if app.auto_add_rows.is_empty() {
        let (text, color) = match app.auto_add_phase {
            AutoAddPhase::Fetching => (
                format!("{} Fetching liked songs from Spotify...", spin),
                Color::Yellow,
            ),
            // design.md: 追加する曲がないことは英語で伝える
            AutoAddPhase::Empty => ("No songs to add".to_string(), Color::DarkGray),
            _ => ("No songs to add".to_string(), Color::DarkGray),
        };
        let empty = Paragraph::new(text)
            .style(Style::default().fg(color))
            .block(Block::default().borders(Borders::ALL).title("AutoAdd"));
        frame.render_widget(empty, area);
        return;
    }

    // 下にカーソル行のTrackData（BPM・Release）の選択欄を出す
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(6)])
        .split(area);
    let (area, detail_area) = (chunks[0], chunks[1]);

    // 一覧の高さが選択欄の分だけ減るので、表示行数とスクロール位置を合わせ直す
    app.visible_rows = (area.height as usize).saturating_sub(2).max(1);
    if app.list_index >= app.list_offset + app.visible_rows {
        app.list_offset = app.list_index + 1 - app.visible_rows;
    }
    if app.list_index < app.list_offset {
        app.list_offset = app.list_index;
    }

    let end = (app.list_offset + app.visible_rows).min(app.auto_add_rows.len());
    let visible = &app.auto_add_rows[app.list_offset..end];

    // 編集中のセルに出すカーソル位置（枠内の列, 表示行）
    let mut edit_cursor: Option<(u16, u16)> = None;

    let items: Vec<ListItem> = visible
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let actual_index = app.list_offset + i;
            let is_cursor = actual_index == app.list_index;
            let prefix = if is_cursor { "> " } else { "  " };

            let (mark, mark_color) = match row.status {
                AutoAddStatus::Pending => ("[ ]".to_string(), Color::DarkGray),
                AutoAddStatus::Checking => (format!("[{}]", spin), Color::Yellow),
                AutoAddStatus::Ok => ("[✓]".to_string(), Color::Green),
                AutoAddStatus::NotFound => ("[✗]".to_string(), Color::Red),
                AutoAddStatus::NetError => ("[!]".to_string(), Color::Yellow),
                AutoAddStatus::Duplicate => ("[dup]".to_string(), Color::DarkGray),
                AutoAddStatus::NoArtist => ("[✗]".to_string(), Color::Red),
            };

            let editing_track = is_cursor && app.auto_add_editing == Some(0);
            let editing_artist = is_cursor && app.auto_add_editing == Some(1);

            let mut spans = vec![
                Span::raw(prefix),
                Span::styled(
                    mark,
                    Style::default().fg(mark_color).add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
            ];

            // 編集欄の手前までの表示幅 + ">" の1桁 + カーソルまでの幅
            let cursor_col = |spans: &[Span]| {
                spans.iter().map(|s| s.width() as u16).sum::<u16>()
                    + 1
                    + display_width_up_to(&app.edit_buffer, app.edit_cursor)
            };

            if editing_track {
                edit_cursor = Some((cursor_col(&spans), i as u16));
                spans.push(Span::styled(
                    format!(">{}", app.edit_buffer),
                    Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                ));
            } else {
                spans.push(Span::raw(truncate_str(&row.track, 34)));
            }

            spans.push(Span::styled("  —  ", Style::default().fg(Color::DarkGray)));

            if editing_artist {
                edit_cursor = Some((cursor_col(&spans), i as u16));
                spans.push(Span::styled(
                    format!(">{}", app.edit_buffer),
                    Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                ));
            } else {
                spans.push(Span::raw(truncate_str(&row.artist, 24)));
            }

            spans.extend(bpm_release_spans(row, spin));

            // 追加日は YYYY-MM-DD だけ見せる
            let date = row.added_at.split('T').next().unwrap_or("").to_string();
            if !date.is_empty() {
                spans.push(Span::styled(
                    format!("  ({})", date),
                    Style::default().fg(Color::DarkGray),
                ));
            }

            // ✗ だった値は ✓ になった後も残す（何をどう直したか追えるように）
            if let Some(reason) = failed_note(row) {
                spans.push(Span::styled(
                    format!("   ✗ was: {}", reason),
                    Style::default().fg(Color::DarkGray).add_modifier(Modifier::ITALIC),
                ));
            }

            if row.status == AutoAddStatus::NoArtist {
                spans.push(Span::styled(
                    "  artist not registered (Enter to register)",
                    Style::default().fg(Color::Red),
                ));
            }

            ListItem::new(Line::from(spans)).style(row_style(app, actual_index))
        })
        .collect();

    let ok = app
        .auto_add_rows
        .iter()
        .filter(|r| r.status == AutoAddStatus::Ok)
        .count();
    let title = match app.auto_add_phase {
        AutoAddPhase::Checking => format!(
            "AutoAdd ({}) {} checking {}/{}",
            app.auto_add_rows.len(),
            spin,
            app.auto_add_done,
            app.auto_add_total
        ),
        AutoAddPhase::Fetching => format!(
            "AutoAdd ({}) {} reloading liked songs...",
            app.auto_add_rows.len(),
            spin
        ),
        _ => format!(
            "AutoAdd ({}) [{} ready] [e: edit, d: delete, r: reload, Enter: add all]",
            app.auto_add_rows.len(),
            ok
        ),
    };

    // フォーカスしている枠の枠線を目立たせる
    let list_border = if app.auto_add_detail_focus {
        Style::default().fg(Color::DarkGray)
    } else {
        Style::default().fg(Color::Cyan)
    };
    let list = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(list_border),
    );
    frame.render_widget(list, area);

    if let Some((col, row)) = edit_cursor {
        // 行が枠からはみ出す長さでも、カーソルは枠の内側に留める
        let max_col = area.width.saturating_sub(3);
        frame.set_cursor_position((area.x + 1 + col.min(max_col), area.y + 1 + row));
    }

    if let Some(row) = app.auto_add_rows.get(app.list_index) {
        let selected = app.auto_add_detail_focus.then_some(app.auto_add_detail_index);
        draw_auto_add_detail(frame, row, spin, selected, detail_area);
    }
}

/// AutoAdd: 一覧の行に付けるBPMとReleaseの短い表示
fn bpm_release_spans(row: &AutoAddRow, spin: char) -> Vec<Span<'static>> {
    if row.status == AutoAddStatus::Duplicate {
        return Vec::new();
    }
    let mut spans = Vec::new();
    let (text, color) = match row.bpm_status {
        AutoAddBpmStatus::Pending => ("  BPM -".to_string(), Color::DarkGray),
        AutoAddBpmStatus::Fetching => (format!("  BPM {}", spin), Color::Yellow),
        AutoAddBpmStatus::NotFound => ("  no BPM".to_string(), Color::Red),
        AutoAddBpmStatus::Error => ("  BPM!".to_string(), Color::Red),
        AutoAddBpmStatus::Found => {
            let bpm = match row.bpm_value() {
                Some(b) if b.parse::<i64>().is_ok() => format!("{} BPM", b),
                Some(b) => b,
                None => "BPM -".to_string(),
            };
            // Spotify IDで一致した候補を選んでいれば確定、それ以外は要確認
            if row.bpm_exact && row.bpm_match_index == 0 {
                (format!("  {}", bpm), Color::Green)
            } else {
                (format!("  {}?", bpm), Color::Yellow)
            }
        }
    };
    spans.push(Span::styled(text, Style::default().fg(color)));
    let release = RELEASE_OPTIONS[row.release];
    if release != "-" {
        spans.push(Span::styled(
            format!("  [{}]", release),
            Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD),
        ));
    }
    spans
}

/// 横並びの選択肢（選択中を [ ] で囲む。TrackDataフォームの選択欄と同じ見た目）
fn select_spans(options: &[String], selected: usize) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    for (i, opt) in options.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("  "));
        }
        if i == selected {
            spans.push(Span::styled(
                format!("[{}]", opt),
                Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            ));
        } else {
            spans.push(Span::styled(
                format!(" {} ", opt),
                Style::default().fg(Color::DarkGray),
            ));
        }
    }
    spans
}

/// AutoAdd: カーソル行のTrackData（BPM候補・BPM・Release）の選択欄
/// selected: フォーカス中なら選択中フィールドの添字
fn draw_auto_add_detail(
    frame: &mut Frame,
    row: &AutoAddRow,
    spin: char,
    selected: Option<usize>,
    area: Rect,
) {
    // 選択中のフィールドはInputのフォームと同じく "> " を付ける
    let label = |s: &str| {
        let idx = AUTO_ADD_DETAIL_FIELDS.iter().position(|f| *f == s);
        if idx.is_some() && idx == selected {
            Span::styled(
                format!("{:<16}", format!("> {}", s)),
                Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(format!("{:<16}", s), Style::default().fg(Color::Cyan))
        }
    };
    let mut lines: Vec<Line> = Vec::new();

    if row.status == AutoAddStatus::Duplicate {
        lines.push(Line::from(Span::styled(
            "Already in CreditData - TrackData is not added",
            Style::default().fg(Color::DarkGray),
        )));
    } else {
        // 候補
        let mut cand = vec![label("Candidate")];
        match row.bpm_status {
            AutoAddBpmStatus::Pending => cand.push(Span::styled(
                "not fetched (r: retry)",
                Style::default().fg(Color::DarkGray),
            )),
            AutoAddBpmStatus::Fetching => cand.push(Span::styled(
                format!("{} searching songbpm: {} - {}", spin, row.bpm_query_artist, row.bpm_query_track),
                Style::default().fg(Color::Yellow),
            )),
            AutoAddBpmStatus::NotFound => cand.push(Span::styled(
                format!("not found: {} - {} (R: search by this row's names)", row.bpm_query_artist, row.bpm_query_track),
                Style::default().fg(Color::Red),
            )),
            AutoAddBpmStatus::Error => cand.push(Span::styled(
                "fetch failed (r: retry)",
                Style::default().fg(Color::Red),
            )),
            AutoAddBpmStatus::Found => {
                if let Some(m) = row.bpm_match() {
                    cand.push(Span::raw(format!(
                        "{}/{}  {} — {}",
                        row.bpm_match_index + 1,
                        row.bpm_matches.len(),
                        m.track_name,
                        m.artist
                    )));
                    if let Some(d) = &m.duration {
                        cand.push(Span::styled(format!("  {}", d), Style::default().fg(Color::DarkGray)));
                    }
                    if row.bpm_exact && row.bpm_match_index == 0 {
                        cand.push(Span::styled("  ✓ Spotify match", Style::default().fg(Color::Green)));
                    } else {
                        cand.push(Span::styled("  ? not the liked version", Style::default().fg(Color::Yellow)));
                    }
                }
            }
        }
        lines.push(Line::from(cand));

        let mut bpm = vec![label("BPM")];
        bpm.extend(select_spans(&row.bpm_options(), row.bpm_choice));
        lines.push(Line::from(bpm));

        let release: Vec<String> = RELEASE_OPTIONS.iter().map(|s| s.to_string()).collect();
        let mut rel = vec![label("Release")];
        rel.extend(select_spans(&release, row.release));
        lines.push(Line::from(rel));

        let dur = row
            .duration_sec
            .map(|d| format!("{}:{:02}", d / 60, d % 60))
            .unwrap_or_else(|| "-".to_string());
        lines.push(Line::from(vec![
            label("Duration"),
            Span::raw(dur),
            Span::styled(
                format!("   {}", row.spotify_url.as_deref().unwrap_or("no Spotify URL")),
                Style::default().fg(Color::DarkGray),
            ),
        ]));
    }

    let detail = Paragraph::new(lines).block(
        Block::default()
            .borders(Borders::ALL)
            .title(format!("TrackData: {} — {}", row.track, row.artist))
            .border_style(if selected.is_some() {
                Style::default().fg(Color::Cyan)
            } else {
                Style::default().fg(Color::DarkGray)
            }),
    );
    frame.render_widget(detail, area);
}

/// ✗ だったときの値を1行で表す。編集で直した場合も自動で直った場合も残す。
/// 曲名・アーティスト名が変わっていない（＝URLの作り方だけが外れていた）場合は、
/// 外れたURLのスラッグを見せる
fn failed_note(row: &AutoAddRow) -> Option<String> {
    let track_changed = row.failed_track.as_ref().is_some_and(|t| *t != row.track);
    let artist_changed = row.failed_artist.as_ref().is_some_and(|a| *a != row.artist);

    match (track_changed, artist_changed) {
        (true, true) => Some(format!(
            "{} — {}",
            row.failed_track.as_ref().unwrap(),
            row.failed_artist.as_ref().unwrap()
        )),
        (true, false) => row.failed_track.clone(),
        (false, true) => row.failed_artist.clone(),
        // 名前は同じでURLだけ外れていた場合
        (false, false) => row.failed_url.as_ref().map(|u| {
            u.rsplit('/').next().unwrap_or(u.as_str()).to_string()
        }),
    }
}

/// TrackDataフォーム表示
fn draw_song_add_form(frame: &mut Frame, app: &App, area: Rect) {
    let has_header = !app.form_header.is_empty();
    let header_len = if has_header { 1 } else { 0 };

    let mut constraints: Vec<Constraint> = vec![Constraint::Length(2)]; // タイトル
    if has_header {
        constraints.push(Constraint::Length(3)); // Trackヘッダー
    }
    for _ in &app.form_fields {
        constraints.push(Constraint::Length(3));
    }
    constraints.push(Constraint::Min(0)); // 余白

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(area);

    // タイトル（アーティスト - 曲名）
    let title = Paragraph::new(format!("{} - {}", app.current_artist, app.current_track))
        .style(Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD));
    frame.render_widget(title, chunks[0]);

    // Trackヘッダー（表示専用、j/kで選択不可）
    if has_header {
        let total = app.bpm_matches.len();
        let current = app.suggestion_index + 1;
        let track_title = if total > 1 {
            format!("Track {}/{} [a:Again]", current, total)
        } else {
            "Track".to_string()
        };
        let header = Paragraph::new(app.form_header.as_str())
            .style(Style::default().fg(Color::White))
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(track_title)
                    .border_style(Style::default().fg(Color::DarkGray)),
            );
        frame.render_widget(header, chunks[1]);
    }

    // フォームフィールド
    for (i, field) in app.form_fields.iter().enumerate() {
        let is_selected = i == app.form_index;
        let is_editing = is_selected && app.mode == Mode::Insert;

        let border_style = if is_editing {
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
        } else if is_selected {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default()
        };

        let title = if is_selected && app.mode == Mode::Normal {
            format!("> {}", field.label)
        } else {
            field.label.clone()
        };

        let chunk = chunks[i + 1 + header_len];

        if field.is_select() {
            // リスト選択型: 横並びの選択肢を表示
            let spans: Vec<Span> = field
                .options
                .iter()
                .enumerate()
                .flat_map(|(oi, opt)| {
                    let is_active = oi == field.selected;
                    let mut parts = Vec::new();
                    if oi > 0 {
                        parts.push(Span::raw("  "));
                    }
                    if is_active {
                        parts.push(Span::styled(
                            format!("[{}]", opt),
                            Style::default()
                                .fg(Color::Yellow)
                                .add_modifier(Modifier::BOLD),
                        ));
                    } else {
                        parts.push(Span::styled(
                            format!(" {} ", opt),
                            Style::default().fg(Color::DarkGray),
                        ));
                    }
                    parts
                })
                .collect();

            let content = Paragraph::new(Line::from(spans)).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(title)
                    .border_style(border_style),
            );
            frame.render_widget(content, chunk);
        } else {
            // テキスト入力型
            let style = if is_selected {
                Style::default().fg(Color::Yellow)
            } else {
                Style::default()
            };

            let display_value = if is_editing && field.value.is_empty() {
                "_".to_string()
            } else {
                field.value.clone()
            };

            let input = Paragraph::new(display_value)
                .style(style)
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(title)
                        .border_style(border_style),
                );

            frame.render_widget(input, chunk);

            // カーソル表示
            if is_editing {
                frame.set_cursor_position((
                    chunk.x + 1 + display_width_up_to(&field.value, field.cursor),
                    chunk.y + 1,
                ));
            }
        }
    }

    // Genreフィールド(index=4)でサジェスト表示
    if app.form_index == 4 && !app.suggestions.is_empty()
        && (app.mode == Mode::Insert || app.selecting_suggestion)
    {
        let remaining_area = chunks.last().copied().unwrap_or(area);
        draw_suggestions(frame, app, remaining_area);
    }
}

/// 曲テーブル
fn draw_song_table(frame: &mut Frame, app: &App, area: Rect) {
    let header = Row::new(vec!["Artist", "Label", "Date", "Album", "Track", "Role", "Name", "Cnt"])
        .style(Style::default().add_modifier(Modifier::BOLD))
        .height(1);

    // list_offsetからvisible_rows分だけスライス
    let end = (app.list_offset + app.visible_rows).min(app.credits.len());
    let visible_songs = &app.credits[app.list_offset..end];

    let rows: Vec<Row> = visible_songs
        .iter()
        .enumerate()
        .map(|(i, song)| {
            let actual_index = app.list_offset + i;
            let style = row_style(app, actual_index);
            let role_str = song.role.clone().unwrap_or_default();
            let is_editing_album = app.editing_log_album && actual_index == app.list_index;
            let album_cell = if is_editing_album {
                Cell::from(format!(">{}", app.edit_buffer))
                    .style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD))
            } else if song.is_aoty {
                Cell::from(song.album.clone().unwrap_or_default()).style(Style::default().fg(GOLD))
            } else {
                Cell::from(song.album.clone().unwrap_or_default())
            };
            let track_cell = if song.is_soty {
                Cell::from(song.track.clone()).style(Style::default().fg(GOLD))
            } else {
                Cell::from(song.track.clone())
            };
            Row::new(vec![
                Cell::from(song.artist.clone()),
                Cell::from(song.label.clone().unwrap_or_default()),
                Cell::from(song.date.clone().unwrap_or_default()),
                album_cell,
                track_cell,
                Cell::from(role_str.clone()).style(Style::default().fg(role_color(&role_str))),
                {
                    let name = song.name.clone().unwrap_or_default();
                    let s = if app.writer_data_names.contains(&name) {
                        Style::default().fg(Color::White)
                    } else {
                        Style::default()
                    };
                    Cell::from(name).style(s)
                },
                Cell::from(song.count.map(|c| c.to_string()).unwrap_or_default()),
            ])
            .style(style)
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Percentage(14), // Artist
            Constraint::Percentage(9),  // Label
            Constraint::Percentage(11), // Date
            Constraint::Percentage(14), // Album
            Constraint::Percentage(17), // Track
            Constraint::Percentage(10), // Role
            Constraint::Percentage(20), // Name
            Constraint::Percentage(5),  // Count
        ],
    )
    .header(header)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(format!("Songs ({})", app.credits.len())),
    );

    frame.render_widget(table, area);
}

/// アーティストテーブル
fn draw_artist_table(frame: &mut Frame, app: &App, area: Rect) {
    // インライン編集中は別の描画関数を使う
    if app.mode == Mode::Insert && app.editing_field.is_some() {
        draw_artist_edit_view(frame, app, area);
        return;
    }

    let header = Row::new(vec!["Artist", "Label", "Memo"])
        .style(Style::default().add_modifier(Modifier::BOLD))
        .height(1);

    // list_offsetからvisible_rows分だけスライス
    let end = (app.list_offset + app.visible_rows).min(app.artists.len());
    let visible_artists = &app.artists[app.list_offset..end];

    let rows: Vec<Row> = visible_artists
        .iter()
        .enumerate()
        .map(|(i, artist)| {
            let actual_index = app.list_offset + i;
            let style = if actual_index == app.list_index && app.mode == Mode::Visual {
                Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)
            } else {
                row_style(app, actual_index)
            };
            Row::new(vec![
                artist.artist.clone(),
                artist.label.clone().unwrap_or_default(),
                artist.memo.clone().unwrap_or_default(),
            ])
            .style(style)
        })
        .collect();

    // タイトルにモードヒントを追加
    let title = match app.mode {
        Mode::Visual => format!("Artists ({}) [j/k: move, d: delete, u: undo, Esc: exit]", app.artists.len()),
        Mode::Normal => format!("Artists ({}) [v: visual, e: edit]", app.artists.len()),
        _ => format!("Artists ({})", app.artists.len()),
    };

    let table = Table::new(
        rows,
        [
            Constraint::Percentage(30),
            Constraint::Percentage(30),
            Constraint::Percentage(40),
        ],
    )
    .header(header)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(title),
    );

    frame.render_widget(table, area);
}

/// アーティストインライン編集ビュー
fn draw_artist_edit_view(frame: &mut Frame, app: &App, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),  // ヘッダー
            Constraint::Min(0),     // リスト
        ])
        .split(area);

    // ヘッダー
    let header = Paragraph::new("Artist              | Label              | Memo")
        .style(Style::default().add_modifier(Modifier::BOLD));
    frame.render_widget(header, chunks[0]);

    // list_offsetからvisible_rows分だけスライス
    let end = (app.list_offset + app.visible_rows).min(app.artists.len());
    let start = app.list_offset;

    let list_area = chunks[1];
    let row_height = 1u16;

    for (i, idx) in (start..end).enumerate() {
        if let Some(artist) = app.artists.get(idx) {
            let y = list_area.y + i as u16 * row_height;
            if y >= list_area.y + list_area.height {
                break;
            }

            let is_current = idx == app.list_index;
            let row_area = Rect::new(list_area.x, y, list_area.width, row_height);

            if is_current && app.editing_field.is_some() {
                // 編集中の行
                let col_widths = [
                    list_area.width * 30 / 100,
                    list_area.width * 30 / 100,
                    list_area.width * 40 / 100,
                ];
                let mut x_offset = list_area.x;

                // Artist (編集不可)
                let artist_text = Paragraph::new(artist.artist.clone())
                    .style(Style::default().fg(Color::DarkGray));
                frame.render_widget(artist_text, Rect::new(x_offset, y, col_widths[0], 1));
                x_offset += col_widths[0];

                // Label
                let label_style = if app.editing_field == Some(0) {
                    Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                let label_text = if app.editing_field == Some(0) {
                    format!(">{}", app.edit_buffer)
                } else {
                    artist.label.clone().unwrap_or_default()
                };
                let label = Paragraph::new(label_text).style(label_style);
                frame.render_widget(label, Rect::new(x_offset, y, col_widths[1], 1));

                // カーソル表示 (Label)
                if app.editing_field == Some(0) {
                    frame.set_cursor_position((
                        x_offset + 1 + display_width_up_to(&app.edit_buffer, app.edit_cursor),
                        y,
                    ));
                }
                x_offset += col_widths[1];

                // Memo
                let memo_style = if app.editing_field == Some(1) {
                    Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                let memo_text = if app.editing_field == Some(1) {
                    format!(">{}", app.edit_buffer)
                } else {
                    artist.memo.clone().unwrap_or_default()
                };
                let memo = Paragraph::new(memo_text).style(memo_style);
                frame.render_widget(memo, Rect::new(x_offset, y, col_widths[2], 1));

                // カーソル表示 (Memo)
                if app.editing_field == Some(1) {
                    frame.set_cursor_position((
                        x_offset + 1 + display_width_up_to(&app.edit_buffer, app.edit_cursor),
                        y,
                    ));
                }
            } else {
                // 通常の行
                let style = if is_current {
                    Style::default().fg(Color::Yellow)
                } else {
                    Style::default()
                };
                let text = format!(
                    "{:<20}| {:<18}| {}",
                    truncate_str(&artist.artist, 18),
                    truncate_str(&artist.label.clone().unwrap_or_default(), 16),
                    artist.memo.clone().unwrap_or_default()
                );
                let row = Paragraph::new(text).style(style);
                frame.render_widget(row, row_area);
            }
        }
    }
}

/// 文字列を指定長で切り詰め（文字数ベース）
fn truncate_str(s: &str, max_len: usize) -> String {
    let char_count = s.chars().count();
    if char_count > max_len {
        let truncated: String = s.chars().take(max_len.saturating_sub(3)).collect();
        format!("{}...", truncated)
    } else {
        s.to_string()
    }
}

/// ライターテーブル
fn draw_writer_table(frame: &mut Frame, app: &App, area: Rect) {
    let header = Row::new(vec!["Name", "RealName", "BirthDate", "BirthPlace", "Occupation", "Agency", "Debut", "Memo"])
        .style(Style::default().add_modifier(Modifier::BOLD))
        .height(1);

    // list_offsetからvisible_rows分だけスライス
    let end = (app.list_offset + app.visible_rows).min(app.writers.len());
    let visible_writers = &app.writers[app.list_offset..end];

    let rows: Vec<Row> = visible_writers
        .iter()
        .enumerate()
        .map(|(i, writer)| {
            let actual_index = app.list_offset + i;
            let style = row_style(app, actual_index);
            Row::new(vec![
                writer.name.clone(),
                writer.real_name.clone().unwrap_or_default(),
                writer.birth_date.clone().unwrap_or_default(),
                writer.birth_place.clone().unwrap_or_default(),
                writer.occupation.clone().unwrap_or_default(),
                writer.agency.clone().unwrap_or_default(),
                writer.debut.clone().unwrap_or_default(),
                writer.memo.clone().unwrap_or_default(),
            ])
            .style(style)
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Percentage(15),
            Constraint::Percentage(13),
            Constraint::Percentage(10),
            Constraint::Percentage(10),
            Constraint::Percentage(14),
            Constraint::Percentage(14),
            Constraint::Percentage(10),
            Constraint::Percentage(14),
        ],
    )
    .header(header)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(format!("Writers ({})", app.writers.len())),
    );

    frame.render_widget(table, area);
}

/// Ranking > Writer: 作家を曲数か再生回数の多い順に並べたテーブル。
/// 並べている方の列見出しを黄色にし、枠の右上に今の並べ方とRoleの絞り込みを出す
fn draw_writer_ranking(frame: &mut Frame, app: &App, area: Rect) {
    let by_plays = app.ranking_by == RankBy::Plays;
    let active = Style::default().fg(Color::Yellow);
    let (songs_header, plays_header) = if by_plays {
        (Cell::from("Songs"), Cell::from("Plays ▼").style(active))
    } else {
        (Cell::from("Songs ▼").style(active), Cell::from("Plays"))
    };
    // もう一方で並べたときの順位（曲数のわりによく聴いている作家などが分かる）
    let other_rank_header = if by_plays { "Songs #" } else { "Plays #" };
    let header = Row::new(vec![
        Cell::from("#"),
        Cell::from("Writer"),
        songs_header,
        plays_header,
        Cell::from(other_rank_header),
        Cell::from("Top Track"),
        Cell::from("Top Plays"),
    ])
    .style(Style::default().add_modifier(Modifier::BOLD))
    .height(1);

    let end = (app.list_offset + app.visible_rows).min(app.writer_ranking.len());
    let visible = &app.writer_ranking[app.list_offset..end];

    // 再生回数の順位は、1回も再生していなければ出さない
    let plays_rank = |w: &WriterRank| if w.plays > 0 { w.plays_rank.to_string() } else { "-".to_string() };
    let rows: Vec<Row> = visible
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let actual_index = app.list_offset + i;
            let (rank, other_rank) = if by_plays {
                (plays_rank(w), w.songs_rank.to_string())
            } else {
                (w.songs_rank.to_string(), plays_rank(w))
            };
            // SearchTrackのCreditsと同じく、WriterDataを登録した作家は白
            let name_style = if app.writer_data_names.contains(&w.name) {
                Style::default().fg(Color::White)
            } else {
                Style::default()
            };
            let (top_track, top_plays) = match &w.top {
                Some(((artist, track), n)) => (format!("{} - {}", artist, track), n.to_string()),
                None => (String::new(), String::new()),
            };
            Row::new(vec![
                Cell::from(rank),
                Cell::from(w.name.clone()).style(name_style),
                Cell::from(w.songs.to_string()),
                Cell::from(w.plays.to_string()),
                Cell::from(other_rank),
                Cell::from(top_track),
                Cell::from(top_plays),
            ])
            .style(row_style(app, actual_index))
        })
        .collect();

    // 枠の右上: 並べ方（Tab）とRoleの絞り込み（r/R）。選んでいるものを黄色にする
    let choice = |label: &str, selected: bool| {
        if selected {
            Span::styled(format!(" {} ", label), active.add_modifier(Modifier::BOLD))
        } else {
            Span::styled(format!(" {} ", label), Style::default().fg(Color::DarkGray))
        }
    };
    let mut switches = vec![
        Span::raw(" "),
        choice("Songs", !by_plays),
        choice("Plays", by_plays),
        Span::raw(" │ "),
        choice("All", app.ranking_role().is_none()),
    ];
    switches.extend(ROLES.iter().map(|role| choice(role, app.ranking_role() == Some(*role))));
    switches.push(Span::raw(" "));

    let table = Table::new(
        rows,
        [
            Constraint::Length(5),      // #
            Constraint::Percentage(24), // Writer
            Constraint::Length(8),      // Songs
            Constraint::Length(8),      // Plays
            Constraint::Length(8),      // 他方の順位
            Constraint::Fill(1),        // Top Track
            Constraint::Length(10),     // Top Plays
        ],
    )
    .header(header)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(format!("Writers ({})", app.writer_ranking.len()))
            .title(Line::from(switches).right_aligned()),
    );

    frame.render_widget(table, area);
}

/// TrackDataテーブル
fn draw_track_table(frame: &mut Frame, app: &App, area: Rect) {
    // 選択中の列は黄色、並べ替え中の列には向きを付ける
    let header = Row::new(TRACK_COLUMNS.iter().enumerate().map(|(i, name)| {
        let label = match app.track_sort {
            Some((col, desc)) if col == i => format!("{} {}", name, if desc { "▼" } else { "▲" }),
            _ => name.to_string(),
        };
        if i == app.track_column {
            Cell::from(label).style(Style::default().fg(Color::Yellow))
        } else {
            Cell::from(label)
        }
    }))
    .style(Style::default().add_modifier(Modifier::BOLD))
    .height(1);

    // list_offsetからvisible_rows分だけスライス
    let end = (app.list_offset + app.visible_rows).min(app.tracks.len());
    let visible_tracks = &app.tracks[app.list_offset..end];

    let rows: Vec<Row> = visible_tracks
        .iter()
        .enumerate()
        .map(|(i, track)| {
            let actual_index = app.list_offset + i;
            let style = row_style(app, actual_index);
            let duration = track
                .duration
                .map(|d| format!("{}:{:02}", d / 60, d % 60))
                .unwrap_or_default();
            let release = if track.is_title {
                "Title"
            } else if track.is_prerelease {
                "Pre"
            } else {
                "-"
            };
            let gold = |on: bool| if on { Style::default().fg(GOLD) } else { Style::default() };
            let genre_display = track.genres.as_ref()
                .map(|g| crate::models::genres_display(g))
                .unwrap_or_default();
            let plays = app
                .play_counts
                .get(&(track.artist.clone(), track.track.clone()))
                .map(|n| n.to_string())
                .unwrap_or_default();
            let cells = [
                (track.artist.clone(), Style::default()),
                (track.label.clone().unwrap_or_default(), Style::default()),
                (track.date.clone().unwrap_or_default(), Style::default()),
                (track.album.clone().unwrap_or_default(), gold(track.is_aoty)),
                (track.track.clone(), gold(track.is_soty)),
                (genre_display, Style::default()),
                (duration, Style::default()),
                (track.bpm.clone().unwrap_or_default(), Style::default()),
                (release.to_string(), Style::default()),
                (plays, Style::default()),
            ];
            Row::new(cells.into_iter().enumerate().map(|(col, (text, cell_style))| {
                // カーソル行の選択中の列を反転させる
                let cell_style = if actual_index == app.list_index && col == app.track_column {
                    cell_style.add_modifier(Modifier::REVERSED)
                } else {
                    cell_style
                };
                Cell::from(text).style(cell_style)
            }))
            .style(style)
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Percentage(14), // Artist
            Constraint::Percentage(8),  // Label
            Constraint::Percentage(9),  // Date
            Constraint::Percentage(15), // Album
            Constraint::Percentage(19), // Track
            Constraint::Percentage(12), // Genre
            Constraint::Percentage(6),  // Duration
            Constraint::Percentage(5),  // BPM
            Constraint::Percentage(6),  // Release
            Constraint::Percentage(6),  // Plays
        ],
    )
    .header(header)
    .block({
        let block = Block::default()
            .borders(Borders::ALL)
            .title(match app.track_filter {
                crate::tui::app::TrackFilter::Soty => format!("TrackData [SOTY] ({})", app.tracks.len()),
                crate::tui::app::TrackFilter::Aoty => format!("TrackData [AOTY] ({})", app.tracks.len()),
                crate::tui::app::TrackFilter::All => format!("TrackData ({})", app.tracks.len()),
            });
        // ListenBrainz の同期に失敗しているときだけ出す
        match &app.listenbrainz_error {
            Some(e) => block.title(Line::from(format!(" ListenBrainz: {} ", e)).style(Style::default().fg(Color::Red))),
            None => block,
        }
    });

    frame.render_widget(table, area);
}

/// Writer検索結果
fn draw_writer_result(frame: &mut Frame, app: &mut App, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(11), // WriterData + Statistics（8行）+ Yearly
            Constraint::Min(0),    // 曲リスト
        ])
        .split(area);

    // 上部を3分割: WriterData | Statistics | Yearly
    let top_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(33),
            Constraint::Percentage(30),
            Constraint::Percentage(37),
        ])
        .split(chunks[0]);

    // WriterData情報
    let writer_text = if let Some(ref wd) = app.search_writer_data {
        let mut lines = Vec::new();
        lines.push(format!("Name: {}", wd.name));
        if let Some(ref v) = wd.real_name { lines.push(format!("Real Name: {}", v)); }
        if let Some(ref v) = wd.birth_date {
            let age_str = calc_age(v).map_or(String::new(), |a| format!(" ({})", a));
            lines.push(format!("Birth Date: {}{}", v, age_str));
        }
        if let Some(ref v) = wd.birth_place { lines.push(format!("Birth Place: {}", v)); }
        if let Some(ref v) = wd.occupation { lines.push(format!("Occupation: {}", v)); }
        if let Some(ref v) = wd.agency { lines.push(format!("Agency: {}", v)); }
        if let Some(ref v) = wd.debut { lines.push(format!("Debut: {}", v)); }
        if let Some(ref v) = wd.memo { lines.push(format!("Memo: {}", v)); }
        lines.join("\n")
    } else {
        "No writer data registered".to_string()
    };

    let writer_info = Paragraph::new(writer_text)
        .block(Block::default().borders(Borders::ALL).title("Writer Data"))
        .wrap(Wrap { trim: true });

    frame.render_widget(writer_info, top_chunks[0]);

    // 統計情報（表形式）
    let stats_map: std::collections::HashMap<&str, i64> = app.writer_stats.iter()
        .map(|(r, c)| (r.as_str(), *c))
        .collect();
    let rank_map: std::collections::HashMap<&str, i64> = app.writer_ranks.iter()
        .map(|(r, c)| (r.as_str(), *c))
        .collect();

    let role_rows = vec![
        ("lyricist", stats_map.get("lyricist").copied().unwrap_or(0)),
        ("composer", stats_map.get("composer").copied().unwrap_or(0)),
        ("arranger", stats_map.get("arranger").copied().unwrap_or(0)),
        ("writer", stats_map.get("writer").copied().unwrap_or(0)),
        ("total", app.writer_total_count),
        ("AOTY", app.writer_aoty_count),
        ("SOTY", app.writer_soty_count),
    ];

    let stats_header = Row::new(vec!["Role", "Sum", "Rank"])
        .style(Style::default().add_modifier(Modifier::BOLD))
        .height(1);

    let mut stats_rows: Vec<Row> = role_rows.iter().map(|(role, count)| {
        let rank = rank_map.get(role).copied().unwrap_or(0);
        Row::new(vec![
            Cell::from(role.to_string()).style(Style::default().fg(role_color(role))),
            Cell::from(count.to_string()),
            Cell::from(if *count > 0 { rank.to_string() } else { "-".to_string() }),
        ])
    }).collect();
    // 関わった曲の再生回数の合計と、その順位（Ranking > Writer の全Roleと同じ）
    let (plays, plays_rank) = match &app.search_writer_rank {
        Some(w) if w.plays > 0 => (w.plays.to_string(), w.plays_rank.to_string()),
        _ => ("0".to_string(), "-".to_string()),
    };
    stats_rows.push(Row::new(vec![
        Cell::from("plays").style(Style::default().fg(Color::Cyan)),
        Cell::from(plays),
        Cell::from(plays_rank),
    ]));

    let stats_table = Table::new(
        stats_rows,
        [
            Constraint::Percentage(40),
            Constraint::Percentage(30),
            Constraint::Percentage(30),
        ],
    )
    .header(stats_header)
    .block(Block::default().borders(Borders::ALL).title("Statistics"));

    frame.render_widget(stats_table, top_chunks[1]);

    // Yearly棒グラフ
    let yearly_map: std::collections::HashMap<String, i64> = app.writer_yearly.iter().cloned().collect();

    let bars: Vec<Bar> = (2022..=2026)
        .map(|y| {
            let count = yearly_map.get(&y.to_string()).copied().unwrap_or(0);
            Bar::default()
                .value(count as u64)
                .label(Line::from(format!("({})", y % 100)))
                .style(Style::default().fg(Color::Cyan))
        })
        .collect();

    let yearly_chart = BarChart::default()
        .block(Block::default().borders(Borders::ALL).title("Yearly"))
        .data(BarGroup::default().bars(&bars))
        .bar_width(4)
        .bar_gap(1)
        .value_style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD));

    frame.render_widget(yearly_chart, top_chunks[2]);

    // 曲リスト（実際の領域に合わせてvisible_rowsを再計算）
    let table_height = chunks[1].height as usize;
    if table_height > 3 {
        app.visible_rows = table_height - 3; // ボーダー2行 + ヘッダー1行
    }
    // スクロール位置を補正
    if app.list_index >= app.list_offset + app.visible_rows {
        app.list_offset = app.list_index - app.visible_rows + 1;
    }

    let header = Row::new(vec!["Artist", "Track", "Role", "Date", "Plays"])
        .style(Style::default().add_modifier(Modifier::BOLD))
        .height(1);

    // list_offsetからvisible_rows分だけスライス
    let end = (app.list_offset + app.visible_rows).min(app.search_results.len());
    let visible_results = &app.search_results[app.list_offset..end];

    let rows: Vec<Row> = visible_results
        .iter()
        .enumerate()
        .map(|(i, song)| {
            let actual_index = app.list_offset + i;
            let style = row_style(app, actual_index);
            let role_str = song.role.clone().unwrap_or_default();
            let track_cell = if song.is_soty {
                Cell::from(song.track.clone()).style(Style::default().fg(GOLD))
            } else {
                Cell::from(song.track.clone())
            };
            let plays = app
                .play_counts
                .get(&(song.artist.clone(), song.track.clone()))
                .map(|n| n.to_string())
                .unwrap_or_default();
            Row::new(vec![
                Cell::from(song.artist.clone()),
                track_cell,
                Cell::from(role_str.clone()).style(Style::default().fg(role_color(&role_str))),
                Cell::from(song.date.clone().unwrap_or_default()),
                Cell::from(plays),
            ])
            .style(style)
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Percentage(24),
            Constraint::Percentage(34),
            Constraint::Percentage(16),
            Constraint::Percentage(16),
            Constraint::Percentage(10),
        ],
    )
    .header(header)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(format!("Songs ({})", app.search_results.len())),
    );

    frame.render_widget(table, chunks[1]);
}

/// TrackDataブロックの描画ヘルパー（縦配置用）
fn draw_track_data_vertical(frame: &mut Frame, td: &crate::models::TrackData, credit: Option<&crate::models::CreditData>, artist_label: Option<&str>, area: Rect) {
    let album = credit.and_then(|c| c.album.as_deref()).unwrap_or("");
    let label = artist_label.unwrap_or("");
    let date = credit.and_then(|c| c.date.as_deref()).unwrap_or("");
    let dur = td.duration.map(|d| format!("{}:{:02}", d / 60, d % 60)).unwrap_or_default();
    let bpm = td.bpm.clone().unwrap_or_default();
    let release = if td.is_title { "Title" } else if td.is_prerelease { "Pre" } else { "-" };
    let aoty = if td.is_aoty { "*" } else { "-" };
    let soty = if td.is_soty { "*" } else { "-" };
    let spotify = if td.spotify.as_ref().map_or(false, |s| !s.is_empty()) { "#" } else { "" };
    let genre_display = td.genres.as_ref()
        .map(|g| crate::models::genres_display(g))
        .unwrap_or_default();

    let lines = vec![
        Line::from(vec![
            Span::styled("Album: ", Style::default().fg(Color::DarkGray)),
            if td.is_aoty { Span::styled(album, Style::default().fg(GOLD)) } else { Span::raw(album) },
        ]),
        Line::from(vec![
            Span::styled("Label: ", Style::default().fg(Color::DarkGray)),
            Span::raw(label),
        ]),
        Line::from(vec![
            Span::styled("Date:  ", Style::default().fg(Color::DarkGray)),
            Span::raw(date),
        ]),
        Line::from(vec![
            Span::styled("Genre: ", Style::default().fg(Color::DarkGray)),
            Span::raw(&genre_display),
        ]),
        Line::from(vec![
            Span::styled("Dur:   ", Style::default().fg(Color::DarkGray)),
            Span::raw(&dur),
        ]),
        Line::from(vec![
            Span::styled("BPM:   ", Style::default().fg(Color::DarkGray)),
            Span::raw(&bpm),
        ]),
        Line::from(vec![
            Span::styled("Rel:   ", Style::default().fg(Color::DarkGray)),
            Span::raw(release),
        ]),
        Line::from(vec![
            Span::styled("AOTY:  ", Style::default().fg(Color::DarkGray)),
            if td.is_aoty { Span::styled(aoty, Style::default().fg(GOLD)) } else { Span::raw(aoty) },
        ]),
        Line::from(vec![
            Span::styled("SOTY:  ", Style::default().fg(Color::DarkGray)),
            if td.is_soty { Span::styled(soty, Style::default().fg(GOLD)) } else { Span::raw(soty) },
        ]),
        Line::from(vec![
            Span::styled("Spotify: ", Style::default().fg(Color::DarkGray)),
            Span::raw(spotify),
        ]),
    ];

    let track_info = Paragraph::new(lines)
        .style(Style::default().fg(Color::White))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title("TrackData")
                .border_style(Style::default().fg(Color::DarkGray)),
        );
    frame.render_widget(track_info, area);
}

/// Song検索結果
fn draw_song_result(frame: &mut Frame, app: &mut App, area: Rect) {
    // 常に固定レイアウト: 上部(Album + TrackData) + 下部(Credits)
    let top_height: u16 = 13; // 11行 + ボーダー2行

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(top_height),
            Constraint::Min(0),
        ])
        .split(area);

    // 横分割: Album | TrackData | Around-The-Day Drops | Plays
    let top_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(22), // Album: 20文字 + ボーダー2
            Constraint::Fill(1),    // TrackData (均等)
            Constraint::Fill(1),    // Around-The-Day Drops (均等)
            Constraint::Fill(1),    // Plays (均等)
        ])
        .split(chunks[0]);

    // Albumブロック（アートがあれば256色カラー、なければ空欄）
    if let Some(ref art_lines) = app.album_art_current {
        let art_text: Vec<Line> = art_lines.iter().map(|row| {
            let spans: Vec<Span> = row.iter().map(|&(ch, r, g, b)| {
                Span::styled(
                    ch.to_string(),
                    Style::default().fg(Color::Indexed(rgb_to_256(r, g, b))),
                )
            }).collect();
            Line::from(spans)
        }).collect();
        let art = Paragraph::new(art_text)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title("Art")
                    .border_style(Style::default().fg(Color::DarkGray)),
            );
        frame.render_widget(art, top_chunks[0]);
    } else {
        draw_art_placeholder(frame, app, top_chunks[0]);
    }

    // TrackData（縦配置）
    if let Some(ref td) = app.search_track_data {
        draw_track_data_vertical(frame, td, app.search_results.first(), app.search_artist_label.as_deref(), top_chunks[1]);
    } else {
        let empty = Block::default()
            .borders(Borders::ALL)
            .title("TrackData")
            .border_style(Style::default().fg(Color::DarkGray));
        frame.render_widget(empty, top_chunks[1]);
    }

    // Around-The-Day Drops
    draw_around_day(frame, app, top_chunks[2], "Around-The-Day Drops");

    // Plays
    draw_plays(frame, app, top_chunks[3]);

    // 下半分: 左に Credits、右に Description（上）と Full Credits（下）。どちらも無ければ Credits だけ（ブラウザ版と同じ）
    let credit_area = if app.note_panels().is_empty() {
        chunks[1]
    } else {
        let bottom = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(chunks[1]);
        draw_song_notes(frame, app, bottom[1], Direction::Vertical);
        bottom[0]
    };

    // Credits テーブル（実際の領域に合わせてvisible_rowsを再計算）
    let table_height = credit_area.height as usize;
    if table_height > 3 {
        app.visible_rows = table_height - 3;
    }
    if app.list_index >= app.list_offset + app.visible_rows {
        app.list_offset = app.list_index - app.visible_rows + 1;
    }

    let header = Row::new(vec!["Role", "Name", "Count"])
        .style(Style::default().add_modifier(Modifier::BOLD))
        .height(1);

    let end = (app.list_offset + app.visible_rows).min(app.search_results.len());
    let visible_results = &app.search_results[app.list_offset..end];

    let rows: Vec<Row> = visible_results
        .iter()
        .enumerate()
        .map(|(i, song)| {
            let actual_index = app.list_offset + i;
            let style = row_style(app, actual_index);
            let role_str = song.role.clone().unwrap_or_default();
            let name = song.name.clone().unwrap_or_default();
            let name_style = if app.writer_data_names.contains(&name) {
                Style::default().fg(Color::White)
            } else {
                Style::default()
            };
            Row::new(vec![
                Cell::from(role_str.clone()).style(Style::default().fg(role_color(&role_str))),
                Cell::from(name).style(name_style),
                Cell::from(song.count.map(|c| c.to_string()).unwrap_or_default()),
            ])
            .style(style)
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Percentage(30),
            Constraint::Percentage(50),
            Constraint::Percentage(20),
        ],
    )
    .header(header)
    .block(Block::default().borders(Borders::ALL).title("Credits"));

    frame.render_widget(table, credit_area);
}

/// 曲の Description と Full Credits（中身のあるものだけ）を area に並べる。
/// 横に並べるときは同じ幅。縦に並べるときは、短いほうを中身の高さにして残りを長いほうに回す（どちらも長ければ半分ずつ）
fn draw_song_notes(frame: &mut Frame, app: &mut App, area: Rect, direction: Direction) {
    let panels = app.note_panels();
    let constraints = match (direction, panels.as_slice()) {
        (Direction::Vertical, [first, second]) => {
            let width = area.width.saturating_sub(2);
            let need = |panel| note_line_count(app, panel, width).saturating_add(2);
            let (a, b) = (need(*first), need(*second));
            let half = area.height / 2;
            if a <= half || a.saturating_add(b) <= area.height {
                vec![Constraint::Length(a), Constraint::Fill(1)]
            } else if b <= area.height - half {
                vec![Constraint::Fill(1), Constraint::Length(b)]
            } else {
                vec![Constraint::Fill(1), Constraint::Fill(1)]
            }
        }
        _ => vec![Constraint::Fill(1); panels.len()],
    };
    let chunks = Layout::default().direction(direction).constraints(constraints).split(area);
    for (i, panel) in panels.into_iter().enumerate() {
        draw_note_panel(frame, app, chunks[i], i, panel);
    }
}

/// 文章の枠の見出しと中身（折り返す前）。
/// 曲の説明は日本語訳があれば訳（t で原文）。ジャンルの説明は Markdown を文字の飾りにする
fn note_content(app: &App, panel: NotePanel) -> (Line<'static>, Text<'static>) {
    let note = app.song_note.as_ref();
    let (title, text) = match panel {
        NotePanel::Description => {
            let original = note.and_then(|n| n.description.as_deref()).unwrap_or("");
            match note.and_then(|n| n.description_ja.as_deref()) {
                Some(ja) => {
                    let on = Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD);
                    let off = Style::default().fg(Color::DarkGray);
                    let (orig_style, ja_style) = if app.note_original { (on, off) } else { (off, on) };
                    let title = Line::from(vec![
                        Span::raw("Description "),
                        Span::styled("原文", orig_style),
                        Span::styled("/", off),
                        Span::styled("日本語", ja_style),
                    ]);
                    (title, plain_text(if app.note_original { original } else { ja }))
                }
                None => (Line::from("Description"), plain_text(original)),
            }
        }
        NotePanel::FullCredits => {
            (Line::from("Full Credits"), plain_text(note.and_then(|n| n.credits_text.as_deref()).unwrap_or("")))
        }
        NotePanel::GenreDescription => {
            let md = app.genre_note.as_ref().and_then(|n| n.description.as_deref()).unwrap_or("");
            (Line::from("Description"), crate::tui::markdown::to_text(md))
        }
    };
    (title, text)
}

/// 文章の枠の中身を width で折り返したときの行数
fn note_line_count(app: &App, panel: NotePanel, width: u16) -> u16 {
    let lines = crate::tui::wrap::wrap_text(&note_content(app, panel).1, width).len();
    lines.min(u16::MAX as usize) as u16
}

/// 貼ったままの文章。タブは幅が無いので空白にする
fn plain_text(s: &str) -> Text<'static> {
    Text::from(s.trim_end().replace('\t', "    "))
}

/// 文章の枠。折り返して出し、はみ出す分は Tab で選んで j/k でスクロールする（どこを見ているかは右下に出す）。
/// index は app.note_panels() の中の位置。選んでいる枠は枠線を黄色にする
fn draw_note_panel(frame: &mut Frame, app: &mut App, area: Rect, index: usize, panel: NotePanel) {
    let (title, text) = note_content(app, panel);
    let height = area.height.saturating_sub(2);
    let lines = crate::tui::wrap::wrap_text(&text, area.width.saturating_sub(2));
    let total = lines.len().min(u16::MAX as usize) as u16;
    // j/k・G は末尾を気にせず動かすので、ここで詰める
    let scroll = app.note_scroll[index].min(total.saturating_sub(height));
    app.note_scroll[index] = scroll;
    app.note_height[index] = height;

    let focused = app.focused_note() == Some(index);
    let mut block = Block::default()
        .borders(Borders::ALL)
        .title(title)
        .border_style(Style::default().fg(if focused { Color::Yellow } else { Color::DarkGray }));
    if total > height {
        block = block.title_bottom(Line::from(format!(" {}-{}/{} ", scroll + 1, scroll + height, total)).right_aligned());
    }
    frame.render_widget(Paragraph::new(lines).block(block).scroll((scroll, 0)), area);
}

/// View > Genre: ジャンルの一覧（曲の多い順）
fn draw_genre_table(frame: &mut Frame, app: &App, area: Rect) {
    let header = Row::new(vec!["Genre", "Songs", "Note"])
        .style(Style::default().add_modifier(Modifier::BOLD))
        .height(1);

    let end = (app.list_offset + app.visible_rows).min(app.genres.len());
    let rows: Vec<Row> = app.genres[app.list_offset..end]
        .iter()
        .enumerate()
        .map(|(i, g)| {
            let style = row_style(app, app.list_offset + i);
            Row::new(vec![
                format!("#{}", g.genre),
                g.songs.to_string(),
                if g.has_note { "✓".to_string() } else { String::new() },
            ])
            .style(style)
        })
        .collect();

    // ジャンル名は短いので、いちばん長い名前に合わせる（広げると Songs・Note が名前から離れて読みにくい）
    let name_width = app.genres.iter().map(|g| display_width_up_to(&g.genre, usize::MAX) + 3).max().unwrap_or(0).max(8);
    let table = Table::new(rows, [Constraint::Length(name_width), Constraint::Length(7), Constraint::Length(4)])
        .header(header)
        .block(Block::default().borders(Borders::ALL).title(format!("Genre ({})", app.genres.len())));
    frame.render_widget(table, area);
}

/// ジャンルのページ: 上に説明（あれば）、下にそのジャンルの曲（新しい順）
fn draw_genre_result(frame: &mut Frame, app: &mut App, area: Rect) {
    let songs_area = if app.note_panels().contains(&NotePanel::GenreDescription) {
        // 説明は中身の高さまで、ただし半分まで（残りはスクロール）
        let need = note_line_count(app, NotePanel::GenreDescription, area.width.saturating_sub(2)).saturating_add(2);
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(need.min(area.height / 2).max(3)), Constraint::Min(0)])
            .split(area);
        draw_note_panel(frame, app, chunks[0], 0, NotePanel::GenreDescription);
        chunks[1]
    } else {
        area
    };

    // 曲の表の実際の高さに合わせてvisible_rowsを再計算（枠2行 + 見出し1行）
    let table_height = songs_area.height as usize;
    if table_height > 3 {
        app.visible_rows = table_height - 3;
    }
    if app.list_index >= app.list_offset + app.visible_rows {
        app.list_offset = app.list_index + 1 - app.visible_rows;
    }

    let header = Row::new(vec!["Date", "Artist", "Track", "Album", "Genre", "BPM", "Plays"])
        .style(Style::default().add_modifier(Modifier::BOLD))
        .height(1);
    let gold = |on: bool| if on { Style::default().fg(GOLD) } else { Style::default() };
    let end = (app.list_offset + app.visible_rows).min(app.genre_songs.len());
    let rows: Vec<Row> = app.genre_songs[app.list_offset..end]
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let style = row_style(app, app.list_offset + i);
            let plays = app
                .play_counts
                .get(&(t.artist.clone(), t.track.clone()))
                .map(|n| n.to_string())
                .unwrap_or_default();
            Row::new(vec![
                Cell::from(t.date.clone().unwrap_or_default()),
                Cell::from(t.artist.clone()),
                Cell::from(t.track.clone()).style(gold(t.is_soty)),
                Cell::from(t.album.clone().unwrap_or_default()).style(gold(t.is_aoty)),
                Cell::from(t.genres.as_ref().map(|g| crate::models::genres_display(g)).unwrap_or_default()),
                Cell::from(t.bpm.clone().unwrap_or_default()),
                Cell::from(plays),
            ])
            .style(style)
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Percentage(10), // Date
            Constraint::Percentage(16), // Artist
            Constraint::Percentage(22), // Track
            Constraint::Percentage(20), // Album
            Constraint::Percentage(17), // Genre
            Constraint::Percentage(7),  // BPM
            Constraint::Percentage(8),  // Plays
        ],
    )
    .header(header)
    .block(Block::default().borders(Borders::ALL).title(format!("Songs ({})", app.genre_songs.len())));
    frame.render_widget(table, songs_area);
}

/// Around-The-Day Drops描画
fn draw_around_day(frame: &mut Frame, app: &App, area: Rect, title: &str) {
    let mut lines: Vec<Line> = Vec::new();

    for (md, items) in &app.around_day_drops {
        // MM-DDヘッダー
        lines.push(Line::from(Span::styled(
            md.as_str(),
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        )));
        if items.is_empty() {
            lines.push(Line::from(Span::styled(
                "  (none)",
                Style::default().fg(Color::DarkGray),
            )));
        } else {
            for (year, artist, track) in items {
                lines.push(Line::from(format!("  {} {} - {}", year, artist, track)));
            }
        }
    }

    let block = Paragraph::new(lines)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(title)
                .border_style(Style::default().fg(Color::DarkGray)),
        );
    frame.render_widget(block, area);
}

/// Plays描画: 上に年ごとの横棒、下に月ごとの縦棒（右端が今月。入りきらない古い月は切る）
fn draw_plays(frame: &mut Frame, app: &App, area: Rect) {
    let total: i64 = app.track_monthly_plays.values().sum();
    let block = Block::default()
        .borders(Borders::ALL)
        .title(if total > 0 { format!("Plays ({})", total) } else { "Plays".to_string() })
        .border_style(Style::default().fg(Color::DarkGray));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let today = Local::now().date_naive();
    let series = month_series(&app.track_monthly_plays, (today.year(), today.month()));
    if series.is_empty() {
        let none = Paragraph::new(Span::styled("(none)", Style::default().fg(Color::DarkGray)));
        frame.render_widget(none, inner);
        return;
    }

    // 年ごとの合計。月グラフに縦棒3行 + 回数1行 + 目盛り1行を残し、入りきらない古い年は切る
    let mut years: Vec<(i32, i64)> = Vec::new();
    for &((y, _), n) in &series {
        match years.last_mut() {
            Some((last, sum)) if *last == y => *sum += n,
            _ => years.push((y, n)),
        }
    }
    let height = inner.height as usize;
    let year_rows = years.len().min(height.saturating_sub(5));
    let years = &years[years.len() - year_rows..];
    // 縦棒が4行以上残るときだけ、年ごとと月ごとの間を1行空ける
    let sep = u16::from(height >= year_rows + 1 + 4 + 2);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(year_rows as u16), // 年ごと
            Constraint::Length(sep),              // 区切り
            Constraint::Min(0),                   // 月ごと
            Constraint::Length(1),                // 多い月の回数
            Constraint::Length(1),                // 目盛り（年）
        ])
        .split(inner);

    // 最多の回数は Writer の Yearly と同じ黄色の太字
    let value_style = Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD);
    let max_year = years.iter().map(|&(_, n)| n).max().unwrap_or(0);
    let count_w = max_year.to_string().len();
    let bar_w = (inner.width as usize).saturating_sub(3 + 1 + count_w); // "YY " + 棒 + " " + 回数
    let year_lines: Vec<Line> = years
        .iter()
        .map(|&(y, n)| {
            Line::from(vec![
                Span::styled(format!("{} ", short_year(y)), Style::default().fg(Color::DarkGray)),
                Span::styled(format!("{:<bar_w$}", hbar(n, max_year, bar_w)), Style::default().fg(Color::Cyan)),
                Span::styled(
                    format!(" {:>count_w$}", n),
                    if n == max_year { value_style } else { Style::default() },
                ),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(year_lines), rows[0]);

    let width = rows[2].width as usize;
    let (shown, bar_width, bar_gap) = month_layout(series.len(), width);
    let months = &series[series.len() - shown..];

    let bars: Vec<Bar> = months
        .iter()
        .map(|&(_, n)| {
            Bar::default()
                .value(n as u64)
                .text_value(String::new())
                .style(Style::default().fg(Color::Cyan))
        })
        .collect();
    let month_chart = BarChart::default()
        .data(BarGroup::default().bars(&bars))
        .bar_width(bar_width as u16)
        .bar_gap(bar_gap as u16);
    frame.render_widget(month_chart, rows[2]);

    let max_month = months.iter().map(|&(_, n)| n).max().unwrap_or(0);
    let mut count_spans: Vec<Span> = Vec::new();
    let mut col = 0;
    for (x, n) in top_month_counts(months, bar_width + bar_gap, bar_width, width) {
        let text = n.to_string();
        count_spans.push(Span::raw(" ".repeat(x - col)));
        col = x + text.len();
        count_spans.push(Span::styled(text, if n == max_month { value_style } else { Style::default() }));
    }
    frame.render_widget(Paragraph::new(Line::from(count_spans)), rows[3]);

    let axis = year_axis(months, bar_width + bar_gap, width);
    frame.render_widget(Paragraph::new(Span::styled(axis, Style::default().fg(Color::DarkGray))), rows[4]);
}

/// 年の下2桁（2024 → "24"）
fn short_year(year: i32) -> String {
    format!("{:02}", year.rem_euclid(100))
}

/// 最初に再生した月から end の月までの、月ごとの再生回数（再生の無い月は0）
fn month_series(months: &std::collections::BTreeMap<String, i64>, end: (i32, u32)) -> Vec<((i32, u32), i64)> {
    let counts: std::collections::HashMap<(i32, u32), i64> = months
        .iter()
        .filter_map(|(ym, &n)| {
            let (y, m) = ym.split_once('-')?;
            Some(((y.parse().ok()?, m.parse().ok()?), n))
        })
        .collect();
    let (Some(&first), Some(&last)) = (counts.keys().min(), counts.keys().max()) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    let mut ym = first;
    while ym <= end.max(last) {
        out.push((ym, counts.get(&ym).copied().unwrap_or(0)));
        ym = if ym.1 == 12 { (ym.0 + 1, 1) } else { (ym.0, ym.1 + 1) };
    }
    out
}

/// 月グラフに出す月数と、棒の幅・間隔。
/// 全部入るなら間を空けて太くし（最大3）、入らなければ1月1文字にして古い月を切る
fn month_layout(months: usize, width: usize) -> (usize, usize, usize) {
    let shown = months.min(width).max(1);
    let gap = if 2 * shown <= width + 1 { 1 } else { 0 };
    let bar_width = ((width + gap) / shown).saturating_sub(gap).clamp(1, 3);
    (shown, bar_width, gap)
}

/// 月グラフの棒の下に書く回数。多い月から3つまで、棒の真ん中の下に書く。
/// 書いた回数と重なる月（隣の月など）は飛ばして、次に多い月に書く。戻り値は (位置, 回数) の位置順
fn top_month_counts(months: &[((i32, u32), i64)], step: usize, bar_width: usize, width: usize) -> Vec<(usize, i64)> {
    let mut order: Vec<usize> = (0..months.len()).filter(|&i| months[i].1 > 0).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(months[i].1));

    let mut labels: Vec<(usize, i64)> = Vec::new();
    let len_of = |n: i64| n.to_string().len();
    for i in order {
        if labels.len() == 3 {
            break;
        }
        let n = months[i].1;
        let len = len_of(n);
        // 枠からはみ出すなら内側へずらす
        let x = ((i * step) as isize + (bar_width as isize - len as isize) / 2)
            .clamp(0, width.saturating_sub(len) as isize) as usize;
        // 隣の回数とは1文字空ける
        if labels.iter().all(|&(lx, ln)| x + len < lx || lx + len_of(ln) < x) {
            labels.push((x, n));
        }
    }
    labels.sort();
    labels
}

/// 月グラフの目盛り。各年の1月の位置に年を書く。
/// 左端が1月でないときは、次の年と重ならなければ左端にもその年を書く
fn year_axis(months: &[((i32, u32), i64)], step: usize, width: usize) -> String {
    let mut labels: Vec<(usize, String)> = months
        .iter()
        .enumerate()
        .filter(|(_, ((_, m), _))| *m == 1)
        .map(|(i, ((y, _), _))| (i * step, short_year(*y)))
        .collect();
    if let Some(&((y, m), _)) = months.first() {
        let label = short_year(y);
        let next_x = labels.first().map_or(width, |(x, _)| *x);
        if m != 1 && next_x > label.len() {
            labels.insert(0, (0, label));
        }
    }

    let mut kept: Vec<(usize, String)> = Vec::new();
    for (x, label) in labels {
        let after_last = kept.last().is_none_or(|(lx, l)| x > lx + l.len());
        if after_last && x + label.len() <= width {
            kept.push((x, label));
        }
    }
    place_labels(kept)
}

/// (位置, 文字列) を1行に並べる。位置の順で、重ならないこと
fn place_labels(labels: Vec<(usize, String)>) -> String {
    let mut line = String::new();
    for (x, label) in labels {
        line.push_str(&" ".repeat(x - line.len()));
        line.push_str(&label);
    }
    line
}

/// 横棒（1/8刻み）。max のときに width 文字。0でなければ最低でも1/8は出す
fn hbar(value: i64, max: i64, width: usize) -> String {
    if value <= 0 || max <= 0 || width == 0 {
        return String::new();
    }
    let eighths = ((value * width as i64 * 8) / max).max(1) as usize;
    let (full, rest) = (eighths / 8, eighths % 8);
    let mut bar = "█".repeat(full);
    if rest > 0 {
        bar.push(['▏', '▎', '▍', '▌', '▋', '▊', '▉'][rest - 1]);
    }
    bar
}

/// Art枠のプレースホルダー（Loading or 空）
fn draw_art_placeholder(frame: &mut Frame, app: &App, area: Rect) {
    if app.album_art_receiver.is_some() {
        let spinner = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
        let ch = spinner[app.tick % spinner.len()];
        let inner_height = area.height.saturating_sub(2) as usize;
        let pad = inner_height / 2;
        let mut lines: Vec<Line> = (0..pad).map(|_| Line::from("")).collect();
        lines.push(Line::from(Span::styled(
            format!("{} Loading", ch),
            Style::default().fg(Color::DarkGray),
        )));
        let art = Paragraph::new(lines)
            .alignment(ratatui::layout::Alignment::Center)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title("Art")
                    .border_style(Style::default().fg(Color::DarkGray)),
            );
        frame.render_widget(art, area);
    } else {
        let art = Block::default()
            .borders(Borders::ALL)
            .title("Album")
            .border_style(Style::default().fg(Color::DarkGray));
        frame.render_widget(art, area);
    }
}

/// RGBを256色パレットのインデックスに変換（6x6x6カラーキューブ: 16-231）
fn rgb_to_256(r: u8, g: u8, b: u8) -> u8 {
    let r6 = ((r as u16 * 5 + 127) / 255) as u8;
    let g6 = ((g as u16 * 5 + 127) / 255) as u8;
    let b6 = ((b as u16 * 5 + 127) / 255) as u8;
    16 + 36 * r6 + 6 * g6 + b6
}

/// Quizヘッダー
fn draw_quiz_header(frame: &mut Frame, question: usize, total: usize, score: usize, mode: Mode, area: Rect) {
    let mode_str = match mode {
        Mode::Normal => "[NORMAL]",
        Mode::Insert => "[INSERT]",
        Mode::Search => "[SEARCH]",
        Mode::Visual => "[VISUAL]",
    };
    let header = Paragraph::new(Line::from(vec![
        Span::styled("Quiz", Style::default().add_modifier(Modifier::BOLD)),
        Span::raw(format!(" ({}/{})  ", question, total)),
        Span::styled(format!("Score: {}", score), Style::default().fg(Color::Cyan)),
        Span::raw("  "),
        Span::styled(mode_str, Style::default().fg(Color::Yellow)),
    ]))
    .block(Block::default().borders(Borders::ALL));
    frame.render_widget(header, area);
}

/// Quiz正誤結果画面
fn draw_quiz_result(frame: &mut Frame, app: &mut App, area: Rect) {
    // 上: Result(全幅)  下: Art + TrackData
    let result_height: u16 = if app.quiz_last_correct { 5 } else { 6 };
    let art_height: u16 = 12;

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(result_height),
            Constraint::Length(art_height),
            Constraint::Min(0),
        ])
        .split(area);

    // Result（正誤表示）全幅
    let mark = if app.quiz_last_correct { "O" } else { "X" };
    let mark_color = if app.quiz_last_correct { Color::Green } else { Color::Red };

    let mut lines = vec![
        Line::from(vec![
            Span::raw("  "),
            Span::styled(mark, Style::default().fg(mark_color).add_modifier(Modifier::BOLD)),
            Span::raw("  "),
            Span::styled("Score: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                format!("{} / {}", app.quiz_score, app.quiz_current + 1),
                Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            ),
        ]),
    ];

    if !app.quiz_last_correct {
        lines.push(Line::from(vec![
            Span::styled("  Your Answer: ", Style::default().fg(Color::DarkGray)),
            Span::styled(&app.quiz_last_answer, Style::default().fg(Color::Red)),
        ]));
    }
    lines.push(Line::from(vec![
        Span::styled("  Correct:     ", Style::default().fg(Color::DarkGray)),
        Span::styled(&app.quiz_last_actual, Style::default().fg(Color::Green)),
    ]));

    let result_block = Paragraph::new(lines)
        .block(Block::default().borders(Borders::ALL).title("Result"));
    frame.render_widget(result_block, chunks[0]);

    // 横分割: Art(22) + TrackData(残り)
    let bottom_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(22),
            Constraint::Min(0),
        ])
        .split(chunks[1]);

    // Album Art
    if let Some(ref art_lines) = app.album_art_current {
        let art_text: Vec<Line> = art_lines.iter().map(|row| {
            let spans: Vec<Span> = row.iter().map(|&(ch, r, g, b)| {
                Span::styled(
                    ch.to_string(),
                    Style::default().fg(Color::Indexed(rgb_to_256(r, g, b))),
                )
            }).collect();
            Line::from(spans)
        }).collect();
        let art = Paragraph::new(art_text)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title("Art")
                    .border_style(Style::default().fg(Color::DarkGray)),
            );
        frame.render_widget(art, bottom_chunks[0]);
    } else {
        draw_art_placeholder(frame, app, bottom_chunks[0]);
    }

    // TrackData
    if let Some(ref td) = app.search_track_data {
        draw_track_data_vertical(frame, td, app.search_results.first(), app.search_artist_label.as_deref(), bottom_chunks[1]);
    } else {
        let empty = Block::default()
            .borders(Borders::ALL)
            .title("TrackData")
            .border_style(Style::default().fg(Color::DarkGray));
        frame.render_widget(empty, bottom_chunks[1]);
    }
}

/// Quiz最終結果画面
fn draw_quiz_final(frame: &mut Frame, app: &App, area: Rect) {
    let total = app.quiz_questions.len();
    let score = app.quiz_score;
    let pct = if total > 0 { score * 100 / total } else { 0 };

    let grade = match pct {
        90..=100 => ("S", Color::Rgb(255, 215, 0)),
        80..=89 => ("A", Color::Green),
        70..=79 => ("B", Color::Cyan),
        60..=69 => ("C", Color::Yellow),
        _ => ("D", Color::Red),
    };

    let mut lines = vec![
        Line::from(""),
        Line::from(Span::styled(
            format!("  Final Score: {} / {}", score, total),
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("  Grade: ", Style::default().fg(Color::DarkGray)),
            Span::styled(grade.0, Style::default().fg(grade.1).add_modifier(Modifier::BOLD)),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "  Press Enter or Esc to return to menu",
            Style::default().fg(Color::DarkGray),
        )),
    ];

    // 全問の結果一覧を表示
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "  Questions:",
        Style::default().add_modifier(Modifier::BOLD),
    )));
    for (i, (artist, track, _)) in app.quiz_questions.iter().enumerate() {
        let answered = i < app.quiz_current + 1; // quiz_currentは0-indexedで最後の問題のインデックス
        if !answered { break; }
        let prefix = format!("  {}. ", i + 1);
        lines.push(Line::from(vec![
            Span::styled(prefix, Style::default().fg(Color::DarkGray)),
            Span::raw(format!("{} - {}", artist, track)),
        ]));
    }

    let block = Paragraph::new(lines)
        .block(Block::default().borders(Borders::ALL).title("Quiz Complete"));
    frame.render_widget(block, area);
}

/// サジェスチョンを表示すべきかどうか
fn should_show_suggestions(app: &App) -> bool {
    if app.suggestions.is_empty() {
        return false;
    }

    match &app.screen {
        // InputCreditData: Artistフィールド(form_index==0)のみ
        Screen::InputCreditData => app.form_index == 0,
        // InputArtistData: Artist(0)またはLabel(1)フィールド
        Screen::InputArtistData => app.form_index <= 1,
        // InputWriterData: Nameフィールド(form_index==0)のみ
        Screen::InputWriterData => app.form_index == 0,
        // その他は常に表示
        _ => true,
    }
}

#[cfg(test)]
mod plays_chart_tests {
    use super::*;

    #[test]
    fn month_series_fills_gaps_up_to_end() {
        let months = std::collections::BTreeMap::from([
            ("2025-11".to_string(), 3),
            ("2026-02".to_string(), 1),
        ]);
        assert_eq!(
            month_series(&months, (2026, 3)),
            vec![((2025, 11), 3), ((2025, 12), 0), ((2026, 1), 0), ((2026, 2), 1), ((2026, 3), 0)]
        );
        assert!(month_series(&std::collections::BTreeMap::new(), (2026, 3)).is_empty());
    }

    #[test]
    fn month_layout_widens_bars_when_they_fit() {
        assert_eq!(month_layout(1, 47), (1, 3, 1));
        assert_eq!(month_layout(12, 47), (12, 3, 1));
        assert_eq!(month_layout(16, 47), (16, 2, 1));
        assert_eq!(month_layout(30, 47), (30, 1, 0));
        // 入らなければ新しい月から width 個
        assert_eq!(month_layout(56, 47), (47, 1, 0));
    }

    #[test]
    fn year_axis_marks_januaries() {
        let months: Vec<((i32, u32), i64)> =
            (6..=12).map(|m| ((2024, m), 0)).chain((1..=12).map(|m| ((2025, m), 0))).collect();
        // 1月1文字: 2024年6月から始まり、2025年1月は7文字目
        assert_eq!(year_axis(&months, 1, 30), "24     25");
        // 左端の年が次の年と重なるなら書かない
        assert_eq!(year_axis(&months[4..], 1, 30), "24 25");
        assert_eq!(year_axis(&months[5..], 1, 30), "  25");
        // 右端からはみ出す年は書かない
        assert_eq!(year_axis(&months, 1, 8), "24");
    }

    #[test]
    fn top_month_counts_under_bars() {
        let months = |counts: &[i64]| -> Vec<((i32, u32), i64)> {
            counts.iter().enumerate().map(|(i, &n)| ((2025, i as u32 + 1), n)).collect()
        };
        let line = |counts: &[i64], step, bar_width, width| {
            let labels = top_month_counts(&months(counts), step, bar_width, width);
            place_labels(labels.into_iter().map(|(x, n)| (x, n.to_string())).collect())
        };
        // 31 と隣の 6 は重なるので、6 を飛ばして次に多い 4 に書く
        assert_eq!(line(&[0, 31, 6, 0, 0, 4, 0, 2, 0, 9], 1, 1, 20), " 31  4   9");
        // 幅2・間隔1の棒
        assert_eq!(line(&[5, 12, 3], 3, 2, 9), "5  12 3");
        // 右端の棒の回数は枠の内側へずらす
        assert_eq!(line(&[0, 0, 0, 0, 100], 1, 1, 5), "  100");
        assert_eq!(line(&[0, 0], 1, 1, 5), "");
    }

    #[test]
    fn hbar_uses_eighths() {
        assert_eq!(hbar(10, 10, 4), "████");
        assert_eq!(hbar(5, 10, 3), "█▌");
        // 0でなければ最低1/8
        assert_eq!(hbar(1, 1000, 4), "▏");
        assert_eq!(hbar(0, 10, 4), "");
    }
}
