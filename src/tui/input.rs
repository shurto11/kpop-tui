use std::sync::mpsc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::models::{ArtistData, BpmTrackInfo, Credit, CreditData, ScrapedSongInfo, TrackData, WriterData, check_genre_name, parse_genres, genres_to_string};
use crate::scraper::{fetch_genius, make_url, search_songbpm};
use crate::ranking::ROLES;
use crate::tui::app::{App, AutoAddBpmStatus, AutoAddMsg, AutoAddPhase, AutoAddRow, AutoAddStatus, FormField, Mode, NotePanel, Screen, TrackFilter, AUTO_ADD_DETAIL_FIELDS, RELEASE_OPTIONS, TRACK_COLUMNS};

/// キー入力を処理
pub fn handle_key(app: &mut App, key: KeyEvent) {
    // エラー表示中は任意キーでクリア
    if app.error.is_some() {
        app.clear_message();
        return;
    }
    // メッセージは次の操作時に自動クリア
    app.message = None;

    match app.mode {
        Mode::Normal => handle_normal_mode(app, key),
        Mode::Insert => handle_insert_mode(app, key),
        Mode::Search => handle_search_mode(app, key),
        Mode::Visual => handle_visual_mode(app, key),
    }
}

/// ノーマルモード
fn handle_normal_mode(app: &mut App, key: KeyEvent) {
    // gg コマンドの処理
    if app.pending_g {
        app.pending_g = false;
        if key.code == KeyCode::Char('g') {
            // 文章の枠を選んでいれば、その枠の先頭へ
            if let Some(i) = app.focused_note() {
                app.note_scroll[i] = 0;
                return;
            }
            // gg: 先頭に移動
            app.list_index = 0;
            app.list_offset = 0;
            app.menu_index = 0;
            return;
        }
    }

    // ViewLog: アルバム名インライン編集
    if app.editing_log_album {
        handle_log_album_edit(app, key);
        return;
    }

    // InputTrackData: BPM検索用アーティスト名の入力
    if app.editing_bpm_artist {
        handle_bpm_artist_edit(app, key);
        return;
    }

    // AutoAdd: Track/Artistのインライン編集
    if app.auto_add_editing.is_some() {
        handle_auto_add_edit(app, key);
        return;
    }

    // AutoAdd: Tabで一覧とTrackData枠を行き来する
    if matches!(app.screen, Screen::InputAutoAdd) {
        if key.code == KeyCode::Tab || key.code == KeyCode::BackTab {
            if !app.auto_add_rows.is_empty() {
                app.auto_add_detail_focus = !app.auto_add_detail_focus;
            }
            return;
        }
        if app.auto_add_detail_focus && handle_auto_add_detail_key(app, key) {
            return;
        }
    }

    // 曲の Description・Full Credits、ジャンルの説明: Tabで枠を選んでスクロール、tで原文⇄日本語訳
    if handle_note_key(app, key) {
        return;
    }

    // ViewTrackData: h/lで列を移動、sで並べ替え、yでAOTY/SOTY、S/Aで絞り込み
    if matches!(app.screen, Screen::ViewTrackData) && handle_track_table_key(app, key) {
        return;
    }

    // RankingWriter: Tabで曲数⇄再生回数、r/RでRoleの絞り込み
    if matches!(app.screen, Screen::RankingWriter) && handle_writer_ranking_key(app, key) {
        return;
    }

    // ViewLog: 削除確認待ち (y/n)
    if let Some(_idx) = app.pending_delete_index {
        match key.code {
            KeyCode::Char('y') => {
                if let Some(credit) = app.credits.get(_idx).cloned() {
                    match app.db.delete_credits_by_artist_track(&credit.artist, &credit.track) {
                        Ok(deleted) => {
                            for d in deleted {
                                app.log_undo_stack.push(d);
                            }
                            app.credits.retain(|c| !(c.artist == credit.artist && c.track == credit.track));
                            if app.list_index >= app.credits.len() && app.list_index > 0 {
                                app.list_index -= 1;
                            }
                            app.show_message("Deleted");
                        }
                        Err(e) => {
                            app.show_error(&format!("Delete failed: {}", e));
                        }
                    }
                }
                app.pending_delete_index = None;
            }
            _ => {
                app.pending_delete_index = None;
                app.show_message("Cancelled");
            }
        }
        return;
    }

    match key.code {
        // アプリ終了
        KeyCode::Char('Q') => {
            stop_spotify(app);
            app.running = false;
        }
        // アプリ終了 (Ctrl+C。Qと同じ)
        KeyCode::Char('c') | KeyCode::Char('C')
            if key.modifiers.contains(KeyModifiers::CONTROL) =>
        {
            stop_spotify(app);
            app.running = false;
        }
        // メニューに戻る
        KeyCode::Char('q') => {
            if app.screen != Screen::MainMenu {
                app.screen_stack.clear();
                app.go_to(Screen::MainMenu);
            }
        }
        // 戻る
        KeyCode::Esc => {
            if app.screen == Screen::MainMenu {
                // MainMenuではEscで何もしない
            } else if matches!(app.screen, Screen::InputAutoAdd) && auto_add_running(app) {
                // app.loadingを使っていないのでmain.rs側のEscキャンセルは効かない。ここで止める
                cancel_auto_add(app);
            } else if matches!(app.screen, Screen::QuizResult) {
                handle_quiz_next(app);
            } else if matches!(app.screen, Screen::QuizFinal) {
                app.screen_stack.clear();
                app.go_to(Screen::MainMenu);
            } else {
                app.go_back();
            }
        }

        // 移動 (vim style)
        KeyCode::Char('j') | KeyCode::Down => {
            move_down(app);
        }
        KeyCode::Char('k') | KeyCode::Up => {
            move_up(app);
        }

        // インサートモードに入る / メニュー選択
        KeyCode::Char('l') => {
            handle_enter_insert_or_select(app);
        }
        KeyCode::Right => {
            if app.spotify_playing {
                send_spotify_command("forward");
            } else {
                handle_enter_insert_or_select(app);
            }
        }

        // 確定（フォーム送信など）
        KeyCode::Enter => {
            handle_select(app);
        }

        // 戻る
        KeyCode::Left => {
            if app.spotify_playing {
                send_spotify_command("backward");
            } else if matches!(app.screen, Screen::InputTrackData) && !app.current_artist.is_empty() && app.form_fields.is_empty() {
                app.current_artist.clear();
                app.suggestion_index = 0;
                app.input_label = "Artist".to_string();
                if let Ok(artists) = app.db.get_artists_without_add_data() {
                    app.suggestions = artists;
                }
            } else if app.screen != Screen::MainMenu {
                app.go_back();
            }
        }
        KeyCode::Char('h') => {
            if matches!(app.screen, Screen::InputTrackData) && !app.current_artist.is_empty() && app.form_fields.is_empty() {
                // InputTrackDataでTrack選択中 → Artist選択に戻る
                app.current_artist.clear();
                app.suggestion_index = 0;
                app.input_label = "Artist".to_string();
                if let Ok(artists) = app.db.get_artists_without_add_data() {
                    app.suggestions = artists;
                }
            } else if matches!(app.screen, Screen::SearchTrack | Screen::Quiz) && !app.current_artist.is_empty() {
                // SearchTrack/QuizでTrack選択中 → Artist選択に戻る
                app.current_artist.clear();
                app.suggestion_index = 0;
                app.selecting_suggestion = false;
                app.input_buffer.clear();
                app.input_cursor = 0;
                app.input_label = "Artist".to_string();
                app.mode = Mode::Insert;
                if let Ok(artists) = app.db.get_all_artists() {
                    app.suggestions = artists;
                }
            } else if app.screen != Screen::MainMenu {
                app.go_back();
            }
        }

        // 先頭に移動 (gg)
        KeyCode::Char('g') => {
            app.pending_g = true;
        }

        // 末尾に移動
        KeyCode::Char('G') => {
            let len = app.list_len();
            if len > 0 {
                app.list_index = len - 1;
                app.menu_index = app.menu_items.len().saturating_sub(1);
                // list_offsetも更新（カーソルが見えるように）
                if app.list_index >= app.visible_rows {
                    app.list_offset = app.list_index - app.visible_rows + 1;
                }
            }
        }

        // 半ページ下
        KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            let half = app.visible_rows / 2;
            for _ in 0..half {
                move_down(app);
            }
        }

        // フィールドを全削除（Inputスクリーンのノーマルモード）
        KeyCode::Char('d') if matches!(
            app.screen,
            Screen::InputCreditData | Screen::InputArtistData | Screen::InputWriterData | Screen::InputTrackData
        ) => {
            if let Some(field) = app.form_fields.get_mut(app.form_index) {
                field.value.clear();
                field.cursor = 0;
            }
        }

        // 半ページ上
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            let half = app.visible_rows / 2;
            for _ in 0..half {
                move_up(app);
            }
        }

        // 検索モード
        KeyCode::Char('/') => {
            app.mode = Mode::Search;
            app.input_buffer.clear();
            app.input_cursor = 0;
        }

        // 次の検索ヒット
        KeyCode::Char('n') => {
            search_next(app);
        }

        // 前の検索ヒット
        KeyCode::Char('N') => {
            search_prev(app);
        }

        // a: 次のBPMマッチ (InputTrackData)
        KeyCode::Char('a') => {
            if matches!(app.screen, Screen::InputTrackData)
                && !app.form_fields.is_empty()
                && app.bpm_matches.len() > 1
            {
                app.suggestion_index = (app.suggestion_index + 1) % app.bpm_matches.len();
                fill_form_from_bpm_match(app);
            } else if matches!(app.screen, Screen::InputAutoAdd) {
                handle_auto_add_next_bpm_match(app);
            }
        }

        // ViewLog: 削除 (y/nで確認) / WriterAka: 非表示
        KeyCode::Char('d') => {
            if matches!(app.screen, Screen::InputAutoAdd) {
                handle_auto_add_delete(app);
            } else if matches!(app.screen, Screen::ViewLog) && !app.credits.is_empty() {
                let c = &app.credits[app.list_index];
                app.show_message(&format!("Delete ALL records for '{} - {}'? (y/n)", c.artist, c.track));
                app.pending_delete_index = Some(app.list_index);
            } else if matches!(app.screen, Screen::InputWriterAka) && !app.aka_pairs.is_empty() {
                handle_writer_aka_dismiss(app);
            }
        }

        // Redo (ViewArtistData)
        KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            if matches!(app.screen, Screen::ViewArtistData) {
                handle_artist_redo(app);
            }
        }

        // ViewLog: リワインド（削除を元に戻す）/ AutoAdd: お気に入りを取り直す / TrackData: BPM再取得
        KeyCode::Char('r') => {
            if matches!(app.screen, Screen::InputAutoAdd) {
                handle_auto_add_reload(app);
            } else if matches!(app.screen, Screen::InputTrackData)
                && !app.form_fields.is_empty()
                && !app.current_track.is_empty()
            {
                // 入力中のフォームは残したまま検索し、結果で上書きする
                let artist = app.current_artist.clone();
                start_bpm_search(app, &artist);
            } else if matches!(app.screen, Screen::ViewLog) {
                if let Some(credit) = app.log_undo_stack.pop() {
                    match app.db.insert_song(&credit) {
                        Ok(_) => {
                            app.show_message(&format!("Restored '{} - {}'", credit.artist, credit.track));
                            app.credits = app.db.get_songs_by_log().unwrap_or_default();
                        }
                        Err(e) => {
                            app.show_error(&format!("Restore failed: {}", e));
                            app.log_undo_stack.push(credit);
                        }
                    }
                } else {
                    app.show_message("Nothing to rewind");
                }
            }
        }

        // TrackData: アーティスト名を指定してBPM再取得。
        // 改名したグループは旧名義でしか載っていないことがある（i-dle → (G)I-DLE）
        KeyCode::Char('R') => {
            if matches!(app.screen, Screen::InputAutoAdd) {
                handle_auto_add_refetch_bpm(app);
            } else if matches!(app.screen, Screen::InputTrackData)
                && !app.form_fields.is_empty()
                && !app.current_track.is_empty()
            {
                app.edit_buffer = app.current_artist.clone();
                app.edit_cursor = app.edit_buffer.chars().count();
                app.editing_bpm_artist = true;
            }
        }

        // URLを開く
        KeyCode::Char('o') => {
            if matches!(app.screen, Screen::InputAutoAdd) {
                handle_auto_add_open(app);
            } else {
                handle_open_url(app);
            }
        }

        // Spotify再生
        KeyCode::Char('c') => {
            handle_open_spotify(app);
        }

        // Spotify停止（プロセスは殺さない）
        KeyCode::Char('x') => {
            if app.spotify_playing {
                send_spotify_command("toggle");
                app.spotify_playing = false;
                app.show_message("Paused");
            }
        }

        // Visualモードに入る (ViewArtistData)
        KeyCode::Char('v') => {
            if matches!(app.screen, Screen::ViewArtistData) && !app.artists.is_empty() {
                app.mode = Mode::Visual;
            }
        }

        // Quiz: パス（不正解扱い）
        KeyCode::Char('p') => {
            if matches!(app.screen, Screen::Quiz) && !app.quiz_questions.is_empty() {
                handle_quiz_pass(app);
            }
        }

        // WriterAka: スペースでAkaトグル
        KeyCode::Char(' ') => {
            if matches!(app.screen, Screen::InputWriterAka) {
                handle_writer_aka_toggle(app);
            }
        }

        // インサートモードに入る
        KeyCode::Char('i') => {
            if matches!(
                app.screen,
                Screen::InputCreditData
                    | Screen::InputArtistData
                    | Screen::InputWriterData
                    | Screen::InputTrackData
                    | Screen::SearchWriter
                    | Screen::SearchTrack
                    | Screen::Quiz
            ) {
                app.mode = Mode::Insert;
            }
        }

        // View → Input に遷移（編集）
        KeyCode::Char('e') => {
            if matches!(app.screen, Screen::InputAutoAdd) && !app.auto_add_rows.is_empty() {
                start_auto_add_edit(app, 0);
            } else if matches!(app.screen, Screen::ViewLog) && !app.credits.is_empty() {
                let c = &app.credits[app.list_index];
                app.edit_buffer = c.album.clone().unwrap_or_default();
                app.edit_cursor = app.edit_buffer.chars().count();
                app.editing_log_album = true;
            } else if matches!(app.screen, Screen::ViewArtistData) && !app.artists.is_empty() {
                let artist = app.artists[app.list_index].clone();
                app.go_to(Screen::InputArtistData);
                app.form_fields[0].value = artist.artist.clone();
                app.form_fields[0].cursor = artist.artist.chars().count();
                app.form_fields[1].value = artist.label.clone().unwrap_or_default();
                app.form_fields[1].cursor = app.form_fields[1].value.chars().count();
                app.form_fields[2].value = artist.memo.clone().unwrap_or_default();
                app.form_fields[2].cursor = app.form_fields[2].value.chars().count();
                app.form_index = 1; // Labelにカーソル
            } else if matches!(app.screen, Screen::ViewWriterData) && !app.writers.is_empty() {
                let w = app.writers[app.list_index].clone();
                app.go_to(Screen::InputWriterData);
                let vals = [
                    w.name,
                    w.real_name.unwrap_or_default(),
                    w.birth_date.unwrap_or_default(),
                    w.birth_place.unwrap_or_default(),
                    w.occupation.unwrap_or_default(),
                    w.agency.unwrap_or_default(),
                    w.debut.unwrap_or_default(),
                    w.memo.unwrap_or_default(),
                ];
                for (i, val) in vals.iter().enumerate() {
                    if i < app.form_fields.len() {
                        app.form_fields[i].value = val.clone();
                        app.form_fields[i].cursor = val.chars().count();
                    }
                }
                app.form_index = 1; // RealNameにカーソル
            } else if matches!(app.screen, Screen::ViewTrackData) && !app.tracks.is_empty() {
                let t = app.tracks[app.list_index].clone();
                app.go_to(Screen::InputTrackData);
                // アーティスト・トラックを設定してフォーム画面へ直接遷移
                app.current_artist = t.artist.clone();
                app.current_track = t.track.clone();
                // SOTY/AOTY を保持
                app.edit_is_soty = t.is_soty;
                app.edit_is_aoty = t.is_aoty;
                // 前の曲のBPM候補が残っていると a で別の曲に切り替わってしまう
                app.bpm_matches.clear();
                app.bpm_pending_matches.clear();
                app.suggestion_index = 0;
                app.form_header = t.track.clone();
                let dur = t.duration.map(|d| d.to_string()).unwrap_or_default();
                let spotify = t.spotify.unwrap_or_default();
                let release_idx = if t.is_title { 1 } else if t.is_prerelease { 2 } else { 0 };
                let existing_genres = t.genres.as_ref().map(|g| genres_to_string(g)).unwrap_or_default();
                let bpm_field = if let Some(ref b) = t.bpm {
                    if let Ok(n) = b.parse::<i64>() {
                        let half = n / 2;
                        let double = n * 2;
                        FormField::select(
                            "BPM",
                            vec![&half.to_string(), &b, &double.to_string(), "MIXX"],
                            1,
                        )
                    } else {
                        FormField::with_value("BPM", b)
                    }
                } else {
                    FormField::new("BPM")
                };
                app.form_fields = vec![
                    FormField::with_value("Duration (sec)", &dur),
                    bpm_field,
                    FormField::with_value("Spotify URL", &spotify),
                    FormField::select("Release", vec!["-", "Title", "Pre"], release_idx),
                    FormField::with_value("Genre", &existing_genres),
                ];
                app.form_index = 0;
                app.mode = Mode::Normal;
                app.suggestions.clear();
            } else if let Screen::SearchWriterResult { name } = app.screen.clone() {
                // エイリアスならprimary nameに解決してwriter_dataを取得
                let primary = app.db.get_primary_name(&name).unwrap_or_else(|_| name.clone());
                let w = app.db.get_writer(&primary).unwrap_or(None);
                app.go_to(Screen::InputWriterData);
                if !app.form_fields.is_empty() {
                    app.form_fields[0].value = primary.clone();
                    app.form_fields[0].cursor = primary.chars().count();
                }
                if let Some(w) = w {
                    let rest = [
                        w.real_name.unwrap_or_default(),
                        w.birth_date.unwrap_or_default(),
                        w.birth_place.unwrap_or_default(),
                        w.occupation.unwrap_or_default(),
                        w.agency.unwrap_or_default(),
                        w.debut.unwrap_or_default(),
                        w.memo.unwrap_or_default(),
                    ];
                    for (i, val) in rest.iter().enumerate() {
                        if i + 1 < app.form_fields.len() {
                            app.form_fields[i + 1].value = val.clone();
                            app.form_fields[i + 1].cursor = val.chars().count();
                        }
                    }
                }
                app.form_index = 1; // RealNameにカーソル
            }
        }

        // Undo (ViewArtistData)
        KeyCode::Char('u') => {
            if matches!(app.screen, Screen::ViewArtistData) {
                handle_artist_undo(app);
            }
        }

        _ => {}
    }
}

