//! 曲ごとの再生回数（ViewTrackData の Plays 列、SearchTrack の Plays 枠）。
//!
//! 過去分は Spotify のデータダウンロード（拡張ストリーミング再生履歴）、それ以降は ListenBrainz
//! （ListenBrainz の Spotify 連携と、YouTube を送る Chrome の Web Scrobbler）から数える。
//! 2026-11 までは Last.fm の scrobble を取っていたが、2026-12 から API の読み取りが Pro 必須になったので
//! 取り込みを止めた（取り込み済みの分はそのまま数える）。
//! 取り込み元どうしで同じ再生が入る期間があるので、各取り込み元は前の取り込み元の最後の再生より
//! 後だけを数える（SOURCES）。
//!
//! 生の再生ログは kpop.db ではなく plays.db に置く。全期間の履歴は大きく、終了時の SQL ダンプ
//! （kpop-tui-data への push）に毎回載ってしまうため。データダウンロードと ListenBrainz から
//! 作り直せる派生データなので、バックアップはしない。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, Result};
use regex::Regex;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::models::TrackData;

/// データダウンロードで1回と数える最短の再生時間。Spotify 自身が1再生と数えるのと同じ30秒
const MIN_MS_PLAYED: i64 = 30_000;

const SOURCE_SPOTIFY: &str = "spotify";
/// 2026-11 までの分。もう取り込まない
const SOURCE_LASTFM: &str = "lastfm";
const SOURCE_LISTENBRAINZ: &str = "listenbrainz";

/// 取り込み元を古い順に。各取り込み元の再生は、これより前の取り込み元の最後の再生より後だけ数える
/// （データダウンロードは後からまとめて取り込むので、その期間の scrobble と重なる）
const SOURCES: [&str; 3] = [SOURCE_SPOTIFY, SOURCE_LASTFM, SOURCE_LISTENBRAINZ];

const LISTENBRAINZ_API: &str = "https://api.listenbrainz.org/1/user";
/// listens の1回の上限
const LISTENBRAINZ_PAGE_LIMIT: usize = 1000;
/// 取り込み済みの最新の再生から、これだけさかのぼって取り直す。Spotify 連携の再生は数時間遅れて
/// 届くことがあり、その間に Web Scrobbler の新しい再生が先に届くと、時刻だけでは取りこぼすため。
/// 取り直した分は UNIQUE で捨てる
const LISTENBRAINZ_LOOKBACK_SECS: i64 = 24 * 60 * 60;
/// ListenBrainz に連打しない
const LISTENBRAINZ_INTERVAL: Duration = Duration::from_millis(250);

/// 再生1回分
#[derive(Debug, Clone, PartialEq)]
pub struct Play {
    /// 再生を始めた時刻（UNIX秒）。scrobble の時刻に合わせて開始時刻で持つ
    pub played_at: i64,
    pub artist: String,
    pub track: String,
    /// Spotify のトラックID。Last.fm 由来と YouTube の scrobble は名前しかないので None
    pub spotify_id: Option<String>,
    /// 聴いた時間（ミリ秒）。scrobble は None（scrobble された時点で1回）
    pub ms_played: Option<i64>,
}

impl Play {
    /// 1回と数えるか。データダウンロードの30秒未満の再生は数えず、名前の対応を覚えるのにだけ使う
    pub fn is_counted(&self) -> bool {
        self.ms_played.is_none_or(|ms| ms >= MIN_MS_PLAYED)
    }
}

/// TrackData の (artist, track)
pub type TrackKey = (String, String);

/// play_log の1行そのまま（サーバーから TUI に写すとき）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayRow {
    pub rowid: i64,
    pub source: String,
    pub played_at: i64,
    pub artist: String,
    pub track: String,
    pub spotify_id: Option<String>,
    pub ms_played: Option<i64>,
}

pub struct PlayDb {
    conn: Connection,
}

