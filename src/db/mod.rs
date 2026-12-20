use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use std::collections::HashMap;
use std::path::Path;

use crate::models::{ArtistData, GenreNote, GenreSummary, TrackData, TrackNote, CreditData, WriterData, parse_genres, genres_to_string};
use crate::ranking::WriterCredit;

pub struct Database {
    conn: Connection,
}

/// 変えると sync_rev が進むテーブル（TUI に写すデータ全部）
const SYNCED_TABLES: [&str; 9] = [
    "credit_data",
    "track_data",
    "artist_data",
    "writer_data",
    "writer_aka",
    "aka_dismissed",
    "writer_genius",
    "track_note",
    "genre_note",
];

impl Database {
    /// データベースを開く（なければ作成）
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        let conn = Connection::open(path).context("Failed to open database")?;
        let db = Self { conn };
        db.migrate_rename_tables()?;
        db.init_schema()?;
        Ok(db)
    }

    /// データベースを読み取り専用で開く（ブラウザ版用）
    ///
    /// マイグレーションを一切走らせないので、TUI版が同じファイルを
    /// 開いたまま起動しても書き込みが競合しない。
    pub fn open_readonly<P: AsRef<Path>>(path: P) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
        )
        .context("Failed to open database (read-only)")?;
        // TUI側の書き込みトランザクション中でも即エラーにせず待つ
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(Self { conn })
    }

    /// スキーマを初期化
    fn init_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            -- 曲データ
            CREATE TABLE IF NOT EXISTS credit_data (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                artist TEXT NOT NULL,
                label TEXT,
                date TEXT,
                album TEXT,
                track TEXT NOT NULL,
                role TEXT,
                name TEXT,
                count INTEGER,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );

            -- 曲追加データ
            CREATE TABLE IF NOT EXISTS track_data (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                track TEXT NOT NULL,
                artist TEXT NOT NULL,
                duration INTEGER,
                bpm TEXT,
                spotify TEXT,
                is_title BOOLEAN DEFAULT TRUE,
                is_prerelease BOOLEAN DEFAULT FALSE,
                is_aoty BOOLEAN DEFAULT FALSE,
                is_soty BOOLEAN DEFAULT FALSE,
                UNIQUE(track, artist)
            );

            -- アーティストデータ
            CREATE TABLE IF NOT EXISTS artist_data (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                artist TEXT UNIQUE NOT NULL,
                label TEXT,
                memo TEXT,
                sort_order INTEGER
            );

            -- ライターデータ
            CREATE TABLE IF NOT EXISTS writer_data (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT UNIQUE NOT NULL,
                real_name TEXT,
                birth_date TEXT,
                birth_place TEXT,
                occupation TEXT,
                agency TEXT,
                debut TEXT,
                memo TEXT
            );

            -- ライターエイリアス（同一人物の別名管理）
            CREATE TABLE IF NOT EXISTS writer_aka (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                primary_name TEXT NOT NULL,
                alias_name TEXT NOT NULL,
                UNIQUE(primary_name, alias_name)
            );

            -- Akaペア非表示リスト
            CREATE TABLE IF NOT EXISTS aka_dismissed (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name_a TEXT NOT NULL,
                name_b TEXT NOT NULL,
                UNIQUE(name_a, name_b)
            );

            -- クレジット名 → Genius artist ID（同じIDの名前をWriterAkaに自動で紐付ける）
            CREATE TABLE IF NOT EXISTS writer_genius (
                name TEXT PRIMARY KEY,
                genius_id INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_writer_genius_id ON writer_genius(genius_id);

            -- 曲の説明と詳しいクレジット（ブラウザ版で貼る）。曲を開いたときだけ読む
            CREATE TABLE IF NOT EXISTS track_note (
                artist TEXT NOT NULL,
                track TEXT NOT NULL,
                description TEXT,
                -- description の日本語訳（kpop-web が訳して入れる）
                description_ja TEXT,
                credits_text TEXT,
                updated_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                PRIMARY KEY (artist, track)
            );

            -- ジャンルの説明（ブラウザ版のジャンルのページで書く Markdown）と時期・地域・種類（View > Genre で書く）。
            -- genre は track_data.genres に書いたままの名前。どれも無くなったら行ごと消す
            CREATE TABLE IF NOT EXISTS genre_note (
                genre TEXT PRIMARY KEY,
                description TEXT,
                era TEXT,
                region TEXT,
                kind TEXT,
                updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );

            -- インデックス
            CREATE INDEX IF NOT EXISTS idx_song_artist ON credit_data(artist);
            CREATE INDEX IF NOT EXISTS idx_song_track ON credit_data(track);
            CREATE INDEX IF NOT EXISTS idx_song_name ON credit_data(name);
            CREATE INDEX IF NOT EXISTS idx_song_role ON credit_data(role);
            CREATE INDEX IF NOT EXISTS idx_song_date ON credit_data(date);
            "#,
        )?;

        // マイグレーション: is_track → is_title
        self.migrate_is_track_to_is_title()?;

        // マイグレーション: writer_data から instagram, x, spotify を削除
        self.migrate_drop_writer_socials()?;

        // マイグレーション: is_best16 → is_soty
        self.migrate_best16_to_soty()?;

        // マイグレーション: is_aoty カラム追加
        self.migrate_add_aoty()?;

        // マイグレーション: genres カラム追加
        self.migrate_add_genres()?;

        // マイグレーション: track_note に description_ja カラム追加
        if !self.has_column("track_note", "description_ja")? {
            self.conn.execute("ALTER TABLE track_note ADD COLUMN description_ja TEXT", [])?;
        }

        // マイグレーション: genre_note に時期・地域・種類を足し、説明を NULL 可にする
        // （説明は無くて時期だけ、という行を置くため。NOT NULL は ALTER で外せないので作り直す。
        // トリガーも消えるが、下の init_sync_rev が作り直す）
        if !self.has_column("genre_note", "era")? {
            self.conn.execute_batch(
                "BEGIN;
                 CREATE TABLE genre_note_new (
                     genre TEXT PRIMARY KEY,
                     description TEXT,
                     era TEXT,
                     region TEXT,
                     kind TEXT,
                     updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
                 );
                 INSERT INTO genre_note_new (genre, description, updated_at)
                     SELECT genre, description, updated_at FROM genre_note;
                 DROP TABLE genre_note;
                 ALTER TABLE genre_note_new RENAME TO genre_note;
                 COMMIT;",
            )?;
        }

        // マイグレーション: ブラウザ版で貼ったクレジットを読み取って置き換える機能をやめたので、
        // 名前の当て先を覚えていた表を消す（トリガーも一緒に消える）
        self.conn.execute("DROP TABLE IF EXISTS credit_name_map", [])?;

        // マイグレーション: アーティスト名正規化（括弧内韓国語除去）
        self.migrate_normalize_artist_names()?;

        self.init_sync_rev()?;

        Ok(())
    }

    /// 変更の通し番号（sync_rev）と、それを進めるトリガーを作る。
    /// TUI はサーバーの番号が前に取った写しと違えば写しを取り直す。
    /// サーバー上で CLI（--backfill-genius-ids など）が直接書いても進むよう、アプリではなくトリガーで数える
    fn init_sync_rev(&self) -> Result<()> {
        let mut sql = String::from(
            "CREATE TABLE IF NOT EXISTS sync_rev (
                 id INTEGER PRIMARY KEY CHECK (id = 1),
                 rev INTEGER NOT NULL
             );
             INSERT OR IGNORE INTO sync_rev (id, rev) VALUES (1, 0);",
        );
        for table in SYNCED_TABLES {
            for event in ["INSERT", "UPDATE", "DELETE"] {
                sql.push_str(&format!(
                    "CREATE TRIGGER IF NOT EXISTS {table}_rev_{e} AFTER {event} ON {table}
                     BEGIN UPDATE sync_rev SET rev = rev + 1; END;",
                    e = event.to_lowercase(),
                ));
            }
        }
        self.conn.execute_batch(&sql)?;
        Ok(())
    }

    /// 変更の通し番号。書き込むたびに進む
    pub fn rev(&self) -> Result<i64> {
        Ok(self.conn.query_row("SELECT rev FROM sync_rev WHERE id = 1", [], |row| row.get(0))?)
    }

    /// DB 全体の写しを path に書き出す（TUI に渡す）。path は存在しないこと
    pub fn snapshot_to(&self, path: &Path) -> Result<()> {
        let path = path.to_str().context("Snapshot path is not UTF-8")?;
        self.conn.execute("VACUUM INTO ?1", [path])?;
        Ok(())
    }

    /// テーブル名をモデル名に対応させる（song_data→credit_data, song_add_data→track_data）
    fn migrate_rename_tables(&self) -> Result<()> {
        // song_data が存在すれば credit_data にリネーム
        let has_song_data: bool = self.conn.query_row(
            "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type='table' AND name='song_data'",
            [],
            |row| row.get(0),
        )?;
        if has_song_data {
            self.conn.execute_batch("ALTER TABLE song_data RENAME TO credit_data;")?;
        }

        // song_add_data が存在すれば track_data にリネーム
        let has_song_add_data: bool = self.conn.query_row(
            "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type='table' AND name='song_add_data'",
            [],
            |row| row.get(0),
        )?;
        if has_song_add_data {
            self.conn.execute_batch("ALTER TABLE song_add_data RENAME TO track_data;")?;
        }

        Ok(())
    }

    /// is_track カラムを is_title にリネーム（既存DB対応）
    fn migrate_is_track_to_is_title(&self) -> Result<()> {
        // カラムが存在するか確認
        let has_is_track: bool = self.conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('track_data') WHERE name = 'is_track'",
            [],
            |row| row.get(0),
        ).unwrap_or(0) > 0;

        if has_is_track {
            // is_track を is_title にリネーム
            self.conn.execute(
                "ALTER TABLE track_data RENAME COLUMN is_track TO is_title",
                [],
            )?;
        }
        Ok(())
    }

    /// writer_data から instagram, x, spotify カラムを削除（既存DB対応）
    fn migrate_drop_writer_socials(&self) -> Result<()> {
        let has_instagram: bool = self.conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('writer_data') WHERE name = 'instagram'",
            [],
            |row| row.get(0),
        ).unwrap_or(0) > 0;

        if has_instagram {
            self.conn.execute("ALTER TABLE writer_data DROP COLUMN instagram", [])?;
            self.conn.execute("ALTER TABLE writer_data DROP COLUMN x", [])?;
            self.conn.execute("ALTER TABLE writer_data DROP COLUMN spotify", [])?;
        }
        Ok(())
    }

    /// is_soty カラムを is_soty にリネーム（既存DB対応）
    fn migrate_best16_to_soty(&self) -> Result<()> {
        let has_best16: bool = self.conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('track_data') WHERE name = 'is_best16'",
            [],
            |row| row.get(0),
        ).unwrap_or(0) > 0;

        if has_best16 {
            self.conn.execute(
                "ALTER TABLE track_data RENAME COLUMN is_best16 TO is_soty",
                [],
            )?;
        }
        Ok(())
    }

    /// is_aoty カラムを追加（既存DB対応）
    fn migrate_add_aoty(&self) -> Result<()> {
        let has_aoty: bool = self.conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('track_data') WHERE name = 'is_aoty'",
            [],
            |row| row.get(0),
        ).unwrap_or(0) > 0;

        if !has_aoty {
            self.conn.execute(
                "ALTER TABLE track_data ADD COLUMN is_aoty BOOLEAN DEFAULT FALSE",
                [],
            )?;
        }
        Ok(())
    }

    /// genres カラムを追加（既存DB対応）
    fn migrate_add_genres(&self) -> Result<()> {
        let has_genres: bool = self.conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('track_data') WHERE name = 'genres'",
            [],
            |row| row.get(0),
        ).unwrap_or(0) > 0;

        if !has_genres {
            self.conn.execute(
                "ALTER TABLE track_data ADD COLUMN genres TEXT",
                [],
            )?;
        }
        Ok(())
    }

    /// アーティスト名を正規化（括弧内韓国語除去・残存韓国語除去）
    /// scraper::normalize_artist_name と同じロジックをインライン実装し、モジュール間依存を避ける
    fn normalize_artist_inline(name: &str) -> String {
        let re = regex::Regex::new(
            r"\s*[\(\[（【][^\)\]）】]*[\u{AC00}-\u{D7A3}][^\)\]）】]*[\)\]）】]"
        ).unwrap();
        let name = Self::strip_feat_and_stray_parens_inline(name);
        let result = re.replace_all(&name, "");
        let result: String = result
            .chars()
            .filter(|c| !('\u{AC00}'..='\u{D7A3}').contains(c))
            .collect();
        result.trim().to_string()
    }

    /// ゼロ幅文字、"(Ft. ...)" グループ（入れ子の括弧を含む）、対応する開き括弧のない ")" を除去
    /// 例: "MASHIRO (Ft. BOBBY (바비))" → "MASHIRO", "MASHIRO)" → "MASHIRO"
    fn strip_feat_and_stray_parens_inline(name: &str) -> String {
        // ゼロ幅文字（"\u{200B}pH-1" など）は見た目が同じで別名扱いになるため除去
        let chars: Vec<char> = name
            .chars()
            .filter(|c| !matches!(c, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}'))
            .collect();
        let mut out = String::new();
        let mut depth = 0usize;
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c == '(' {
                let rest: String = chars[i + 1..].iter().collect::<String>().to_lowercase();
                if rest.starts_with("ft.") || rest.starts_with("feat.") {
                    // 対応する ")" まで読み飛ばす
                    let mut d = 0usize;
                    while i < chars.len() {
                        match chars[i] {
                            '(' => d += 1,
                            ')' => {
                                d -= 1;
                                if d == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        i += 1;
                    }
                    i += 1;
                    continue;
                }
                depth += 1;
            } else if c == ')' {
                if depth == 0 {
                    i += 1;
                    continue;
                }
                depth -= 1;
            }
            out.push(c);
            i += 1;
        }
        out.trim().to_string()
    }

    /// 既存データのアーティスト名を一括正規化（起動時マイグレーション）
    fn migrate_normalize_artist_names(&self) -> Result<()> {
        // 全テーブルの distinct artist 名を収集
        let all_artists: Vec<String> = {
            let mut stmt = self.conn.prepare(
                "SELECT DISTINCT artist FROM credit_data
                 UNION
                 SELECT DISTINCT artist FROM track_data
                 UNION
                 SELECT DISTINCT artist FROM artist_data",
            )?;
            let result: Vec<String> = stmt
                .query_map([], |row| row.get(0))?
                .filter_map(|r| r.ok())
                .collect();
            result
        };

        for old_name in all_artists {
            let new_name = Self::normalize_artist_inline(&old_name);
            if new_name == old_name {
                continue;
            }

            // credit_data: UNIQUE制約なし → 単純UPDATE
            self.conn.execute(
                "UPDATE credit_data SET artist = ?1 WHERE artist = ?2",
                params![new_name, old_name],
            )?;

            // track_data: UNIQUE(track, artist) → OR IGNORE で衝突行をスキップ、残りを削除
            self.conn.execute(
                "UPDATE OR IGNORE track_data SET artist = ?1 WHERE artist = ?2",
                params![new_name, old_name],
            )?;
            self.conn.execute(
                "DELETE FROM track_data WHERE artist = ?1",
                params![old_name],
            )?;

            // artist_data: UNIQUE(artist) → new_name が既存なら old を削除、なければ UPDATE
            let new_exists: bool = self.conn.query_row(
                "SELECT COUNT(*) > 0 FROM artist_data WHERE artist = ?1",
                params![new_name],
                |row| row.get(0),
            ).unwrap_or(false);

            if new_exists {
                self.conn.execute(
                    "DELETE FROM artist_data WHERE artist = ?1",
                    params![old_name],
                )?;
            } else {
                self.conn.execute(
                    "UPDATE artist_data SET artist = ?1 WHERE artist = ?2",
                    params![new_name, old_name],
                )?;
            }
        }

        Ok(())
    }

    // ========== CreditData ==========

    /// CSVからcredit_dataを一括インポート
    pub fn import_credits_from_csv(&self, path: &str) -> Result<usize> {
        let mut reader = csv::Reader::from_path(path)?;
        let mut count = 0;

        let tx = self.conn.unchecked_transaction()?;
        for result in reader.records() {
            let record = result?;
            // CSV列: Artist,Num,Lable,Date,Album,Track,Best16,Role,Name,Count,LOSE YOUR SHXT
            let artist = record.get(0).unwrap_or("").trim();
            let label = record.get(2).unwrap_or("").trim();
            let date = record.get(3).unwrap_or("").trim();
            let album = record.get(4).unwrap_or("").trim();
            let track = record.get(5).unwrap_or("").trim();
            let role = record.get(7).unwrap_or("").trim();
            let name = record.get(8).unwrap_or("").trim();
            let count_val: Option<i64> = record.get(9).and_then(|s| s.trim().parse().ok());

            if artist.is_empty() || track.is_empty() { continue; }

            self.conn.execute(
                r#"INSERT INTO credit_data (artist, label, date, album, track, role, name, count)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"#,
                params![
                    artist,
                    if label.is_empty() { None } else { Some(label) },
                    if date.is_empty() { None } else { Some(date) },
                    if album.is_empty() { None } else { Some(album) },
                    track,
                    if role.is_empty() { None } else { Some(role) },
                    if name.is_empty() { None } else { Some(name) },
                    count_val
                ],
            )?;
            count += 1;
        }
        tx.commit()?;
        Ok(count)
    }

    /// CSVからtrack_dataを一括インポート
    pub fn import_tracks_from_csv(&self, path: &str) -> Result<usize> {
        let mut reader = csv::Reader::from_path(path)?;
        let mut count = 0;

        let tx = self.conn.unchecked_transaction()?;
        for result in reader.records() {
            let record = result?;
            // CSV列: Artist,Num,Lable,Date,Album,Track,Duration,BPM,Spotify,Title,Pre-release
            let artist = record.get(0).unwrap_or("").trim();
            let track = record.get(5).unwrap_or("").trim();
            let duration_str = record.get(6).unwrap_or("").trim();
            let bpm_str = record.get(7).unwrap_or("").trim();
            let spotify = record.get(8).unwrap_or("").trim();
            let title = record.get(9).unwrap_or("").trim();
            let prerelease = record.get(10).unwrap_or("").trim();

            if artist.is_empty() || track.is_empty() { continue; }

            // Duration: "2:48" → 168秒
            let duration: Option<i64> = if duration_str.contains(':') {
                let parts: Vec<&str> = duration_str.split(':').collect();
                if parts.len() == 2 {
                    let m: i64 = parts[0].parse().unwrap_or(0);
                    let s: i64 = parts[1].parse().unwrap_or(0);
                    Some(m * 60 + s)
                } else { None }
            } else {
                duration_str.parse().ok()
            };

            // BPM: 値が2つ（括弧あり）→ "MIXX"、1つ→ そのまま
            let bpm: Option<String> = if bpm_str.is_empty() {
                None
            } else if bpm_str.contains('(') {
                Some("MIXX".to_string())
            } else {
                Some(bpm_str.to_string())
            };

            let is_title = title.eq_ignore_ascii_case("TRUE");
            let is_prerelease = prerelease.eq_ignore_ascii_case("TRUE");

            self.conn.execute(
                r#"INSERT OR REPLACE INTO track_data (track, artist, duration, bpm, spotify, is_title, is_prerelease, is_aoty, is_soty)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, FALSE, FALSE)"#,
                params![
                    track,
                    artist,
                    duration,
                    bpm,
                    if spotify.is_empty() { None } else { Some(spotify) },
                    is_title,
                    is_prerelease
                ],
            )?;
            count += 1;
        }
        tx.commit()?;
        Ok(count)
    }

    /// CSVからartist_dataを一括インポート
    pub fn import_artists_from_csv(&self, path: &str) -> Result<usize> {
        let mut reader = csv::Reader::from_path(path)?;
        let mut count = 0;

        let tx = self.conn.unchecked_transaction()?;
        for result in reader.records() {
            let record = result?;
            // CSV列: Artist,Label,Memo,...
            let artist = record.get(0).unwrap_or("").trim();
            let label = record.get(1).unwrap_or("").trim();
            let memo = record.get(2).unwrap_or("").trim();

            if artist.is_empty() { continue; }

            self.conn.execute(
                r#"INSERT OR IGNORE INTO artist_data (artist, label, memo, sort_order)
                   VALUES (?1, ?2, ?3, ?4)"#,
                params![
                    artist,
                    if label.is_empty() { None } else { Some(label) },
                    if memo.is_empty() { None } else { Some(memo) },
                    count as i64
                ],
            )?;
            count += 1;
        }
        tx.commit()?;
        Ok(count)
    }

    /// CSVからwriter_dataを一括インポート
    pub fn import_writers_from_csv(&self, path: &str) -> Result<usize> {
        let mut reader = csv::Reader::from_path(path)?;
        let mut count = 0;

        let tx = self.conn.unchecked_transaction()?;
        for result in reader.records() {
            let record = result?;
            // CSV列: Name,본명,출생일,출생지,직업,소속사,데뷔,MBTI,메모,...
            let name = record.get(0).unwrap_or("").trim();
            let real_name = record.get(1).unwrap_or("").trim();
            let birth_date = record.get(2).unwrap_or("").trim();
            let birth_place = record.get(3).unwrap_or("").trim();
            let occupation = record.get(4).unwrap_or("").trim();
            let agency = record.get(5).unwrap_or("").trim();
            let debut = record.get(6).unwrap_or("").trim();
            // 7: MBTI (skip)
            let memo = record.get(8).unwrap_or("").trim();

            if name.is_empty() { continue; }

            let o = |s: &str| -> Option<String> { if s.is_empty() { None } else { Some(s.to_string()) } };

            self.conn.execute(
                r#"INSERT OR IGNORE INTO writer_data (name, real_name, birth_date, birth_place, occupation, agency, debut, memo)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"#,
                params![
                    name,
                    o(real_name),
                    o(birth_date),
                    o(birth_place),
                    o(occupation),
                    o(agency),
                    o(debut),
                    o(memo)
                ],
            )?;
            count += 1;
        }
        tx.commit()?;
        Ok(count)
    }

    /// 曲データを挿入
    pub fn insert_song(&self, song: &CreditData) -> Result<i64> {
        self.conn.execute(
            r#"INSERT INTO credit_data (artist, date, album, track, role, name, count)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"#,
            params![
                song.artist,
                song.date,
                song.album,
                song.track,
                song.role,
                song.name,
                song.count
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// credit_dataを1件削除（id指定）
    pub fn delete_credit_by_id(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM credit_data WHERE id = ?1", [id])?;
        Ok(())
    }

    /// artist+trackで全クレジットを削除（undo用に削除前のデータを返す）
    pub fn delete_credits_by_artist_track(&self, artist: &str, track: &str) -> Result<Vec<CreditData>> {
        let deleted = self.search_song(artist, track)?;
        self.conn.execute(
            "DELETE FROM credit_data WHERE artist = ?1 AND track = ?2",
            params![artist, track],
        )?;
        Ok(deleted)
    }

    /// artist+trackの全レコードのalbumを更新
    pub fn update_album_by_artist_track(&self, artist: &str, track: &str, album: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE credit_data SET album = ?1 WHERE artist = ?2 AND track = ?3",
            params![album, artist, track],
        )?;
        Ok(())
    }

    /// 最後にcredit_dataへ入った曲の (artist, track)。
    /// get_songs_by_log()は全件SELECTするので、1行だけ欲しいときはこちらを使う
    pub fn get_newest_credit(&self) -> Result<Option<(String, String)>> {
        let result = self.conn.query_row(
            "SELECT artist, track FROM credit_data ORDER BY id DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        );
        match result {
            Ok(v) => Ok(Some(v)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// その曲のクレジットが既に入っているか。
    /// credit_dataにUNIQUE制約がなくinsert_songもON CONFLICTを持たないので、
    /// 一括追加の前にこれで弾かないと全クレジットが二重化する
    pub fn credit_exists(&self, artist: &str, track: &str) -> Result<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM credit_data WHERE artist = ?1 AND track = ?2)",
            params![artist, track],
            |row| row.get(0),
        )?;
        Ok(n != 0)
    }

    /// クレジットをまとめて挿入する。1件ずつINSERTするとfsyncが効いて遅いのでトランザクションで包む。
    /// Appが持つのは Arc<Database> で可変借用が取れないため、
    /// Connection::transaction() ではなく明示的な BEGIN/COMMIT を使う
    pub fn insert_credits_batch(&self, songs: &[CreditData]) -> Result<usize> {
        if songs.is_empty() {
            return Ok(0);
        }

        self.conn.execute_batch("BEGIN")?;

        let result = (|| -> Result<()> {
            let mut stmt = self.conn.prepare(
                r#"INSERT INTO credit_data (artist, date, album, track, role, name, count)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"#,
            )?;
            for song in songs {
                stmt.execute(params![
                    song.artist,
                    song.date,
                    song.album,
                    song.track,
                    song.role,
                    song.name,
                    song.count
                ])?;
            }
            Ok(())
        })();

        match result {
            Ok(()) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(songs.len())
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    /// 曲データを取得（入力順、新しい順）
    pub fn get_songs_by_log(&self) -> Result<Vec<CreditData>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.id, s.artist, a.label, s.date, s.album, s.track, s.role, s.name, s.count, s.created_at,
                    COALESCE(t.is_aoty, 0), COALESCE(t.is_soty, 0)
             FROM credit_data s
             LEFT JOIN artist_data a ON s.artist = a.artist
             LEFT JOIN track_data t ON s.artist = t.artist AND s.track = t.track
             ORDER BY s.id DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(CreditData {
                id: Some(row.get(0)?),
                artist: row.get(1)?,
                label: row.get(2)?,
                date: row.get(3)?,
                album: row.get(4)?,
                track: row.get(5)?,
                role: row.get(6)?,
                name: row.get(7)?,
                count: row.get(8)?,
                created_at: row.get(9)?,
                is_aoty: row.get(10)?,
                is_soty: row.get(11)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// 曲データを取得（Artist順、日付順）
    pub fn get_songs_sorted(&self) -> Result<Vec<CreditData>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.id, s.artist, a.label, s.date, s.album, s.track, s.role, s.name, s.count, s.created_at,
                    COALESCE(t.is_aoty, 0), COALESCE(t.is_soty, 0)
             FROM credit_data s
             LEFT JOIN artist_data a ON s.artist = a.artist
             LEFT JOIN track_data t ON s.artist = t.artist AND s.track = t.track
             ORDER BY COALESCE(a.sort_order, 999999), s.artist ASC, s.date ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(CreditData {
                id: Some(row.get(0)?),
                artist: row.get(1)?,
                label: row.get(2)?,
                date: row.get(3)?,
                album: row.get(4)?,
                track: row.get(5)?,
                role: row.get(6)?,
                name: row.get(7)?,
                count: row.get(8)?,
                created_at: row.get(9)?,
                is_aoty: row.get(10)?,
                is_soty: row.get(11)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Writer名で曲を検索（エイリアス対応）
    pub fn search_songs_by_writer(&self, writer: &str) -> Result<Vec<CreditData>> {
        let names = self.get_all_names_for_writer(writer)?;
        let placeholders = make_placeholders(names.len());
        let sql = format!(
            "SELECT s.id, s.artist, s.label, s.date, s.album, s.track, s.role, s.name, s.count, s.created_at,
                    COALESCE(t.is_aoty, 0), COALESCE(t.is_soty, 0)
             FROM credit_data s
             LEFT JOIN artist_data a ON s.artist = a.artist
             LEFT JOIN track_data t ON s.artist = t.artist AND s.track = t.track
             WHERE s.name IN ({})
             ORDER BY COALESCE(a.sort_order, 999999), s.artist ASC, s.date ASC,
                      s.track ASC,
                      CASE s.role
                          WHEN 'lyricist' THEN 1
                          WHEN 'composer' THEN 2
                          WHEN 'arranger' THEN 3
                          WHEN 'writer' THEN 4
                          ELSE 5
                      END",
            placeholders
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let params: Vec<&dyn rusqlite::types::ToSql> = names.iter().map(|s| s as &dyn rusqlite::types::ToSql).collect();
        let rows = stmt.query_map(rusqlite::params_from_iter(params), |row| {
            Ok(CreditData {
                id: Some(row.get(0)?),
                artist: row.get(1)?,
                label: row.get(2)?,
                date: row.get(3)?,
                album: row.get(4)?,
                track: row.get(5)?,
                role: row.get(6)?,
                name: row.get(7)?,
                count: row.get(8)?,
                created_at: row.get(9)?,
                is_aoty: row.get(10)?,
                is_soty: row.get(11)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Artist + Trackで曲を検索
    pub fn search_song(&self, artist: &str, track: &str) -> Result<Vec<CreditData>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.id, s.artist, s.label, s.date, s.album, s.track, s.role, s.name,
                    (SELECT COUNT(DISTINCT c2.track || c2.artist) FROM credit_data c2
                     WHERE c2.name = s.name AND c2.role = s.role) as count,
                    s.created_at,
                    COALESCE(t.is_aoty, 0), COALESCE(t.is_soty, 0)
             FROM credit_data s
             LEFT JOIN track_data t ON s.artist = t.artist AND s.track = t.track
             WHERE s.artist = ?1 AND s.track = ?2 ORDER BY s.id ASC",
        )?;
        let rows = stmt.query_map([artist, track], |row| {
            Ok(CreditData {
                id: Some(row.get(0)?),
                artist: row.get(1)?,
                label: row.get(2)?,
                date: row.get(3)?,
                album: row.get(4)?,
                track: row.get(5)?,
                role: row.get(6)?,
                name: row.get(7)?,
                count: row.get(8)?,
                created_at: row.get(9)?,
                is_aoty: row.get(10)?,
                is_soty: row.get(11)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// アーティストの曲一覧
    pub fn get_tracks_by_artist(&self, artist: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT track FROM credit_data WHERE artist = ?1 ORDER BY date DESC",
        )?;
        let rows = stmt.query_map([artist], |row| row.get(0))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// 全アーティスト一覧
    pub fn get_all_artists(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT artist FROM credit_data ORDER BY artist",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Durationが未入力のTrackDataがあるアーティスト一覧
    pub fn get_artists_without_add_data(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT c.artist FROM credit_data c
             WHERE NOT EXISTS (
                 SELECT 1 FROM track_data t WHERE t.artist = c.artist AND t.track = c.track
             )
             ORDER BY c.artist",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// 指定アーティストのTrackDataが未登録の曲一覧
    pub fn get_tracks_without_add_data(&self, artist: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT c.track FROM credit_data c
             WHERE c.artist = ?1
               AND NOT EXISTS (
                   SELECT 1 FROM track_data t WHERE t.artist = c.artist AND t.track = c.track
               )
             ORDER BY c.date DESC",
        )?;
        let rows = stmt.query_map([artist], |row| row.get(0))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Writer名の曲数カウントを更新（エイリアス対応）
    pub fn update_writer_count(&self, name: &str) -> Result<()> {
        let names = self.get_all_names_for_writer(name)?;
        let placeholders = make_placeholders(names.len());
        let sql = format!(
            "SELECT COUNT(DISTINCT track || artist) FROM credit_data WHERE name IN ({})",
            placeholders
        );
        let params: Vec<&dyn rusqlite::types::ToSql> = names.iter().map(|s| s as &dyn rusqlite::types::ToSql).collect();
        let count: i64 = self.conn.query_row(&sql, rusqlite::params_from_iter(&params), |row| row.get(0))?;
        // 全エイリアス名のcountを更新
        for n in &names {
            self.conn.execute(
                "UPDATE credit_data SET count = ?1 WHERE name = ?2",
                params![count, n],
            )?;
        }
        Ok(())
    }

    // ========== TrackNote（ブラウザ版で貼る曲の説明・クレジットの原文） ==========

    /// 曲の説明とクレジットの原文。
    /// track_note の無い古い DB を読み取り専用で開いたとき（手元で kpop-web を動かすとき）も None を返す
    pub fn get_track_note(&self, artist: &str, track: &str) -> Result<Option<TrackNote>> {
        if !self.has_table("track_note")? {
            return Ok(None);
        }
        // description_ja の無い DB（読み取り専用で開いた古い写し）では訳が無いものとして読む
        let ja = if self.has_column("track_note", "description_ja")? { "description_ja" } else { "NULL" };
        let result = self.conn.query_row(
            &format!(
                "SELECT artist, track, description, {ja}, credits_text, updated_at FROM track_note
                 WHERE artist = ?1 AND track = ?2"
            ),
            params![artist, track],
            |row| {
                Ok(TrackNote {
                    artist: row.get(0)?,
                    track: row.get(1)?,
                    description: row.get(2)?,
                    description_ja: row.get(3)?,
                    credits_text: row.get(4)?,
                    updated_at: row.get(5)?,
                })
            },
        );
        match result {
            Ok(note) => Ok(Some(note)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn has_table(&self, name: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            [name],
            |row| row.get(0),
        )?)
    }

    fn has_column(&self, table: &str, column: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
            [table, column],
            |row| row.get(0),
        )?)
    }

    /// その曲が DB にあるか（クレジットか TrackData のどちらかがあれば）
    pub fn song_exists(&self, artist: &str, track: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM credit_data WHERE artist = ?1 AND track = ?2)
                 OR EXISTS(SELECT 1 FROM track_data WHERE artist = ?1 AND track = ?2)",
            params![artist, track],
            |row| row.get(0),
        )?)
    }

    /// 曲の説明を書き換える。None なら消す。
    /// 中身が変わったら日本語訳を消す（kpop-web が訳し直す）。同じ文章で保存し直しただけなら訳は残す
    pub fn set_track_description(&self, artist: &str, track: &str, description: Option<&str>) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        self.conn.execute(
            "UPDATE track_note SET description_ja = NULL
             WHERE artist = ?1 AND track = ?2 AND description IS NOT ?3 AND description_ja IS NOT NULL",
            params![artist, track, description],
        )?;
        self.set_note_column(artist, track, "description", description)?;
        tx.commit()?;
        Ok(())
    }

    /// 日本語訳がまだ無い説明（artist, track, 説明）。新しく書いたものから
    pub fn untranslated_descriptions(&self) -> Result<Vec<(String, String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT artist, track, description FROM track_note
             WHERE description IS NOT NULL AND description_ja IS NULL
             ORDER BY updated_at DESC, artist, track",
        )?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// 説明の日本語訳を入れる。訳している間に説明が書き換わっていたら（source と違えば）入れずに false
    pub fn set_description_ja(&self, artist: &str, track: &str, source: &str, ja: &str) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE track_note SET description_ja = ?4
             WHERE artist = ?1 AND track = ?2 AND description = ?3",
            params![artist, track, source, ja],
        )?;
        Ok(n > 0)
    }

    /// track_note の1列を書き換える。説明もクレジットの原文も無くなったら行ごと消す
    fn set_note_column(&self, artist: &str, track: &str, column: &str, value: Option<&str>) -> Result<()> {
        debug_assert!(matches!(column, "description" | "credits_text"));
        match value {
            Some(value) => {
                self.conn.execute(
                    &format!(
                        "INSERT INTO track_note (artist, track, {column}, updated_at)
                         VALUES (?1, ?2, ?3, CURRENT_TIMESTAMP)
                         ON CONFLICT(artist, track) DO UPDATE SET
                           {column} = excluded.{column},
                           updated_at = excluded.updated_at"
                    ),
                    params![artist, track, value],
                )?;
            }
            None => {
                self.conn.execute(
                    &format!(
                        "UPDATE track_note SET {column} = NULL, updated_at = CURRENT_TIMESTAMP
                         WHERE artist = ?1 AND track = ?2 AND {column} IS NOT NULL"
                    ),
                    params![artist, track],
                )?;
                self.conn.execute(
                    "DELETE FROM track_note WHERE artist = ?1 AND track = ?2
                       AND description IS NULL AND credits_text IS NULL",
                    params![artist, track],
                )?;
            }
        }
        Ok(())
    }

    /// 曲の詳しいクレジット（ブラウザ版の Full Credits に貼ったもの）を書き換える。None なら消す。
    /// 貼ったまま出すだけで、credit_data（Credits）には触らない
    pub fn set_track_credits_text(&self, artist: &str, track: &str, text: Option<&str>) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        self.set_note_column(artist, track, "credits_text", text)?;
        tx.commit()?;
        Ok(())
    }

    // ========== TrackData ==========

    /// 曲追加データを挿入または更新
    pub fn upsert_song_add(&self, data: &TrackData) -> Result<()> {
        let genres_str: Option<String> = data.genres.as_ref().map(|g| genres_to_string(g));
        self.conn.execute(
            r#"INSERT INTO track_data (track, artist, duration, bpm, spotify, is_title, is_prerelease, is_aoty, is_soty, genres)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
               ON CONFLICT(track, artist) DO UPDATE SET
                 duration = excluded.duration,
                 bpm = excluded.bpm,
                 spotify = excluded.spotify,
                 is_title = excluded.is_title,
                 is_prerelease = excluded.is_prerelease,
                 is_aoty = excluded.is_aoty,
                 is_soty = excluded.is_soty,
                 genres = excluded.genres"#,
            params![
                data.track,
                data.artist,
                data.duration,
                data.bpm,
                data.spotify,
                data.is_title,
                data.is_prerelease,
                data.is_aoty,
                data.is_soty,
                genres_str
            ],
        )?;
        Ok(())
    }

    /// 曲追加データを取得
    pub fn get_song_add(&self, artist: &str, track: &str) -> Result<Option<TrackData>> {
        let result = self.conn.query_row(
            "SELECT id, track, artist, duration, bpm, spotify, is_title, is_prerelease, is_aoty, is_soty, genres
             FROM track_data WHERE artist = ?1 AND track = ?2",
            [artist, track],
            |row| {
                let genres_str: Option<String> = row.get(10)?;
                Ok(TrackData {
                    id: Some(row.get(0)?),
                    track: row.get(1)?,
                    artist: row.get(2)?,
                    label: None,
                    date: None,
                    album: None,
                    duration: row.get(3)?,
                    bpm: row.get(4)?,
                    spotify: row.get(5)?,
                    is_title: row.get(6)?,
                    is_prerelease: row.get(7)?,
                    is_aoty: row.get(8)?,
                    is_soty: row.get(9)?,
                    genres: genres_str.map(|s| parse_genres(&s)),
                })
            },
        );
        match result {
            Ok(data) => Ok(Some(data)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Best16の曲一覧
    pub fn get_soty(&self) -> Result<Vec<TrackData>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.id, s.artist, a.label, c.date, c.album, s.track,
                    s.duration, s.bpm, s.spotify, s.is_title, s.is_prerelease, COALESCE(s.is_aoty, 0), s.is_soty, s.genres
             FROM track_data s
             LEFT JOIN artist_data a ON s.artist = a.artist
             LEFT JOIN (SELECT DISTINCT artist, track, date, album FROM credit_data) c
                    ON s.artist = c.artist AND s.track = c.track
             WHERE s.is_soty = TRUE
             ORDER BY c.date DESC, s.artist, s.track",
        )?;
        let rows = stmt.query_map([], |row| {
            let genres_str: Option<String> = row.get(13)?;
            Ok(TrackData {
                id: Some(row.get(0)?),
                artist: row.get(1)?,
                label: row.get(2)?,
                date: row.get(3)?,
                album: row.get(4)?,
                track: row.get(5)?,
                duration: row.get(6)?,
                bpm: row.get(7)?,
                spotify: row.get(8)?,
                is_title: row.get(9)?,
                is_prerelease: row.get(10)?,
                is_aoty: row.get(11)?,
                is_soty: row.get(12)?,
                genres: genres_str.map(|s| parse_genres(&s)),
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// AOTYの曲一覧
    pub fn get_aoty(&self) -> Result<Vec<TrackData>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.id, s.artist, a.label, c.date, c.album, s.track,
                    s.duration, s.bpm, s.spotify, s.is_title, s.is_prerelease, s.is_aoty, COALESCE(s.is_soty, 0), s.genres
             FROM track_data s
             LEFT JOIN artist_data a ON s.artist = a.artist
             LEFT JOIN (SELECT DISTINCT artist, track, date, album FROM credit_data) c
                    ON s.artist = c.artist AND s.track = c.track
             WHERE s.is_aoty = TRUE
             ORDER BY c.date DESC, s.artist, s.track",
        )?;
        let rows = stmt.query_map([], |row| {
            let genres_str: Option<String> = row.get(13)?;
            Ok(TrackData {
                id: Some(row.get(0)?),
                artist: row.get(1)?,
                label: row.get(2)?,
                date: row.get(3)?,
                album: row.get(4)?,
                track: row.get(5)?,
                duration: row.get(6)?,
                bpm: row.get(7)?,
                spotify: row.get(8)?,
                is_title: row.get(9)?,
                is_prerelease: row.get(10)?,
                is_aoty: row.get(11)?,
                is_soty: row.get(12)?,
                genres: genres_str.map(|s| parse_genres(&s)),
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// 全TrackData一覧（Artist順）
    pub fn get_all_track_data(&self) -> Result<Vec<TrackData>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.id, c.artist, a.label, c.date, c.album, c.track,
                    s.duration, s.bpm, s.spotify,
                    COALESCE(s.is_title, 0), COALESCE(s.is_prerelease, 0), COALESCE(s.is_aoty, 0), COALESCE(s.is_soty, 0), s.genres
             FROM (SELECT MIN(rowid) as min_rowid, artist, track, date, album FROM credit_data GROUP BY artist, track, date, album) c
             LEFT JOIN track_data s ON c.artist = s.artist AND c.track = s.track
             LEFT JOIN artist_data a ON c.artist = a.artist
             ORDER BY COALESCE(a.sort_order, 999999), c.artist, c.date ASC, c.min_rowid ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let genres_str: Option<String> = row.get(13)?;
            Ok(TrackData {
                id: row.get(0)?,
                artist: row.get(1)?,
                label: row.get(2)?,
                date: row.get(3)?,
                album: row.get(4)?,
                track: row.get(5)?,
                duration: row.get(6)?,
                bpm: row.get(7)?,
                spotify: row.get(8)?,
                is_title: row.get(9)?,
                is_prerelease: row.get(10)?,
                is_aoty: row.get(11)?,
                is_soty: row.get(12)?,
                genres: genres_str.map(|s| parse_genres(&s)),
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// 曲のジャンルだけを書き換える（ブラウザ版）。空なら消す。
    /// TrackData の行が無い曲には、ジャンルだけの行を作る（Release などは未設定のまま）
    pub fn set_track_genres(&self, artist: &str, track: &str, genres: &[String]) -> Result<()> {
        if genres.is_empty() {
            self.conn.execute(
                "UPDATE track_data SET genres = NULL WHERE artist = ?1 AND track = ?2 AND genres IS NOT NULL",
                params![artist, track],
            )?;
        } else {
            self.conn.execute(
                "INSERT INTO track_data (track, artist, is_title, is_prerelease, is_aoty, is_soty, genres)
                 VALUES (?1, ?2, 0, 0, 0, 0, ?3)
                 ON CONFLICT(track, artist) DO UPDATE SET genres = excluded.genres",
                params![track, artist, genres_to_string(genres)],
            )?;
        }
        Ok(())
    }

    /// そのジャンルの曲（View > TrackData と同じ並び。同じ曲は最初の1行だけ）。ジャンル名は書いたままで比べる
    pub fn genre_songs(&self, genre: &str) -> Result<Vec<TrackData>> {
        let mut seen = std::collections::HashSet::new();
        Ok(self
            .get_all_track_data()?
            .into_iter()
            .filter(|t| t.genres.as_ref().is_some_and(|g| g.iter().any(|g| g == genre)))
            .filter(|t| seen.insert((t.artist.clone(), t.track.clone())))
            .collect())
    }

    /// ジャンルごとの曲数（genre_songs と同じ数え方）。説明だけあるジャンルは 0 曲で入る。名前順
    pub fn genre_counts(&self) -> Result<Vec<(String, i64)>> {
        let mut counts: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
        let mut seen = std::collections::HashSet::new();
        for t in self.get_all_track_data()? {
            if !seen.insert((t.artist.clone(), t.track.clone())) {
                continue;
            }
            for g in t.genres.unwrap_or_default() {
                *counts.entry(g).or_default() += 1;
            }
        }
        for name in self.genre_note_names()? {
            counts.entry(name).or_default();
        }
        Ok(counts.into_iter().collect())
    }

    /// View > Genre の一覧（曲の数、説明があるか、時期・地域・種類）。曲の多い順（同じなら名前順）
    pub fn genre_summaries(&self) -> Result<Vec<GenreSummary>> {
        let mut notes: HashMap<String, GenreNote> =
            self.genre_notes()?.into_iter().map(|n| (n.genre.clone(), n)).collect();
        let mut rows: Vec<GenreSummary> = self
            .genre_counts()?
            .into_iter()
            .map(|(genre, songs)| {
                let note = notes.remove(&genre);
                GenreSummary {
                    has_note: note.as_ref().is_some_and(|n| n.description.is_some()),
                    era: note.as_ref().and_then(|n| n.era.clone()),
                    region: note.as_ref().and_then(|n| n.region.clone()),
                    kind: note.and_then(|n| n.kind),
                    genre,
                    songs,
                }
            })
            .collect();
        rows.sort_by(|a, b| b.songs.cmp(&a.songs).then_with(|| a.genre.to_lowercase().cmp(&b.genre.to_lowercase())));
        Ok(rows)
    }

    /// 説明か時期・地域・種類のあるジャンル（genre_note の行のあるもの）
    pub fn genre_note_names(&self) -> Result<Vec<String>> {
        if !self.has_table("genre_note")? {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare("SELECT genre FROM genre_note ORDER BY genre")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// ジャンルの説明と時期・地域・種類。genre_note の無い古い DB（読み取り専用で開いた写し）でも None
    pub fn get_genre_note(&self, genre: &str) -> Result<Option<GenreNote>> {
        Ok(self.query_genre_notes("WHERE genre = ?1", [genre])?.pop())
    }

    /// genre_note の全行（名前順）
    fn genre_notes(&self) -> Result<Vec<GenreNote>> {
        self.query_genre_notes("ORDER BY genre", [])
    }

    fn query_genre_notes<P: rusqlite::Params>(&self, filter: &str, params: P) -> Result<Vec<GenreNote>> {
        if !self.has_table("genre_note")? {
            return Ok(Vec::new());
        }
        // 時期・地域・種類の無い DB（読み取り専用で開いた古い写し）では無いものとして読む
        let has_info = self.has_column("genre_note", "era")?;
        let info = if has_info { "era, region, kind" } else { "NULL, NULL, NULL" };
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT genre, description, {info}, updated_at FROM genre_note {filter}"))?;
        let rows = stmt.query_map(params, |row| {
            Ok(GenreNote {
                genre: row.get(0)?,
                description: row.get(1)?,
                era: row.get(2)?,
                region: row.get(3)?,
                kind: row.get(4)?,
                updated_at: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// ジャンルの説明を書き換える。None なら消す
    pub fn set_genre_description(&self, genre: &str, description: Option<&str>) -> Result<()> {
        self.set_genre_columns(genre, &[("description", description)])
    }

    /// ジャンルの時期・地域・種類を書き換える。None の欄は消す
    pub fn set_genre_info(&self, genre: &str, era: Option<&str>, region: Option<&str>, kind: Option<&str>) -> Result<()> {
        self.set_genre_columns(genre, &[("era", era), ("region", region), ("kind", kind)])
    }

    /// ジャンル名を変える（ブラウザ版）。曲の genres の中の from を to に書き換え、genre_note の行も移す。
    /// to が既にあるジャンルなら、曲はそちらにまとめる（同じ曲に2つ並ばないようにする）。
    /// 両方に genre_note の行があるときはまとめ方が決められないので、何も変えずに Err。
    /// 名前は書いたままで比べる（`Jazz` → `JAZZ` のような大文字・小文字だけの変更もできる）。返すのは書き換えた曲の行数
    pub fn rename_genre(&self, from: &str, to: &str) -> Result<usize> {
        if from == to {
            return Ok(0);
        }
        let tx = self.conn.unchecked_transaction()?;
        if self.has_table("genre_note")? {
            let has_note = |g: &str| -> Result<bool> {
                Ok(self.conn.query_row("SELECT EXISTS(SELECT 1 FROM genre_note WHERE genre = ?1)", [g], |r| r.get(0))?)
            };
            if has_note(from)? {
                if has_note(to)? {
                    anyhow::bail!("both #{from} and #{to} have a description or era/region/type");
                }
                self.conn.execute("UPDATE genre_note SET genre = ?2 WHERE genre = ?1", params![from, to])?;
            }
        }
        let rows: Vec<(i64, String)> = {
            let mut stmt = self.conn.prepare("SELECT id, genres FROM track_data WHERE genres IS NOT NULL AND genres != ''")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut changed = 0;
        for (id, genres) in rows {
            let genres = parse_genres(&genres);
            if !genres.iter().any(|g| g == from) {
                continue;
            }
            let mut renamed: Vec<String> = Vec::with_capacity(genres.len());
            for g in genres {
                let g = if g == from { to.to_string() } else { g };
                if !renamed.contains(&g) {
                    renamed.push(g);
                }
            }
            self.conn
                .execute("UPDATE track_data SET genres = ?2 WHERE id = ?1", params![id, genres_to_string(&renamed)])?;
            changed += 1;
        }
        tx.commit()?;
        Ok(changed)
    }

    /// genre_note の列を書き換える。どれも変わらなければ書き込まない（通し番号を進めない）。
    /// 説明も時期・地域・種類も無くなったら行ごと消す
    fn set_genre_columns(&self, genre: &str, values: &[(&str, Option<&str>)]) -> Result<()> {
        debug_assert!(values.iter().all(|(c, _)| matches!(*c, "description" | "era" | "region" | "kind")));
        let columns: Vec<&str> = values.iter().map(|(c, _)| *c).collect();
        let tx = self.conn.unchecked_transaction()?;
        if values.iter().any(|(_, v)| v.is_some()) {
            let placeholders: Vec<String> = (2..values.len() + 2).map(|i| format!("?{i}")).collect();
            let sets: Vec<String> = columns.iter().map(|c| format!("{c} = excluded.{c}")).collect();
            let changed: Vec<String> = columns.iter().map(|c| format!("genre_note.{c} IS NOT excluded.{c}")).collect();
            let sql = format!(
                "INSERT INTO genre_note (genre, {cols}, updated_at) VALUES (?1, {placeholders}, CURRENT_TIMESTAMP)
                 ON CONFLICT(genre) DO UPDATE SET {sets}, updated_at = excluded.updated_at
                 WHERE {changed}",
                cols = columns.join(", "),
                placeholders = placeholders.join(", "),
                sets = sets.join(", "),
                changed = changed.join(" OR "),
            );
            let mut args: Vec<&dyn rusqlite::ToSql> = vec![&genre];
            args.extend(values.iter().map(|(_, v)| v as &dyn rusqlite::ToSql));
            self.conn.execute(&sql, args.as_slice())?;
        } else {
            let sets: Vec<String> = columns.iter().map(|c| format!("{c} = NULL")).collect();
            let present: Vec<String> = columns.iter().map(|c| format!("{c} IS NOT NULL")).collect();
            self.conn.execute(
                &format!(
                    "UPDATE genre_note SET {}, updated_at = CURRENT_TIMESTAMP WHERE genre = ?1 AND ({})",
                    sets.join(", "),
                    present.join(" OR ")
                ),
                [genre],
            )?;
        }
        self.conn.execute(
            "DELETE FROM genre_note WHERE genre = ?1
               AND description IS NULL AND era IS NULL AND region IS NULL AND kind IS NULL",
            [genre],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// 全ジャンル名を取得（サジェスト用）
    pub fn get_all_genres(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT genres FROM track_data WHERE genres IS NOT NULL AND genres != ''",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut genre_set = std::collections::BTreeSet::new();
        for row in rows {
            let genres_str = row?;
            for g in parse_genres(&genres_str) {
                genre_set.insert(g);
            }
        }
        Ok(genre_set.into_iter().collect())
    }

    /// AOTYフラグを切り替え
    pub fn toggle_aoty(&self, artist: &str, track: &str) -> Result<bool> {
        let current: bool = self.conn.query_row(
            "SELECT is_aoty FROM track_data WHERE artist = ?1 AND track = ?2",
            [artist, track],
            |row| row.get(0),
        ).unwrap_or(false);

        let new_value = !current;
        self.conn.execute(
            r#"INSERT INTO track_data (track, artist, is_aoty)
               VALUES (?1, ?2, ?3)
               ON CONFLICT(track, artist) DO UPDATE SET is_aoty = excluded.is_aoty"#,
            params![track, artist, new_value],
        )?;
        Ok(new_value)
    }

    /// SOTYフラグを切り替え
    pub fn toggle_soty(&self, artist: &str, track: &str) -> Result<bool> {
        let current: bool = self.conn.query_row(
            "SELECT is_soty FROM track_data WHERE artist = ?1 AND track = ?2",
            [artist, track],
            |row| row.get(0),
        ).unwrap_or(false);

        let new_value = !current;
        self.conn.execute(
            r#"INSERT INTO track_data (track, artist, is_soty)
               VALUES (?1, ?2, ?3)
               ON CONFLICT(track, artist) DO UPDATE SET is_soty = excluded.is_soty"#,
            params![track, artist, new_value],
        )?;
        Ok(new_value)
    }

    // ========== ArtistData ==========

    /// アーティストを挿入または更新
    pub fn upsert_artist(&self, data: &ArtistData) -> Result<()> {
        self.conn.execute(
            r#"INSERT INTO artist_data (artist, label, memo, sort_order)
               VALUES (?1, ?2, ?3, ?4)
               ON CONFLICT(artist) DO UPDATE SET
                 label = excluded.label,
                 memo = excluded.memo,
                 sort_order = excluded.sort_order"#,
            params![data.artist, data.label, data.memo, data.sort_order],
        )?;
        Ok(())
    }

    /// アーティスト一覧（sort_order順）
    pub fn get_artists_sorted(&self) -> Result<Vec<ArtistData>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, artist, label, memo, sort_order
             FROM artist_data ORDER BY COALESCE(sort_order, 999999), label, artist",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ArtistData {
                id: Some(row.get(0)?),
                artist: row.get(1)?,
                label: row.get(2)?,
                memo: row.get(3)?,
                sort_order: row.get(4)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// アーティストを削除
    pub fn delete_artist(&self, artist: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM artist_data WHERE artist = ?1",
            [artist],
        )?;
        Ok(())
    }

    /// アーティストの順序を一括更新
    pub fn update_artists_order(&self, artists: &[ArtistData]) -> Result<()> {
        for (i, artist) in artists.iter().enumerate() {
            self.conn.execute(
                "UPDATE artist_data SET sort_order = ?1, label = ?2, memo = ?3 WHERE artist = ?4",
                params![i as i64, &artist.label, &artist.memo, &artist.artist],
            )?;
        }
        Ok(())
    }

    /// ArtistDataテーブルからアーティスト名一覧を取得
    pub fn get_artist_data_names(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT artist FROM artist_data ORDER BY COALESCE(sort_order, 999999), artist",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Labelがないアーティスト一覧
    pub fn get_artists_without_label(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT artist FROM artist_data WHERE label IS NULL OR label = '' ORDER BY artist",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// CreditData(credit_data)に出てくる名前一覧
    pub fn get_credit_names(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT name FROM credit_data WHERE name IS NOT NULL AND name != '' ORDER BY name",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// アーティストを取得
    pub fn get_artist(&self, artist: &str) -> Result<Option<ArtistData>> {
        let result = self.conn.query_row(
            "SELECT id, artist, label, memo, sort_order FROM artist_data WHERE artist = ?1",
            [artist],
            |row| {
                Ok(ArtistData {
                    id: Some(row.get(0)?),
                    artist: row.get(1)?,
                    label: row.get(2)?,
                    memo: row.get(3)?,
                    sort_order: row.get(4)?,
                })
            },
        );
        match result {
            Ok(data) => Ok(Some(data)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// 全Labelを取得（重複なし）
    pub fn get_all_labels(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT label FROM artist_data WHERE label IS NOT NULL ORDER BY label",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    // ========== WriterData ==========

    /// ライターを挿入または更新
    pub fn upsert_writer(&self, data: &WriterData) -> Result<()> {
        self.conn.execute(
            r#"INSERT INTO writer_data (name, real_name, birth_date, birth_place, occupation, agency, debut, memo)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
               ON CONFLICT(name) DO UPDATE SET
                 real_name = excluded.real_name,
                 birth_date = excluded.birth_date,
                 birth_place = excluded.birth_place,
                 occupation = excluded.occupation,
                 agency = excluded.agency,
                 debut = excluded.debut,
                 memo = excluded.memo"#,
            params![
                data.name,
                data.real_name,
                data.birth_date,
                data.birth_place,
                data.occupation,
                data.agency,
                data.debut,
                data.memo
            ],
        )?;
        Ok(())
    }

    /// ライター一覧
    pub fn get_writers(&self) -> Result<Vec<WriterData>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, real_name, birth_date, birth_place, occupation, agency, debut, memo
             FROM writer_data ORDER BY id DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(WriterData {
                id: Some(row.get(0)?),
                name: row.get(1)?,
                real_name: row.get(2)?,
                birth_date: row.get(3)?,
                birth_place: row.get(4)?,
                occupation: row.get(5)?,
                agency: row.get(6)?,
                debut: row.get(7)?,
                memo: row.get(8)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// writer_dataに登録済みの全名前を取得
    pub fn get_writer_data_names(&self) -> Result<std::collections::HashSet<String>> {
        let mut stmt = self.conn.prepare("SELECT name FROM writer_data")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<std::collections::HashSet<_>, _>>().map_err(Into::into)
    }

    /// ライターを取得
    pub fn get_writer(&self, name: &str) -> Result<Option<WriterData>> {
        let result = self.conn.query_row(
            "SELECT id, name, real_name, birth_date, birth_place, occupation, agency, debut, memo
             FROM writer_data WHERE name = ?1",
            [name],
            |row| {
                Ok(WriterData {
                    id: Some(row.get(0)?),
                    name: row.get(1)?,
                    real_name: row.get(2)?,
                    birth_date: row.get(3)?,
                    birth_place: row.get(4)?,
                    occupation: row.get(5)?,
                    agency: row.get(6)?,
                    debut: row.get(7)?,
                    memo: row.get(8)?,
                })
            },
        );
        match result {
            Ok(data) => Ok(Some(data)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Writer名の補完候補を取得
    pub fn get_writer_suggestions(&self, prefix: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT name FROM credit_data WHERE name LIKE ?1 ORDER BY name LIMIT 10",
        )?;
        let pattern = format!("{}%", prefix);
        let rows = stmt.query_map([pattern], |row| row.get(0))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    // ========== Around-The-Day Drops ==========

    /// リリース日の前日・当日・翌日(MM-DD)に該当する他のTitle/Pre曲を全年横断で検索
    pub fn get_around_day_drops(
        &self,
        md1: &str,
        md2: &str,
        md3: &str,
        exclude_artist: &str,
        exclude_track: &str,
        exclude_album: &str,
    ) -> Result<Vec<(String, String, String)>> {
        let mut stmt = self.conn.prepare(
            r#"SELECT DISTINCT c.date, s.artist, s.track
               FROM track_data s
               INNER JOIN (SELECT DISTINCT artist, track, date, album FROM credit_data) c
                       ON s.artist = c.artist AND s.track = c.track
               WHERE (s.is_title = TRUE OR s.is_prerelease = TRUE)
                 AND substr(c.date, 6) IN (?1, ?2, ?3)
                 AND NOT (s.artist = ?4 AND s.track = ?5)
                 AND (c.album IS NULL OR c.album = '' OR c.album != ?6)
               ORDER BY c.date"#,
        )?;
        let rows = stmt.query_map(params![md1, md2, md3, exclude_artist, exclude_track, exclude_album], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// 指定MM-DDに発売された曲からランダムに1曲取得（全曲対象、Release不問）
    pub fn get_random_track_by_month_day(&self, md: &str) -> Result<Option<(String, String)>> {
        let result = self.conn.query_row(
            "SELECT DISTINCT c.artist, c.track FROM credit_data c
             INNER JOIN track_data t ON t.artist = c.artist AND t.track = c.track
             WHERE substr(c.date, 6) = ?1 AND t.spotify IS NOT NULL AND t.spotify != ''
             ORDER BY RANDOM() LIMIT 1",
            [md],
            |row| Ok((row.get(0)?, row.get(1)?)),
        );
        match result {
            Ok(data) => Ok(Some(data)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// track_dataに最後に追加された曲を取得（Today's Dropsが無い日のフォールバック用）
    pub fn get_newest_track(&self) -> Result<Option<(String, String)>> {
        let result = self.conn.query_row(
            "SELECT artist, track FROM track_data WHERE spotify IS NOT NULL AND spotify != '' ORDER BY id DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        );
        match result {
            Ok(data) => Ok(Some(data)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Spotify URLがある曲からランダムにN件取得 (artist, track, spotify_url)
    pub fn get_random_tracks_with_spotify(&self, count: usize) -> Result<Vec<(String, String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT artist, track, spotify FROM track_data
             WHERE spotify IS NOT NULL AND spotify != ''
             ORDER BY RANDOM() LIMIT ?1",
        )?;
        let rows = stmt.query_map([count as i64], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    // ========== 統計 ==========

    /// Writerごとの曲数（Role別、エイリアス対応）
    pub fn get_writer_stats(&self, name: &str) -> Result<Vec<(String, i64)>> {
        let names = self.get_all_names_for_writer(name)?;
        let placeholders = make_placeholders(names.len());
        let sql = format!(
            "SELECT role, COUNT(DISTINCT track || artist) as cnt
             FROM credit_data WHERE name IN ({}) GROUP BY role ORDER BY cnt DESC",
            placeholders
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let params: Vec<&dyn rusqlite::types::ToSql> = names.iter().map(|s| s as &dyn rusqlite::types::ToSql).collect();
        let rows = stmt.query_map(rusqlite::params_from_iter(params), |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Writerの総曲数（ロール重複なし、エイリアス対応）
    pub fn get_writer_total_count(&self, name: &str) -> Result<i64> {
        let names = self.get_all_names_for_writer(name)?;
        let placeholders = make_placeholders(names.len());
        let sql = format!(
            "SELECT COUNT(DISTINCT track || artist) FROM credit_data WHERE name IN ({})",
            placeholders
        );
        let params: Vec<&dyn rusqlite::types::ToSql> = names.iter().map(|s| s as &dyn rusqlite::types::ToSql).collect();
        self.conn.query_row(&sql, rusqlite::params_from_iter(params), |row| row.get(0)).map_err(Into::into)
    }

    /// WriterのAOTY入り曲数（エイリアス対応）
    pub fn get_writer_aoty_count(&self, name: &str) -> Result<i64> {
        let names = self.get_all_names_for_writer(name)?;
        let placeholders = make_placeholders(names.len());
        let sql = format!(
            r#"SELECT COUNT(DISTINCT s.track || s.artist)
               FROM credit_data s
               JOIN track_data sa ON s.track = sa.track AND s.artist = sa.artist
               WHERE s.name IN ({}) AND sa.is_aoty = TRUE"#,
            placeholders
        );
        let params: Vec<&dyn rusqlite::types::ToSql> = names.iter().map(|s| s as &dyn rusqlite::types::ToSql).collect();
        self.conn.query_row(&sql, rusqlite::params_from_iter(params), |row| row.get(0)).map_err(Into::into)
    }

    /// WriterのSOTY入り曲数（エイリアス対応）
    pub fn get_writer_soty_count(&self, name: &str) -> Result<i64> {
        let names = self.get_all_names_for_writer(name)?;
        let placeholders = make_placeholders(names.len());
        let sql = format!(
            r#"SELECT COUNT(DISTINCT s.track || s.artist)
               FROM credit_data s
               JOIN track_data sa ON s.track = sa.track AND s.artist = sa.artist
               WHERE s.name IN ({}) AND sa.is_soty = TRUE"#,
            placeholders
        );
        let params: Vec<&dyn rusqlite::types::ToSql> = names.iter().map(|s| s as &dyn rusqlite::types::ToSql).collect();
        self.conn.query_row(&sql, rusqlite::params_from_iter(params), |row| row.get(0)).map_err(Into::into)
    }

    /// Writerの順位（各ロール・合計・Best16、エイリアス対応）
    pub fn get_writer_ranks(&self, name: &str) -> Result<Vec<(String, i64)>> {
        let primary = self.get_primary_name(name)?;
        let mut ranks = Vec::new();
        // 各ロール別の順位（CTE内でLEFT JOIN writer_akaしてalias解決）
        for role in &["lyricist", "composer", "arranger", "writer"] {
            let rank: i64 = self.conn.query_row(
                "WITH counts AS (
                    SELECT COALESCE(wa.primary_name, c.name) as resolved_name,
                           COUNT(DISTINCT c.track || c.artist) as cnt
                    FROM credit_data c
                    LEFT JOIN writer_aka wa ON c.name = wa.alias_name
                    WHERE c.role = ?1
                    GROUP BY resolved_name
                )
                SELECT COUNT(*) + 1 FROM counts
                WHERE cnt > COALESCE((SELECT cnt FROM counts WHERE resolved_name = ?2), 0)",
                rusqlite::params![role, primary],
                |row| row.get(0),
            )?;
            ranks.push((role.to_string(), rank));
        }
        // 合計の順位
        let total_rank: i64 = self.conn.query_row(
            "WITH counts AS (
                SELECT COALESCE(wa.primary_name, c.name) as resolved_name,
                       COUNT(DISTINCT c.track || c.artist) as cnt
                FROM credit_data c
                LEFT JOIN writer_aka wa ON c.name = wa.alias_name
                GROUP BY resolved_name
            )
            SELECT COUNT(*) + 1 FROM counts
            WHERE cnt > COALESCE((SELECT cnt FROM counts WHERE resolved_name = ?1), 0)",
            [&primary],
            |row| row.get(0),
        )?;
        ranks.push(("total".to_string(), total_rank));
        // SOTYの順位
        let soty_rank: i64 = self.conn.query_row(
            "WITH counts AS (
                SELECT COALESCE(wa.primary_name, s.name) as resolved_name,
                       COUNT(DISTINCT s.track || s.artist) as cnt
                FROM credit_data s
                JOIN track_data sa ON s.track = sa.track AND s.artist = sa.artist
                LEFT JOIN writer_aka wa ON s.name = wa.alias_name
                WHERE sa.is_soty = TRUE
                GROUP BY resolved_name
            )
            SELECT COUNT(*) + 1 FROM counts
            WHERE cnt > COALESCE((SELECT cnt FROM counts WHERE resolved_name = ?1), 0)",
            [&primary],
            |row| row.get(0),
        )?;
        ranks.push(("SOTY".to_string(), soty_rank));
        // AOTYの順位
        let aoty_rank: i64 = self.conn.query_row(
            "WITH counts AS (
                SELECT COALESCE(wa.primary_name, s.name) as resolved_name,
                       COUNT(DISTINCT s.track || s.artist) as cnt
                FROM credit_data s
                JOIN track_data sa ON s.track = sa.track AND s.artist = sa.artist
                LEFT JOIN writer_aka wa ON s.name = wa.alias_name
                WHERE sa.is_aoty = TRUE
                GROUP BY resolved_name
            )
            SELECT COUNT(*) + 1 FROM counts
            WHERE cnt > COALESCE((SELECT cnt FROM counts WHERE resolved_name = ?1), 0)",
            [&primary],
            |row| row.get(0),
        )?;
        ranks.push(("AOTY".to_string(), aoty_rank));
        Ok(ranks)
    }

    /// 全作家の関わった曲を Role ごとに返す。作家名は WriterAka で primary に揃える（Ranking > Writer 用）
    pub fn get_writer_credits(&self) -> Result<Vec<WriterCredit>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT COALESCE(wa.primary_name, c.name), c.role, c.artist, c.track
             FROM credit_data c
             LEFT JOIN writer_aka wa ON c.name = wa.alias_name
             WHERE c.name IS NOT NULL AND c.name != '' AND c.role IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(WriterCredit {
                writer: row.get(0)?,
                role: row.get(1)?,
                artist: row.get(2)?,
                track: row.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Writerの年別曲数
    pub fn get_writer_yearly_stats(&self, name: &str) -> Result<Vec<(String, i64)>> {
        let names = self.get_all_names_for_writer(name)?;
        let placeholders = make_placeholders(names.len());
        let sql = format!(
            "SELECT substr(date, 1, 4) as year, COUNT(DISTINCT track || artist) as cnt
             FROM credit_data WHERE name IN ({}) AND date IS NOT NULL
             GROUP BY year ORDER BY year DESC",
            placeholders
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let params: Vec<&dyn rusqlite::types::ToSql> = names.iter().map(|s| s as &dyn rusqlite::types::ToSql).collect();
        let rows = stmt.query_map(rusqlite::params_from_iter(params), |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    // ========== WriterAka ==========

    /// 名前からprimary nameを解決（エイリアスならprimary_nameを返す、なければそのまま）
    pub fn get_primary_name(&self, name: &str) -> Result<String> {
        let result = self.conn.query_row(
            "SELECT primary_name FROM writer_aka WHERE alias_name = ?1",
            [name],
            |row| row.get(0),
        );
        match result {
            Ok(primary) => Ok(primary),
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                // primary_nameとして登録されているかチェック
                let exists: bool = self.conn.query_row(
                    "SELECT COUNT(*) > 0 FROM writer_aka WHERE primary_name = ?1",
                    [name],
                    |row| row.get(0),
                )?;
                if exists {
                    Ok(name.to_string())
                } else {
                    Ok(name.to_string())
                }
            }
            Err(e) => Err(e.into()),
        }
    }

    /// 名前→primary解決→全aliases(primary自身含む)を収集
    pub fn get_all_names_for_writer(&self, name: &str) -> Result<Vec<String>> {
        let primary = self.get_primary_name(name)?;
        let mut names = vec![primary.clone()];
        let mut stmt = self.conn.prepare(
            "SELECT alias_name FROM writer_aka WHERE primary_name = ?1",
        )?;
        let rows = stmt.query_map([&primary], |row| row.get::<_, String>(0))?;
        for row in rows {
            let alias = row?;
            if alias != primary {
                names.push(alias);
            }
        }
        // primaryがaliasと同じ場合の重複を除去
        names.dedup();
        Ok(names)
    }

    /// エイリアスを追加
    pub fn add_writer_aka(&self, primary_name: &str, alias_name: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO writer_aka (primary_name, alias_name) VALUES (?1, ?2)",
            params![primary_name, alias_name],
        )?;
        Ok(())
    }

    /// エイリアスを削除
    pub fn delete_writer_aka(&self, primary_name: &str, alias_name: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM writer_aka WHERE primary_name = ?1 AND alias_name = ?2",
            params![primary_name, alias_name],
        )?;
        Ok(())
    }

    /// primary_nameに対するエイリアス一覧を取得
    pub fn get_aliases_for_writer(&self, primary_name: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT alias_name FROM writer_aka WHERE primary_name = ?1 ORDER BY alias_name",
        )?;
        let rows = stmt.query_map([primary_name], |row| row.get(0))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// 2つの名前が同一人物（Aka）かどうか判定
    pub fn is_aka_pair(&self, name_a: &str, name_b: &str) -> Result<bool> {
        let primary_a = self.get_primary_name(name_a)?;
        let primary_b = self.get_primary_name(name_b)?;
        Ok(primary_a == primary_b && name_a != name_b)
    }

    /// Akaペアをトグル（ON/OFF切替）
    pub fn toggle_writer_aka(&self, name_a: &str, name_b: &str) -> Result<bool> {
        if self.is_aka_pair(name_a, name_b)? {
            // OFF: 接続を削除
            self.conn.execute(
                "DELETE FROM writer_aka WHERE
                 (primary_name = ?1 AND alias_name = ?2) OR
                 (primary_name = ?2 AND alias_name = ?1)",
                params![name_a, name_b],
            )?;
            // 共有primary経由で接続されている場合
            let primary = self.get_primary_name(name_a).unwrap_or_else(|_| name_a.to_string());
            if primary != name_a && primary != name_b {
                self.conn.execute(
                    "DELETE FROM writer_aka WHERE primary_name = ?1 AND alias_name = ?2",
                    params![&primary, name_b],
                )?;
            }
            Ok(false)
        } else {
            // ON: name_aをprimary、name_bをaliasとして追加
            self.add_writer_aka(name_a, name_b)?;
            Ok(true)
        }
    }

    /// Akaペアを非表示にする
    pub fn dismiss_aka_pair(&self, name_a: &str, name_b: &str) -> Result<()> {
        let (a, b) = if name_a < name_b { (name_a, name_b) } else { (name_b, name_a) };
        self.conn.execute(
            "INSERT OR IGNORE INTO aka_dismissed (name_a, name_b) VALUES (?1, ?2)",
            params![a, b],
        )?;
        Ok(())
    }

    /// Akaペアが非表示かチェック
    pub fn is_aka_dismissed(&self, name_a: &str, name_b: &str) -> bool {
        let (a, b) = if name_a < name_b { (name_a, name_b) } else { (name_b, name_a) };
        self.conn
            .query_row(
                "SELECT COUNT(*) > 0 FROM aka_dismissed WHERE name_a = ?1 AND name_b = ?2",
                params![a, b],
                |row| row.get::<_, bool>(0),
            )
            .unwrap_or(false)
    }

    /// 非表示リストをすべてクリア
    pub fn clear_aka_dismissed(&self) -> Result<()> {
        self.conn.execute("DELETE FROM aka_dismissed", [])?;
        Ok(())
    }

    // ========== Genius artist ID ==========

    /// クレジット名の Genius artist ID を記録する。
    /// Genius が重複ページを統合すると同じ名前でも ID が変わるので、後から来た ID で上書きする
    pub fn set_writer_genius_ids(&self, pairs: &[(String, u64)]) -> Result<()> {
        let mut stmt = self.conn.prepare(
            "INSERT INTO writer_genius (name, genius_id) VALUES (?1, ?2)
             ON CONFLICT(name) DO UPDATE SET genius_id = excluded.genius_id",
        )?;
        for (name, id) in pairs {
            stmt.execute(params![name, *id as i64])?;
        }
        Ok(())
    }

    /// クレジット名 → Genius artist ID の全件
    pub fn get_writer_genius_map(&self) -> Result<HashMap<String, u64>> {
        let mut stmt = self.conn.prepare("SELECT name, genius_id FROM writer_genius")?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as u64)))?;
        rows.collect::<Result<HashMap<_, _>, _>>().map_err(Into::into)
    }

    /// Genius artist ID が記録されている ID の一覧
    pub fn get_all_genius_ids(&self) -> Result<Vec<u64>> {
        let mut stmt = self.conn.prepare("SELECT DISTINCT genius_id FROM writer_genius")?;
        let rows = stmt.query_map([], |row| Ok(row.get::<_, i64>(0)? as u64))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// ID 補完の対象: Genius ID が未登録の名前を含む曲を、新しい順に (artist, track, 未登録の名前) で返す
    pub fn get_tracks_missing_genius_ids(&self) -> Result<Vec<(String, String, Vec<String>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT c.artist, c.track, c.name FROM credit_data c
             LEFT JOIN writer_genius g ON g.name = c.name
             WHERE g.name IS NULL AND c.name IS NOT NULL AND c.name != ''
             GROUP BY c.artist, c.track, c.name
             ORDER BY MAX(c.date) DESC, c.artist, c.track, c.name",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
        })?;

        let mut tracks: Vec<(String, String, Vec<String>)> = Vec::new();
        let mut index: HashMap<(String, String), usize> = HashMap::new();
        for row in rows {
            let (artist, track, name) = row?;
            let i = *index.entry((artist.clone(), track.clone())).or_insert_with(|| {
                tracks.push((artist, track, Vec::new()));
                tracks.len() - 1
            });
            tracks[i].2.push(name);
        }
        Ok(tracks)
    }

    /// 同じ Genius artist ID を持つ名前どうしを writer_aka で紐付ける。戻り値は新たに紐付けた (primary, alias)。
    ///
    /// 手動で紐付けたグループが既にあればその primary に寄せる（別グループどうしなら1つにまとめる）。
    /// なければ、プロフィール（writer_data）がある名前 → Genius の現在の名前 → クレジット数が多い名前 の順で primary を選ぶ。
    /// current_names は ID → Genius 上の現在の名前
    pub fn sync_aka_for_genius_ids(
        &self,
        ids: &[u64],
        current_names: &HashMap<u64, String>,
    ) -> Result<Vec<(String, String)>> {
        self.conn.execute_batch("BEGIN")?;
        let result = (|| -> Result<Vec<(String, String)>> {
            let mut linked = Vec::new();
            let mut stmt = self
                .conn
                .prepare("SELECT name FROM writer_genius WHERE genius_id = ?1 ORDER BY name")?;
            for &id in ids {
                let names = stmt
                    .query_map([id as i64], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                if names.len() < 2 {
                    continue;
                }

                // 既存グループの primary。手動で別 ID の名前と紐付けていればグループ外の名前のこともある
                let roots = names
                    .iter()
                    .map(|n| self.aka_root(n))
                    .collect::<Result<Vec<_>>>()?;
                let mut existing = Vec::new();
                for (name, root) in names.iter().zip(&roots) {
                    if root != name || self.has_aliases(name)? {
                        existing.push(root.clone());
                    }
                }
                existing.sort();
                existing.dedup();

                let pool = if existing.is_empty() { &names } else { &existing };
                let primary = self.pick_aka_primary(pool, current_names.get(&id))?;

                for (name, root) in names.iter().zip(&roots) {
                    if *name == primary {
                        continue;
                    }
                    if *root != primary {
                        self.merge_aka_group(&primary, root)?;
                        linked.push((primary.clone(), name.clone()));
                    }
                    // 鎖の途中にいる名前は primary の直下に付け替える（集計 SQL は別名を1段しか辿らない）
                    if self.get_primary_name(name)? != primary {
                        self.conn.execute("DELETE FROM writer_aka WHERE alias_name = ?1", [name])?;
                        self.merge_aka_group(&primary, name)?;
                    }
                }
            }
            Ok(linked)
        })();

        match result {
            Ok(linked) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(linked)
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    /// alias → primary を根まで辿る。
    /// toggle_writer_aka は alias 側を primary にした組も作れるので鎖になっていることがある（循環対策で上限つき）
    fn aka_root(&self, name: &str) -> Result<String> {
        let mut cur = name.to_string();
        for _ in 0..16 {
            let next = self.conn.query_row(
                "SELECT primary_name FROM writer_aka WHERE alias_name = ?1 AND primary_name != ?1",
                [&cur],
                |row| row.get::<_, String>(0),
            );
            match next {
                Ok(p) => cur = p,
                Err(rusqlite::Error::QueryReturnedNoRows) => break,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(cur)
    }

    fn has_aliases(&self, name: &str) -> Result<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM writer_aka WHERE primary_name = ?1)",
            [name],
            |row| row.get(0),
        )?;
        Ok(n != 0)
    }

    /// primary 候補から1つ選ぶ。
    /// プロフィールは名前で引くので、プロフィールがある名前を primary にしないと WriterSearch から見えなくなる
    fn pick_aka_primary(&self, pool: &[String], current: Option<&String>) -> Result<String> {
        let mut best: Option<((bool, bool, i64), &String)> = None;
        for name in pool {
            let has_profile: i64 = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM writer_data WHERE name = ?1)",
                [name],
                |row| row.get(0),
            )?;
            let credits: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM credit_data WHERE name = ?1",
                [name],
                |row| row.get(0),
            )?;
            let score = (has_profile != 0, current == Some(name), credits);
            // pool は名前順なので、同点なら名前順で先のものが残る
            if best.map_or(true, |(s, _)| score > s) {
                best = Some((score, name));
            }
        }
        best.map(|(_, n)| n.clone())
            .ok_or_else(|| anyhow::anyhow!("No primary candidates"))
    }

    /// root と、root の alias をまとめて primary の alias にする
    fn merge_aka_group(&self, primary: &str, root: &str) -> Result<()> {
        if primary == root {
            return Ok(());
        }
        self.conn.execute(
            "INSERT OR IGNORE INTO writer_aka (primary_name, alias_name)
             SELECT ?1, alias_name FROM writer_aka WHERE primary_name = ?2 AND alias_name != ?1",
            params![primary, root],
        )?;
        self.conn.execute("DELETE FROM writer_aka WHERE primary_name = ?1", [root])?;
        self.add_writer_aka(primary, root)
    }

    /// 全テーブルをCSVにエクスポート
    pub fn export_all_csv(&self, dir: &Path) -> Result<(usize, usize, usize, usize, usize)> {
        let c1 = self.export_credits_csv(&dir.join("credit.csv"))?;
        let c2 = self.export_tracks_csv(&dir.join("track.csv"))?;
        let c3 = self.export_artists_csv(&dir.join("artist.csv"))?;
        let c4 = self.export_writers_csv(&dir.join("writer.csv"))?;
        let c5 = self.export_writer_aka_csv(&dir.join("writer_aka.csv"))?;
        Ok((c1, c2, c3, c4, c5))
    }

    fn export_credits_csv(&self, path: &Path) -> Result<usize> {
        let mut wtr = csv::Writer::from_path(path)?;
        wtr.write_record(["Artist", "Num", "Label", "Date", "Album", "Track", "Best16", "Role", "Name", "Count"])?;
        let mut stmt = self.conn.prepare(
            "SELECT artist, label, date, album, track, role, name, count FROM credit_data ORDER BY id"
        )?;
        let mut count = 0;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let artist: String = row.get(0)?;
            let label: Option<String> = row.get(1)?;
            let date: Option<String> = row.get(2)?;
            let album: Option<String> = row.get(3)?;
            let track: String = row.get(4)?;
            let role: Option<String> = row.get(5)?;
            let name: Option<String> = row.get(6)?;
            let cnt: Option<i64> = row.get(7)?;
            wtr.write_record([
                &artist, "", &label.unwrap_or_default(), &date.unwrap_or_default(),
                &album.unwrap_or_default(), &track, "",
                &role.unwrap_or_default(), &name.unwrap_or_default(),
                &cnt.map(|c| c.to_string()).unwrap_or_default(),
            ])?;
            count += 1;
        }
        wtr.flush()?;
        Ok(count)
    }

    fn export_tracks_csv(&self, path: &Path) -> Result<usize> {
        let mut wtr = csv::Writer::from_path(path)?;
        wtr.write_record(["Artist", "Num", "Label", "Date", "Album", "Track", "Duration", "BPM", "Spotify", "Title", "Pre-release", "AOTY", "SOTY"])?;
        let mut stmt = self.conn.prepare(
            "SELECT track, artist, duration, bpm, spotify, is_title, is_prerelease, is_aoty, is_soty FROM track_data ORDER BY id"
        )?;
        let mut count = 0;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let track: String = row.get(0)?;
            let artist: String = row.get(1)?;
            let duration: Option<i64> = row.get(2)?;
            let bpm: Option<String> = row.get(3)?;
            let spotify: Option<String> = row.get(4)?;
            let is_title: bool = row.get(5)?;
            let is_prerelease: bool = row.get(6)?;
            let is_aoty: bool = row.get(7)?;
            let is_soty: bool = row.get(8)?;
            let dur_str = duration.map(|d| format!("{}:{:02}", d / 60, d % 60)).unwrap_or_default();
            let bpm_str = bpm.unwrap_or_default();
            let spotify_str = spotify.unwrap_or_default();
            let title_str = if is_title { "TRUE" } else { "" };
            let pre_str = if is_prerelease { "TRUE" } else { "" };
            let aoty_str = if is_aoty { "TRUE" } else { "" };
            let soty_str = if is_soty { "TRUE" } else { "" };
            wtr.write_record([
                artist.as_str(), "", "", "", "", track.as_str(), dur_str.as_str(),
                bpm_str.as_str(), spotify_str.as_str(),
                title_str, pre_str, aoty_str, soty_str,
            ])?;
            count += 1;
        }
        wtr.flush()?;
        Ok(count)
    }

    fn export_artists_csv(&self, path: &Path) -> Result<usize> {
        let mut wtr = csv::Writer::from_path(path)?;
        wtr.write_record(["Artist", "Label", "Memo"])?;
        let mut stmt = self.conn.prepare(
            "SELECT artist, label, memo FROM artist_data ORDER BY sort_order, id"
        )?;
        let mut count = 0;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let artist: String = row.get(0)?;
            let label: Option<String> = row.get(1)?;
            let memo: Option<String> = row.get(2)?;
            wtr.write_record([&artist, &label.unwrap_or_default(), &memo.unwrap_or_default()])?;
            count += 1;
        }
        wtr.flush()?;
        Ok(count)
    }

    fn export_writers_csv(&self, path: &Path) -> Result<usize> {
        let mut wtr = csv::Writer::from_path(path)?;
        wtr.write_record(["Name", "本名", "出生日", "出生地", "職業", "所属社", "デビュー", "MBTI", "メモ"])?;
        let mut stmt = self.conn.prepare(
            "SELECT name, real_name, birth_date, birth_place, occupation, agency, debut, memo FROM writer_data ORDER BY id"
        )?;
        let mut count = 0;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            let real_name: Option<String> = row.get(1)?;
            let birth_date: Option<String> = row.get(2)?;
            let birth_place: Option<String> = row.get(3)?;
            let occupation: Option<String> = row.get(4)?;
            let agency: Option<String> = row.get(5)?;
            let debut: Option<String> = row.get(6)?;
            let memo: Option<String> = row.get(7)?;
            wtr.write_record([
                &name, &real_name.unwrap_or_default(), &birth_date.unwrap_or_default(),
                &birth_place.unwrap_or_default(), &occupation.unwrap_or_default(),
                &agency.unwrap_or_default(), &debut.unwrap_or_default(),
                "", &memo.unwrap_or_default(),
            ])?;
            count += 1;
        }
        wtr.flush()?;
        Ok(count)
    }

    fn export_writer_aka_csv(&self, path: &Path) -> Result<usize> {
        let mut wtr = csv::Writer::from_path(path)?;
        wtr.write_record(["PrimaryName", "AliasName"])?;
        let mut stmt = self.conn.prepare(
            "SELECT primary_name, alias_name FROM writer_aka ORDER BY id"
        )?;
        let mut count = 0;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let primary: String = row.get(0)?;
            let alias: String = row.get(1)?;
            wtr.write_record([&primary, &alias])?;
            count += 1;
        }
        wtr.flush()?;
        Ok(count)
    }
}

/// IN句用のプレースホルダーを生成 (e.g. "?1, ?2, ?3")
fn make_placeholders(count: usize) -> String {
    (1..=count).map(|i| format!("?{}", i)).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod genius_aka_tests {
    use super::*;

    fn db_with_credits(names: &[(&str, i64)]) -> Database {
        let db = Database::open(":memory:").unwrap();
        for (name, credits) in names {
            for i in 0..*credits {
                db.conn
                    .execute(
                        "INSERT INTO credit_data (artist, track, role, name) VALUES ('A', ?1, 'composer', ?2)",
                        params![format!("t{}", i), name],
                    )
                    .unwrap();
            }
        }
        db
    }

    fn ids(db: &Database, pairs: &[(&str, u64)]) -> Vec<u64> {
        let pairs: Vec<(String, u64)> = pairs.iter().map(|(n, i)| (n.to_string(), *i)).collect();
        db.set_writer_genius_ids(&pairs).unwrap();
        let mut v: Vec<u64> = pairs.iter().map(|p| p.1).collect();
        v.sort();
        v.dedup();
        v
    }

    #[test]
    fn links_same_id_with_current_name_as_primary() {
        let db = db_with_credits(&[("Haewon (NMIXX)", 5), ("HAEWON (해원)", 1), ("Other", 1)]);
        let all = ids(&db, &[("Haewon (NMIXX)", 1), ("HAEWON (해원)", 1), ("Other", 2)]);
        let current = HashMap::from([(1, "HAEWON (해원)".to_string())]);

        let linked = db.sync_aka_for_genius_ids(&all, &current).unwrap();
        assert_eq!(linked, vec![("HAEWON (해원)".to_string(), "Haewon (NMIXX)".to_string())]);
        assert_eq!(db.get_primary_name("Haewon (NMIXX)").unwrap(), "HAEWON (해원)");

        // 2回目は何もしない
        assert!(db.sync_aka_for_genius_ids(&all, &current).unwrap().is_empty());
    }

    #[test]
    fn falls_back_to_most_credits_without_current_name() {
        let db = db_with_credits(&[("a", 1), ("b", 3)]);
        let all = ids(&db, &[("a", 1), ("b", 1)]);
        db.sync_aka_for_genius_ids(&all, &HashMap::new()).unwrap();
        assert_eq!(db.get_primary_name("a").unwrap(), "b");
    }

    #[test]
    fn keeps_name_with_profile_as_primary() {
        let db = db_with_credits(&[("Old", 1), ("New", 1)]);
        db.upsert_writer(&WriterData::new("Old".to_string())).unwrap();
        let all = ids(&db, &[("Old", 1), ("New", 1)]);
        let current = HashMap::from([(1, "New".to_string())]);

        db.sync_aka_for_genius_ids(&all, &current).unwrap();
        assert_eq!(db.get_primary_name("New").unwrap(), "Old");
    }

    #[test]
    fn joins_existing_manual_group() {
        // 手動で P ← X を紐付け済み。Y が X と同じ ID なら P のグループに入る
        let db = db_with_credits(&[("P", 1), ("X", 1), ("Y", 1)]);
        db.add_writer_aka("P", "X").unwrap();
        let all = ids(&db, &[("X", 1), ("Y", 1)]);
        let current = HashMap::from([(1, "Y".to_string())]);

        let linked = db.sync_aka_for_genius_ids(&all, &current).unwrap();
        assert_eq!(linked, vec![("P".to_string(), "Y".to_string())]);
        assert_eq!(db.get_primary_name("Y").unwrap(), "P");
        assert_eq!(db.get_primary_name("X").unwrap(), "P");
    }

    #[test]
    fn merges_two_manual_groups() {
        // P1 ← X, P2 ← Y, Z。X と Y が同じ ID なら1つのグループにまとまる
        let db = db_with_credits(&[("P1", 5), ("X", 1), ("P2", 1), ("Y", 1), ("Z", 1)]);
        db.add_writer_aka("P1", "X").unwrap();
        db.add_writer_aka("P2", "Y").unwrap();
        db.add_writer_aka("P2", "Z").unwrap();
        let all = ids(&db, &[("X", 1), ("Y", 1)]);

        db.sync_aka_for_genius_ids(&all, &HashMap::new()).unwrap();
        for name in ["X", "P2", "Y", "Z"] {
            assert_eq!(db.get_primary_name(name).unwrap(), "P1", "{}", name);
        }
        let mut names = db.get_all_names_for_writer("Z").unwrap();
        names.sort();
        assert_eq!(names, vec!["P1", "P2", "X", "Y", "Z"]);
    }

    #[test]
    fn follows_alias_chain_to_root() {
        // toggle_writer_aka で X ← Y の鎖ができていても、根の P に寄せる
        let db = db_with_credits(&[("P", 1), ("X", 1), ("Y", 1), ("W", 1)]);
        db.add_writer_aka("P", "X").unwrap();
        db.add_writer_aka("X", "Y").unwrap();
        let all = ids(&db, &[("Y", 1), ("W", 1)]);

        db.sync_aka_for_genius_ids(&all, &HashMap::new()).unwrap();
        assert_eq!(db.get_primary_name("W").unwrap(), "P");
        assert_eq!(db.get_primary_name("Y").unwrap(), "P");
    }

    #[test]
    fn later_id_overwrites_and_missing_tracks_are_listed() {
        let db = db_with_credits(&[("a", 2), ("b", 1)]);
        ids(&db, &[("a", 1)]);
        ids(&db, &[("a", 9)]);
        assert_eq!(db.get_writer_genius_map().unwrap().get("a"), Some(&9));

        let missing = db.get_tracks_missing_genius_ids().unwrap();
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].2, vec!["b".to_string()]);
    }
}

#[cfg(test)]
mod sync_rev_tests {
    use super::*;

    #[test]
    fn rev_advances_on_every_write_to_synced_tables() {
        let db = Database::open(":memory:").unwrap();
        let start = db.rev().unwrap();

        let artist = ArtistData { id: None, artist: "IVE".into(), label: None, memo: None, sort_order: None };
        db.upsert_artist(&artist).unwrap();
        let after_insert = db.rev().unwrap();
        assert!(after_insert > start);

        db.toggle_aoty("IVE", "LOVE DIVE").unwrap();
        let after_toggle = db.rev().unwrap();
        assert!(after_toggle > after_insert);

        db.delete_artist("IVE").unwrap();
        assert!(db.rev().unwrap() > after_toggle);
    }

    #[test]
    fn reopening_keeps_rev_and_does_not_add_triggers_twice() {
        let dir = std::env::temp_dir().join(format!("kpop-rev-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("kpop.db");
        let _ = std::fs::remove_file(&path);

        let db = Database::open(&path).unwrap();
        db.add_writer_aka("A", "B").unwrap();
        let rev = db.rev().unwrap();
        drop(db);

        let db = Database::open(&path).unwrap();
        assert_eq!(db.rev().unwrap(), rev);
        db.add_writer_aka("A", "C").unwrap();
        // トリガーが2重に付いていれば2つ進む
        assert_eq!(db.rev().unwrap(), rev + 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn snapshot_has_same_data_and_rev() {
        let dir = std::env::temp_dir().join(format!("kpop-snapshot-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let snapshot = dir.join("snapshot.db");
        let _ = std::fs::remove_file(&snapshot);

        let db = Database::open(":memory:").unwrap();
        db.add_writer_aka("A", "B").unwrap();
        db.snapshot_to(&snapshot).unwrap();

        let copy = Database::open_readonly(&snapshot).unwrap();
        assert_eq!(copy.rev().unwrap(), db.rev().unwrap());
        assert_eq!(copy.get_primary_name("B").unwrap(), "A");
        drop(copy);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod track_note_tests {
    use super::*;

    fn db_with_song() -> Database {
        let db = Database::open(":memory:").unwrap();
        let mut song = CreditData::new("IVE".into(), "I AM".into());
        song.date = Some("2023-04-10".into());
        song.album = Some("I've IVE".into());
        for (role, name) in [("composer", "Ryan S. Jhun"), ("arranger", "Ryan S. Jhun"), ("writer", "Old Name")] {
            song.role = Some(role.into());
            song.name = Some(name.into());
            db.insert_song(&song).unwrap();
        }
        db
    }

    #[test]
    fn description_is_saved_and_cleared() {
        let db = db_with_song();
        assert!(db.get_track_note("IVE", "I AM").unwrap().is_none());

        let rev = db.rev().unwrap();
        db.set_track_description("IVE", "I AM", Some("내가 가는 길에\n확신을")).unwrap();
        assert!(db.rev().unwrap() > rev, "TUI の写しに届くよう通し番号が進む");
        let note = db.get_track_note("IVE", "I AM").unwrap().unwrap();
        assert_eq!(note.description.as_deref(), Some("내가 가는 길에\n확신을"));
        assert_eq!(note.credits_text, None);

        db.set_track_description("IVE", "I AM", None).unwrap();
        assert!(db.get_track_note("IVE", "I AM").unwrap().is_none(), "空になったら行ごと消す");
    }

    #[test]
    fn full_credits_are_saved_without_touching_credits() {
        let db = db_with_song();
        let credits = |db: &Database| -> Vec<(String, String)> {
            db.search_song("IVE", "I AM").unwrap().into_iter().map(|c| (c.role.unwrap(), c.name.unwrap())).collect()
        };
        let before = credits(&db);
        db.set_track_description("IVE", "I AM", Some("원문")).unwrap();
        db.set_description_ja("IVE", "I AM", "원문", "原文").unwrap();

        let rev = db.rev().unwrap();
        db.set_track_credits_text("IVE", "I AM", Some("Synthesizer: Ryan S. Jhun\nMixed by 구종필")).unwrap();
        assert!(db.rev().unwrap() > rev, "TUI の写しに届くよう通し番号が進む");
        let note = db.get_track_note("IVE", "I AM").unwrap().unwrap();
        assert_eq!(note.credits_text.as_deref(), Some("Synthesizer: Ryan S. Jhun\nMixed by 구종필"));
        assert_eq!(note.description_ja.as_deref(), Some("原文"), "説明の訳には触らない");
        assert_eq!(credits(&db), before, "Credits（credit_data）には触らない");

        // 消しても説明は残り、両方消えたら行ごと消える
        db.set_track_credits_text("IVE", "I AM", None).unwrap();
        assert_eq!(db.get_track_note("IVE", "I AM").unwrap().unwrap().description.as_deref(), Some("원문"));
        db.set_track_description("IVE", "I AM", None).unwrap();
        assert!(db.get_track_note("IVE", "I AM").unwrap().is_none());
    }

    #[test]
    fn credit_name_map_from_the_old_parser_is_dropped() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE credit_name_map (written_key TEXT PRIMARY KEY, name TEXT NOT NULL);").unwrap();
        let db = Database { conn };
        db.migrate_rename_tables().unwrap();
        db.init_schema().unwrap();
        assert!(!db.has_table("credit_name_map").unwrap());
    }

    #[test]
    fn old_database_without_track_note_reads_as_none() {
        let dir = std::env::temp_dir().join(format!("kpop-note-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.db");
        let _ = std::fs::remove_file(&path);
        Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE credit_data (id INTEGER PRIMARY KEY, artist TEXT, track TEXT);")
            .unwrap();

        let db = Database::open_readonly(&path).unwrap();
        assert!(db.get_track_note("IVE", "I AM").unwrap().is_none());
        drop(db);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn translation_follows_the_description() {
        let db = db_with_song();
        db.set_track_description("IVE", "I AM", Some("원문")).unwrap();
        assert_eq!(
            db.untranslated_descriptions().unwrap(),
            vec![("IVE".to_string(), "I AM".to_string(), "원문".to_string())]
        );

        assert!(db.set_description_ja("IVE", "I AM", "원문", "原文").unwrap());
        assert!(db.untranslated_descriptions().unwrap().is_empty());
        let note = db.get_track_note("IVE", "I AM").unwrap().unwrap();
        assert_eq!(note.description_ja.as_deref(), Some("原文"));

        // 同じ文章で保存し直しただけなら訳は残す
        db.set_track_description("IVE", "I AM", Some("원문")).unwrap();
        let note = db.get_track_note("IVE", "I AM").unwrap().unwrap();
        assert_eq!(note.description_ja.as_deref(), Some("原文"));

        // 書き換えたら訳は消え、訳し直す対象に戻る。前の文章の訳は入れない
        db.set_track_description("IVE", "I AM", Some("새 원문")).unwrap();
        let note = db.get_track_note("IVE", "I AM").unwrap().unwrap();
        assert_eq!(note.description_ja, None);
        assert!(!db.set_description_ja("IVE", "I AM", "원문", "原文").unwrap());
        assert_eq!(db.untranslated_descriptions().unwrap().len(), 1);

        // 説明を消したら行ごと消える（訳だけ残らない）
        assert!(db.set_description_ja("IVE", "I AM", "새 원문", "新しい原文").unwrap());
        db.set_track_description("IVE", "I AM", None).unwrap();
        assert!(db.get_track_note("IVE", "I AM").unwrap().is_none());
    }

    #[test]
    fn track_note_without_description_ja_is_migrated() {
        let dir = std::env::temp_dir().join(format!("kpop-note-ja-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("before-ja.db");
        let _ = std::fs::remove_file(&path);
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE track_note (artist TEXT NOT NULL, track TEXT NOT NULL, description TEXT,
                   credits_text TEXT, updated_at DATETIME DEFAULT CURRENT_TIMESTAMP, PRIMARY KEY (artist, track));
                 INSERT INTO track_note (artist, track, description) VALUES ('NMIXX', 'Heavy Serenade', '원문');",
            )
            .unwrap();

        // 読み取り専用（マイグレーションしない）でも読める
        let db = Database::open_readonly(&path).unwrap();
        let note = db.get_track_note("NMIXX", "Heavy Serenade").unwrap().unwrap();
        assert_eq!((note.description.as_deref(), note.description_ja), (Some("원문"), None));
        drop(db);

        let db = Database::open(&path).unwrap();
        assert_eq!(db.untranslated_descriptions().unwrap().len(), 1);
        assert!(db.set_description_ja("NMIXX", "Heavy Serenade", "원문", "原文").unwrap());
        drop(db);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod genre_tests {
    use super::*;

    /// IVE - I AM（BPM などの TrackData あり）と IVE - Kitsch（TrackData なし）
    fn db_with_songs() -> Database {
        let db = Database::open(":memory:").unwrap();
        for (track, date) in [("I AM", "2023-04-10"), ("Kitsch", "2023-03-27")] {
            let mut song = CreditData::new("IVE".into(), track.into());
            song.date = Some(date.into());
            song.role = Some("composer".into());
            song.name = Some("Ryan S. Jhun".into());
            db.insert_song(&song).unwrap();
        }
        let mut td = TrackData::new("I AM".into(), "IVE".into());
        td.bpm = Some("122".into());
        td.is_title = true;
        td.genres = Some(vec!["Pop".into()]);
        db.upsert_song_add(&td).unwrap();
        db
    }

    #[test]
    fn genres_are_changed_without_touching_the_rest_of_track_data() {
        let db = db_with_songs();
        let rev = db.rev().unwrap();
        db.set_track_genres("IVE", "I AM", &["Pop".into(), "EDM".into()]).unwrap();
        assert!(db.rev().unwrap() > rev, "TUI の写しに届くよう通し番号が進む");
        let td = db.get_song_add("IVE", "I AM").unwrap().unwrap();
        assert_eq!(td.genres, Some(vec!["Pop".to_string(), "EDM".to_string()]));
        assert_eq!((td.bpm.as_deref(), td.is_title), (Some("122"), true), "ほかの列はそのまま");

        db.set_track_genres("IVE", "I AM", &[]).unwrap();
        let td = db.get_song_add("IVE", "I AM").unwrap().unwrap();
        assert_eq!((td.genres, td.bpm.as_deref()), (None, Some("122")), "空なら消すが行は残す");
    }

    #[test]
    fn genres_make_a_track_data_row_when_there_is_none() {
        let db = db_with_songs();
        db.set_track_genres("IVE", "Kitsch", &[]).unwrap();
        assert!(db.get_song_add("IVE", "Kitsch").unwrap().is_none(), "空なら行を作らない");

        db.set_track_genres("IVE", "Kitsch", &["HIPHOP".into()]).unwrap();
        let td = db.get_song_add("IVE", "Kitsch").unwrap().unwrap();
        assert_eq!(td.genres, Some(vec!["HIPHOP".to_string()]));
        assert!(!td.is_title && !td.is_prerelease && !td.is_aoty && !td.is_soty, "Release などは未設定");
    }

    #[test]
    fn songs_and_counts_by_genre() {
        let db = db_with_songs();
        db.set_track_genres("IVE", "Kitsch", &["HIPHOP".into(), "Pop".into()]).unwrap();
        // 同じ曲が別の日付でも入っている（View > TrackData では2行）
        let mut again = CreditData::new("IVE".into(), "Kitsch".into());
        again.date = Some("2023-04-10".into());
        again.role = Some("lyricist".into());
        again.name = Some("Someone".into());
        db.insert_song(&again).unwrap();

        let tracks = |g: &str| db.genre_songs(g).unwrap().into_iter().map(|t| t.track).collect::<Vec<_>>();
        assert_eq!(tracks("Pop"), ["Kitsch", "I AM"], "View > TrackData と同じ並びで、同じ曲は1回");
        assert_eq!(tracks("HIPHOP"), ["Kitsch"]);
        assert!(tracks("pop").is_empty(), "名前は書いたままで比べる");

        db.set_genre_description("Ballad", Some("ゆっくり")).unwrap();
        assert_eq!(
            db.genre_counts().unwrap(),
            [("Ballad".to_string(), 0), ("HIPHOP".to_string(), 1), ("Pop".to_string(), 2)],
            "説明だけのジャンルも 0 曲で入る"
        );
        db.set_genre_info("HIPHOP", Some("1970年代"), Some("米国"), None).unwrap();
        let summary = |genre: &str, songs, has_note, era: Option<&str>, region: Option<&str>| GenreSummary {
            genre: genre.to_string(),
            songs,
            has_note,
            era: era.map(String::from),
            region: region.map(String::from),
            kind: None,
        };
        assert_eq!(
            db.genre_summaries().unwrap(),
            [
                summary("Pop", 2, false, None, None),
                summary("HIPHOP", 1, false, Some("1970年代"), Some("米国")),
                summary("Ballad", 0, true, None, None),
            ],
            "View > Genre は曲の多い順で、説明があるか（時期などだけなら false）と時期・地域・種類も付く"
        );
    }

    #[test]
    fn genre_description_is_saved_and_cleared() {
        let db = db_with_songs();
        assert!(db.get_genre_note("Pop").unwrap().is_none());

        let rev = db.rev().unwrap();
        db.set_genre_description("Pop", Some("# Pop\n明るい")).unwrap();
        assert!(db.rev().unwrap() > rev, "TUI の写しに届くよう通し番号が進む");
        assert_eq!(db.get_genre_note("Pop").unwrap().unwrap().description.as_deref(), Some("# Pop\n明るい"));
        assert_eq!(db.genre_note_names().unwrap(), ["Pop"]);

        let rev = db.rev().unwrap();
        db.set_genre_description("Pop", Some("# Pop\n明るい")).unwrap();
        assert_eq!(db.rev().unwrap(), rev, "同じ文章で保存し直しただけなら書き込まない");

        db.set_genre_description("Pop", None).unwrap();
        assert!(db.get_genre_note("Pop").unwrap().is_none());
    }

    #[test]
    fn genre_info_lives_beside_the_description() {
        let db = db_with_songs();
        db.set_genre_description("Pop", Some("明るい")).unwrap();

        let rev = db.rev().unwrap();
        db.set_genre_info("Pop", Some("1950年代〜"), Some("米国・英国"), Some("ポピュラー音楽")).unwrap();
        assert!(db.rev().unwrap() > rev, "TUI の写しに届くよう通し番号が進む");
        let note = db.get_genre_note("Pop").unwrap().unwrap();
        assert_eq!(note.description.as_deref(), Some("明るい"), "説明には触らない");
        assert_eq!(
            (note.era.as_deref(), note.region.as_deref(), note.kind.as_deref()),
            (Some("1950年代〜"), Some("米国・英国"), Some("ポピュラー音楽"))
        );

        let rev = db.rev().unwrap();
        db.set_genre_info("Pop", Some("1950年代〜"), Some("米国・英国"), Some("ポピュラー音楽")).unwrap();
        assert_eq!(db.rev().unwrap(), rev, "同じ値で保存し直しただけなら書き込まない");

        // 説明を消しても時期などが残っていれば行は残る
        db.set_genre_description("Pop", None).unwrap();
        let note = db.get_genre_note("Pop").unwrap().unwrap();
        assert_eq!((note.description, note.era.as_deref()), (None, Some("1950年代〜")));
        assert_eq!(db.genre_note_names().unwrap(), ["Pop"]);

        db.set_genre_info("Pop", None, Some("米国"), None).unwrap();
        let note = db.get_genre_note("Pop").unwrap().unwrap();
        assert_eq!((note.era, note.region.as_deref(), note.kind), (None, Some("米国"), None), "None の欄は消える");

        // 全部消えたら行ごと消える。もともと無い行に全部空を書いても行は作らない
        db.set_genre_info("Pop", None, None, None).unwrap();
        assert!(db.get_genre_note("Pop").unwrap().is_none());
        let rev = db.rev().unwrap();
        db.set_genre_info("HIPHOP", None, None, None).unwrap();
        assert_eq!(db.rev().unwrap(), rev);
        assert!(db.get_genre_note("HIPHOP").unwrap().is_none());
    }

    #[test]
    fn rename_genre_rewrites_songs_and_moves_the_note() {
        let db = db_with_songs();
        let set = |track: &str, genres: &[&str]| {
            let genres: Vec<String> = genres.iter().map(|g| g.to_string()).collect();
            db.set_track_genres("IVE", track, &genres).unwrap();
        };
        let genres_of = |track: &str| db.get_song_add("IVE", track).unwrap().unwrap().genres.unwrap_or_default();
        set("I AM", &["Pop", "HIPHOP"]);
        set("Kitsch", &["Pop"]);
        db.set_genre_description("Pop", Some("明るい")).unwrap();
        db.set_genre_info("Pop", Some("1950年代〜"), None, None).unwrap();

        let rev = db.rev().unwrap();
        assert_eq!(db.rename_genre("Pop", "KPOP").unwrap(), 2);
        assert!(db.rev().unwrap() > rev, "TUI の写しに届くよう通し番号が進む");
        assert!(db.genre_songs("Pop").unwrap().is_empty());
        assert_eq!(db.genre_songs("KPOP").unwrap().len(), 2);
        assert_eq!(genres_of("I AM"), ["KPOP", "HIPHOP"], "並びはそのまま");
        assert!(db.get_genre_note("Pop").unwrap().is_none());
        let note = db.get_genre_note("KPOP").unwrap().unwrap();
        assert_eq!((note.description.as_deref(), note.era.as_deref()), (Some("明るい"), Some("1950年代〜")));

        // 大文字・小文字だけの変更
        assert_eq!(db.rename_genre("KPOP", "Kpop").unwrap(), 2);
        assert!(db.get_genre_note("Kpop").unwrap().is_some());

        // 既にあるジャンルにまとめる。同じ曲に2つ並ばない
        assert_eq!(db.rename_genre("HIPHOP", "Kpop").unwrap(), 1);
        assert_eq!(genres_of("I AM"), ["Kpop"]);
        assert_eq!(db.genre_songs("Kpop").unwrap().len(), 2);

        // 両方に説明などがあるとまとめず、何も変えない
        set("I AM", &["Kpop", "Rock"]);
        db.set_genre_info("Rock", None, Some("米国"), None).unwrap();
        let rev = db.rev().unwrap();
        assert!(db.rename_genre("Rock", "Kpop").is_err());
        assert_eq!(db.rev().unwrap(), rev);
        assert_eq!(genres_of("I AM"), ["Kpop", "Rock"]);
        assert!(db.get_genre_note("Rock").unwrap().is_some());

        // 同じ名前・無いジャンルは何もしない
        let rev = db.rev().unwrap();
        assert_eq!(db.rename_genre("Kpop", "Kpop").unwrap(), 0);
        assert_eq!(db.rename_genre("NoSuchGenre", "Other").unwrap(), 0);
        assert_eq!(db.rev().unwrap(), rev);
    }

    #[test]
    fn genre_note_with_required_description_is_migrated() {
        // 時期・地域・種類を足す前の genre_note（説明が NOT NULL）
        let path = std::env::temp_dir().join(format!("kpop-genre-note-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let db = Database::open(&path).unwrap();
            db.conn
                .execute_batch(
                    "DROP TABLE genre_note;
                     CREATE TABLE genre_note (genre TEXT PRIMARY KEY, description TEXT NOT NULL,
                         updated_at DATETIME DEFAULT CURRENT_TIMESTAMP);
                     INSERT INTO genre_note (genre, description, updated_at) VALUES ('Pop', '明るい', '2026-12-19 08:59:32');",
                )
                .unwrap();
        }
        let db = Database::open(&path).unwrap();
        let note = db.get_genre_note("Pop").unwrap().unwrap();
        assert_eq!(note.description.as_deref(), Some("明るい"));
        assert_eq!(note.updated_at.as_deref(), Some("2026-12-19 08:59:32"), "書いた日時はそのまま");

        // 説明の無い行を置けて、作り直した表でも通し番号が進む
        let rev = db.rev().unwrap();
        db.set_genre_info("Rock", Some("1950年代"), None, None).unwrap();
        assert!(db.rev().unwrap() > rev);
        assert_eq!(db.get_genre_note("Rock").unwrap().unwrap().description, None);
        drop(db);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn old_database_without_genre_note_reads_as_none() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE credit_data (id INTEGER PRIMARY KEY, artist TEXT, label TEXT, date TEXT, album TEXT,
                 track TEXT, role TEXT, name TEXT, count INTEGER, created_at TEXT);
             CREATE TABLE track_data (id INTEGER PRIMARY KEY, track TEXT, artist TEXT, duration INTEGER, bpm TEXT,
                 spotify TEXT, is_title BOOLEAN, is_prerelease BOOLEAN, is_aoty BOOLEAN, is_soty BOOLEAN, genres TEXT);
             CREATE TABLE artist_data (id INTEGER PRIMARY KEY, artist TEXT, label TEXT, memo TEXT, sort_order INTEGER);",
        )
        .unwrap();
        let db = Database { conn };
        assert!(db.get_genre_note("Pop").unwrap().is_none());
        assert!(db.genre_note_names().unwrap().is_empty());
        assert!(db.genre_counts().unwrap().is_empty());
    }
}