/// インサートモード
fn handle_insert_mode(app: &mut App, key: KeyEvent) {
    // ViewArtistDataのインライン編集
    if matches!(app.screen, Screen::ViewArtistData) && app.editing_field.is_some() {
        handle_artist_inline_edit(app, key);
        return;
    }

    // Suggestions選択中の処理
    if app.selecting_suggestion {
        handle_suggestion_select(app, key);
        return;
    }

    // リスト選択型フィールドの処理
    if !app.form_fields.is_empty() && app.form_fields[app.form_index].is_select() {
        handle_select_field(app, key);
        return;
    }

    // jj でノーマルモードに戻る
    if key.code == KeyCode::Char('j') {
        if app.pending_j {
            // jj: 直前の'j'を削除してノーマルモードへ
            app.pending_j = false;
            if !app.form_fields.is_empty() {
                let field = &mut app.form_fields[app.form_index];
                if field.cursor > 0 {
                    field.cursor -= 1;
                    remove_char_at(&mut field.value, field.cursor);
                }
            } else if app.input_cursor > 0 {
                app.input_cursor -= 1;
                remove_char_at(&mut app.input_buffer, app.input_cursor);
            }
            app.mode = Mode::Normal;
            app.suggestions.clear();
            return;
        } else {
            // 最初の'j': フラグを立てて通常の文字入力として処理
            app.pending_j = true;
        }
    } else {
        app.pending_j = false;
    }

    match key.code {
        // ノーマルモードに戻る
        KeyCode::Esc => {
            app.mode = Mode::Normal;
            app.suggestions.clear();
        }

        // キャンセル
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.mode = Mode::Normal;
            app.input_buffer.clear();
            app.suggestions.clear();
            app.go_back();
        }

        // Tab: Suggestions選択モードに入る
        KeyCode::Tab => {
            if !app.suggestions.is_empty() {
                app.selecting_suggestion = true;
            }
        }

        // 前のフィールド
        KeyCode::BackTab => {
            handle_tab(app, true);
        }

        // 文字入力
        KeyCode::Char(c) => {
            if !app.form_fields.is_empty() {
                let field = &mut app.form_fields[app.form_index];
                let byte_idx = char_to_byte_index(&field.value, field.cursor);
                field.value.insert(byte_idx, c);
                field.cursor += 1;
            } else {
                let byte_idx = char_to_byte_index(&app.input_buffer, app.input_cursor);
                app.input_buffer.insert(byte_idx, c);
                app.input_cursor += 1;
            }
            update_suggestions(app);
        }

        // バックスペース
        KeyCode::Backspace => {
            if !app.form_fields.is_empty() {
                let field = &mut app.form_fields[app.form_index];
                if field.cursor > 0 {
                    field.cursor -= 1;
                    remove_char_at(&mut field.value, field.cursor);
                }
            } else if app.input_cursor > 0 {
                app.input_cursor -= 1;
                remove_char_at(&mut app.input_buffer, app.input_cursor);
            }
            update_suggestions(app);
        }

        // カーソル移動
        KeyCode::Left => {
            if !app.form_fields.is_empty() {
                let field = &mut app.form_fields[app.form_index];
                field.cursor = field.cursor.saturating_sub(1);
            } else {
                app.input_cursor = app.input_cursor.saturating_sub(1);
            }
        }

        KeyCode::Right => {
            if !app.form_fields.is_empty() {
                let field = &mut app.form_fields[app.form_index];
                if field.cursor < field.value.chars().count() {
                    field.cursor += 1;
                }
            } else if app.input_cursor < app.input_buffer.chars().count() {
                app.input_cursor += 1;
            }
        }

        KeyCode::Up => {
            // フォームで上のフィールドに移動
            if !app.form_fields.is_empty() && app.form_index > 0 {
                app.form_index -= 1;
                update_suggestions(app);
            } else if !app.suggestions.is_empty() {
                app.suggestion_index = app.suggestion_index.saturating_sub(1);
            }
        }

        KeyCode::Down => {
            // フォームで下のフィールドに移動
            if !app.form_fields.is_empty() && app.form_index < app.form_fields.len() - 1 {
                app.form_index += 1;
                update_suggestions(app);
            } else if !app.suggestions.is_empty() {
                if app.suggestion_index < app.suggestions.len() - 1 {
                    app.suggestion_index += 1;
                }
            }
        }

        _ => {}
    }
}

/// 検索モード
fn handle_search_mode(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Esc => {
            app.mode = Mode::Normal;
            app.input_buffer.clear();
            app.search_query.clear();
            app.search_match_indices.clear();
        }

        KeyCode::Enter => {
            let query = app.input_buffer.clone();
            if !query.is_empty() {
                app.search_query = query.to_lowercase();
                execute_search(app);
                // 最初のヒットにジャンプ
                if !app.search_match_indices.is_empty() {
                    app.search_match_pos = 0;
                    app.list_index = app.search_match_indices[0];
                }
            }
            app.mode = Mode::Normal;
            app.input_buffer.clear();
        }

        KeyCode::Backspace => {
            app.input_buffer.pop();
            app.input_cursor = app.input_buffer.chars().count();
        }

        KeyCode::Char(c) => {
            app.input_buffer.push(c);
            app.input_cursor = app.input_buffer.chars().count();
        }

        _ => {}
    }
}

/// 検索を実行してマッチするインデックスを収集
fn execute_search(app: &mut App) {
    let q = &app.search_query;
    app.search_match_indices.clear();

    match &app.screen {
        Screen::ViewCreditData | Screen::ViewLog => {
            for (i, c) in app.credits.iter().enumerate() {
                if c.artist.to_lowercase().contains(q)
                    || c.track.to_lowercase().contains(q)
                    || c.name.as_deref().unwrap_or("").to_lowercase().contains(q)
                    || c.album.as_deref().unwrap_or("").to_lowercase().contains(q)
                {
                    app.search_match_indices.push(i);
                }
            }
        }
        Screen::ViewTrackData => {
            for (i, t) in app.tracks.iter().enumerate() {
                if t.artist.to_lowercase().contains(q)
                    || t.track.to_lowercase().contains(q)
                    || t.album.as_deref().unwrap_or("").to_lowercase().contains(q)
                {
                    app.search_match_indices.push(i);
                }
            }
        }
        Screen::ViewGenre => {
            for (i, (genre, _, _)) in app.genres.iter().enumerate() {
                if genre.to_lowercase().contains(q) {
                    app.search_match_indices.push(i);
                }
            }
        }
        Screen::ViewGenreResult { .. } => {
            for (i, t) in app.genre_songs.iter().enumerate() {
                if t.artist.to_lowercase().contains(q)
                    || t.track.to_lowercase().contains(q)
                    || t.album.as_deref().unwrap_or("").to_lowercase().contains(q)
                {
                    app.search_match_indices.push(i);
                }
            }
        }
        Screen::ViewArtistData => {
            for (i, a) in app.artists.iter().enumerate() {
                if a.artist.to_lowercase().contains(q)
                    || a.label.as_deref().unwrap_or("").to_lowercase().contains(q)
                {
                    app.search_match_indices.push(i);
                }
            }
        }
        Screen::ViewWriterData => {
            for (i, w) in app.writers.iter().enumerate() {
                if w.name.to_lowercase().contains(q)
                    || w.real_name.as_deref().unwrap_or("").to_lowercase().contains(q)
                    || w.occupation.as_deref().unwrap_or("").to_lowercase().contains(q)
                {
                    app.search_match_indices.push(i);
                }
            }
        }
        Screen::RankingWriter => {
            for (i, w) in app.writer_ranking.iter().enumerate() {
                let top = w.top.as_ref().map(|((artist, track), _)| (artist.as_str(), track.as_str()));
                if w.name.to_lowercase().contains(q)
                    || top.is_some_and(|(a, t)| a.to_lowercase().contains(q) || t.to_lowercase().contains(q))
                {
                    app.search_match_indices.push(i);
                }
            }
        }
        Screen::SearchWriterResult { .. } | Screen::SearchTrackResult { .. } => {
            for (i, c) in app.search_results.iter().enumerate() {
                if c.artist.to_lowercase().contains(q)
                    || c.track.to_lowercase().contains(q)
                    || c.name.as_deref().unwrap_or("").to_lowercase().contains(q)
                {
                    app.search_match_indices.push(i);
                }
            }
        }
        _ => {}
    }
}

/// 次の検索ヒットに移動
fn search_next(app: &mut App) {
    if app.search_match_indices.is_empty() { return; }
    app.search_match_pos = (app.search_match_pos + 1) % app.search_match_indices.len();
    app.list_index = app.search_match_indices[app.search_match_pos];
}

/// 前の検索ヒットに移動
fn search_prev(app: &mut App) {
    if app.search_match_indices.is_empty() { return; }
    if app.search_match_pos == 0 {
        app.search_match_pos = app.search_match_indices.len() - 1;
    } else {
        app.search_match_pos -= 1;
    }
    app.list_index = app.search_match_indices[app.search_match_pos];
}

/// Visualモード（ViewArtistData用: 並び替え・削除）
fn handle_visual_mode(app: &mut App, key: KeyEvent) {
    use crate::tui::app::ArtistAction;

    match key.code {
        // Normalモードに戻る（DBに保存）
        KeyCode::Esc | KeyCode::Char('v') => {
            // 変更をDBに保存
            if let Err(e) = app.db.update_artists_order(&app.artists) {
                app.show_error(&format!("Failed to save: {}", e));
            } else {
                app.show_message("Changes saved");
            }
            app.mode = Mode::Normal;
            app.artist_undo_stack.clear();
            app.artist_redo_stack.clear();
        }

        // 上に移動（アイテムを上に移動）
        KeyCode::Char('k') | KeyCode::Up => {
            if app.list_index > 0 {
                // スワップ
                app.artists.swap(app.list_index, app.list_index - 1);
                // undoスタックに追加
                app.artist_undo_stack.push(ArtistAction::Move {
                    from: app.list_index,
                    to: app.list_index - 1,
                });
                app.artist_redo_stack.clear();
                app.list_index -= 1;
                // スクロール調整
                if app.list_index < app.list_offset {
                    app.list_offset = app.list_index;
                }
            }
        }

        // 下に移動（アイテムを下に移動）
        KeyCode::Char('j') | KeyCode::Down => {
            if app.list_index < app.artists.len() - 1 {
                // スワップ
                app.artists.swap(app.list_index, app.list_index + 1);
                // undoスタックに追加
                app.artist_undo_stack.push(ArtistAction::Move {
                    from: app.list_index,
                    to: app.list_index + 1,
                });
                app.artist_redo_stack.clear();
                app.list_index += 1;
                // スクロール調整
                if app.list_index >= app.list_offset + app.visible_rows {
                    app.list_offset = app.list_index - app.visible_rows + 1;
                }
            }
        }

        // 削除
        KeyCode::Char('d') => {
            if !app.artists.is_empty() {
                let removed = app.artists.remove(app.list_index);
                // DBからも削除
                if let Err(e) = app.db.delete_artist(&removed.artist) {
                    app.show_error(&format!("Failed to delete: {}", e));
                    // 削除失敗時は元に戻す
                    app.artists.insert(app.list_index, removed);
                    return;
                }
                app.artist_undo_stack.push(ArtistAction::Delete {
                    index: app.list_index,
                    data: removed,
                });
                app.artist_redo_stack.clear();
                // インデックス調整
                if app.list_index >= app.artists.len() && app.list_index > 0 {
                    app.list_index -= 1;
                }
                if app.artists.is_empty() {
                    app.mode = Mode::Normal;
                }
            }
        }

        // Undo
        KeyCode::Char('u') => {
            handle_artist_undo(app);
        }

        // Redo
        KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            handle_artist_redo(app);
        }

        _ => {}
    }
}