impl PlayDb {
    /// 再生ログのDBを開く（なければ作成）
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        let conn = Connection::open(path).context("Failed to open plays database")?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS play_log (
                source TEXT NOT NULL,
                played_at INTEGER NOT NULL,
                artist TEXT NOT NULL,
                track TEXT NOT NULL,
                spotify_id TEXT,
                ms_played INTEGER,
                UNIQUE(source, played_at, artist, track)
            );",
        )?;
        Ok(Self { conn })
    }

    /// 再生ログのDBを読み取り専用で開く（ブラウザ版を写しの横で動かすとき。書き込むのは TUI だけ）
    pub fn open_readonly<P: AsRef<Path>>(path: P) -> Result<Self> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .context("Failed to open plays database (read-only)")?;
        conn.busy_timeout(Duration::from_secs(5))?;
        Ok(Self { conn })
    }

    /// データダウンロードの再生を追加する。取り込み済みの再生は飛ばす。戻り値は新しく入った件数
    pub fn insert_spotify(&self, plays: &[Play]) -> Result<usize> {
        self.insert(SOURCE_SPOTIFY, plays)
    }

    /// ListenBrainz の再生を追加する。取り込み済みの再生は飛ばす。戻り値は新しく入った件数
    pub fn insert_listenbrainz(&self, plays: &[Play]) -> Result<usize> {
        self.insert(SOURCE_LISTENBRAINZ, plays)
    }

    fn insert(&self, source: &str, plays: &[Play]) -> Result<usize> {
        let tx = self.conn.unchecked_transaction()?;
        let mut inserted = 0;
        {
            let mut stmt = tx.prepare(
                "INSERT OR IGNORE INTO play_log (source, played_at, artist, track, spotify_id, ms_played)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for p in plays {
                inserted += stmt.execute(params![
                    source,
                    p.played_at,
                    p.artist,
                    p.track,
                    p.spotify_id,
                    p.ms_played
                ])?;
            }
        }
        tx.commit()?;
        Ok(inserted)
    }

    /// 取り込み済みの ListenBrainz の最新時刻。次の同期はここを目安に取りに行く
    pub fn last_listenbrainz_at(&self) -> Result<Option<i64>> {
        Ok(self.conn.query_row(
            "SELECT MAX(played_at) FROM play_log WHERE source = ?1",
            params![SOURCE_LISTENBRAINZ],
            |row| row.get(0),
        )?)
    }

    /// 再生ログの状態（件数と最後の rowid）。再生が増えると変わるので、数え直しが要るかの判定に使う
    pub fn version(&self) -> Result<(i64, i64)> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*), COALESCE(MAX(rowid), 0) FROM play_log",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    /// rowid が after より後の再生を、rowid 順に limit 件まで（TUI に写す分）
    pub fn rows_after(&self, after: i64, limit: usize) -> Result<Vec<PlayRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT rowid, source, played_at, artist, track, spotify_id, ms_played
             FROM play_log WHERE rowid > ?1 ORDER BY rowid LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![after, limit as i64], |row| {
            Ok(PlayRow {
                rowid: row.get(0)?,
                source: row.get(1)?,
                played_at: row.get(2)?,
                artist: row.get(3)?,
                track: row.get(4)?,
                spotify_id: row.get(5)?,
                ms_played: row.get(6)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
    }

    /// rowid が upto 以下の再生の件数。TUI の写しがサーバーと食い違っていないかの確かめに使う
    pub fn count_upto(&self, upto: i64) -> Result<i64> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM play_log WHERE rowid <= ?1", [upto], |row| row.get(0))?)
    }

    /// サーバーから写した再生を、サーバーと同じ rowid で入れる。戻り値は新しく入った件数
    pub fn insert_rows(&self, rows: &[PlayRow]) -> Result<usize> {
        let tx = self.conn.unchecked_transaction()?;
        let mut inserted = 0;
        {
            let mut stmt = tx.prepare(
                "INSERT OR IGNORE INTO play_log (rowid, source, played_at, artist, track, spotify_id, ms_played)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for r in rows {
                inserted += stmt.execute(params![
                    r.rowid,
                    r.source,
                    r.played_at,
                    r.artist,
                    r.track,
                    r.spotify_id,
                    r.ms_played
                ])?;
            }
        }
        tx.commit()?;
        Ok(inserted)
    }

    /// 再生ログを空にする（写しがサーバーと食い違っていたときに取り直す前）
    pub fn clear(&self) -> Result<()> {
        self.conn.execute("DELETE FROM play_log", [])?;
        Ok(())
    }

    /// play_counts の数え直しが要るかの判定用。再生ログの状態（version）と、
    /// 再生との突き合わせに使う TrackData の項目（artist, track, spotify）から作る
    pub fn counts_key(&self, tracks: &[TrackData]) -> Result<u64> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        self.version()?.hash(&mut h);
        for t in tracks {
            (&t.artist, &t.track, &t.spotify).hash(&mut h);
        }
        Ok(h.finish())
    }

    /// TrackData の (artist, track) ごとの再生回数。再生の無い曲は入らない
    pub fn play_counts(&self, tracks: &[TrackData]) -> Result<HashMap<TrackKey, i64>> {
        Ok(Matcher::new(tracks).count(&self.groups()?))
    }

    /// 1曲の月ごとの再生回数（"YYYY-MM" → 回数。月はローカル時刻で区切る）。再生の無い月は入らない。
    /// 突き合わせは play_counts と同じ（tracks は TrackData の全曲）
    pub fn monthly_plays(&self, tracks: &[TrackData], key: &TrackKey) -> Result<BTreeMap<String, i64>> {
        let groups = self.groups()?;
        let mut stmt = self.conn.prepare(&format!(
            "SELECT strftime('%Y-%m', played_at, 'unixepoch', 'localtime'), COUNT(*)
             FROM play_log
             WHERE artist = ?2 AND track = ?3 AND spotify_id IS ?4
               AND (ms_played IS NULL OR ms_played >= ?1)
               AND {}
             GROUP BY 1",
            counted_sources_sql()
        ))?;

        let mut months = BTreeMap::new();
        for (g, keys) in groups.iter().zip(Matcher::new(tracks).resolve(&groups)) {
            if !keys.contains(&key) {
                continue;
            }
            let rows = stmt.query_map(
                params![MIN_MS_PLAYED, g.artist, g.track, g.spotify_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )?;
            for row in rows {
                let (month, n) = row?;
                *months.entry(month).or_default() += n;
            }
        }
        Ok(months)
    }

    /// 再生を (artist, track, spotify_id) ごとにまとめる。count は数える再生（Play::is_counted）の数。
    /// scrobble は前の取り込み元の最後の再生より後だけ（counted_sources_sql）
    fn groups(&self) -> Result<Vec<PlayGroup>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT artist, track, spotify_id,
                    COUNT(CASE WHEN ms_played IS NULL OR ms_played >= ?1 THEN 1 END)
             FROM play_log
             WHERE {}
             GROUP BY artist, track, spotify_id",
            counted_sources_sql()
        ))?;
        let rows = stmt.query_map(params![MIN_MS_PLAYED], |row| {
            Ok(PlayGroup {
                artist: row.get(0)?,
                track: row.get(1)?,
                spotify_id: row.get(2)?,
                count: row.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }
}

/// 数える再生の条件（SOURCES）。各取り込み元は、それより前の取り込み元の最後の再生より後だけ
fn counted_sources_sql() -> String {
    let conds: Vec<String> = SOURCES
        .iter()
        .enumerate()
        .map(|(i, source)| {
            if i == 0 {
                return format!("source = '{source}'");
            }
            let earlier: Vec<String> = SOURCES[..i].iter().map(|s| format!("'{s}'")).collect();
            format!(
                "(source = '{source}' AND played_at > COALESCE(
                    (SELECT MAX(played_at) FROM play_log WHERE source IN ({})), -1))",
                earlier.join(", ")
            )
        })
        .collect();
    format!("({})", conds.join(" OR "))
}