/// ViewTrackData: 列の移動・並べ替え・絞り込み・AOTY/SOTY・詳細。処理したらtrue
fn handle_track_table_key(app: &mut App, key: KeyEvent) -> bool {
    // ←/→ は再生中ならシークに回す（他の画面と同じ）
    let code = match key.code {
        KeyCode::Left if !app.spotify_playing => KeyCode::Char('h'),
        KeyCode::Right if !app.spotify_playing => KeyCode::Char('l'),
        code => code,
    };
    match code {
        KeyCode::Char('h') => {
            app.track_column = app.track_column.saturating_sub(1);
        }
        KeyCode::Char('l') => {
            app.track_column = (app.track_column + 1).min(TRACK_COLUMNS.len() - 1);
        }
        // 同じ列なら昇順⇄降順、別の列なら昇順から
        KeyCode::Char('s') => {
            let desc = app.track_sort == Some((app.track_column, false));
            app.track_sort = Some((app.track_column, desc));
            app.list_index = 0;
            app.list_offset = 0;
            reload_tracks(app);
        }
        // SOTY/AOTYだけに絞り込む。もう一度押すと解除。並べ替えはそのまま
        KeyCode::Char('S') | KeyCode::Char('A') => {
            let filter = if code == KeyCode::Char('S') { TrackFilter::Soty } else { TrackFilter::Aoty };
            app.track_filter = if app.track_filter == filter { TrackFilter::All } else { filter };
            app.list_index = 0;
            app.list_offset = 0;
            reload_tracks(app);
        }
        KeyCode::Char('y') => {
            toggle_track_aoty_soty(app);
        }
        // 詳細（SearchTrackResult）へ
        KeyCode::Enter => {
            if let Some(t) = app.tracks.get(app.list_index) {
                let artist = t.artist.clone();
                let track = t.track.clone();
                app.go_to(Screen::SearchTrackResult { artist, track });
            }
        }
        _ => return false,
    }
    true
}

/// 文章の枠（曲の Description・Full Credits、ジャンルの説明）。読むだけで、TUI からは書き換えない。
/// Tabで一覧 → 枠 → … → 一覧と選び、枠を選んでいる間は j/k・Ctrl+d/u・gg/G でその枠をスクロールする
/// （gg は handle_normal_mode の頭で見る）。tで曲の説明の原文⇄日本語訳。処理したらtrue
fn handle_note_key(app: &mut App, key: KeyEvent) -> bool {
    let panels = app.note_panels();
    if panels.is_empty() {
        return false;
    }
    let choices = panels.len() + 1;
    match key.code {
        KeyCode::Tab => app.note_focus = (app.note_focus + 1) % choices,
        KeyCode::BackTab => app.note_focus = (app.note_focus + choices - 1) % choices,
        KeyCode::Char('t') if app.has_description_ja() => {
            app.note_original = !app.note_original;
            if let Some(i) = panels.iter().position(|p| *p == NotePanel::Description) {
                app.note_scroll[i] = 0;
            }
        }
        _ => {
            let Some(i) = app.focused_note().filter(|&i| i < panels.len()) else {
                return false;
            };
            let half = (app.note_height[i] / 2).max(1);
            let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
            let scroll = &mut app.note_scroll[i];
            // 末尾を超えた分は描くときに詰める
            match key.code {
                KeyCode::Char('j') | KeyCode::Down => *scroll = scroll.saturating_add(1),
                KeyCode::Char('k') | KeyCode::Up => *scroll = scroll.saturating_sub(1),
                KeyCode::Char('d') if ctrl => *scroll = scroll.saturating_add(half),
                KeyCode::Char('u') if ctrl => *scroll = scroll.saturating_sub(half),
                KeyCode::Char('G') => *scroll = u16::MAX,
                _ => return false,
            }
        }
    }
    true
}

/// RankingWriter: Tabで曲数⇄再生回数、r/RでRoleの絞り込み（全Role → lyricist → … → writer）を切り替える。
/// 処理したらtrue
fn handle_writer_ranking_key(app: &mut App, key: KeyEvent) -> bool {
    let choices = ROLES.len() + 1;
    match key.code {
        KeyCode::Tab | KeyCode::BackTab => app.ranking_by = app.ranking_by.toggled(),
        KeyCode::Char('r') => app.ranking_role = (app.ranking_role + 1) % choices,
        KeyCode::Char('R') => app.ranking_role = (app.ranking_role + choices - 1) % choices,
        _ => return false,
    }
    app.rerank_writers();
    // 並びが変わったので検索の一致位置を取り直す
    if !app.search_query.is_empty() {
        execute_search(app);
    }
    true
}

/// ViewTrackData: 選択中の列がAlbumならAOTY、TrackならSOTYを切り替える
fn toggle_track_aoty_soty(app: &mut App) {
    let Some(item) = app.tracks.get(app.list_index) else {
        return;
    };
    let artist = item.artist.clone();
    let track = item.track.clone();
    let result = match TRACK_COLUMNS[app.track_column] {
        "Album" => app.db.toggle_aoty(&artist, &track).map(|on| ("AOTY", on)),
        "Track" => app.db.toggle_soty(&artist, &track).map(|on| ("SOTY", on)),
        _ => {
            app.show_message("y: AOTY on Album, SOTY on Track");
            return;
        }
    };
    match result {
        Ok((kind, on)) => {
            let status = if on { "ON" } else { "OFF" };
            app.show_message(&format!("{} {} for '{}'", kind, status, track));
            // 絞り込み中に外した曲は一覧から消える
            reload_tracks(app);
        }
        Err(e) => {
            app.show_error(&format!("Failed: {}", e));
        }
    }
}

/// ViewTrackDataを読み直す。カーソルは今の位置のまま（はみ出したら末尾へ）
fn reload_tracks(app: &mut App) {
    app.load_tracks();
    app.list_index = app.list_index.min(app.tracks.len().saturating_sub(1));
    app.list_offset = app.list_offset.min(app.list_index);
    // 並びが変わったので検索ヒットの位置を取り直す
    if !app.search_query.is_empty() {
        execute_search(app);
        app.search_match_pos = 0;
    }
}

/// Artist操作のUndo
fn handle_artist_undo(app: &mut App) {
    use crate::tui::app::ArtistAction;

    if let Some(action) = app.artist_undo_stack.pop() {
        match action.clone() {
            ArtistAction::Move { from, to } => {
                // 逆方向にスワップ
                app.artists.swap(from, to);
                app.list_index = from;
                app.artist_redo_stack.push(action);
            }
            ArtistAction::Delete { index, data } => {
                // 削除を元に戻す（DBにも再挿入）
                if let Err(e) = app.db.upsert_artist(&data) {
                    app.show_error(&format!("Failed to restore: {}", e));
                    app.artist_undo_stack.push(action);
                    return;
                }
                app.artists.insert(index, data.clone());
                app.list_index = index;
                app.artist_redo_stack.push(action);
            }
            ArtistAction::Edit { index, old, new: _ } => {
                // 編集を元に戻す（DBにも保存）
                if index < app.artists.len() {
                    if let Err(e) = app.db.upsert_artist(&old) {
                        app.show_error(&format!("Failed to undo: {}", e));
                        app.artist_undo_stack.push(action);
                        return;
                    }
                    let current = app.artists[index].clone();
                    app.artists[index] = old;
                    app.artist_redo_stack.push(ArtistAction::Edit {
                        index,
                        old: current,
                        new: app.artists[index].clone(),
                    });
                }
            }
        }
    }
}

/// Artist操作のRedo
fn handle_artist_redo(app: &mut App) {
    use crate::tui::app::ArtistAction;

    if let Some(action) = app.artist_redo_stack.pop() {
        match action.clone() {
            ArtistAction::Move { from, to } => {
                // 再度スワップ
                app.artists.swap(from, to);
                app.list_index = to;
                app.artist_undo_stack.push(action);
            }
            ArtistAction::Delete { index, data } => {
                // 再度削除（DBからも削除）
                if index < app.artists.len() {
                    if let Err(e) = app.db.delete_artist(&data.artist) {
                        app.show_error(&format!("Failed to delete: {}", e));
                        app.artist_redo_stack.push(action);
                        return;
                    }
                    app.artists.remove(index);
                    app.artist_undo_stack.push(ArtistAction::Delete { index, data });
                    if app.list_index >= app.artists.len() && app.list_index > 0 {
                        app.list_index -= 1;
                    }
                }
            }
            ArtistAction::Edit { index, old, new } => {
                // 再度編集（DBにも保存）
                if index < app.artists.len() {
                    if let Err(e) = app.db.upsert_artist(&new) {
                        app.show_error(&format!("Failed to redo: {}", e));
                        app.artist_redo_stack.push(action);
                        return;
                    }
                    app.artists[index] = new.clone();
                    app.artist_undo_stack.push(ArtistAction::Edit { index, old, new });
                }
            }
        }
    }
}

/// ViewArtistDataのインライン編集
fn handle_artist_inline_edit(app: &mut App, key: KeyEvent) {
    // jj でノーマルモードに戻る（編集を確定）
    if key.code == KeyCode::Char('j') {
        if app.pending_j {
            app.pending_j = false;
            // 直前の'j'を削除
            if app.edit_cursor > 0 {
                app.edit_cursor -= 1;
                remove_char_at(&mut app.edit_buffer, app.edit_cursor);
            }
            // 編集を確定してundoスタックに追加
            save_artist_edit(app);
            app.mode = Mode::Normal;
            app.editing_field = None;
            return;
        } else {
            app.pending_j = true;
        }
    } else {
        app.pending_j = false;
    }

    match key.code {
        // Escでキャンセル
        KeyCode::Esc => {
            app.mode = Mode::Normal;
            app.editing_field = None;
            app.edit_buffer.clear();
            app.edit_cursor = 0;
        }

        // Tab/↓で次のフィールドへ
        KeyCode::Tab | KeyCode::Down => {
            // 現在の編集を保存
            save_artist_edit(app);
            // 次のフィールドへ
            if let Some(field) = app.editing_field {
                if field == 0 {
                    // Label -> Memo
                    app.editing_field = Some(1);
                    if let Some(artist) = app.artists.get(app.list_index) {
                        app.edit_buffer = artist.memo.clone().unwrap_or_default();
                        app.edit_cursor = app.edit_buffer.chars().count();
                    }
                } else {
                    // Memo -> 次の行のLabel
                    if app.list_index < app.artists.len() - 1 {
                        app.list_index += 1;
                        app.editing_field = Some(0);
                        if let Some(artist) = app.artists.get(app.list_index) {
                            app.edit_buffer = artist.label.clone().unwrap_or_default();
                            app.edit_cursor = app.edit_buffer.chars().count();
                        }
                    }
                }
            }
        }

        // Shift+Tab/↑で前のフィールドへ
        KeyCode::BackTab | KeyCode::Up => {
            // 現在の編集を保存
            save_artist_edit(app);
            // 前のフィールドへ
            if let Some(field) = app.editing_field {
                if field == 1 {
                    // Memo -> Label
                    app.editing_field = Some(0);
                    if let Some(artist) = app.artists.get(app.list_index) {
                        app.edit_buffer = artist.label.clone().unwrap_or_default();
                        app.edit_cursor = app.edit_buffer.chars().count();
                    }
                } else {
                    // Label -> 前の行のMemo
                    if app.list_index > 0 {
                        app.list_index -= 1;
                        app.editing_field = Some(1);
                        if let Some(artist) = app.artists.get(app.list_index) {
                            app.edit_buffer = artist.memo.clone().unwrap_or_default();
                            app.edit_cursor = app.edit_buffer.chars().count();
                        }
                    }
                }
            }
        }

        // 文字入力
        KeyCode::Char(c) => {
            let byte_idx = char_to_byte_index(&app.edit_buffer, app.edit_cursor);
            app.edit_buffer.insert(byte_idx, c);
            app.edit_cursor += 1;
        }

        // バックスペース
        KeyCode::Backspace => {
            if app.edit_cursor > 0 {
                app.edit_cursor -= 1;
                remove_char_at(&mut app.edit_buffer, app.edit_cursor);
            }
        }

        // カーソル移動
        KeyCode::Left => {
            app.edit_cursor = app.edit_cursor.saturating_sub(1);
        }
        KeyCode::Right => {
            if app.edit_cursor < app.edit_buffer.chars().count() {
                app.edit_cursor += 1;
            }
        }

        _ => {}
    }
}

/// Artist編集の保存
fn save_artist_edit(app: &mut App) {
    use crate::tui::app::ArtistAction;
    if let Some(field) = app.editing_field {
        if let Some(artist) = app.artists.get(app.list_index).cloned() {
            let old = artist.clone();
            let mut new = artist;
            let new_value = if app.edit_buffer.is_empty() {
                None
            } else {
                Some(app.edit_buffer.clone())
            };

            if field == 0 {
                new.label = new_value;
            } else {
                new.memo = new_value;
            }

            // 変更があった場合のみ保存
            if old.label != new.label || old.memo != new.memo {
                // DBに保存
                if let Err(e) = app.db.upsert_artist(&new) {
                    app.show_error(&format!("Failed to save: {}", e));
                    return;
                }
                app.artists[app.list_index] = new.clone();
                app.artist_undo_stack.push(ArtistAction::Edit {
                    index: app.list_index,
                    old,
                    new,
                });
                app.artist_redo_stack.clear();
            }
        }
    }
}

/// ViewLog: アルバム名インライン編集
fn handle_log_album_edit(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Enter => {
            save_log_album_edit(app);
            app.editing_log_album = false;
        }
        KeyCode::Esc => {
            app.editing_log_album = false;
            app.edit_buffer.clear();
            app.edit_cursor = 0;
        }
        _ => edit_buffer_key(app, key),
    }
}

/// InputTrackData: BPM検索用アーティスト名の入力
fn handle_bpm_artist_edit(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Enter => {
            app.editing_bpm_artist = false;
            let artist = app.edit_buffer.trim().to_string();
            app.edit_buffer.clear();
            app.edit_cursor = 0;
            if !artist.is_empty() {
                start_bpm_search(app, &artist);
            }
        }
        KeyCode::Esc => {
            app.editing_bpm_artist = false;
            app.edit_buffer.clear();
            app.edit_cursor = 0;
        }
        _ => edit_buffer_key(app, key),
    }
}

/// edit_buffer への1行入力の共通キー処理
fn edit_buffer_key(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Char(c) => {
            let byte_idx = char_to_byte_index(&app.edit_buffer, app.edit_cursor);
            app.edit_buffer.insert(byte_idx, c);
            app.edit_cursor += 1;
        }
        KeyCode::Backspace => {
            if app.edit_cursor > 0 {
                app.edit_cursor -= 1;
                remove_char_at(&mut app.edit_buffer, app.edit_cursor);
            }
        }
        KeyCode::Left => {
            app.edit_cursor = app.edit_cursor.saturating_sub(1);
        }
        KeyCode::Right => {
            if app.edit_cursor < app.edit_buffer.chars().count() {
                app.edit_cursor += 1;
            }
        }
        _ => {}
    }
}

fn save_log_album_edit(app: &mut App) {
    if let Some(credit) = app.credits.get(app.list_index).cloned() {
        let new_album: Option<&str> = if app.edit_buffer.is_empty() { None } else { Some(&app.edit_buffer) };
        match app.db.update_album_by_artist_track(&credit.artist, &credit.track, new_album) {
            Ok(()) => {
                let new_album_owned: Option<String> = if app.edit_buffer.is_empty() { None } else { Some(app.edit_buffer.clone()) };
                for c in &mut app.credits {
                    if c.artist == credit.artist && c.track == credit.track {
                        c.album = new_album_owned.clone();
                    }
                }
                app.show_message("Album updated");
            }
            Err(e) => {
                app.show_error(&format!("Failed to update album: {}", e));
            }
        }
    }
    app.edit_buffer.clear();
    app.edit_cursor = 0;
}

/// Suggestions選択モード（インサートモード中にCtrl+pで入る）
fn handle_suggestion_select(app: &mut App, key: KeyEvent) {
    match key.code {
        // 下に移動
        KeyCode::Char('j') | KeyCode::Down => {
            if !app.suggestions.is_empty() && app.suggestion_index < app.suggestions.len() - 1 {
                app.suggestion_index += 1;
            }
        }

        // 上に移動
        KeyCode::Char('k') | KeyCode::Up => {
            if !app.suggestions.is_empty() {
                app.suggestion_index = app.suggestion_index.saturating_sub(1);
            }
        }

        // 選択確定: 候補を入力欄に反映してノーマルモードに戻る
        KeyCode::Char('l') | KeyCode::Enter => {
            if matches!(app.screen, Screen::SearchTrack | Screen::Quiz) {
                // SearchTrack/Quiz: Suggestionsから直接遷移
                if let Some(suggestion) = app.suggestions.get(app.suggestion_index).cloned() {
                    if app.current_artist.is_empty() {
                        // Artist選択 → Track選択へ（入力欄なし、Suggestions直接表示）
                        app.current_artist = suggestion.clone();
                        app.input_buffer.clear();
                        app.input_cursor = 0;
                        app.input_label = "Track".to_string();
                        if let Ok(tracks) = app.db.get_tracks_by_artist(&suggestion) {
                            app.suggestions = tracks;
                        }
                        app.suggestion_index = 0;
                        // Suggestions選択モードのまま維持
                        return;
                    } else {
                        if matches!(app.screen, Screen::Quiz) {
                            // Quiz: Track選択 → 回答チェック
                            let answered_track = suggestion;
                            let answered_artist = app.current_artist.clone();
                            app.current_artist.clear();
                            app.selecting_suggestion = false;
                            app.mode = Mode::Normal;
                            handle_quiz_answer(app, &answered_artist, &answered_track);
                            return;
                        }
                        // Track選択 → SearchTrackResultへ遷移
                        let artist = app.current_artist.clone();
                        app.current_artist.clear();
                        app.selecting_suggestion = false;
                        app.mode = Mode::Normal;
                        app.go_to(Screen::SearchTrackResult { artist, track: suggestion });
                        return;
                    }
                }
            } else if let Some(suggestion) = app.suggestions.get(app.suggestion_index) {
                if !app.form_fields.is_empty() {
                    // Genreフィールド: 最後のトークンだけ置換
                    if matches!(app.screen, Screen::InputTrackData) && app.form_index == 4 {
                        let field = &mut app.form_fields[app.form_index];
                        let parts: Vec<&str> = field.value.split(',').collect();
                        let mut new_parts: Vec<String> = parts[..parts.len().saturating_sub(1)]
                            .iter()
                            .map(|p| p.trim().to_string())
                            .filter(|p| !p.is_empty())
                            .collect();
                        new_parts.push(suggestion.clone());
                        let new_value = format!("{}, ", new_parts.join(", "));
                        field.cursor = new_value.chars().count();
                        field.value = new_value;
                    } else {
                        app.form_fields[app.form_index].value = suggestion.clone();
                        app.form_fields[app.form_index].cursor = suggestion.chars().count();
                    }
                } else {
                    app.input_buffer = suggestion.clone();
                    app.input_cursor = suggestion.chars().count();
                }
            }
            app.selecting_suggestion = false;
            app.mode = Mode::Normal;
        }

        // キャンセル: Suggestions選択モードを抜ける（インサートモードに戻る）
        KeyCode::Char('h') => {
            app.selecting_suggestion = false;
        }

        _ => {}
    }
}

/// 下に移動
fn move_down(app: &mut App) {
    if is_menu_screen(&app.screen) {
        if app.menu_index < app.menu_items.len() - 1 {
            app.menu_index += 1;
        }
    } else if is_in_form_mode(app) {
        // フォーム画面: フィールド間を移動
        if !app.form_fields.is_empty() && app.form_index < app.form_fields.len() - 1 {
            app.form_index += 1;
        }
    } else if is_suggestion_screen(&app.screen) {
        // 補完候補画面: 補完候補間を移動
        if !app.suggestions.is_empty() && app.suggestion_index < app.suggestions.len() - 1 {
            app.suggestion_index += 1;
        }
    } else {
        // View画面などのリスト表示
        let len = app.list_len();
        if len > 0 && app.list_index < len - 1 {
            app.list_index += 1;
            // カーソルが画面下端を超えたらスクロール
            if app.list_index >= app.list_offset + app.visible_rows {
                // カーソルが見えるようにスクロール
                app.list_offset = app.list_index - app.visible_rows + 1;
            }
        }
    }
}

/// 上に移動
fn move_up(app: &mut App) {
    if is_menu_screen(&app.screen) {
        app.menu_index = app.menu_index.saturating_sub(1);
    } else if is_in_form_mode(app) {
        // フォーム画面: フィールド間を移動
        if !app.form_fields.is_empty() {
            app.form_index = app.form_index.saturating_sub(1);
        }
    } else if is_suggestion_screen(&app.screen) {
        // 補完候補画面: 補完候補間を移動
        if !app.suggestions.is_empty() {
            app.suggestion_index = app.suggestion_index.saturating_sub(1);
        }
    } else {
        // View画面などのリスト表示
        if app.list_index > 0 {
            app.list_index -= 1;
            // カーソルが画面上端より上に行ったらスクロール
            if app.list_index < app.list_offset {
                app.list_offset = app.list_index;
            }
        }
    }
}

/// メニュー画面かどうか
fn is_menu_screen(screen: &Screen) -> bool {
    matches!(
        screen,
        Screen::MainMenu | Screen::InputMenu | Screen::SearchMenu | Screen::ViewMenu | Screen::RankingMenu
    )
}

/// フォーム入力画面かどうか（フォームが表示されている場合）
fn is_form_screen(screen: &Screen) -> bool {
    matches!(
        screen,
        Screen::InputCreditData | Screen::InputArtistData | Screen::InputWriterData
    )
}

/// フォーム入力中かどうか（InputTrackDataでフォーム表示中も含む）
fn is_in_form_mode(app: &App) -> bool {
    if is_form_screen(&app.screen) {
        return true;
    }
    // InputTrackDataでフォームが表示されている場合
    if matches!(app.screen, Screen::InputTrackData) && !app.form_fields.is_empty() {
        return true;
    }
    false
}

/// 補完候補表示画面かどうか
fn is_suggestion_screen(screen: &Screen) -> bool {
    matches!(
        screen,
        Screen::InputTrackData | Screen::SearchTrack | Screen::SearchWriter | Screen::Quiz
    )
}

/// l/→ でインサートモードに入る、またはメニュー選択
fn handle_enter_insert_or_select(app: &mut App) {
    if matches!(app.screen, Screen::InputAutoAdd) {
        // l/→ では追加しない（Enterのみ）。誤爆を防ぐ
        return;
    }
    if matches!(app.screen, Screen::QuizResult) {
        // QuizResult: 次の問題へ（最終問ならQuizFinalへ）
        handle_quiz_next(app);
        return;
    } else if matches!(app.screen, Screen::QuizFinal) {
        // QuizFinal: メニューへ戻る
        app.screen_stack.clear();
        app.go_to(Screen::MainMenu);
        return;
    } else if is_menu_screen(&app.screen) {
        // メニュー画面: 選択して遷移
        if let Some(item) = app.menu_items.get(app.menu_index) {
            let screen = item.screen.clone();
            app.go_to(screen);
        }
    } else if matches!(app.screen, Screen::InputTrackData) && app.form_fields.is_empty() {
        // InputTrackData（フォーム未表示）: Normalモードで選択
        handle_confirm(app);
    } else if matches!(app.screen, Screen::ViewWriterData) && !app.writers.is_empty() {
        // ViewWriterData: SearchWriterResultに遷移
        let name = app.writers[app.list_index].name.clone();
        app.go_to(Screen::SearchWriterResult { name });
    } else if matches!(app.screen, Screen::RankingWriter) && !app.writer_ranking.is_empty() {
        // RankingWriter: SearchWriterResultに遷移
        let name = app.writer_ranking[app.list_index].name.clone();
        app.go_to(Screen::SearchWriterResult { name });
    } else if matches!(app.screen, Screen::ViewGenre | Screen::ViewGenreResult { .. }) {
        open_genre_row(app);
    } else if matches!(app.screen, Screen::SearchTrackResult { .. }) && !app.search_results.is_empty() {
        // SearchTrackResult: 選択したCreditのnameでSearchWriterResultに遷移
        if let Some(name) = app.search_results.get(app.list_index).and_then(|c| c.name.clone()) {
            if !name.is_empty() {
                app.go_to(Screen::SearchWriterResult { name });
            }
        }
    } else if matches!(app.screen, Screen::ViewLog | Screen::ViewCreditData) && !app.credits.is_empty() {
        // ViewLog/ViewCreditData: 選択したCreditのnameでSearchWriterResultに遷移
        if let Some(name) = app.credits.get(app.list_index).and_then(|c| c.name.clone()) {
            if !name.is_empty() {
                app.go_to(Screen::SearchWriterResult { name });
            }
        }
    } else if matches!(app.screen, Screen::SearchWriterResult { .. }) && !app.search_results.is_empty() {
        // SearchWriterResult: 選択した曲のSearchTrackResultに遷移
        let c = &app.search_results[app.list_index];
        let artist = c.artist.clone();
        let track = c.track.clone();
        app.go_to(Screen::SearchTrackResult { artist, track });
    } else if is_form_screen(&app.screen) || is_suggestion_screen(&app.screen) || is_in_form_mode(app) {
        // フォーム画面・補完候補画面: インサートモードに入る
        app.mode = Mode::Insert;
    }
}

/// 選択を実行（Enter）
fn handle_select(app: &mut App) {
    if matches!(app.screen, Screen::InputAutoAdd) {
        handle_auto_add_commit(app);
        return;
    }
    if matches!(app.screen, Screen::QuizResult) {
        handle_quiz_next(app);
        return;
    } else if matches!(app.screen, Screen::QuizFinal) {
        app.screen_stack.clear();
        app.go_to(Screen::MainMenu);
        return;
    } else if is_menu_screen(&app.screen) {
        if let Some(item) = app.menu_items.get(app.menu_index) {
            let screen = item.screen.clone();
            app.go_to(screen);
        }
    } else if matches!(app.screen, Screen::SearchTrack) {
        // SearchTrack: NormalモードのEnterでは遷移しない（Suggestionsからのみ）
    } else if is_form_screen(&app.screen) || is_suggestion_screen(&app.screen) {
        // フォーム画面・補完候補画面: 確定処理
        handle_confirm(app);
    } else {
        // リスト選択の処理
        match &app.screen {
            Screen::InputTrackData => {
                // アーティスト選択後、曲選択へ
                if !app.suggestions.is_empty() {
                    if let Some(artist) = app.suggestions.get(app.list_index) {
                        app.current_artist = artist.clone();
                        if let Ok(tracks) = app.db.get_tracks_by_artist(artist) {
                            app.suggestions = tracks;
                            app.list_index = 0;
                            app.input_label = "Track".to_string();
                        }
                    }
                }
            }
            Screen::ViewWriterData => {
                if !app.writers.is_empty() {
                    let name = app.writers[app.list_index].name.clone();
                    app.go_to(Screen::SearchWriterResult { name });
                }
            }
            Screen::RankingWriter => {
                if !app.writer_ranking.is_empty() {
                    let name = app.writer_ranking[app.list_index].name.clone();
                    app.go_to(Screen::SearchWriterResult { name });
                }
            }
            Screen::ViewGenre | Screen::ViewGenreResult { .. } => open_genre_row(app),
            _ => {}
        }
    }
}

/// View > Genre ならカーソルのジャンルのページへ、ジャンルのページならカーソルの曲（SearchTrackResult）へ
fn open_genre_row(app: &mut App) {
    match &app.screen {
        Screen::ViewGenre => {
            if let Some((genre, _, _)) = app.genres.get(app.list_index) {
                let genre = genre.clone();
                app.go_to(Screen::ViewGenreResult { genre });
            }
        }
        Screen::ViewGenreResult { .. } => {
            if let Some(t) = app.genre_songs.get(app.list_index) {
                let (artist, track) = (t.artist.clone(), t.track.clone());
                app.go_to(Screen::SearchTrackResult { artist, track });
            }
        }
        _ => {}
    }
}

/// 確定処理（ノーマルモードでEnter）
fn handle_confirm(app: &mut App) {
    match &app.screen {
        Screen::InputCreditData => {
            // フォームからデータを取得してスクレイピング（バックグラウンド）
            if app.form_fields.len() >= 2 {
                let artist = app.form_fields[0].value.trim().to_string();
                let track = app.form_fields[1].value.trim().to_string();

                if artist.is_empty() || track.is_empty() {
                    app.show_error("Artist and Track are required");
                    return;
                }

                let config = app.config.clone();

                let (tx, rx) = mpsc::channel();
                app.loading = true;
                app.loading_message = format!("Searching Genius: {} - {}", artist, track);
                app.scrape_receiver = Some(rx);

                std::thread::spawn(move || {
                    let result = fetch_genius(&artist, &track, &config);
                    let _ = tx.send(result.map_err(|e| e.to_string()));
                });
            }
        }

        Screen::InputArtistData => {
            if app.form_fields.len() >= 3 {
                let artist = app.form_fields[0].value.trim().to_string();
                let label = app.form_fields[1].value.trim().to_string();
                let memo = app.form_fields[2].value.trim().to_string();

                if artist.is_empty() {
                    app.show_error("Artist name is required");
                    return;
                }

                let data = ArtistData {
                    id: None,
                    artist: artist.clone(),
                    label: if label.is_empty() { None } else { Some(label) },
                    memo: if memo.is_empty() { None } else { Some(memo) },
                    sort_order: None,
                };

                match app.db.upsert_artist(&data) {
                    Ok(_) => {
                        // AutoAddから来た場合はそのまま戻る（戻り先で未登録行を判定し直す）
                        if matches!(app.screen_stack.last(), Some((Screen::InputAutoAdd, ..))) {
                            app.go_back();
                            let remaining = app
                                .auto_add_rows
                                .iter()
                                .filter(|r| r.status == AutoAddStatus::NoArtist)
                                .count();
                            if remaining > 0 {
                                app.show_message(&format!(
                                    "Artist '{}' saved - {} unregistered left (Enter to register)",
                                    artist, remaining
                                ));
                            } else {
                                app.show_message(&format!(
                                    "Artist '{}' saved - Enter to add",
                                    artist
                                ));
                            }
                            return;
                        }
                        app.show_message(&format!("Artist '{}' saved", artist));
                        for field in &mut app.form_fields {
                            field.value.clear();
                            field.cursor = 0;
                        }
                        app.form_index = 0;
                    }
                    Err(e) => {
                        app.show_error(&format!("Failed to save: {}", e));
                    }
                }
            }
        }

        Screen::InputWriterData => {
            if !app.form_fields.is_empty() {
                let name = app.form_fields[0].value.trim().to_string();

                if name.is_empty() {
                    app.show_error("Name is required");
                    return;
                }

                let get_field = |idx: usize| -> Option<String> {
                    app.form_fields
                        .get(idx)
                        .map(|f| f.value.trim().to_string())
                        .filter(|s| !s.is_empty())
                };

                let data = WriterData {
                    id: None,
                    name: name.clone(),
                    real_name: get_field(1),
                    birth_date: get_field(2),
                    birth_place: get_field(3),
                    occupation: get_field(4),
                    agency: get_field(5),
                    debut: get_field(6),
                    memo: get_field(7),
                };

                match app.db.upsert_writer(&data) {
                    Ok(_) => {
                        app.show_message(&format!("Writer '{}' saved", name));
                        for field in &mut app.form_fields {
                            field.value.clear();
                            field.cursor = 0;
                        }
                        app.form_index = 0;
                    }
                    Err(e) => {
                        app.show_error(&format!("Failed to save: {}", e));
                    }
                }
            }
        }

        Screen::SearchWriter => {
            let name = app.input_buffer.trim().to_string();
            if !name.is_empty() {
                app.go_to(Screen::SearchWriterResult { name });
            }
        }

        Screen::SearchTrack | Screen::Quiz => {
            // Artist入力 → Enterで確定してTrack選択(Suggestions)へ
            if app.current_artist.is_empty() {
                let artist = app.input_buffer.trim().to_string();
                if !artist.is_empty() {
                    app.current_artist = artist.clone();
                    app.input_buffer.clear();
                    app.input_cursor = 0;
                    app.input_label = "Track".to_string();
                    if let Ok(tracks) = app.db.get_tracks_by_artist(&artist) {
                        app.suggestions = tracks;
                    }
                    app.suggestion_index = 0;
                    app.selecting_suggestion = true;
                }
            }
            // Track選択はSuggestionsのEnterで処理（handle_confirmには来ない）
        }

        Screen::InputTrackData => {
            // フォーム表示中の場合 → DB保存
            if !app.form_fields.is_empty() {
                let duration: Option<i64> = parse_duration(app.form_fields[0].value.trim());
                let bpm_str = app.form_fields[1].value.trim().to_string();
                let bpm: Option<String> = if bpm_str.is_empty() { None } else { Some(bpm_str) };
                let spotify = if app.form_fields[2].value.trim().is_empty() {
                    None
                } else {
                    Some(app.form_fields[2].value.trim().to_string())
                };
                // Releaseフィールドの解析
                let release = app.form_fields.get(3)
                    .map(|f| f.value.trim().to_lowercase())
                    .unwrap_or_default();
                let is_title = release == "title";
                let is_prerelease = release == "pre";
                // Genreフィールドの解析
                let genres_str = app.form_fields.get(4)
                    .map(|f| f.value.trim().to_string())
                    .unwrap_or_default();
                let genres = if genres_str.is_empty() {
                    None
                } else {
                    Some(parse_genres(&genres_str))
                };
                // 入力規則に合わないジャンル（空白入りなど）があれば保存せず、フォームのまま直してもらう
                if let Some((name, reason)) =
                    genres.iter().flatten().find_map(|g| check_genre_name(g).err().map(|e| (g, e)))
                {
                    app.show_error(&format!("Genre \"{name}\": {reason}"));
                    return;
                }

                let data = TrackData {
                    id: None,
                    track: app.current_track.clone(),
                    artist: app.current_artist.clone(),
                    label: None,
                    date: None,
                    album: None,
                    duration,
                    bpm,
                    spotify,
                    is_title,
                    is_prerelease,
                    is_aoty: app.edit_is_aoty,
                    is_soty: app.edit_is_soty,
                    genres,
                };

                match app.db.upsert_song_add(&data) {
                    Ok(_) => {
                        app.show_message(&format!(
                            "TrackData saved: {} - {}",
                            app.current_artist, app.current_track
                        ));
                        // リセットして次の曲入力へ
                        app.form_fields.clear();
                        app.current_track.clear();
                        app.current_artist.clear();
                        app.suggestion_index = 0;
                        app.mode = Mode::Normal;
                        // 残りのアーティストをリロード
                        if let Ok(artists) = app.db.get_artists_without_add_data() {
                            app.suggestions = artists;
                        }
                        app.input_label = "Artist".to_string();
                    }
                    Err(e) => {
                        app.show_error(&format!("Failed to save: {}", e));
                    }
                }
            } else if !app.suggestions.is_empty() {
                // Suggestionsから選択（Normalモード）
                if app.current_artist.is_empty() {
                    // アーティスト選択
                    if let Some(artist) = app.suggestions.get(app.suggestion_index) {
                        app.current_artist = artist.clone();
                        app.input_label = "Track".to_string();
                        app.suggestion_index = 0;
                        // AddDataがない曲のみロード
                        if let Ok(tracks) = app.db.get_tracks_without_add_data(&app.current_artist) {
                            app.suggestions = tracks;
                        }
                    }
                } else {
                    // 曲選択
                    if let Some(track) = app.suggestions.get(app.suggestion_index) {
                        app.current_track = track.clone();
                        let artist = app.current_artist.clone();
                        start_bpm_search(app, &artist);
                    }
                }
            }
        }


        _ => {}
    }
}