/// 同じ名前・IDの再生をまとめたもの
#[derive(Debug, Clone)]
struct PlayGroup {
    artist: String,
    track: String,
    spotify_id: Option<String>,
    /// 数える再生の数。30秒未満しか無ければ 0（名前の対応を覚えるのにだけ使う）
    count: i64,
}

// ========== 再生と TrackData の突き合わせ ==========

/// "(feat. X)" "[feat. X]" "(Prod. X)" と末尾の " feat. X"。表記が揺れるので外して比べる
static FEAT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s*[\(\[]\s*(feat|ft|prod|with)\b[^\)\]]*[\)\]]|\s+(feat|ft)\.\s.*$").unwrap()
});
/// "JIKJIN - KR ver.-" のような韓国語版の印。DB は韓国語版しか持たない
static KR_VER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s+-\s+(kr|kor|korean)\.?\s*ver.*$").unwrap());
/// 括弧内の末尾の "Ver."。Genius は "(Baila Ver.)"、Spotify は "(Baila)" と書くことがある
static VER_SUFFIX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s+ver(?:\.|sion)?\s*([\)\]])").unwrap());
static PAREN_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\(\[]([^\)\]]*)[\)\]]").unwrap());
/// "(Remix)" "(Inst.)" のような版違いの印。これが付く曲は括弧を外して比べない（別の曲として数える）
static VERSION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(remix|mix|inst|instrumental|sped|slowed|acoustic|live|edit|unplugged|ver|version|english|eng|japanese|jp|remaster|remastered|cover|demo|acapella)\b",
    )
    .unwrap()
});
/// 連名の区切り。Spotify は "aespa, Ty Dolla $ign"、Genius は "NMIXX & Anderson .Paak"
static ARTIST_SPLIT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s*(?:&|,|×|\s+x\s+|\s+with\s+)\s*").unwrap());