/// リスト選択型フィールドの処理
fn handle_select_field(app: &mut App, key: KeyEvent) {
    // jj でノーマルモードに戻る
    if key.code == KeyCode::Char('j') {
        if app.pending_j {
            app.pending_j = false;
            app.mode = Mode::Normal;
            return;
        } else {
            app.pending_j = true;
            return;
        }
    } else {
        app.pending_j = false;
    }

    match key.code {
        KeyCode::Esc => {
            app.mode = Mode::Normal;
        }

        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.mode = Mode::Normal;
            app.go_back();
        }

        // 左に移動
        KeyCode::Char('h') | KeyCode::Left => {
            let field = &mut app.form_fields[app.form_index];
            if field.selected > 0 {
                field.selected -= 1;
                field.value = field.options[field.selected].clone();
            }
        }

        // 右に移動
        KeyCode::Char('l') | KeyCode::Right => {
            let field = &mut app.form_fields[app.form_index];
            if field.selected < field.options.len() - 1 {
                field.selected += 1;
                field.value = field.options[field.selected].clone();
            }
        }

        // 次/前のフィールド
        KeyCode::Tab => {
            handle_tab(app, false);
        }
        KeyCode::BackTab => {
            handle_tab(app, true);
        }

        _ => {}
    }
}

/// Tab / Shift+Tab
fn handle_tab(app: &mut App, reverse: bool) {
    if !app.suggestions.is_empty() {
        // 補完候補を選択
        if reverse {
            app.suggestion_index = app.suggestion_index.saturating_sub(1);
        } else if app.suggestion_index < app.suggestions.len() - 1 {
            app.suggestion_index += 1;
        }

        // 選択した候補を入力欄に反映
        if let Some(suggestion) = app.suggestions.get(app.suggestion_index) {
            if !app.form_fields.is_empty() {
                // Genreフィールド: 最後のトークンだけ置換
                if matches!(app.screen, Screen::InputTrackData) && app.form_index == 4 {
                    let field = &mut app.form_fields[app.form_index];
                    let parts: Vec<&str> = field.value.split(',').collect();
                    let mut new_parts: Vec<String> = parts[..parts.len().saturating_sub(1)]
                        .iter()
                        .map(|p| p.trim().to_string())
                        .filter(|p| !p.is_empty())
                        .collect();
                    new_parts.push(suggestion.clone());
                    let new_value = format!("{}, ", new_parts.join(", "));
                    field.cursor = new_value.chars().count();
                    field.value = new_value;
                } else {
                    app.form_fields[app.form_index].value = suggestion.clone();
                    app.form_fields[app.form_index].cursor = suggestion.chars().count();
                }
            } else {
                app.input_buffer = suggestion.clone();
                app.input_cursor = suggestion.chars().count();
            }
        }
    } else if !app.form_fields.is_empty() {
        // フォームフィールド間を移動
        if reverse {
            if app.form_index > 0 {
                app.form_index -= 1;
                update_suggestions(app);
            }
        } else if app.form_index < app.form_fields.len() - 1 {
            app.form_index += 1;
            update_suggestions(app);
        }
    }
}

/// Duration文字列をパース（秒数 or M:SS形式）
fn parse_duration(s: &str) -> Option<i64> {
    if s.is_empty() {
        return None;
    }
    // M:SS 形式
    if let Some((m, ss)) = s.split_once(':') {
        let min: i64 = m.trim().parse().ok()?;
        let sec: i64 = ss.trim().parse().ok()?;
        return Some(min * 60 + sec);
    }
    // 秒数
    s.parse().ok()
}

/// 補完候補を更新
fn update_suggestions(app: &mut App) {
    // InputTrackDataのフォーム表示中: Genreフィールド(index=4)のみサジェスト
    if matches!(app.screen, Screen::InputTrackData) && !app.form_fields.is_empty() {
        if app.form_index == 4 {
            // Genreフィールド: 最後のカンマ以降のトークンで前方一致フィルタ
            let value = app.form_fields[4].value.clone();
            let last_token = value.rsplit(',').next().unwrap_or("").trim().to_lowercase();
            let all_genres = app.db.get_all_genres().unwrap_or_default();
            // 既に入力済みのジャンルを除外
            let existing: Vec<String> = parse_genres(&value);
            if last_token.is_empty() {
                app.suggestions = all_genres.into_iter()
                    .filter(|g| !existing.contains(g))
                    .collect();
            } else {
                app.suggestions = all_genres.into_iter()
                    .filter(|g| g.to_lowercase().starts_with(&last_token) && !existing.iter().any(|e| e.to_lowercase() == g.to_lowercase()))
                    .collect();
            }
            app.suggestion_index = 0;
        } else {
            app.suggestions.clear();
        }
        return;
    }

    let input = if !app.form_fields.is_empty() {
        app.form_fields[app.form_index].value.clone()
    } else {
        app.input_buffer.clone()
    };

    if input.is_empty() {
        // 全候補を表示
        match &app.screen {
            Screen::InputTrackData | Screen::SearchTrack | Screen::Quiz => {
                if app.current_artist.is_empty() {
                    app.suggestions = app.db.get_all_artists().unwrap_or_default();
                } else {
                    app.suggestions = app
                        .db
                        .get_tracks_by_artist(&app.current_artist)
                        .unwrap_or_default();
                }
            }
            Screen::SearchWriter => {
                app.suggestions = app.db.get_writer_suggestions("").unwrap_or_default();
            }
            Screen::InputCreditData => {
                // Artistフィールド（form_index == 0）でArtistData候補
                if app.form_index == 0 {
                    app.suggestions = app.db.get_artist_data_names().unwrap_or_default();
                } else {
                    app.suggestions.clear();
                }
            }
            Screen::InputArtistData => {
                if app.form_index == 0 {
                    app.suggestions = app.db.get_artists_without_label().unwrap_or_default();
                } else if app.form_index == 1 {
                    app.suggestions = app.db.get_all_labels().unwrap_or_default();
                } else {
                    app.suggestions.clear();
                }
            }
            Screen::InputWriterData => {
                // Nameフィールド（form_index == 0）でライター名候補
                if app.form_index == 0 {
                    app.suggestions = app.db.get_credit_names().unwrap_or_default();
                } else {
                    app.suggestions.clear();
                }
            }
            _ => {}
        }
        app.suggestion_index = 0;
        return;
    }

    // 入力に基づいて候補をフィルタ（先頭一致）
    let input_lower = input.to_lowercase();
    match &app.screen {
        Screen::InputTrackData | Screen::SearchTrack | Screen::Quiz => {
            if app.current_artist.is_empty() {
                // アーティスト候補
                let all_artists = app.db.get_all_artists().unwrap_or_default();
                app.suggestions = all_artists
                    .into_iter()
                    .filter(|a| a.to_lowercase().starts_with(&input_lower))
                    .collect();
            } else {
                // 曲候補
                let all_tracks = app
                    .db
                    .get_tracks_by_artist(&app.current_artist)
                    .unwrap_or_default();
                app.suggestions = all_tracks
                    .into_iter()
                    .filter(|t| t.to_lowercase().starts_with(&input_lower))
                    .collect();
            }
        }
        Screen::SearchWriter => {
            app.suggestions = app.db.get_writer_suggestions(&input).unwrap_or_default();
        }
        Screen::InputArtistData => {
            if app.form_index == 0 {
                let all_artists = app.db.get_artists_without_label().unwrap_or_default();
                app.suggestions = all_artists
                    .into_iter()
                    .filter(|a| a.to_lowercase().starts_with(&input_lower))
                    .collect();
            } else if app.form_index == 1 {
                let all_labels = app.db.get_all_labels().unwrap_or_default();
                app.suggestions = all_labels
                    .into_iter()
                    .filter(|l| l.to_lowercase().starts_with(&input_lower))
                    .collect();
            } else {
                app.suggestions.clear();
            }
        }
        Screen::InputCreditData => {
            // Artistフィールド（form_index == 0）でArtistData補完
            if app.form_index == 0 {
                let all_artists = app.db.get_artist_data_names().unwrap_or_default();
                app.suggestions = all_artists
                    .into_iter()
                    .filter(|a| a.to_lowercase().starts_with(&input_lower))
                    .collect();
            } else {
                app.suggestions.clear();
            }
        }
        Screen::InputWriterData => {
            // Nameフィールド（form_index == 0）でライター名補完
            if app.form_index == 0 {
                let all_writers = app.db.get_credit_names().unwrap_or_default();
                app.suggestions = all_writers
                    .into_iter()
                    .filter(|w| w.to_lowercase().starts_with(&input_lower))
                    .collect();
            } else {
                app.suggestions.clear();
            }
        }
        _ => {}
    }
    app.suggestion_index = 0;
}

/// URLを開く
fn handle_open_url(_app: &mut App) {
}

/// Spotify URLをURIに変換
/// https://open.spotify.com/track/XXX?si=yyy → spotify:track:XXX
/// spotify:track:XXX → spotify:track:XXX (そのまま)
fn spotify_url_to_uri(url: &str) -> Option<String> {
    if url.starts_with("spotify:") {
        return Some(url.split('?').next()?.to_string());
    }
    let path = url.split('?').next()?.trim_end_matches('/');
    let parts: Vec<&str> = path.split('/').collect();
    let n = parts.len();
    if n >= 2 && !parts[n - 1].is_empty() {
        Some(format!("spotify:{}:{}", parts[n - 2], parts[n - 1]))
    } else {
        None
    }
}

/// Spotify再生を開始
fn handle_open_spotify(app: &mut App) {
    let url = if matches!(app.screen, Screen::InputTrackData) {
        // InputTrackData: フォームのSpotify URLフィールドから取得
        if app.form_fields.len() > 2 {
            let val = app.form_fields[2].value.trim().to_string();
            if val.is_empty() { None } else { Some(val) }
        } else {
            None
        }
    } else if matches!(app.screen, Screen::InputAutoAdd) {
        // AutoAdd: カーソル行のお気に入りのURL（BPMを聴いて確かめる用）
        app.auto_add_rows.get(app.list_index).and_then(|r| r.spotify_url.clone())
    } else if matches!(app.screen, Screen::ViewTrackData) {
        // View画面: カーソル位置のトラックからSpotify URLを取得
        app.tracks.get(app.list_index)
            .and_then(|t| t.spotify.clone())
            .filter(|s| !s.is_empty())
    } else if matches!(app.screen, Screen::ViewGenreResult { .. }) {
        // ジャンルのページ: カーソル位置の曲
        app.genre_songs.get(app.list_index)
            .and_then(|t| t.spotify.clone())
            .filter(|s| !s.is_empty())
    } else if matches!(app.screen, Screen::SearchTrackResult { .. } | Screen::MainMenu) {
        // SearchTrackResult / MainMenu: search_track_dataからSpotify URLを取得
        app.search_track_data.as_ref()
            .and_then(|td| td.spotify.clone())
            .filter(|s| !s.is_empty())
    } else if matches!(app.screen, Screen::Quiz) {
        // Quiz: 現在の問題のSpotify URL
        app.quiz_questions.get(app.quiz_current)
            .map(|(_, _, url)| url.clone())
            .filter(|s| !s.is_empty())
    } else if matches!(app.screen, Screen::RankingWriter) {
        // RankingWriter: カーソル位置の作家のいちばん再生した曲
        app.writer_ranking.get(app.list_index)
            .and_then(|w| w.top.as_ref())
            .and_then(|((artist, track), _)| app.db.get_song_add(artist, track).ok().flatten())
            .and_then(|td| td.spotify)
            .filter(|s| !s.is_empty())
    } else if matches!(app.screen, Screen::SearchWriterResult { .. }) {
        // SearchWriterResult: カーソル位置の曲のSpotify URLをtrack_dataから取得
        app.search_results.get(app.list_index)
            .and_then(|c| app.db.get_song_add(&c.artist, &c.track).ok().flatten())
            .and_then(|td| td.spotify)
            .filter(|s| !s.is_empty())
    } else {
        None
    };

    let Some(url) = url else {
        app.show_error("No Spotify URL");
        return;
    };

    // 同じURLで一時停止中なら再開
    if url == app.spotify_url && !app.spotify_playing {
        let _ = std::process::Command::new("spotatui")
            .args(["playback", "--toggle"])
            .spawn();
        app.spotify_playing = true;
        app.show_message("Resumed");
        return;
    }

    start_spotify_play(app, &url);
}

/// Spotifyを一時停止（アプリ終了時用）
fn stop_spotify(app: &mut App) {
    if app.spotify_playing {
        let _ = std::process::Command::new("spotatui")
            .args(["playback", "--toggle"])
            .output();
    }
    app.spotify_playing = false;
}

/// Spotifyにコマンドを送信
fn send_spotify_command(cmd: &str) {
    match cmd {
        "toggle" => {
            let _ = std::process::Command::new("spotatui")
                .args(["playback", "--toggle"])
                .spawn();
        }
        "forward" => {
            let _ = std::process::Command::new("spotatui")
                .args(["playback", "--seek", "+10"])
                .spawn();
        }
        "backward" => {
            let _ = std::process::Command::new("spotatui")
                .args(["playback", "--seek", "-10"])
                .spawn();
        }
        _ => {}
    }
}

/// 文字インデックスをバイトインデックスに変換
fn char_to_byte_index(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(byte_idx, _)| byte_idx)
        .unwrap_or(s.len())
}

/// 文字インデックスの位置の文字を削除
fn remove_char_at(s: &mut String, char_idx: usize) {
    let mut chars: Vec<char> = s.chars().collect();
    if char_idx < chars.len() {
        chars.remove(char_idx);
        *s = chars.into_iter().collect();
    }
}

/// バックグラウンドでsongbpm.comの曲検索を開始。
/// artist は通常 current_artist だが、R で別名義を指定できる
fn start_bpm_search(app: &mut App, artist: &str) {
    let artist = artist.to_string();
    let track = app.current_track.clone();
    let (tx, rx) = mpsc::channel();
    // 前の検索の受信側はここで捨てられ、結果は届かなくなる
    app.bpm_receiver = Some(rx);
    app.loading = true;
    app.loading_message = format!("Fetching BPM: {} - {}", artist, track);

    std::thread::spawn(move || {
        let result = search_songbpm(&artist, &track);
        let _ = tx.send(result.map_err(|e| e.to_string()));
    });
}

/// TrackDataフォームをセットアップ
fn setup_track_form(app: &mut App, dur: &str, bpm: Option<String>, spotify: &str, bpm_track_name: &str) {
    let bpm_field = if let Some(ref b) = bpm {
        if let Ok(n) = b.parse::<i64>() {
            let half = n / 2;
            let double = n * 2;
            FormField::select(
                "BPM",
                vec![
                    &half.to_string(),
                    b,
                    &double.to_string(),
                    "MIXX",
                ],
                1,
            )
        } else {
            FormField::with_value("BPM", b)
        }
    } else {
        FormField::new("BPM")
    };

    // フォーム表示中（候補の切り替え・再取得）なら入力済みのRelease/Genreを残す
    let kept_release = app.form_fields.get(3).cloned();
    let kept_genre = app.form_fields.get(4).cloned();

    // 既存のgenresを取得
    let existing_genres = app.db.get_song_add(&app.current_artist, &app.current_track)
        .ok()
        .flatten()
        .and_then(|td| td.genres)
        .map(|g| genres_to_string(&g))
        .unwrap_or_default();

    // Track名はフォーム上部の表示専用ヘッダー
    app.form_header = bpm_track_name.to_string();

    app.form_fields = vec![
        FormField::with_value("Duration (sec)", dur),
        bpm_field,
        FormField::with_value("Spotify URL", spotify),
        kept_release.unwrap_or_else(|| FormField::select("Release", vec!["-", "Title", "Pre"], 0)),
        kept_genre.unwrap_or_else(|| FormField::with_value("Genre", &existing_genres)),
    ];
    app.form_index = 0;
    app.mode = Mode::Normal;
    app.suggestions.clear();
}

/// BPMマッチをフォームに反映。1件なら即フォーム、複数なら選択UIを表示
fn handle_bpm_matches(app: &mut App, mut matches: Vec<BpmTrackInfo>) {
    // 重複除去（track_name, bpm, duration, spotify_url が同じものを除く）
    matches.dedup_by(|a, b| {
        a.track_name == b.track_name
            && a.bpm == b.bpm
            && a.duration == b.duration
            && a.spotify_url == b.spotify_url
    });

    // 再取得で見つからなければ、入力済みの値を消さない
    if matches.is_empty() && !app.form_fields.is_empty() {
        app.show_message(&format!("No BPM found: {} - {}", app.current_artist, app.current_track));
        return;
    }

    if matches.is_empty() {
        app.bpm_matches = Vec::new();
        app.bpm_pending_matches = Vec::new();
        app.suggestion_index = 0;
        fill_form_from_bpm_match(app);
    } else {
        // 最初の1件で即フォーム表示、残りはpendingへ
        let first = matches.remove(0);
        app.bpm_matches = vec![first];
        app.bpm_pending_matches = matches;
        app.suggestion_index = 0;
        fill_form_from_bpm_match(app);
    }
}

/// pendingマッチを1件ずつbpm_matchesに移動（main loopから毎tick呼ばれる）
pub fn tick_bpm_pending(app: &mut App) {
    if app.bpm_pending_matches.is_empty() {
        return;
    }
    let next = app.bpm_pending_matches.remove(0);
    app.bpm_matches.push(next);
}

/// bpm_matches[suggestion_index]でフォームを埋める
fn fill_form_from_bpm_match(app: &mut App) {
    if let Some(m) = app.bpm_matches.get(app.suggestion_index) {
        let dur = m.duration.clone().unwrap_or_default();
        let spotify = m.spotify_url.clone().unwrap_or_default();
        let track_name = m.track_name.clone();
        setup_track_form(app, &dur, m.bpm.clone(), &spotify, &track_name);
    } else {
        setup_track_form(app, "", None, "", "");
    }
}

/// BPM検索結果を処理
pub fn process_bpm_result(app: &mut App, result: Result<Vec<BpmTrackInfo>, String>) {
    match result {
        Ok(matches) => {
            // フォーム表示中に届くのは r による再取得の結果
            if matches!(app.screen, Screen::InputTrackData) && !app.current_track.is_empty() {
                handle_bpm_matches(app, matches);
            }
        }
        Err(e) => {
            if !matches!(app.screen, Screen::InputTrackData) || app.current_track.is_empty() {
                return;
            }
            if app.form_fields.is_empty() {
                // 検索失敗 → 空フォームを表示して手入力可
                setup_track_form(app, "", None, "", "");
            } else {
                // 再取得の失敗 → 入力済みの値は残す
                app.show_error(&format!("BPM fetch failed: {}", e));
            }
        }
    }
}

/// WriterAka: Akaトグル（Spaceで呼ばれる）
fn handle_writer_aka_toggle(app: &mut App) {
    if let Some((name_a, name_b, _is_aka)) = app.aka_pairs.get(app.list_index).cloned() {
        match app.db.toggle_writer_aka(&name_a, &name_b) {
            Ok(new_state) => {
                app.aka_pairs[app.list_index].2 = new_state;
                let status = if new_state { "Aka ON" } else { "Aka OFF" };
                app.show_message(&format!("{} ↔ {} {}", name_a, name_b, status));
            }
            Err(e) => app.show_error(&format!("Failed: {}", e)),
        }
    }
}

/// WriterAka: ペアを非表示にする（dで呼ばれる）
fn handle_writer_aka_dismiss(app: &mut App) {
    if let Some((name_a, name_b, is_aka)) = app.aka_pairs.get(app.list_index).cloned() {
        if is_aka {
            app.show_message("Aka ON のペアは削除できません");
            return;
        }
        match app.db.dismiss_aka_pair(&name_a, &name_b) {
            Ok(()) => {
                app.aka_pairs.remove(app.list_index);
                if app.list_index >= app.aka_pairs.len() && app.list_index > 0 {
                    app.list_index -= 1;
                }
                app.show_message(&format!("{} ↔ {} dismissed", name_a, name_b));
            }
            Err(e) => app.show_error(&format!("Failed: {}", e)),
        }
    }
}

/// Quiz: 回答チェック
fn handle_quiz_answer(app: &mut App, answered_artist: &str, answered_track: &str) {
    if let Some((correct_artist, correct_track, _)) = app.quiz_questions.get(app.quiz_current).cloned() {
        let is_correct = answered_artist == correct_artist && answered_track == correct_track;
        if is_correct {
            app.quiz_score += 1;
        }
        app.quiz_last_correct = is_correct;
        app.quiz_last_answer = format!("{} - {}", answered_artist, answered_track);
        app.quiz_last_actual = format!("{} - {}", correct_artist, correct_track);
        // QuizResult画面へ（go_toを使わずscreen直接変更してQuiz状態を保持）
        app.screen = Screen::QuizResult;
        app.mode = Mode::Normal;
        app.suggestions.clear();
        app.input_buffer.clear();
        app.input_cursor = 0;
        // 正解曲のTrackData/Art/Creditsをロード
        load_quiz_result_data(app, &correct_artist, &correct_track);
        // 次の問題の曲を先に再生開始
        quiz_auto_play_next(app);
    }
}

/// Quiz: パス（不正解扱い）
fn handle_quiz_pass(app: &mut App) {
    if let Some((correct_artist, correct_track, _)) = app.quiz_questions.get(app.quiz_current).cloned() {
        app.quiz_last_correct = false;
        app.quiz_last_answer = "Pass".to_string();
        app.quiz_last_actual = format!("{} - {}", correct_artist, correct_track);
        app.screen = Screen::QuizResult;
        app.mode = Mode::Normal;
        app.suggestions.clear();
        app.input_buffer.clear();
        app.input_cursor = 0;
        app.current_artist.clear();
        // 正解曲のTrackData/Art/Creditsをロード
        load_quiz_result_data(app, &correct_artist, &correct_track);
        // 次の問題の曲を先に再生開始
        quiz_auto_play_next(app);
    }
}

/// Quiz: 次の問題へ（最終問ならQuizFinalへ）
fn handle_quiz_next(app: &mut App) {
    app.quiz_current += 1;
    if app.quiz_current >= app.quiz_questions.len() {
        // 全問終了 → QuizFinal
        app.screen = Screen::QuizFinal;
        app.mode = Mode::Normal;
    } else {
        // 次の問題
        app.screen = Screen::Quiz;
        app.mode = Mode::Insert;
        app.current_artist.clear();
        app.input_buffer.clear();
        app.input_cursor = 0;
        app.input_label = "Artist".to_string();
        if let Ok(artists) = app.db.get_all_artists() {
            app.suggestions = artists;
        }
        app.suggestion_index = 0;
        app.selecting_suggestion = false;
        // Spotifyは既にQuizResult画面で再生開始済み
    }
}

/// Quiz: 正解曲のTrackData/Art/Creditsをロード
fn load_quiz_result_data(app: &mut App, artist: &str, track: &str) {
    app.search_track_data = app.db.get_song_add(artist, track).unwrap_or(None);
    app.search_artist_label = app.db.get_artist(artist).ok().flatten().and_then(|a| a.label);
    app.search_results = app.db.search_song(artist, track).unwrap_or_default();
    app.list_index = 0;
    app.list_offset = 0;

    // アルバムアート取得
    app.album_art_current = None;
    if let Some(ref td) = app.search_track_data {
        if let Some(ref url) = td.spotify {
            if !url.is_empty() {
                if let Some(cached) = app.album_art_cache.get(url) {
                    app.album_art_current = Some(cached.clone());
                } else {
                    let url_clone = url.clone();
                    let (tx, rx) = mpsc::channel();
                    std::thread::spawn(move || {
                        let result = crate::scraper::fetch_album_art_ascii(&url_clone, 20, 10);
                        let _ = tx.send(match result {
                            Ok(lines) => Ok((url_clone, lines)),
                            Err(e) => Err(e.to_string()),
                        });
                    });
                    app.album_art_receiver = Some(rx);
                }
            }
        }
    }
}

/// Quiz: 次の問題の曲を先行再生（QuizResult表示時に呼ぶ）
fn quiz_auto_play_next(app: &mut App) {
    let next = app.quiz_current + 1;
    if next >= app.quiz_questions.len() {
        return; // 最終問なので次の曲なし
    }
    if let Some((_, _, ref url)) = app.quiz_questions.get(next) {
        if !url.is_empty() {
            let url_clone = url.clone();
            start_spotify_play(app, &url_clone);
        }
    }
}

/// Quiz: Spotify自動再生（現在の問題）
pub fn quiz_auto_play(app: &mut App) {
    if let Some((_, _, ref url)) = app.quiz_questions.get(app.quiz_current) {
        if !url.is_empty() {
            // 同じURLなら何もしない
            if *url == app.spotify_url && app.spotify_playing {
                return;
            }
            let url_clone = url.clone();
            start_spotify_play(app, &url_clone);
        }
    }
}

/// Spotify再生を開始（共通処理）
fn start_spotify_play(app: &mut App, url: &str) {
    let Some(uri) = spotify_url_to_uri(url) else {
        return;
    };

    app.spotify_playing = false;
    app.spotify_url = url.to_string();

    let (tx, rx) = std::sync::mpsc::channel();
    app.spotify_receiver = Some(rx);

    std::thread::spawn(move || {
        let result = std::process::Command::new("spotatui")
            .args(["play", "--uri", &uri])
            .output();
        match result {
            Ok(o) if o.status.success() => {
                let _ = tx.send(Ok("Playing".to_string()));
            }
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                let msg = if err.is_empty() {
                    String::from_utf8_lossy(&o.stdout).trim().to_string()
                } else {
                    err
                };
                let _ = tx.send(Err(if msg.is_empty() { "Play failed".to_string() } else { msg }));
            }
            Err(e) => {
                let _ = tx.send(Err(format!("spotatui not found: {}", e)));
            }
        }
    });
}

/// スクレイピング結果を処理
pub fn process_scrape_result(app: &mut App, result: Result<ScrapedSongInfo, String>) {
    match result {
        Ok(info) => {
            // Genius からのアーティスト名を正規化
            let genius_artist = crate::scraper::normalize_artist_name(&info.artist);

            // フォームに入力されたアーティスト名（DBの登録名と一致する可能性が高い）
            let form_artist = app.form_fields.get(0)
                .map(|f| f.value.trim().to_string())
                .unwrap_or_default();

            // Genius名 → フォーム入力名の順でDBを照合し、使用するアーティスト名を決定
            let (artist, artist_not_found) =
                if app.db.get_artist(&genius_artist).ok().flatten().is_some() {
                    (genius_artist, false)
                } else if !form_artist.is_empty()
                    && app.db.get_artist(&form_artist).ok().flatten().is_some()
                {
                    (form_artist, false)
                } else {
                    (genius_artist, true)
                };

            // クレジットごとにCreditDataを挿入
            let mut inserted = 0;
            for credit in &info.credits {
                let song = CreditData {
                    id: None,
                    artist: artist.clone(),
                    label: None,
                    date: info.date.clone(),
                    album: info.album.clone(),
                    track: info.track.clone(),
                    role: Some(credit.role.clone()),
                    name: Some(credit.name.clone()),
                    count: None,
                    created_at: None,
                    is_aoty: false,
                    is_soty: false,
                };

                if app.db.insert_song(&song).is_ok() {
                    inserted += 1;
                    let _ = app.db.update_writer_count(&credit.name);
                }
            }

            let aka_note = record_genius_ids(app, &info.credits);
            let date_warn = if info.date.is_none() { " [WARNING: date not found]" } else { "" };

            // アーティストがDBにない場合、ArtistData画面に遷移
            if artist_not_found {
                app.go_to(Screen::InputArtistData);
                // go_toでform_fieldsが初期化された後にアーティスト名を自動入力
                if !app.form_fields.is_empty() {
                    app.form_fields[0].value = artist.clone();
                    app.form_fields[0].cursor = artist.chars().count();
                }
                // Labelフィールドにカーソルを置いてInsertモード
                app.form_index = 1;
                app.mode = Mode::Insert;
                app.suggestions.clear();
                // go_toがmessageをクリアするので、遷移後にメッセージをセット
                app.show_message(&format!(
                    "Added {} credits for '{}'.{} New artist '{}' - please register.{}",
                    inserted, info.track, date_warn, artist, aka_note
                ));
                return;
            }

            if inserted > 0 {
                app.show_message(&format!(
                    "Added {} credits for '{}'{}{}",
                    inserted, info.track, date_warn, aka_note
                ));
            } else {
                app.show_message("No new credits found");
            }

            // Trackフィールドのみクリア、Artistはそのまま
            if app.form_fields.len() >= 2 {
                app.form_fields[1].value.clear();
                app.form_fields[1].cursor = 0;
            }
            app.form_index = 1;
            app.mode = Mode::Normal;
        }
        Err(e) => {
            app.show_error(&format!("Scraping failed: {}", e));
        }
    }
}