/// 比較用に潰す。大文字小文字・空白・記号の違いを無視する
fn squash(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 曲名の比較用の候補。
/// Genius は "여우비 (Crush)"、Spotify は "Crush" や "Pocket (YEJI)" のように括弧の付け方が違うので、
/// 括弧の外・中もそれぞれ候補にする
fn title_variants(title: &str) -> HashSet<String> {
    let title = FEAT_RE.replace_all(title, "");
    let title = KR_VER_RE.replace(&title, "");

    let mut out = HashSet::from([
        squash(&title),
        squash(&VER_SUFFIX_RE.replace_all(&title, "$1")),
    ]);
    let inners: Vec<&str> = PAREN_RE
        .captures_iter(&title)
        .filter_map(|c| c.get(1).map(|m| m.as_str()))
        .collect();
    if !inners.iter().any(|s| VERSION_RE.is_match(s)) {
        out.insert(squash(&PAREN_RE.replace_all(&title, "")));
        out.extend(inners.iter().map(|s| squash(s)));
    }
    out.remove("");
    out
}

/// アーティスト名の比較用の候補。
/// "YEJI & ITZY" "V8 (VERNON & THE 8)" "KEY (SHINee)" のような連名・括弧書きを、1人ずつにも分ける
fn artist_variants(artist: &str) -> HashSet<String> {
    let mut pieces = vec![artist.to_string(), PAREN_RE.replace_all(artist, " ").into_owned()];
    pieces.extend(
        PAREN_RE
            .captures_iter(artist)
            .filter_map(|c| c.get(1).map(|m| m.as_str().to_string())),
    );

    let mut out = HashSet::new();
    for piece in &pieces {
        out.insert(squash(piece));
        out.extend(ARTIST_SPLIT_RE.split(piece).map(squash));
    }
    out.remove("");
    out
}

/// Spotify URL（https://open.spotify.com/track/<id>?si=...）からトラックIDを取り出す
fn spotify_track_id(url: &str) -> Option<&str> {
    let id = url.split("/track/").nth(1)?.split(['?', '/']).next()?;
    (!id.is_empty()).then_some(id)
}

struct Matcher {
    /// Spotify のトラックID → TrackData。BPM 取得の取り違えで、別の曲の行に同じ URL が入っていることがある
    by_id: HashMap<String, Vec<TrackKey>>,
    /// (アーティスト候補, 曲名候補) → TrackData
    by_name: HashMap<(String, String), Vec<TrackKey>>,
}

impl Matcher {
    fn new(tracks: &[TrackData]) -> Self {
        let mut by_id: HashMap<String, Vec<TrackKey>> = HashMap::new();
        let mut by_name: HashMap<(String, String), Vec<TrackKey>> = HashMap::new();
        for t in tracks {
            let key = (t.artist.clone(), t.track.clone());
            if let Some(id) = t.spotify.as_deref().and_then(spotify_track_id) {
                by_id.entry(id.to_string()).or_default().push(key.clone());
            }
            let titles = title_variants(&t.track);
            for a in artist_variants(&t.artist) {
                for title in &titles {
                    let keys = by_name.entry((a.clone(), title.clone())).or_default();
                    if !keys.contains(&key) {
                        keys.push(key.clone());
                    }
                }
            }
        }
        Self { by_id, by_name }
    }

    fn count(&self, groups: &[PlayGroup]) -> HashMap<TrackKey, i64> {
        let mut counts: HashMap<TrackKey, i64> = HashMap::new();
        for (g, keys) in groups.iter().zip(self.resolve(groups)) {
            for key in keys {
                *counts.entry(key.clone()).or_default() += g.count;
            }
        }
        counts
    }

    /// まとまりごとに、どの TrackData の再生か。数える再生の無いまとまり（count == 0）は空
    fn resolve(&self, groups: &[PlayGroup]) -> Vec<Vec<&TrackKey>> {
        // IDで決まった再生から、Spotify 側の名前 → TrackData の対応を覚える。
        // ソロ曲がグループ名義で出ている（LEESEO "Super ICY" → IVE "Super ICY (LEESEO Solo)"）など
        // 名前では合わない曲も、Last.fm（名前しか無い）や別IDの同じ曲で数えられるようにするため。
        // 連名の曲は先頭の名義になる（KISS OF LIFE "Superpower" → VALORANT "SUPERPOWER"）。
        // DB の ID では30秒未満しか聴いていないこともあるので、数えない再生からも覚える
        let by_id: Vec<Vec<&TrackKey>> = groups.iter().map(|g| self.lookup_by_id(g)).collect();
        let mut learned: HashMap<(String, String), &[&TrackKey]> = HashMap::new();
        for (g, keys) in groups.iter().zip(&by_id) {
            if !keys.is_empty() {
                learned.insert((squash(&g.artist), squash(&g.track)), keys);
            }
        }

        groups
            .iter()
            .zip(&by_id)
            .map(|(g, id_keys)| {
                if g.count == 0 {
                    Vec::new()
                } else if !id_keys.is_empty() {
                    id_keys.clone()
                } else if let Some(keys) = learned.get(&(squash(&g.artist), squash(&g.track))) {
                    keys.to_vec()
                } else {
                    self.lookup_by_name(&g.artist, &g.track)
                }
            })
            .collect()
    }

    /// IDで引く。同じ URL が複数の行に入っているときは、名前も合う行に絞る
    /// （合う行が無ければ、同じ曲が別名義で2行あるとみなして全部）
    fn lookup_by_id(&self, g: &PlayGroup) -> Vec<&TrackKey> {
        let Some(keys) = g.spotify_id.as_ref().and_then(|id| self.by_id.get(id)) else {
            return Vec::new();
        };
        if keys.len() == 1 {
            return keys.iter().collect();
        }
        let by_name = self.lookup_by_name(&g.artist, &g.track);
        let narrowed: Vec<&TrackKey> = keys.iter().filter(|k| by_name.contains(k)).collect();
        if narrowed.is_empty() {
            keys.iter().collect()
        } else {
            narrowed
        }
    }

    /// 名前で引く。同じ曲が DB に別名義で2行あるときは両方に数える
    fn lookup_by_name(&self, artist: &str, track: &str) -> Vec<&TrackKey> {
        let titles = title_variants(track);
        let mut out: Vec<&TrackKey> = Vec::new();
        for a in artist_variants(artist) {
            for title in &titles {
                for key in self.by_name.get(&(a.clone(), title.clone())).into_iter().flatten() {
                    if !out.contains(&key) {
                        out.push(key);
                    }
                }
            }
        }
        out
    }
}

// ========== Spotify のデータダウンロード ==========

/// データダウンロードを読んだ結果
pub struct SpotifyHistory {
    /// 曲の再生。30秒未満も含む（Play::is_counted で数えるものを選ぶ）
    pub plays: Vec<Play>,
    pub files: usize,
    /// 読んだ行数（ポッドキャスト・30秒未満も含む）
    pub rows: usize,
}

/// Spotify のデータダウンロード（拡張ストリーミング再生履歴）を読む。
/// path はフォルダ（中の Streaming_History_Audio_*.json をすべて読む）か、JSON ファイル1つ
pub fn read_spotify_history(path: &Path) -> Result<SpotifyHistory> {
    let files = if path.is_dir() {
        let mut files = Vec::new();
        collect_history_files(path, &mut files)?;
        files.sort();
        files
    } else {
        vec![path.to_path_buf()]
    };
    if files.is_empty() {
        anyhow::bail!("No Streaming_History_Audio_*.json in {}", path.display());
    }

    let mut history = SpotifyHistory { plays: Vec::new(), files: files.len(), rows: 0 };
    for file in &files {
        let body = std::fs::read_to_string(file)
            .with_context(|| format!("Failed to read {}", file.display()))?;
        let rows: Vec<serde_json::Value> = serde_json::from_str(&body)
            .with_context(|| format!("Failed to parse {}", file.display()))?;
        history.rows += rows.len();
        history.plays.extend(rows.iter().filter_map(parse_history_row));
    }
    Ok(history)
}

fn collect_history_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(dir).with_context(|| format!("Failed to read {}", dir.display()))? {
        let path = entry?.path();
        if path.is_dir() {
            collect_history_files(&path, out)?;
            continue;
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.starts_with("Streaming_History_Audio") && name.ends_with(".json") {
            out.push(path);
        }
    }
    Ok(())
}

/// 1行を Play に変換する。ポッドキャスト（曲名が null）は飛ばす
fn parse_history_row(row: &serde_json::Value) -> Option<Play> {
    let ms_played = row["ms_played"].as_i64()?;
    let track = row["master_metadata_track_name"].as_str()?;
    let artist = row["master_metadata_album_artist_name"].as_str()?;
    // ts は再生が終わった時刻
    let ended = chrono::DateTime::parse_from_rfc3339(row["ts"].as_str()?).ok()?;

    Some(Play {
        played_at: ended.timestamp() - ms_played / 1000,
        artist: artist.to_string(),
        track: track.to_string(),
        spotify_id: row["spotify_track_uri"]
            .as_str()
            .and_then(|uri| uri.strip_prefix("spotify:track:"))
            .map(|id| id.to_string()),
        ms_played: Some(ms_played),
    })
}

// ========== ListenBrainz ==========

/// ListenBrainz から取った再生
pub struct ListenBrainzUpdate {
    /// ListenBrainz 側の再生の件数。次の同期で、変わっていなければ再生を取りに行かない
    pub count: u64,
    pub plays: Vec<Play>,
}

/// ListenBrainz の再生を取る。件数が known_count から変わっていなければ None（再生は取りに行かない）。
/// 取るのは latest（取り込み済みの最新の再生）の少し前から。None なら全件
pub fn fetch_listenbrainz(
    user: &str,
    known_count: Option<u64>,
    latest: Option<i64>,
) -> Result<Option<ListenBrainzUpdate>> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("kpop-tui")
        .build()?;
    // https://api.listenbrainz.org/1/user/<user>/<endpoint>（ユーザー名はエンコードされる）
    let url = |endpoint: &str| -> Result<reqwest::Url> {
        let mut url = reqwest::Url::parse(LISTENBRAINZ_API)?;
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("Invalid ListenBrainz URL"))?
            .push(user)
            .push(endpoint);
        Ok(url)
    };

    // 毎回取り直すと重いので、件数（数十バイト）が変わったときだけ再生を取る。
    // 遅れて届いた古い再生も件数には数えられる
    let count = get_listenbrainz(&client, url("listen-count")?, &[])?["payload"]["count"]
        .as_u64()
        .context("Unexpected ListenBrainz response")?;
    if known_count == Some(count) {
        return Ok(None);
    }

    let mut min_ts = latest.map_or(0, |t| t - LISTENBRAINZ_LOOKBACK_SECS);
    let mut plays = Vec::new();
    loop {
        // min_ts を付けると、それより後の再生が古いほうから count 件返る（並びは新しい順）
        let json = get_listenbrainz(
            &client,
            url("listens")?,
            &[("min_ts", min_ts.to_string()), ("count", LISTENBRAINZ_PAGE_LIMIT.to_string())],
        )?;
        let listens = json["payload"]["listens"].as_array().context("Unexpected ListenBrainz response")?;
        plays.extend(listens.iter().filter_map(parse_listen));

        let newest = listens.iter().filter_map(|l| l["listened_at"].as_i64()).max();
        match newest {
            Some(t) if listens.len() >= LISTENBRAINZ_PAGE_LIMIT => min_ts = t,
            _ => break,
        }
        std::thread::sleep(LISTENBRAINZ_INTERVAL);
    }
    Ok(Some(ListenBrainzUpdate { count, plays }))
}