/// 取り込んだクレジットの Genius artist ID を記録し、同じ ID の名前を Aka に紐付ける。
/// 新しく紐付いた組があればメッセージの末尾に付ける文字列を返す（なければ空）
fn record_genius_ids<'a>(app: &App, credits: impl IntoIterator<Item = &'a Credit>) -> String {
    let mut pairs: Vec<(String, u64)> = Vec::new();
    // 取り込んだ直後の名前は Genius 上の現在の名前
    let mut current: std::collections::HashMap<u64, String> = std::collections::HashMap::new();
    for c in credits {
        if let Some(id) = c.genius_id {
            pairs.push((c.name.clone(), id));
            current.insert(id, c.name.clone());
        }
    }
    if pairs.is_empty() || app.db.set_writer_genius_ids(&pairs).is_err() {
        return String::new();
    }

    let ids: Vec<u64> = current.keys().copied().collect();
    match app.db.sync_aka_for_genius_ids(&ids, &current) {
        Ok(linked) if !linked.is_empty() => {
            let list: Vec<String> = linked
                .iter()
                .map(|(primary, alias)| format!("{} ← {}", primary, alias))
                .collect();
            format!(" - Aka: {}", list.join(", "))
        }
        _ => String::new(),
    }
}

// ==================== AutoAdd ====================

/// 曲名をマッチング用に正規化して比較する
fn track_matches(a: &str, b: &str) -> bool {
    let na = crate::scraper::normalize_track_name(a);
    let nb = crate::scraper::normalize_track_name(b);
    !na.is_empty() && na == nb
}

/// アーティスト名をマッチング用に正規化して比較する
fn artist_matches(a: &str, b: &str) -> bool {
    let na = crate::scraper::normalize_artist_name(a).to_lowercase();
    let nb = crate::scraper::normalize_artist_name(b).to_lowercase();
    !na.is_empty() && na == nb
}

/// ワーカーからのメッセージを処理する。DB操作はすべてここ（メインスレッド）で行う
pub fn process_auto_add_msg(app: &mut App, msg: AutoAddMsg) {
    match msg {
        AutoAddMsg::Liked(Ok(liked)) => build_auto_add_rows(app, liked),
        AutoAddMsg::Liked(Err(e)) => {
            // r での取り直しに失敗したときは、今の一覧をそのまま残す
            app.auto_add_phase = if app.auto_add_rows.is_empty() {
                AutoAddPhase::Empty
            } else {
                AutoAddPhase::Ready
            };
            app.show_error(&e);
        }
        AutoAddMsg::Checked { id, seq, result } => apply_check_result(app, id, seq, result),
        AutoAddMsg::Aborted(e) => {
            app.auto_add_phase = AutoAddPhase::Ready;
            app.show_error(&e);
        }
        AutoAddMsg::Bpm { id, result } => apply_bpm_result(app, id, result),
    }
}

/// お気に入り一覧から追加候補を切り出す。
/// design.md通り「credit_dataのlog最新1曲をお気に入りの中で探し、それより新しいものだけ」を候補にする。
/// r で取り直したとき（auto_add_all）は切らずに全件を出し、今ある行の手直し（曲名・アーティストの編集、BPMの選択）を引き継ぐ
fn build_auto_add_rows(app: &mut App, liked: Vec<crate::spotify::LikedTrack>) {
    let mut old = std::mem::take(&mut app.auto_add_rows);

    if liked.is_empty() {
        app.auto_add_phase = AutoAddPhase::Empty;
        app.show_message("No liked songs found on Spotify");
        return;
    }

    // credit_dataに入っているのはGenius名、お気に入りはSpotify名なので素の一致では通らない。
    // 曲名一致を主、アーティスト一致を補助にする。
    let newest = app.db.get_newest_credit().unwrap_or(None);
    let cut = newest.as_ref().and_then(|(artist, track)| {
        liked.iter().position(|l| {
            track_matches(&l.name, track) && l.artists.iter().any(|a| artist_matches(a, artist))
        })
        .or_else(|| liked.iter().position(|l| track_matches(&l.name, track)))
    });

    // 最新曲が見つかればそれより新しいものだけ、見つからなければ全件。
    // d で外した曲を後から足したいときに、その曲が最新曲より古くなっていると二度と出てこないので、r では切らない
    let candidates: Vec<_> = match cut {
        Some(idx) if !app.auto_add_all => liked[..idx].to_vec(),
        _ => liked.clone(),
    };

    if candidates.is_empty() {
        app.auto_add_phase = AutoAddPhase::Empty;
        app.show_message("No songs to add");
        return;
    }

    for l in candidates {
        let artist = l.artists.first().cloned().unwrap_or_default();
        let id = app.auto_add_next_id;
        app.auto_add_next_id += 1;

        // 「最新1曲で切る」判定は、後から古い曲を手動で足すと最新曲がその古い曲になり
        // 追加済みの曲が候補に戻る弱点を持つ。ここで重複を印して安全弁にする。
        let dup = app.db.credit_exists(&artist, &l.name).unwrap_or(false);

        // 取り直す前からあった行は手直しごと残し、Genius だけ判定し直す
        let kept = l
            .url
            .as_ref()
            .filter(|_| !dup)
            .and_then(|url| {
                old.iter().position(|o| {
                    o.status != AutoAddStatus::Duplicate && o.spotify_url.as_ref() == Some(url)
                })
            })
            .map(|i| old.swap_remove(i));
        if let Some(mut row) = kept {
            reset_auto_add_check(&mut row);
            app.auto_add_rows.push(row);
            continue;
        }

        app.auto_add_rows.push(AutoAddRow {
            id,
            seq: 0,
            track: l.name.clone(),
            artist,
            artists_all: l.artists.clone(),
            added_at: l.added_at.clone(),
            status: if dup {
                AutoAddStatus::Duplicate
            } else {
                AutoAddStatus::Pending
            },
            resolved_artist: None,
            info: None,
            genius_url: None,
            spotify_album: l.album.clone(),
            spotify_date: l.release_date.clone(),
            failed_track: None,
            failed_artist: None,
            failed_url: None,
            spotify_url: l.url.clone(),
            duration_sec: l.duration_ms.map(|ms| (ms + 500) / 1000),
            // 追加済みの曲はTrackDataも入れないのでBPMも取らない
            bpm_status: if dup {
                AutoAddBpmStatus::NotFound
            } else {
                AutoAddBpmStatus::Pending
            },
            // songbpmはSpotifyのデータなのでSpotify名で引く
            bpm_query_artist: l.artists.first().cloned().unwrap_or_default(),
            bpm_query_track: l.name.clone(),
            bpm_matches: Vec::new(),
            bpm_match_index: 0,
            bpm_exact: false,
            bpm_choice: 0,
            release: 0,
        });
    }

    app.list_index = 0;
    app.list_offset = 0;
    if app.auto_add_all {
        app.show_message(&format!("Showing all {} liked songs", app.auto_add_rows.len()));
    }
    start_pending_checks(app);
    start_pending_bpm(app);
}

/// BPM未取得の行をまとめて取得にかける。
/// ワーカーは1本だけなので、取得中の行も含めて投げ直す
fn start_pending_bpm(app: &mut App) {
    let mut targets = Vec::new();
    for row in app.auto_add_rows.iter_mut() {
        if row.status == AutoAddStatus::Duplicate
            || !matches!(row.bpm_status, AutoAddBpmStatus::Pending | AutoAddBpmStatus::Fetching)
        {
            continue;
        }
        row.bpm_status = AutoAddBpmStatus::Fetching;
        targets.push((
            row.id,
            row.bpm_query_artist.clone(),
            row.bpm_query_track.clone(),
            row.spotify_url.clone(),
        ));
    }
    app.start_auto_add_bpm(targets);
}

/// BPM取得結果を行に反映する
fn apply_bpm_result(
    app: &mut App,
    id: u64,
    result: Result<(Vec<BpmTrackInfo>, bool), String>,
) {
    let Some(row) = app.auto_add_rows.iter_mut().find(|r| r.id == id) else {
        return;
    };
    match result {
        Ok((matches, exact)) => {
            row.bpm_status = if matches.is_empty() {
                AutoAddBpmStatus::NotFound
            } else {
                AutoAddBpmStatus::Found
            };
            row.bpm_matches = matches;
            row.bpm_exact = exact;
        }
        Err(_) => {
            row.bpm_status = AutoAddBpmStatus::Error;
            row.bpm_matches.clear();
            row.bpm_exact = false;
        }
    }
    row.bpm_match_index = 0;
    row.bpm_choice = row.default_bpm_choice();
}

/// BPMワーカーが終了した（txがdropされた）ときの後処理
pub fn finish_auto_add_bpm(app: &mut App) {
    // 届かなかった行はPendingに戻しておく（r / R で再試行できる）
    for row in app.auto_add_rows.iter_mut() {
        if row.bpm_status == AutoAddBpmStatus::Fetching {
            row.bpm_status = AutoAddBpmStatus::Pending;
        }
    }
}

/// Pending状態の行をまとめてチェックにかける
fn start_pending_checks(app: &mut App) {
    let targets: Vec<(u64, u32, String, String)> = app
        .auto_add_rows
        .iter()
        .filter(|r| r.status == AutoAddStatus::Pending)
        .map(|r| (r.id, r.seq, r.artist.clone(), r.track.clone()))
        .collect();

    if targets.is_empty() {
        app.auto_add_phase = AutoAddPhase::Ready;
        return;
    }

    for row in app.auto_add_rows.iter_mut() {
        if row.status == AutoAddStatus::Pending {
            row.status = AutoAddStatus::Checking;
        }
    }
    app.start_auto_add_check(targets);
}

/// チェック結果を行に反映する
fn apply_check_result(app: &mut App, id: u64, seq: u32, result: crate::scraper::GeniusCheck) {
    use crate::scraper::GeniusCheck;

    // 行が消えている／編集で seq が進んでいる結果は捨てる。
    // これがないと、スキャン中の削除・編集で別の行に○×が付く。
    let Some(idx) = app.auto_add_rows.iter().position(|r| r.id == id) else {
        app.auto_add_done += 1;
        return;
    };
    if app.auto_add_rows[idx].seq != seq {
        app.auto_add_done += 1;
        return;
    }

    app.auto_add_done += 1;

    match result {
        GeniusCheck::Found {
            url,
            info,
            failed_url,
        } => {
            // 実際にDBへ入るのはGenius名なので、未登録判定も必ずGenius名で行う。
            // Spotify名で判定すると「判定は通ったのに未登録の名前で行が入る」ことが起きる。
            let genius_artist = crate::scraper::normalize_artist_name(&info.artist);
            let row_artist = app.auto_add_rows[idx].artist.clone();

            let resolved = if app.db.get_artist(&genius_artist).ok().flatten().is_some() {
                Some(genius_artist)
            } else if app.db.get_artist(&row_artist).ok().flatten().is_some() {
                Some(row_artist)
            } else {
                None
            };
            // 一覧を作るときの重複判定はSpotify名なので、表記が違う追加済みの曲（feat. の有無など）は素通りする。
            // DBに入る名前（Genius名）でも確かめないと、r で全件出したときに二重に入る
            let dup = resolved
                .as_ref()
                .is_some_and(|a| app.db.credit_exists(a, &info.track).unwrap_or(false));

            let row = &mut app.auto_add_rows[idx];

            // 第1候補が404で第2候補以降が当たった場合、外れた曲名とURLを残す。
            // ✓ になった後も消さない（何をどう直したか一覧で追えるように）
            if let Some(fu) = failed_url {
                if row.failed_url.is_none() {
                    row.failed_track = Some(row.track.clone());
                    row.failed_url = Some(fu);
                }
            }

            // Geniusが持つ正式なタイトルに寄せる
            if !info.track.is_empty() {
                row.track = info.track.clone();
            }

            row.status = match &resolved {
                Some(_) if dup => AutoAddStatus::Duplicate,
                Some(_) => AutoAddStatus::Ok,
                None => AutoAddStatus::NoArtist,
            };
            row.resolved_artist = resolved;
            row.info = Some(*info);
            row.genius_url = Some(url);
        }
        GeniusCheck::NotFound { tried } => {
            let row = &mut app.auto_add_rows[idx];
            row.status = AutoAddStatus::NotFound;
            row.info = None;
            row.genius_url = None;
            row.failed_track = Some(row.track.clone());
            row.failed_artist = Some(row.artist.clone());
            row.failed_url = tried.into_iter().next();
        }
        GeniusCheck::NetworkError(e) => {
            let row = &mut app.auto_add_rows[idx];
            row.status = AutoAddStatus::NetError;
            row.info = None;
            let _ = e;
        }
    }
}

/// ワーカーが終了した（txがdropされた）ときの後処理
pub fn finish_auto_add_scan(app: &mut App) {
    if app.auto_add_phase == AutoAddPhase::Checking {
        // 届かなかった行はPendingに戻しておく（rで再試行できる）
        for row in app.auto_add_rows.iter_mut() {
            if row.status == AutoAddStatus::Checking {
                row.status = AutoAddStatus::Pending;
            }
        }
        app.auto_add_phase = AutoAddPhase::Ready;
    } else if app.auto_add_phase == AutoAddPhase::Fetching {
        // Likedが来ないまま終了＝キャンセルされた
        app.auto_add_phase = AutoAddPhase::Empty;
    }
}

/// AutoAdd: 実行中か（Esc でキャンセルできる状態か）
fn auto_add_running(app: &App) -> bool {
    matches!(
        app.auto_add_phase,
        AutoAddPhase::Fetching | AutoAddPhase::Checking
    ) || app.auto_add_bpm_rx.is_some()
}

/// AutoAdd: 走っているワーカーを止める
fn cancel_auto_add(app: &mut App) {
    app.auto_add_cancel
        .store(true, std::sync::atomic::Ordering::Relaxed);
    app.auto_add_rx = None;
    app.auto_add_bpm_cancel
        .store(true, std::sync::atomic::Ordering::Relaxed);
    app.auto_add_bpm_rx = None;
    finish_auto_add_bpm(app);
    for row in app.auto_add_rows.iter_mut() {
        if row.status == AutoAddStatus::Checking {
            row.status = AutoAddStatus::Pending;
        }
    }
    app.auto_add_phase = if app.auto_add_rows.is_empty() {
        AutoAddPhase::Empty
    } else {
        AutoAddPhase::Ready
    };
    app.show_message("Cancelled");
}

/// AutoAdd: インライン編集を開始（0=Track, 1=Artist）
fn start_auto_add_edit(app: &mut App, field: usize) {
    let Some(row) = app.auto_add_rows.get(app.list_index) else {
        return;
    };
    app.edit_buffer = if field == 0 {
        row.track.clone()
    } else {
        row.artist.clone()
    };
    app.edit_cursor = app.edit_buffer.chars().count();
    app.auto_add_editing = Some(field);
}