fn get_listenbrainz(
    client: &reqwest::blocking::Client,
    url: reqwest::Url,
    query: &[(&str, String)],
) -> Result<serde_json::Value> {
    let resp = client
        .get(url)
        .query(query)
        .send()
        .map_err(|e| anyhow::anyhow!("Network error: {}", e.without_url()))?;
    let status = resp.status();
    let body = resp.text().map_err(|e| anyhow::anyhow!("Network error: {}", e.without_url()))?;
    let json: serde_json::Value = serde_json::from_str(&body)
        .with_context(|| format!("Failed to parse ListenBrainz response (HTTP {})", status.as_u16()))?;
    if !status.is_success() {
        // 例: 404 {"code":404,"error":"Cannot find user: x"}
        anyhow::bail!("ListenBrainz error {}: {}", status.as_u16(), json["error"].as_str().unwrap_or(""));
    }
    Ok(json)
}

/// listens の1件を Play に変換する
fn parse_listen(listen: &serde_json::Value) -> Option<Play> {
    let listened_at = listen["listened_at"].as_i64()?;
    let meta = &listen["track_metadata"];
    let info = &meta["additional_info"];

    // ListenBrainz の Spotify 連携で入った再生の時刻は聴き終えた時刻。開始時刻に揃える
    // （Web Scrobbler などの scrobble は開始時刻）
    let from_spotify_import =
        info["submission_client"] == "listenbrainz" && info["music_service"] == "spotify.com";
    let played_at = match info["duration_ms"].as_i64() {
        Some(ms) if from_spotify_import => listened_at - ms / 1000,
        _ => listened_at,
    };

    Some(Play {
        played_at,
        artist: meta["artist_name"].as_str()?.to_string(),
        track: meta["track_name"].as_str()?.to_string(),
        // "https://open.spotify.com/track/<id>"
        spotify_id: info["spotify_id"].as_str().and_then(spotify_track_id).map(|id| id.to_string()),
        ms_played: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(artist: &str, title: &str, spotify: Option<&str>) -> TrackData {
        let mut t = TrackData::new(title.to_string(), artist.to_string());
        t.spotify = spotify.map(|s| s.to_string());
        t
    }

    /// Last.fm・ListenBrainz の scrobble
    fn scrobble(at: i64, artist: &str, title: &str) -> Play {
        Play { played_at: at, artist: artist.to_string(), track: title.to_string(), spotify_id: None, ms_played: None }
    }

    /// データダウンロードの再生
    fn listen(at: i64, artist: &str, title: &str, id: &str, ms: i64) -> Play {
        Play { spotify_id: Some(id.to_string()), ms_played: Some(ms), ..scrobble(at, artist, title) }
    }

    fn key(artist: &str, title: &str) -> TrackKey {
        (artist.to_string(), title.to_string())
    }

    fn row(rowid: i64, at: i64) -> PlayRow {
        PlayRow {
            rowid,
            source: SOURCE_LISTENBRAINZ.to_string(),
            played_at: at,
            artist: "IVE".to_string(),
            track: "LOVE DIVE".to_string(),
            spotify_id: None,
            ms_played: None,
        }
    }

    #[test]
    fn replica_gets_rows_after_its_last_rowid_with_the_same_rowids() {
        let server = PlayDb::open(":memory:").unwrap();
        server.insert_listenbrainz(&[scrobble(100, "IVE", "LOVE DIVE"), scrobble(200, "IVE", "LOVE DIVE")]).unwrap();
        let replica = PlayDb::open(":memory:").unwrap();

        let rows = server.rows_after(0, 10).unwrap();
        assert_eq!(rows.iter().map(|r| r.rowid).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(replica.insert_rows(&rows).unwrap(), 2);

        server.insert_listenbrainz(&[scrobble(300, "IVE", "LOVE DIVE")]).unwrap();
        let (count, max) = replica.version().unwrap();
        assert_eq!(server.count_upto(max).unwrap(), count);
        let rows = server.rows_after(max, 10).unwrap();
        assert_eq!(rows, vec![PlayRow { played_at: 300, ..row(3, 0) }]);
        replica.insert_rows(&rows).unwrap();
        assert_eq!(replica.version().unwrap(), server.version().unwrap());
        // 同じ行を2度入れても増えない
        assert_eq!(replica.insert_rows(&rows).unwrap(), 0);
    }

    #[test]
    fn rows_after_pages_by_limit_and_count_upto_spots_a_diverged_replica() {
        let server = PlayDb::open(":memory:").unwrap();
        server.insert_rows(&[row(1, 1), row(2, 2), row(3, 3)]).unwrap();
        assert_eq!(server.rows_after(0, 2).unwrap(), vec![row(1, 1), row(2, 2)]);
        assert_eq!(server.rows_after(2, 2).unwrap(), vec![row(3, 3)]);

        // 手元に、サーバーに無い行がある（写したあとに手元で ListenBrainz を取り込んだなど）
        let replica = PlayDb::open(":memory:").unwrap();
        replica.insert_rows(&[row(1, 1), row(2, 2), row(3, 3), row(4, 4)]).unwrap();
        let (count, max) = replica.version().unwrap();
        assert_ne!(server.count_upto(max).unwrap(), count);
        replica.clear().unwrap();
        assert_eq!(replica.version().unwrap(), (0, 0));
    }

    #[test]
    fn matches_spotify_names_to_genius_names() {
        let m = Matcher::new(&[
            track("xikers", "문제아 (Outsider)", None),
            track("ITZY", "Pocket", None),
            track("YEJI & ITZY", "Pocket", None),
            track("NMIXX & Anderson\u{a0}.Paak", "Caution", None),
            track("aespa", "WDA (Whole Different Animal)", None),
            track("V8\u{a0}(VERNON & THE 8)", "Song", None),
            track("ZICO", "사랑해 (I LOVE YOU)", None),
            track("NMIXX", "O.O Part 1 (Baila Ver.)", None),
        ]);
        let hit = |a: &str, t: &str| m.lookup_by_name(a, t).into_iter().cloned().collect::<Vec<_>>();

        assert_eq!(hit("xikers", "Outsider"), vec![key("xikers", "문제아 (Outsider)")]);
        assert_eq!(hit("NMIXX, Anderson .Paak", "Caution"), vec![key("NMIXX & Anderson\u{a0}.Paak", "Caution")]);
        assert_eq!(
            hit("aespa", "WDA (Whole Different Animal) [feat. G-DRAGON]"),
            vec![key("aespa", "WDA (Whole Different Animal)")]
        );
        assert_eq!(hit("THE 8, Vernon", "Song"), vec![key("V8\u{a0}(VERNON & THE 8)", "Song")]);
        assert_eq!(hit("ZICO", "I LOVE YOU - KR Ver."), vec![key("ZICO", "사랑해 (I LOVE YOU)")]);
        assert_eq!(hit("NMIXX", "O.O Part 1 (Baila)"), vec![key("NMIXX", "O.O Part 1 (Baila Ver.)")]);
        // 同じ曲が別名義で2行あるときは両方
        let mut both = hit("ITZY", "Pocket (YEJI)");
        both.sort();
        assert_eq!(both, vec![key("ITZY", "Pocket"), key("YEJI & ITZY", "Pocket")]);
    }

    #[test]
    fn remixes_are_different_songs() {
        let m = Matcher::new(&[track("Billlie", "ZAP", None), track("ITZY", "Motto", None)]);
        assert!(m.lookup_by_name("Billlie", "ZAP - ultraviolet remix").is_empty());
        assert!(m.lookup_by_name("Billlie", "ZAP (Remix)").is_empty());
        assert!(m.lookup_by_name("ITZY", "Motto - Unplugged Ver.").is_empty());
        assert!(m.lookup_by_name("ITZY", "Motto (Band Ver.)").is_empty());
        // アーティストが違えば同じ曲名でも数えない
        assert!(m.lookup_by_name("Other", "ZAP").is_empty());
    }

    #[test]
    fn learns_names_from_id_matches() {
        let m = Matcher::new(&[track("LEESEO", "Super ICY", Some("https://open.spotify.com/track/ID1?si=x"))]);
        let groups = vec![
            // データダウンロード（IDあり）で、Spotify 側の名前を覚える
            PlayGroup { artist: "IVE".into(), track: "Super ICY (LEESEO Solo)".into(), spotify_id: Some("ID1".into()), count: 3 },
            // Last.fm は名前しか無い
            PlayGroup { artist: "IVE".into(), track: "Super ICY (LEESEO Solo)".into(), spotify_id: None, count: 2 },
        ];
        assert_eq!(m.count(&groups), HashMap::from([(key("LEESEO", "Super ICY"), 5)]));
    }

    #[test]
    fn shared_spotify_url_is_narrowed_by_name() {
        // BPM 取得の取り違えで "like JENNIE" の行に ExtraL の URL が入っている
        let m = Matcher::new(&[
            track("JENNIE", "ExtraL", Some("https://open.spotify.com/track/EXTRAL")),
            track("JENNIE", "like JENNIE", Some("https://open.spotify.com/track/EXTRAL")),
            track("ITZY", "Pocket", Some("https://open.spotify.com/track/POCKET")),
            track("YEJI & ITZY", "Pocket", Some("https://open.spotify.com/track/POCKET")),
        ]);
        let groups = vec![
            PlayGroup { artist: "JENNIE".into(), track: "ExtraL (feat. Doechii)".into(), spotify_id: Some("EXTRAL".into()), count: 5 },
            PlayGroup { artist: "JENNIE".into(), track: "like JENNIE".into(), spotify_id: Some("LIKE".into()), count: 3 },
            // 名前ではどちらにも合わないときは、同じ曲が別名義で2行あるとみなして両方
            PlayGroup { artist: "YEJI".into(), track: "Pocket - YEJI Solo".into(), spotify_id: Some("POCKET".into()), count: 2 },
        ];
        assert_eq!(
            m.count(&groups),
            HashMap::from([
                (key("JENNIE", "ExtraL"), 5),
                (key("JENNIE", "like JENNIE"), 3),
                (key("ITZY", "Pocket"), 2),
                (key("YEJI & ITZY", "Pocket"), 2),
            ])
        );
    }

    #[test]
    fn scrobbles_count_only_after_earlier_sources() {
        let db = PlayDb::open(":memory:").unwrap();
        let tracks = [track("NMIXX", "LOUD", Some("https://open.spotify.com/track/LOUD"))];
        let count = |db: &PlayDb| db.play_counts(&tracks).unwrap()[&key("NMIXX", "LOUD")];

        db.insert(SOURCE_LASTFM, &[scrobble(50, "NMIXX", "LOUD"), scrobble(150, "NMIXX", "LOUD")]).unwrap();
        // データダウンロードが無いうちは Last.fm を全部数える
        assert_eq!(count(&db), 2);

        // 100 までデータダウンロードがあるなら、Last.fm は 150 の1回だけ
        db.insert_spotify(&[listen(10, "NMIXX", "LOUD", "LOUD", 200_000), listen(100, "NMIXX", "LOUD", "LOUD", 200_000)]).unwrap();
        assert_eq!(count(&db), 3);

        // ListenBrainz は Last.fm の最後（150）より後だけ
        db.insert_listenbrainz(&[scrobble(140, "NMIXX", "LOUD"), scrobble(160, "NMIXX", "LOUD")]).unwrap();
        assert_eq!(count(&db), 4);

        // 同じ再生をもう一度入れても増えない
        assert_eq!(db.insert_spotify(&[listen(10, "NMIXX", "LOUD", "LOUD", 200_000)]).unwrap(), 0);
        assert_eq!(db.insert_listenbrainz(&[scrobble(160, "NMIXX", "LOUD")]).unwrap(), 0);
        assert_eq!(db.last_listenbrainz_at().unwrap(), Some(160));

        // 後から 200 までのデータダウンロードを入れたら、それ以前の scrobble は数えない
        db.insert_spotify(&[listen(200, "NMIXX", "LOUD", "LOUD", 200_000)]).unwrap();
        assert_eq!(count(&db), 3);
    }

    #[test]
    fn learns_names_from_short_plays() {
        // 連名の曲は先頭の名義（VALORANT）で出る。DB の ID では30秒未満しか聴いていない
        let db = PlayDb::open(":memory:").unwrap();
        let tracks = [
            track("KISS OF LIFE", "Superpower", Some("https://open.spotify.com/track/DB")),
            track("NMIXX", "LOUD", Some("https://open.spotify.com/track/LOUD")),
        ];
        db.insert_spotify(&[
            listen(10, "VALORANT", "SUPERPOWER", "DB", 5_000),
            listen(20, "VALORANT", "SUPERPOWER", "SINGLE", 200_000),
            listen(30, "VALORANT", "SUPERPOWER", "ALBUM", 200_000),
            listen(40, "NMIXX", "LOUD", "LOUD", 5_000),
        ])
        .unwrap();
        // 30秒未満しか無い曲は空欄のまま（0 と出さない）
        assert_eq!(
            db.play_counts(&tracks).unwrap(),
            HashMap::from([(key("KISS OF LIFE", "Superpower"), 2)])
        );
    }

    #[test]
    fn monthly_plays_of_one_track() {
        let db = PlayDb::open(":memory:").unwrap();
        let tracks = [
            track("LEESEO", "Super ICY", Some("https://open.spotify.com/track/ICY")),
            track("NMIXX", "LOUD", Some("https://open.spotify.com/track/LOUD")),
        ];
        // 月の真ん中の正午（UTC）。どのタイムゾーンでも同じ月になる
        let at = |y, m| {
            chrono::NaiveDate::from_ymd_opt(y, m, 15).unwrap().and_hms_opt(12, 0, 0).unwrap().and_utc().timestamp()
        };
        db.insert_spotify(&[
            listen(at(2025, 3), "IVE", "Super ICY (LEESEO Solo)", "ICY", 200_000),
            listen(at(2025, 3) + 600, "IVE", "Super ICY (LEESEO Solo)", "ICY", 200_000),
            // 30秒未満は数えない
            listen(at(2025, 4), "IVE", "Super ICY (LEESEO Solo)", "ICY", 5_000),
            listen(at(2026, 1), "NMIXX", "LOUD", "LOUD", 200_000),
        ])
        .unwrap();
        // scrobble は名前しか無いが、データダウンロードで覚えた名前で数える
        db.insert_listenbrainz(&[scrobble(at(2026, 2), "IVE", "Super ICY (LEESEO Solo)")]).unwrap();

        assert_eq!(
            db.monthly_plays(&tracks, &key("LEESEO", "Super ICY")).unwrap(),
            BTreeMap::from([("2025-03".to_string(), 2), ("2026-02".to_string(), 1)])
        );
        assert!(db.monthly_plays(&tracks, &key("NMIXX", "Other")).unwrap().is_empty());
    }

    #[test]
    fn parses_spotify_history_rows() {
        let row = serde_json::json!({
            "ts": "2026-06-01T12:03:30Z",
            "ms_played": 210_000,
            "master_metadata_track_name": "LOUD",
            "master_metadata_album_artist_name": "NMIXX",
            "spotify_track_uri": "spotify:track:abc"
        });
        assert_eq!(
            parse_history_row(&row),
            Some(listen(1780315410 - 210, "NMIXX", "LOUD", "abc", 210_000))
        );

        let short = serde_json::json!({
            "ts": "2026-06-01T12:03:30Z", "ms_played": 29_999,
            "master_metadata_track_name": "LOUD", "master_metadata_album_artist_name": "NMIXX",
            "spotify_track_uri": "spotify:track:abc"
        });
        // 30秒未満も取り込むが、数えない
        assert!(!parse_history_row(&short).unwrap().is_counted());

        let podcast = serde_json::json!({
            "ts": "2026-06-01T12:03:30Z", "ms_played": 600_000,
            "master_metadata_track_name": null, "master_metadata_album_artist_name": null,
            "spotify_track_uri": null, "episode_name": "ep"
        });
        assert_eq!(parse_history_row(&podcast), None);
    }

    #[test]
    fn parses_listenbrainz_listens() {
        // ListenBrainz の Spotify 連携で入った再生。時刻は聴き終えた時刻なので開始時刻に戻す
        let spotify = serde_json::json!({
            "listened_at": 1796634226,
            "recording_msid": "225a3d5f-b844-475b-a99f-38b1aa7d3545",
            "track_metadata": {
                "artist_name": "ILLIT",
                "track_name": "Pop",
                "additional_info": {
                    "duration_ms": 143875,
                    "music_service": "spotify.com",
                    "submission_client": "listenbrainz",
                    "spotify_id": "https://open.spotify.com/track/0pMUFsi8eS2bEkIW0fePtI"
                }
            }
        });
        assert_eq!(
            parse_listen(&spotify),
            Some(Play { spotify_id: Some("0pMUFsi8eS2bEkIW0fePtI".into()), ..scrobble(1796634226 - 143, "ILLIT", "Pop") })
        );

        // Web Scrobbler（YouTube）。時刻は開始時刻で、ID は無い
        let youtube = serde_json::json!({
            "listened_at": 1796634226,
            "track_metadata": {
                "artist_name": "NMIXX",
                "track_name": "Blue Valentine",
                "additional_info": {"duration_ms": 186000, "submission_client": "Web Scrobbler"}
            }
        });
        assert_eq!(parse_listen(&youtube), Some(scrobble(1796634226, "NMIXX", "Blue Valentine")));

        let broken = serde_json::json!({"listened_at": 1796634226, "track_metadata": {"track_name": "x"}});
        assert_eq!(parse_listen(&broken), None);
    }
}