/// AutoAdd: 編集内容を行に書き戻し、その行だけ再チェックする
fn save_auto_add_edit(app: &mut App, recheck: bool) {
    let Some(field) = app.auto_add_editing else {
        return;
    };
    let Some(row) = app.auto_add_rows.get_mut(app.list_index) else {
        return;
    };

    let new_value = app.edit_buffer.trim().to_string();
    if new_value.is_empty() {
        return;
    }

    let changed = if field == 0 {
        let c = row.track != new_value;
        // 直す前の値を残す（✓になった後も表示し続ける）
        if c && row.failed_track.is_none() {
            row.failed_track = Some(row.track.clone());
        }
        row.track = new_value;
        c
    } else {
        let c = row.artist != new_value;
        if c && row.failed_artist.is_none() {
            row.failed_artist = Some(row.artist.clone());
        }
        row.artist = new_value;
        c
    };

    if !changed || !recheck {
        return;
    }

    // seqを進めて、先に投げた結果が後から届いても無視されるようにする
    row.seq += 1;
    row.status = AutoAddStatus::Checking;
    row.info = None;
    row.genius_url = None;
    row.resolved_artist = None;

    let target = (row.id, row.seq, row.artist.clone(), row.track.clone());
    app.start_auto_add_check(vec![target]);
}

/// AutoAdd: インライン編集中のキー処理（ViewLogのアルバム編集と同じ流儀）
fn handle_auto_add_edit(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Esc => {
            app.auto_add_editing = None;
            app.edit_buffer.clear();
            app.edit_cursor = 0;
        }
        KeyCode::Enter => {
            save_auto_add_edit(app, true);
            app.auto_add_editing = None;
            app.edit_buffer.clear();
            app.edit_cursor = 0;
        }
        // Track ⇄ Artist の切り替え。hは全画面で「戻る」なので列カーソルには使わない
        KeyCode::Tab => {
            let next = app.auto_add_editing.map(|f| 1 - f).unwrap_or(0);
            save_auto_add_edit(app, false);
            start_auto_add_edit(app, next);
        }
        KeyCode::Backspace => {
            if app.edit_cursor > 0 {
                app.edit_cursor -= 1;
                remove_char_at(&mut app.edit_buffer, app.edit_cursor);
            }
        }
        KeyCode::Delete => {
            if app.edit_cursor < app.edit_buffer.chars().count() {
                remove_char_at(&mut app.edit_buffer, app.edit_cursor);
            }
        }
        KeyCode::Left => {
            app.edit_cursor = app.edit_cursor.saturating_sub(1);
        }
        KeyCode::Right => {
            if app.edit_cursor < app.edit_buffer.chars().count() {
                app.edit_cursor += 1;
            }
        }
        KeyCode::Home => app.edit_cursor = 0,
        KeyCode::End => app.edit_cursor = app.edit_buffer.chars().count(),
        KeyCode::Char(c) => {
            let byte_idx = char_to_byte_index(&app.edit_buffer, app.edit_cursor);
            app.edit_buffer.insert(byte_idx, c);
            app.edit_cursor += 1;
        }
        _ => {}
    }
}

/// AutoAdd: カーソル行を候補から外す（credit_dataには触らない）
fn handle_auto_add_delete(app: &mut App) {
    if app.auto_add_rows.is_empty() {
        return;
    }
    let row = app.auto_add_rows.remove(app.list_index);
    if app.list_index >= app.auto_add_rows.len() && app.list_index > 0 {
        app.list_index -= 1;
    }
    app.show_message(&format!("Removed '{}'", row.track));
}

/// AutoAdd: お気に入りを取り直し、最新曲で切らずに全件を一覧に出す（d で外した曲も戻る）。
/// 残っていた行の手直しは build_auto_add_rows で引き継ぎ、Genius は全行判定し直す
fn handle_auto_add_reload(app: &mut App) {
    if app.auto_add_phase == AutoAddPhase::Fetching {
        return;
    }
    app.auto_add_all = true;
    // 判定中のワーカーを止める。受信口は start_auto_add_fetch で差し替わる。
    // BPM のワーカーは止めない（届いた結果は行ごと引き継がれ、残りは作り直した後に投げ直す）
    app.auto_add_cancel
        .store(true, std::sync::atomic::Ordering::Relaxed);
    for row in app.auto_add_rows.iter_mut() {
        if row.status == AutoAddStatus::Checking {
            row.status = AutoAddStatus::Pending;
        }
    }
    app.auto_add_done = 0;
    app.auto_add_total = 0;
    app.show_message("Reloading liked songs...");
    app.start_auto_add_fetch();
}

/// Genius の判定を捨てて判定待ちに戻す。取れているBPMは選択ごと残し、取れなかった行だけ取り直す
fn reset_auto_add_check(row: &mut AutoAddRow) {
    row.seq += 1;
    row.status = AutoAddStatus::Pending;
    row.info = None;
    row.genius_url = None;
    row.resolved_artist = None;
    if matches!(row.bpm_status, AutoAddBpmStatus::NotFound | AutoAddBpmStatus::Error) {
        row.bpm_status = AutoAddBpmStatus::Pending;
    }
}

/// AutoAdd: 次のBPM候補へ（InputTrackDataの a と同じ）
fn handle_auto_add_next_bpm_match(app: &mut App) {
    let Some(row) = app.auto_add_rows.get_mut(app.list_index) else {
        return;
    };
    if row.bpm_matches.len() < 2 {
        return;
    }
    row.bpm_match_index = (row.bpm_match_index + 1) % row.bpm_matches.len();
    row.bpm_choice = row.default_bpm_choice();
}

/// AutoAdd: TrackData枠にフォーカス中のキー処理。
/// Inputのフォームと同じく j/k でフィールド移動、h/l で選択肢を切り替える。
/// 処理したら true。false のキー（Enter・c・R・q など）は通常の処理に回す
fn handle_auto_add_detail_key(app: &mut App, key: KeyEvent) -> bool {
    let n_fields = AUTO_ADD_DETAIL_FIELDS.len();
    match key.code {
        KeyCode::Esc => app.auto_add_detail_focus = false,
        KeyCode::Char('j') | KeyCode::Down => {
            if app.auto_add_detail_index + 1 < n_fields {
                app.auto_add_detail_index += 1;
            }
        }
        KeyCode::Char('k') | KeyCode::Up => {
            app.auto_add_detail_index = app.auto_add_detail_index.saturating_sub(1);
        }
        KeyCode::Char('h') | KeyCode::Left => move_auto_add_detail_choice(app, false),
        KeyCode::Char('l') | KeyCode::Right => move_auto_add_detail_choice(app, true),
        // 一覧の操作（行の削除・編集など）は枠の中では効かせない
        KeyCode::Char('d') | KeyCode::Char('e') | KeyCode::Char('o') | KeyCode::Char('r') => {}
        _ => return false,
    }
    true
}

/// AutoAdd: TrackData枠の選択中フィールドの選択肢を左右に動かす（端で止める）
fn move_auto_add_detail_choice(app: &mut App, forward: bool) {
    let field = AUTO_ADD_DETAIL_FIELDS[app.auto_add_detail_index];
    let Some(row) = app.auto_add_rows.get_mut(app.list_index) else {
        return;
    };
    if row.status == AutoAddStatus::Duplicate {
        return;
    }
    let step = |cur: usize, len: usize| -> usize {
        if forward {
            (cur + 1).min(len.saturating_sub(1))
        } else {
            cur.saturating_sub(1)
        }
    };
    match field {
        "Candidate" => {
            let next = step(row.bpm_match_index, row.bpm_matches.len());
            if next != row.bpm_match_index {
                row.bpm_match_index = next;
                row.bpm_choice = row.default_bpm_choice();
            }
        }
        "BPM" => row.bpm_choice = step(row.bpm_choice, row.bpm_options().len()),
        "Release" => row.release = step(row.release, RELEASE_OPTIONS.len()),
        _ => {}
    }
}

/// AutoAdd: カーソル行のBPMを、行の今の名前（Genius名・編集後の名前）で取り直す。
/// Spotify名で見つからない曲向け
fn handle_auto_add_refetch_bpm(app: &mut App) {
    let Some(row) = app.auto_add_rows.get_mut(app.list_index) else {
        return;
    };
    if row.status == AutoAddStatus::Duplicate {
        return;
    }
    row.bpm_query_artist = row.resolved_artist.clone().unwrap_or_else(|| row.artist.clone());
    row.bpm_query_track = row.track.clone();
    row.bpm_status = AutoAddBpmStatus::Pending;
    row.bpm_matches.clear();
    row.bpm_match_index = 0;
    row.bpm_exact = false;
    row.bpm_choice = 0;
    let msg = format!("Refetching BPM: {} - {}", row.bpm_query_artist, row.bpm_query_track);
    start_pending_bpm(app);
    app.show_message(&msg);
}

/// AutoAdd: カーソル行のGeniusページをブラウザで開く
fn handle_auto_add_open(app: &mut App) {
    let Some(row) = app.auto_add_rows.get(app.list_index) else {
        return;
    };
    // チェックで当たったURLがあればそれを、まだなら第1候補を開く
    let url = row
        .genius_url
        .clone()
        .unwrap_or_else(|| make_url(&row.artist, &row.track));
    match open::that(&url) {
        Ok(_) => app.show_message(&format!("Opened {}", url)),
        Err(e) => app.show_error(&format!("Failed to open browser: {}", e)),
    }
}

/// AutoAdd: 全行をcredit_dataへ一括追加する。
/// DB操作はすべてメインスレッドで行う（Arc<Database>はスレッドに渡せない）
fn handle_auto_add_commit(app: &mut App) {
    if app.auto_add_rows.is_empty() {
        app.show_message("No songs to add");
        return;
    }
    if auto_add_running(app) {
        app.show_error("Still checking - please wait");
        return;
    }

    // 未登録アーティストがあれば、そのままInputArtistDataで登録してもらう。
    // AutoAddの状態は残したまま遷移し、保存すると戻ってくる
    if let Some(idx) = app
        .auto_add_rows
        .iter()
        .position(|r| r.status == AutoAddStatus::NoArtist)
    {
        app.list_index = idx;
        let row = &app.auto_add_rows[idx];
        // DBに入るのはGenius名なので、それで登録する
        let artist = row
            .info
            .as_ref()
            .map(|i| crate::scraper::normalize_artist_name(&i.artist))
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| row.artist.clone());
        let track = row.track.clone();
        let remaining = app
            .auto_add_rows
            .iter()
            .filter(|r| r.status == AutoAddStatus::NoArtist)
            .count();

        app.go_to(Screen::InputArtistData);
        app.form_fields[0].value = artist.clone();
        app.form_fields[0].cursor = artist.chars().count();
        app.form_index = 1; // Labelにカーソル
        app.mode = Mode::Insert;
        app.suggestions.clear();
        app.show_message(&format!(
            "New artist '{}' ({}) - please register. [{} unregistered]",
            artist, track, remaining
        ));
        return;
    }

    let bpm_waiting = app
        .auto_add_rows
        .iter()
        .filter(|r| r.status != AutoAddStatus::Duplicate)
        .filter(|r| matches!(r.bpm_status, AutoAddBpmStatus::Pending | AutoAddBpmStatus::Fetching))
        .count();
    if bpm_waiting > 0 {
        app.show_error(&format!(
            "BPM not fetched yet ({} left) - wait, or r to retry",
            bpm_waiting
        ));
        return;
    }

    // ✓ と dup 以外が残っていたら追加しない
    let not_ready = app
        .auto_add_rows
        .iter()
        .filter(|r| !matches!(r.status, AutoAddStatus::Ok | AutoAddStatus::Duplicate))
        .count();
    if not_ready > 0 {
        app.show_error(&format!(
            "All rows must be OK before adding ({} not ready)",
            not_ready
        ));
        return;
    }

    // design.md: お気に入りの古い順に追加する。
    // お気に入りは新しい順で並んでいるので逆順に回す。
    let mut credits: Vec<CreditData> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut tracks: Vec<TrackData> = Vec::new();
    let mut no_bpm = 0usize;
    let mut songs = 0usize;

    for row in app.auto_add_rows.iter().rev() {
        if row.status == AutoAddStatus::Duplicate {
            continue;
        }
        let (Some(artist), Some(info)) = (row.resolved_artist.as_ref(), row.info.as_ref()) else {
            continue;
        };

        songs += 1;
        for credit in &info.credits {
            credits.push(CreditData {
                id: None,
                artist: artist.clone(),
                label: None,
                // Geniusが拾えなかった分はSpotify側の情報で補う
                date: info.date.clone().or_else(|| row.spotify_date.clone()),
                album: info.album.clone().or_else(|| row.spotify_album.clone()),
                track: info.track.clone(),
                role: Some(credit.role.clone()),
                name: Some(credit.name.clone()),
                count: None,
                created_at: None,
                is_aoty: false,
                is_soty: false,
            });
            if !names.contains(&credit.name) {
                names.push(credit.name.clone());
            }
        }

        // BPMが空の曲はTrackDataを作らない。作るとInputTrackDataの候補から消えて後で埋めにくい
        let Some(bpm) = row.bpm_value() else {
            no_bpm += 1;
            continue;
        };
        tracks.push(TrackData {
            id: None,
            // credit_dataと同じ名前で入れる（InputTrackData等はこの組で突き合わせる）
            track: info.track.clone(),
            artist: artist.clone(),
            label: None,
            date: None,
            album: None,
            duration: row.duration_sec.or_else(|| {
                row.bpm_match()
                    .and_then(|m| m.duration.as_deref())
                    .and_then(parse_duration)
            }),
            bpm: Some(bpm),
            spotify: row.spotify_url.clone(),
            is_title: RELEASE_OPTIONS[row.release] == "Title",
            is_prerelease: RELEASE_OPTIONS[row.release] == "Pre",
            is_aoty: false,
            is_soty: false,
            genres: None,
        });
    }

    if credits.is_empty() {
        app.show_message("No songs to add");
        return;
    }

    let total = credits.len();
    if let Err(e) = app.db.insert_credits_batch(&credits) {
        app.show_error(&format!("Failed to add: {}", e));
        return;
    }

    // update_writer_countは毎回全件COUNTするので、クレジット毎ではなく
    // distinctな名前について1回ずつだけ呼ぶ
    for name in &names {
        let _ = app.db.update_writer_count(name);
    }

    let aka_note = record_genius_ids(
        app,
        app.auto_add_rows
            .iter()
            .filter(|r| r.status != AutoAddStatus::Duplicate && r.resolved_artist.is_some())
            .filter_map(|r| r.info.as_ref())
            .flat_map(|info| &info.credits),
    );

    // 既にTrackDataがある曲は上書きしない（upsertだとgenresやAOTY/SOTYが消える）
    let mut track_added = 0usize;
    let mut track_failed = 0usize;
    for t in &tracks {
        if app.db.get_song_add(&t.artist, &t.track).ok().flatten().is_some() {
            continue;
        }
        match app.db.upsert_song_add(t) {
            Ok(_) => track_added += 1,
            Err(_) => track_failed += 1,
        }
    }

    app.auto_add_rows.clear();
    app.auto_add_detail_focus = false;
    app.auto_add_phase = AutoAddPhase::Empty;
    let mut msg = format!(
        "Added {} songs ({} credits, {} TrackData)",
        songs, total, track_added
    );
    if no_bpm > 0 {
        msg.push_str(&format!(" - {} without BPM: fill in InputTrackData", no_bpm));
    }
    msg.push_str(&aka_note);
    if track_failed > 0 {
        app.show_error(&format!("{} - {} TrackData failed to save", msg, track_failed));
    } else {
        app.show_message(&msg);
    }
}
