//! kpop-tui のブラウザ版サーバー。
//!
//! JSON API + 静的アセットを配信する。ブラウザからは閲覧だけ。
//! Tailscale 経由での公開を想定しているので、既定では 127.0.0.1 にのみバインドし、
//! `tailscale serve` にプロキシさせる。
//!
//! config.toml に `[web] token` があれば DB の正を持つサーバーとして動く（dynabook）。
//! kpop.db を読み書きで開き、TUI からの書き込みと写しの同期（/api/sync/*）を受け付け、
//! ListenBrainz の再生も取り込む。token が無ければ kpop.db を読み取り専用で開くだけ
//! （plays.db があれば再生回数も読み取り専用で出す）。
//!
//! DB の正を持ち、`[web] edit_token` もあれば、ブラウザから曲の説明と Full Credits（貼ったままの詳しいクレジット）を書き込める（/api/edit/*）。
//! 書き込みは JSON だけを受け付け、edit_token を Bearer で要る（別サイトからの書き込みを二重に防ぐ）。
//!
//! `[translate] claude` もあれば、書き込まれた曲の説明を Claude Code（claude -p）で日本語に訳して入れる。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, HeaderName, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use serde::{Deserialize, Serialize};

use kpop_tui::db::Database;
use kpop_tui::markdown;
use kpop_tui::models::{check_genre_name, clean_genre_info, ArtistData, Config, CreditData, GenreNote, GenreSummary, TrackData, TrackNote, WriterData};
use kpop_tui::plays::{PlayDb, TrackKey};
use kpop_tui::ranking::{rank_writers, RankBy, WriterRank, ROLES};
use kpop_tui::scraper::GeniusApi;
use kpop_tui::sync::{self, Op, OpResponse, PlaysPage};
use kpop_tui::translate::ClaudeTranslator;

/// ListenBrainz を見に行く間隔（TUI がやっていたのと同じ）
const LISTENBRAINZ_SYNC_INTERVAL: Duration = Duration::from_secs(60);

// ========== 静的アセット（バイナリに埋め込む） ==========

const INDEX_HTML: &str = include_str!("../../web/index.html");
const APP_CSS: &str = include_str!("../../web/app.css");
const APP_JS: &str = include_str!("../../web/app.js");

// ========== 状態 ==========

struct AppState {
    /// rusqlite の Connection は Sync ではないので Mutex で包む。
    /// 個人用途の読み取り専用アクセスなので直列化で十分。
    db: Mutex<Database>,
    /// Spotify oEmbed のサムネイルURLキャッシュ。
    /// 失敗（None）も一定時間は覚えておき、ネットワーク断のときに毎回待たされないようにする。
    art_cache: Mutex<HashMap<String, (Option<String>, Instant)>>,
    /// Genius 公式 API（[genius] access_token があるときだけ）。作家の Instagram を引くのに使う
    genius: Option<Arc<GeniusApi>>,
    /// Genius artist ID → Instagram のユーザー名（登録が無ければ None）。
    /// 引けなかったとき（Err）は引こうとした時刻を ART_FAILURE_TTL の間だけ覚える
    instagram_cache: Mutex<HashMap<u64, std::result::Result<Option<String>, Instant>>>,
    /// 再生ログ。DB の正を持つときは必ずある。読み取り専用のときは plays.db があれば開く
    plays: Option<Mutex<PlayDb>>,
    /// 曲ごとの再生回数と、数えたときの PlayDb::counts_key。
    /// 数えるのに0.3秒ほどかかるので、再生ログも TrackData も変わっていなければ使い回す（TUI と同じ）
    play_counts: Mutex<Option<(u64, PlayCounts)>>,
    /// DB の正を持つとき（[web] token があるとき）だけ
    sync: Option<SyncState>,
    /// ブラウザから書き込むときの token（DB の正を持ち、[web] edit_token があるときだけ）
    edit_token: Option<String>,
    /// 曲の説明の日本語訳（DB の正を持ち、[translate] claude があるときだけ）
    translate: Option<TranslateState>,
}

/// 曲の説明を訳すスレッドとのやりとり
struct TranslateState {
    /// 説明が書き換わったら送って、訳すスレッドを起こす
    wake: mpsc::Sender<()>,
    /// 訳せなかった説明（(artist, track) → いつやり直すか）
    failures: Mutex<HashMap<(String, String), TranslateFailure>>,
}

struct TranslateFailure {
    /// 訳そうとした説明。書き換わったら、この失敗は忘れてすぐ訳し直す
    source: String,
    attempts: u32,
    retry_at: Instant,
}

/// TUI との同期に使うもの
struct SyncState {
    /// /api/sync/* に要る Bearer token
    token: String,
    /// ListenBrainz の同期が失敗していれば、その内容（TUI に見せる）
    listenbrainz_error: Arc<Mutex<Option<String>>>,
    /// 写しの一時ファイル名を重ねないための番号
    snapshot_seq: AtomicU64,
}

type Shared = Arc<AppState>;

/// 曲ごとの再生回数（PlayDb::play_counts）。キャッシュから配るので Arc で包む
type PlayCounts = Arc<HashMap<TrackKey, i64>>;

/// anyhow::Error を 500 JSON に変換するラッパー
struct AppError(anyhow::Error);

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let body = Json(serde_json::json!({ "error": self.0.to_string() }));
        (StatusCode::INTERNAL_SERVER_ERROR, body).into_response()
    }
}

impl<E> From<E> for AppError
where
    E: Into<anyhow::Error>,
{
    fn from(err: E) -> Self {
        Self(err.into())
    }
}

type ApiResult<T> = std::result::Result<Json<T>, AppError>;

// ========== レスポンス型 ==========

#[derive(Serialize)]
struct DropItem {
    year: String,
    artist: String,
    track: String,
}

#[derive(Serialize)]
struct DropGroup {
    md: String,
    items: Vec<DropItem>,
}

/// 曲詳細（Home と 曲検索で共用）
#[derive(Serialize)]
struct SongDetail {
    artist: String,
    track: String,
    artist_label: Option<String>,
    track_data: Option<TrackData>,
    credits: Vec<CreditData>,
    around_day: Vec<DropGroup>,
    /// credits のうち WriterData に登録済みの名前（ハイライト用）
    known_writers: Vec<String>,
    art_url: Option<String>,
    /// 今日リリースの曲が無く、最新曲にフォールバックした場合 true
    is_random_fallback: bool,
    found: bool,
    /// 月ごとの再生回数（"YYYY-MM" → 回数）。曲検索だけ（TUI の SearchTrack の Plays 枠）。Home では null
    monthly_plays: Option<BTreeMap<String, i64>>,
    /// 曲の説明とクレジットの原文
    note: Option<TrackNote>,
    /// ブラウザから書き込めるか（[web] edit_token があるか）
    editable: bool,
    /// 説明の日本語訳の様子。"pending"（訳している・順番待ち）/ "failed"（訳せなかった。あとでやり直す）/
    /// null（訳がある・説明が無い・訳さない設定）
    translation: Option<&'static str>,
}

/// TrackData に再生回数を足したもの（View > TrackData の Plays 列）
#[derive(Serialize)]
struct TrackRow {
    #[serde(flatten)]
    track: TrackData,
    plays: i64,
}

/// CreditData に再生回数を足したもの（Writer検索結果の曲リストの Plays 列）
#[derive(Serialize)]
struct CreditRow {
    #[serde(flatten)]
    credit: CreditData,
    plays: i64,
}

#[derive(Serialize)]
struct StatRow {
    role: String,
    count: i64,
    rank: i64,
}

#[derive(Serialize)]
struct YearCount {
    year: String,
    count: i64,
}

#[derive(Serialize)]
struct WriterResult {
    /// 検索語
    query: String,
    /// エイリアス解決後の代表名
    name: String,
    aliases: Vec<String>,
    writer_data: Option<WriterData>,
    stats: Vec<StatRow>,
    yearly: Vec<YearCount>,
    songs: Vec<CreditRow>,
    found: bool,
}

/// Ranking > Writer の1行（ranking::WriterRank）
#[derive(Serialize)]
struct RankingRow {
    name: String,
    songs: usize,
    songs_rank: usize,
    plays: i64,
    plays_rank: usize,
    /// いちばん再生した曲。1回も再生していなければ null
    top: Option<TopTrack>,
    /// WriterData に登録済み（WriterAka の primary name で比べる）
    known: bool,
}

#[derive(Serialize)]
struct TopTrack {
    artist: String,
    track: String,
    plays: i64,
}

// ========== クエリ型 ==========

#[derive(Deserialize)]
struct NameQuery {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct SongQuery {
    #[serde(default)]
    artist: String,
    #[serde(default)]
    track: String,
}

#[derive(Deserialize)]
struct FilterQuery {
    #[serde(default)]
    filter: String,
}

#[derive(Deserialize)]
struct SuggestQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    artist: String,
}

#[derive(Deserialize)]
struct UrlQuery {
    url: String,
}

#[derive(Deserialize)]
struct RankingQuery {
    /// "songs"（既定）か "plays"
    #[serde(default)]
    by: String,
    /// ranking::ROLES のどれか。空・それ以外なら全 Role
    #[serde(default)]
    role: String,
}

// ========== main ==========

#[tokio::main]
async fn main() -> Result<()> {
    let data_dir = kpop_tui::data_dir();
    let config = load_config(&data_dir)?;
    let db_path = data_dir.join(&config.database.path);

    let plays_path = data_dir.join("plays.db");
    let (db, plays, sync) = match config.web_token() {
        // DB の正を持つ。スキーマのマイグレーションもここで走る
        Some(token) => {
            let db = Database::open(&db_path)
                .with_context(|| format!("Failed to open {}", db_path.display()))?;
            let listenbrainz_error = Arc::new(Mutex::new(None));
            match config.listenbrainz_user() {
                Some(user) => spawn_listenbrainz_sync(user.to_string(), plays_path.clone(), listenbrainz_error.clone()),
                None => println!("  [listenbrainz] user が無いので、再生は取り込まない"),
            }
            let plays = PlayDb::open(&plays_path)?;
            let sync = SyncState {
                token: token.to_string(),
                listenbrainz_error,
                snapshot_seq: AtomicU64::new(0),
            };
            (db, Some(plays), Some(sync))
        }
        None => {
            if !db_path.exists() {
                anyhow::bail!("Database not found: {}", db_path.display());
            }
            let db = Database::open_readonly(&db_path)
                .with_context(|| format!("Failed to open {}", db_path.display()))?;
            // 再生ログは無くても動く（再生回数が出ないだけ）
            let plays = if plays_path.exists() {
                Some(PlayDb::open_readonly(&plays_path)?)
            } else {
                println!("  {} が無いので、再生回数は出さない", plays_path.display());
                None
            };
            (db, plays, None)
        }
    };
    let serves_sync = sync.is_some();
    let edit_token = config.web_edit_token().map(str::to_string);
    let serves_edit = edit_token.is_some();
    let translator = config
        .translate_claude()
        .map(|claude| ClaudeTranslator::new(claude, config.translate_model().map(str::to_string)));
    let (translate, translate_wake) = match translator {
        Some(_) => {
            let (wake, woken) = mpsc::channel();
            (Some(TranslateState { wake, failures: Mutex::new(HashMap::new()) }), Some(woken))
        }
        None => (None, None),
    };

    // reqwest::blocking のクライアントは tokio のワーカー上で作れないので専用スレッドで作る
    let genius_config = config.clone();
    let genius = match tokio::task::spawn_blocking(move || GeniusApi::new(&genius_config)).await? {
        Ok(api) => Some(Arc::new(api)),
        Err(_) => {
            println!("  [genius] access_token が無いので、作家の Instagram は出さない");
            None
        }
    };

    let state: Shared = Arc::new(AppState {
        db: Mutex::new(db),
        art_cache: Mutex::new(HashMap::new()),
        genius,
        instagram_cache: Mutex::new(HashMap::new()),
        plays: plays.map(Mutex::new),
        play_counts: Mutex::new(None),
        sync,
        edit_token,
        translate,
    });
    if let (Some(translator), Some(woken)) = (translator, translate_wake) {
        if !translator.program().exists() {
            println!("  [translate] {} が見つかりません（訳すときに失敗します）", translator.program().display());
        }
        println!("  descriptions are translated with {}", translator.program().display());
        spawn_translator(state.clone(), translator, woken);
    }

    let app = Router::new()
        .route("/", get(index))
        .route("/app.css", get(app_css))
        .route("/app.js", get(app_js))
        .route("/api/home", get(api_home))
        .route("/api/view/log", get(api_view_log))
        .route("/api/view/credits", get(api_view_credits))
        .route("/api/view/tracks", get(api_view_tracks))
        .route("/api/view/artists", get(api_view_artists))
        .route("/api/view/writers", get(api_view_writers))
        .route("/api/writer-names", get(api_writer_names))
        .route("/api/search/writer", get(api_search_writer))
        .route("/api/writer/instagram", get(api_writer_instagram))
        .route("/api/search/track", get(api_search_track))
        .route("/api/note", get(api_note))
        .route("/api/genres", get(api_genres))
        .route("/api/genre", get(api_genre))
        .route("/api/suggest/writers", get(api_suggest_writers))
        .route("/api/suggest/artists", get(api_suggest_artists))
        .route("/api/suggest/tracks", get(api_suggest_tracks))
        .route("/api/ranking/writers", get(api_ranking_writers))
        .route("/api/art", get(api_art))
        .route(sync::PATH_OP, post(api_sync_op))
        .route(sync::PATH_STATE, get(api_sync_state))
        .route(sync::PATH_SNAPSHOT, get(api_sync_snapshot))
        .route(sync::PATH_PLAYS, get(api_sync_plays))
        .route("/api/edit/check", get(api_edit_check))
        .route("/api/edit/note", put(api_edit_note))
        .route("/api/edit/track-genres", put(api_edit_track_genres))
        .route("/api/edit/genre-note", put(api_edit_genre_note))
        .route("/api/edit/genre-name", put(api_edit_genre_name))
        .layer(tower_http::compression::CompressionLayer::new())
        .with_state(state);

    let addr = listen_addr()?;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("Failed to bind {}", addr))?;

    println!("kpop-web listening on http://{}", addr);
    println!(
        "  db: {} ({})",
        db_path.display(),
        if serves_sync { "read-write, TUI sync enabled" } else { "read-only" }
    );
    if serves_edit {
        println!("  browser edits enabled ([web] edit_token)");
    }
    println!("  tailnet:  tailscale serve --bg {}", addr.port());

    axum::serve(listener, app).await?;
    Ok(())
}

/// バインド先。`--addr HOST:PORT` または環境変数 KPOP_WEB_ADDR、既定は 127.0.0.1:8787
fn listen_addr() -> Result<SocketAddr> {
    let args: Vec<String> = std::env::args().collect();
    let from_args = args
        .iter()
        .position(|a| a == "--addr")
        .and_then(|i| args.get(i + 1))
        .cloned();
    let raw = from_args
        .or_else(|| std::env::var("KPOP_WEB_ADDR").ok())
        .unwrap_or_else(|| "127.0.0.1:8787".to_string());
    raw.parse()
        .with_context(|| format!("Invalid listen address: {}", raw))
}

fn load_config(data_dir: &Path) -> Result<Config> {
    let path = data_dir.join("config.toml");
    if path.exists() {
        let content = std::fs::read_to_string(&path)?;
        Ok(toml::from_str(&content)?)
    } else {
        Ok(Config::default())
    }
}

// ========== 静的アセット ==========

async fn index() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], INDEX_HTML)
}

async fn app_css() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], APP_CSS)
}

async fn app_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        APP_JS,
    )
}

// ========== View API ==========

async fn api_view_log(State(st): State<Shared>) -> ApiResult<Vec<CreditData>> {
    let db = st.db.lock().unwrap();
    Ok(Json(db.get_songs_by_log()?))
}

async fn api_view_credits(State(st): State<Shared>) -> ApiResult<Vec<CreditData>> {
    let db = st.db.lock().unwrap();
    Ok(Json(db.get_songs_sorted()?))
}

/// TrackData（全件・SOTY・AOTY）と曲ごとの再生回数。
/// SOTY・AOTY は全件から絞り込むだけなので、並びは全件と同じ（TUI の ViewTrackData と同じ）
async fn api_view_tracks(
    State(st): State<Shared>,
    Query(q): Query<FilterQuery>,
) -> ApiResult<Vec<TrackRow>> {
    let tracks = st.db.lock().unwrap().get_all_track_data()?;
    let counts = play_counts(&st, &tracks)?;
    let rows = tracks
        .into_iter()
        .filter(|t| match q.filter.as_str() {
            "soty" => t.is_soty,
            "aoty" => t.is_aoty,
            _ => true,
        })
        .map(|t| TrackRow {
            plays: plays_of(&counts, &t.artist, &t.track),
            track: t,
        })
        .collect();
    Ok(Json(rows))
}

async fn api_view_artists(State(st): State<Shared>) -> ApiResult<Vec<ArtistData>> {
    let db = st.db.lock().unwrap();
    Ok(Json(db.get_artists_sorted()?))
}

async fn api_view_writers(State(st): State<Shared>) -> ApiResult<Vec<WriterData>> {
    let db = st.db.lock().unwrap();
    Ok(Json(db.get_writers()?))
}

// ========== ジャンル ==========

/// ジャンルの説明と時期・地域・種類。html は description（Markdown）を HTML にしたもの（危ないものは落としてある）
#[derive(Serialize)]
struct GenreNoteView {
    description: Option<String>,
    html: Option<String>,
    era: Option<String>,
    region: Option<String>,
    kind: Option<String>,
    updated_at: Option<String>,
}

impl From<GenreNote> for GenreNoteView {
    fn from(note: GenreNote) -> Self {
        Self {
            html: note.description.as_deref().map(markdown::to_html),
            description: note.description,
            era: note.era,
            region: note.region,
            kind: note.kind,
            updated_at: note.updated_at,
        }
    }
}

/// ジャンルのページ
#[derive(Serialize)]
struct GenreDetail {
    genre: String,
    note: Option<GenreNoteView>,
    songs: Vec<TrackRow>,
    /// ブラウザから書き込めるか（[web] edit_token があるか）
    editable: bool,
}

/// ジャンルの一覧。曲の多い順（同じなら名前順）
async fn api_genres(State(st): State<Shared>) -> ApiResult<Vec<GenreSummary>> {
    Ok(Json(st.db.lock().unwrap().genre_summaries()?))
}

/// ジャンルのページ（説明と曲）。曲も説明も無いジャンルでも空で返す
async fn api_genre(State(st): State<Shared>, Query(q): Query<NameQuery>) -> ApiResult<GenreDetail> {
    let (all, songs, note) = {
        let db = st.db.lock().unwrap();
        (db.get_all_track_data()?, db.genre_songs(&q.name)?, db.get_genre_note(&q.name)?)
    };
    let counts = play_counts(&st, &all)?;
    let songs = songs
        .into_iter()
        .map(|t| TrackRow { plays: plays_of(&counts, &t.artist, &t.track), track: t })
        .collect();
    Ok(Json(GenreDetail {
        genre: q.name,
        note: note.map(Into::into),
        songs,
        editable: st.edit_token.is_some(),
    }))
}

/// WriterData に登録済みの名前一覧（一覧表示で太字にするため）
async fn api_writer_names(State(st): State<Shared>) -> ApiResult<Vec<String>> {
    let db = st.db.lock().unwrap();
    let mut names: Vec<String> = db.get_writer_data_names()?.into_iter().collect();
    names.sort();
    Ok(Json(names))
}

// ========== Home ==========

async fn api_home(State(st): State<Shared>) -> ApiResult<SongDetail> {
    let today = chrono::Local::now().format("%m-%d").to_string();

    let (picked, is_fallback) = {
        let db = st.db.lock().unwrap();
        let today_track = db.get_random_track_by_month_day(&today).unwrap_or(None);
        let is_fallback = today_track.is_none();
        let picked = match today_track {
            Some(t) => Some(t),
            None => db.get_newest_track().unwrap_or(None),
        };
        (picked, is_fallback)
    };

    let Some((artist, track)) = picked else {
        return Ok(Json(empty_detail(String::new(), String::new())));
    };

    // TUI の MainMenu と同じく、Home には Plays 枠を出さない
    let mut detail = build_song_detail(&st, &artist, &track, false).await?;
    detail.is_random_fallback = is_fallback;
    Ok(Json(detail))
}

// ========== Search ==========

async fn api_search_track(
    State(st): State<Shared>,
    Query(q): Query<SongQuery>,
) -> ApiResult<SongDetail> {
    if q.artist.is_empty() || q.track.is_empty() {
        return Ok(Json(empty_detail(q.artist, q.track)));
    }
    Ok(Json(build_song_detail(&st, &q.artist, &q.track, true).await?))
}

async fn api_search_writer(
    State(st): State<Shared>,
    Query(q): Query<NameQuery>,
) -> ApiResult<WriterResult> {
    let query = q.name.clone();

    if query.is_empty() {
        return Ok(Json(WriterResult {
            query,
            name: String::new(),
            aliases: Vec::new(),
            writer_data: None,
            stats: Vec::new(),
            yearly: Vec::new(),
            songs: Vec::new(),
            found: false,
        }));
    }

    let db = st.db.lock().unwrap();
    let primary = db.get_primary_name(&query)?;
    let aliases = db.get_aliases_for_writer(&primary).unwrap_or_default();
    let songs = db.search_songs_by_writer(&query)?;
    let writer_data = db.get_writer(&primary).unwrap_or(None);

    // 統計（TUIの Statistics ブロックと同じ並び）
    let role_counts: HashMap<String, i64> = db.get_writer_stats(&query)?.into_iter().collect();
    let ranks: HashMap<String, i64> = db.get_writer_ranks(&query)?.into_iter().collect();
    let total = db.get_writer_total_count(&query)?;
    let aoty = db.get_writer_aoty_count(&query)?;
    let soty = db.get_writer_soty_count(&query)?;
    let yearly: Vec<YearCount> = db
        .get_writer_yearly_stats(&query)?
        .into_iter()
        .map(|(year, count)| YearCount { year, count })
        .collect();
    let tracks = db.get_all_track_data()?;
    let credits = db.get_writer_credits()?;
    drop(db);

    // 関わった曲の再生回数の合計と、その順位（Ranking > Writer の全 Role と同じ）
    let counts = play_counts(&st, &tracks)?;
    let plays: Option<WriterRank> = rank_writers(&credits, &counts, None, RankBy::Plays)
        .into_iter()
        .find(|w| w.name == primary);

    let mut stats = vec![
        stat_row("lyricist", role_counts.get("lyricist").copied().unwrap_or(0), &ranks),
        stat_row("composer", role_counts.get("composer").copied().unwrap_or(0), &ranks),
        stat_row("arranger", role_counts.get("arranger").copied().unwrap_or(0), &ranks),
        stat_row("writer", role_counts.get("writer").copied().unwrap_or(0), &ranks),
        stat_row("total", total, &ranks),
        stat_row("AOTY", aoty, &ranks),
        stat_row("SOTY", soty, &ranks),
    ];
    stats.push(StatRow {
        role: "plays".to_string(),
        count: plays.as_ref().map_or(0, |w| w.plays),
        rank: plays.as_ref().map_or(0, |w| w.plays_rank as i64),
    });

    let found = !songs.is_empty() || writer_data.is_some();
    let songs = songs
        .into_iter()
        .map(|c| CreditRow {
            plays: plays_of(&counts, &c.artist, &c.track),
            credit: c,
        })
        .collect();

    Ok(Json(WriterResult {
        query,
        name: primary,
        aliases,
        writer_data,
        stats,
        yearly,
        songs,
        found,
    }))
}

fn stat_row(role: &str, count: i64, ranks: &HashMap<String, i64>) -> StatRow {
    StatRow {
        role: role.to_string(),
        count,
        rank: ranks.get(role).copied().unwrap_or(0),
    }
}

// ========== 作家の Instagram ==========

#[derive(Serialize)]
struct InstagramResult {
    /// Instagram のユーザー名。Genius に登録が無い・引けないときは None
    handle: Option<String>,
}

/// 作家の Instagram のユーザー名を Genius から引く。
/// 本名義に Genius ID が無い・Instagram が無いときは Aka の名前の ID も順に見る
async fn api_writer_instagram(
    State(st): State<Shared>,
    Query(q): Query<NameQuery>,
) -> ApiResult<InstagramResult> {
    let Some(api) = st.genius.clone() else {
        return Ok(Json(InstagramResult { handle: None }));
    };
    if q.name.is_empty() {
        return Ok(Json(InstagramResult { handle: None }));
    }

    let ids: Vec<u64> = {
        let db = st.db.lock().unwrap();
        let primary = db.get_primary_name(&q.name)?;
        let aliases = db.get_aliases_for_writer(&primary).unwrap_or_default();
        let genius_ids = db.get_writer_genius_map()?;
        let mut ids = Vec::new();
        for name in std::iter::once(&primary).chain(&aliases) {
            if let Some(&id) = genius_ids.get(name) {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        ids
    };

    for id in ids {
        if let Some(handle) = instagram_for(&st, &api, id).await {
            return Ok(Json(InstagramResult { handle: Some(handle) }));
        }
    }
    Ok(Json(InstagramResult { handle: None }))
}

/// Genius artist ID の Instagram。引けたもの（登録が無いことも含む）は恒久キャッシュ、失敗は5分だけキャッシュ
async fn instagram_for(st: &Shared, api: &Arc<GeniusApi>, id: u64) -> Option<String> {
    match st.instagram_cache.lock().unwrap().get(&id) {
        Some(Ok(handle)) => return handle.clone(),
        Some(Err(at)) if at.elapsed() < ART_FAILURE_TTL => return None,
        _ => {}
    }

    // reqwest::blocking は tokio ワーカースレッド上で呼べないので専用スレッドに逃がす
    let api = api.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(kpop_tui::scraper::fetch_artist_instagram(&api, id).map_err(|e| e.to_string()));
    });
    let result = rx.await.unwrap_or_else(|_| Err("lookup thread died".to_string()));

    let entry = match &result {
        Ok(handle) => Ok(handle.clone()),
        Err(e) => {
            eprintln!("  [genius] artist {} の Instagram を引けなかった: {}", id, e);
            Err(Instant::now())
        }
    };
    st.instagram_cache.lock().unwrap().insert(id, entry);
    result.ok().flatten()
}

// ========== Ranking ==========

/// Ranking > Writer: 作家を曲数か再生回数の多い順に（TUI の RankingWriter と同じ）
async fn api_ranking_writers(
    State(st): State<Shared>,
    Query(q): Query<RankingQuery>,
) -> ApiResult<Vec<RankingRow>> {
    let by = if q.by == "plays" { RankBy::Plays } else { RankBy::Songs };
    let role = ROLES.iter().copied().find(|r| *r == q.role);

    let (tracks, credits, known) = {
        let db = st.db.lock().unwrap();
        // 作家は primary name で並ぶので、WriterData の名前も primary に揃える
        let known: HashSet<String> = db
            .get_writer_data_names()?
            .into_iter()
            .map(|name| db.get_primary_name(&name).unwrap_or(name))
            .collect();
        (db.get_all_track_data()?, db.get_writer_credits()?, known)
    };
    let counts = play_counts(&st, &tracks)?;

    let rows = rank_writers(&credits, &counts, role, by)
        .into_iter()
        .map(|w| RankingRow {
            known: known.contains(&w.name),
            top: w.top.map(|((artist, track), plays)| TopTrack { artist, track, plays }),
            name: w.name,
            songs: w.songs,
            songs_rank: w.songs_rank,
            plays: w.plays,
            plays_rank: w.plays_rank,
        })
        .collect();
    Ok(Json(rows))
}

// ========== 再生回数 ==========

/// 曲ごとの再生回数。tracks は TrackData の全曲（再生との突き合わせに使う）。
/// 再生ログが無ければ空。再生ログも TrackData も前回から変わっていなければ前回の結果を使う
fn play_counts(st: &AppState, tracks: &[TrackData]) -> Result<PlayCounts> {
    let Some(plays) = st.plays.as_ref() else {
        return Ok(Arc::default());
    };
    // 数えている間は plays を握ったままにして、同時に来た要求に二重に数えさせない
    let plays = plays.lock().unwrap();
    let key = plays.counts_key(tracks)?;
    if let Some((cached_key, counts)) = st.play_counts.lock().unwrap().as_ref() {
        if *cached_key == key {
            return Ok(counts.clone());
        }
    }
    let counts = Arc::new(plays.play_counts(tracks)?);
    *st.play_counts.lock().unwrap() = Some((key, counts.clone()));
    Ok(counts)
}

fn plays_of(counts: &HashMap<TrackKey, i64>, artist: &str, track: &str) -> i64 {
    counts
        .get(&(artist.to_string(), track.to_string()))
        .copied()
        .unwrap_or(0)
}

// ========== 補完 ==========

async fn api_suggest_writers(
    State(st): State<Shared>,
    Query(q): Query<SuggestQuery>,
) -> ApiResult<Vec<String>> {
    let db = st.db.lock().unwrap();
    Ok(Json(db.get_writer_suggestions(&q.q)?))
}

async fn api_suggest_artists(
    State(st): State<Shared>,
    Query(q): Query<SuggestQuery>,
) -> ApiResult<Vec<String>> {
    let db = st.db.lock().unwrap();
    let needle = q.q.to_lowercase();
    let artists: Vec<String> = db
        .get_all_artists()?
        .into_iter()
        .filter(|a| needle.is_empty() || a.to_lowercase().contains(&needle))
        .take(30)
        .collect();
    Ok(Json(artists))
}

async fn api_suggest_tracks(
    State(st): State<Shared>,
    Query(q): Query<SuggestQuery>,
) -> ApiResult<Vec<String>> {
    let db = st.db.lock().unwrap();
    if q.artist.is_empty() {
        return Ok(Json(Vec::new()));
    }
    let needle = q.q.to_lowercase();
    let tracks: Vec<String> = db
        .get_tracks_by_artist(&q.artist)?
        .into_iter()
        .filter(|t| needle.is_empty() || t.to_lowercase().contains(&needle))
        .collect();
    Ok(Json(tracks))
}

// ========== アルバムアート ==========

async fn api_art(
    State(st): State<Shared>,
    Query(q): Query<UrlQuery>,
) -> ApiResult<serde_json::Value> {
    let url = art_url_for(&st, &q.url).await;
    Ok(Json(serde_json::json!({ "art_url": url })))
}

/// 取得失敗をキャッシュしておく時間
const ART_FAILURE_TTL: Duration = Duration::from_secs(300);

/// Spotify URL からサムネイルURLを引く。成功は恒久キャッシュ、失敗は5分だけキャッシュ。
async fn art_url_for(st: &Shared, spotify_url: &str) -> Option<String> {
    if spotify_url.is_empty() {
        return None;
    }
    if let Some((cached, at)) = st.art_cache.lock().unwrap().get(spotify_url) {
        if cached.is_some() || at.elapsed() < ART_FAILURE_TTL {
            return cached.clone();
        }
    }

    // reqwest::blocking は tokio ワーカースレッド上で呼べないので専用スレッドに逃がす
    let target = spotify_url.to_string();
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(kpop_tui::scraper::fetch_album_art_url(&target).ok());
    });
    let result = rx.await.unwrap_or(None);

    st.art_cache
        .lock()
        .unwrap()
        .insert(spotify_url.to_string(), (result.clone(), Instant::now()));
    result
}

// ========== 曲詳細の組み立て ==========

fn empty_detail(artist: String, track: String) -> SongDetail {
    SongDetail {
        artist,
        track,
        artist_label: None,
        track_data: None,
        credits: Vec::new(),
        around_day: Vec::new(),
        known_writers: Vec::new(),
        art_url: None,
        is_random_fallback: false,
        found: false,
        monthly_plays: None,
        note: None,
        editable: false,
        translation: None,
    }
}

/// with_plays なら月ごとの再生回数（Plays 枠）も数える
async fn build_song_detail(st: &Shared, artist: &str, track: &str, with_plays: bool) -> Result<SongDetail> {
    // DBロックはこのブロック内で閉じる（await をまたがせない）
    let (credits, track_data, artist_label, around_day, known_writers, all_tracks, note) = {
        let db = st.db.lock().unwrap();
        let credits = db.search_song(artist, track)?;
        let note = db.get_track_note(artist, track)?;
        let track_data = db.get_song_add(artist, track).unwrap_or(None);
        let artist_label = db.get_artist(artist).ok().flatten().and_then(|a| a.label);
        let around_day = around_day_groups(&db, artist, track, credits.first());

        let registered: HashSet<String> = db.get_writer_data_names().unwrap_or_default();
        let known_writers: Vec<String> = credits
            .iter()
            .filter_map(|c| c.name.clone())
            .filter(|n| registered.contains(n))
            .collect::<HashSet<String>>()
            .into_iter()
            .collect();
        let all_tracks = if with_plays { Some(db.get_all_track_data()?) } else { None };

        (credits, track_data, artist_label, around_day, known_writers, all_tracks, note)
    };

    // 突き合わせは再生回数と同じ（TrackData の全曲を渡す）。再生ログが無ければ空
    let monthly_plays = match (all_tracks, st.plays.as_ref()) {
        (Some(tracks), Some(plays)) => {
            let key = (artist.to_string(), track.to_string());
            Some(plays.lock().unwrap().monthly_plays(&tracks, &key)?)
        }
        (Some(_), None) => Some(BTreeMap::new()),
        (None, _) => None,
    };

    let art_url = match track_data.as_ref().and_then(|t| t.spotify.as_deref()) {
        Some(url) if !url.is_empty() => art_url_for(st, url).await,
        _ => None,
    };

    let found = !credits.is_empty() || track_data.is_some();
    let translation = translation_status(st, note.as_ref());

    Ok(SongDetail {
        artist: artist.to_string(),
        track: track.to_string(),
        artist_label,
        track_data,
        credits,
        around_day,
        known_writers,
        art_url,
        is_random_fallback: false,
        found,
        monthly_plays,
        note,
        editable: st.edit_token.is_some(),
        translation,
    })
}

/// 曲の説明と、その日本語訳の様子（説明を保存したあと、訳が入るまでブラウザが見に来る）
#[derive(Serialize)]
struct NoteState {
    note: Option<TrackNote>,
    translation: Option<&'static str>,
}

async fn api_note(State(st): State<Shared>, Query(q): Query<SongQuery>) -> ApiResult<NoteState> {
    let note = st.db.lock().unwrap().get_track_note(&q.artist, &q.track)?;
    let translation = translation_status(&st, note.as_ref());
    Ok(Json(NoteState { note, translation }))
}

/// SongDetail::translation
fn translation_status(st: &AppState, note: Option<&TrackNote>) -> Option<&'static str> {
    let note = note?;
    let source = note.description.as_deref()?;
    if note.description_ja.is_some() {
        return None;
    }
    let translate = st.translate.as_ref()?;
    let key = (note.artist.clone(), note.track.clone());
    let failed = translate.failures.lock().unwrap().get(&key).is_some_and(|f| f.source == source);
    Some(if failed { "failed" } else { "pending" })
}

/// リリース日の前日・当日・翌日に出た他の Title/Pre 曲（TUIの Around-The-Day Drops と同じ）
fn around_day_groups(
    db: &Database,
    artist: &str,
    track: &str,
    credit: Option<&CreditData>,
) -> Vec<DropGroup> {
    let Some(date_str) = credit.and_then(|c| c.date.as_deref()) else {
        return Vec::new();
    };
    let Ok(date) = chrono::NaiveDate::parse_from_str(date_str, "%Y-%m-%d") else {
        return Vec::new();
    };

    let prev = date - chrono::Duration::days(1);
    let next = date + chrono::Duration::days(1);
    let mds = [
        prev.format("%m-%d").to_string(),
        date.format("%m-%d").to_string(),
        next.format("%m-%d").to_string(),
    ];
    let album = credit.and_then(|c| c.album.as_deref()).unwrap_or("");

    let Ok(drops) = db.get_around_day_drops(&mds[0], &mds[1], &mds[2], artist, track, album) else {
        return Vec::new();
    };

    mds.iter()
        .map(|md| DropGroup {
            md: md.clone(),
            items: drops
                .iter()
                .filter(|(d, _, _)| d.len() >= 10 && &d[5..] == md.as_str())
                .map(|(d, a, t)| DropItem {
                    year: d[..4].to_string(),
                    artist: a.clone(),
                    track: t.clone(),
                })
                .collect(),
        })
        .collect()
}

// ========== TUI との同期（[web] token があるときだけ） ==========

/// /api/sync/* の入り口。token が合わなければ 401、同期をしていなければ 404
fn authorize<'a>(st: &'a AppState, headers: &HeaderMap) -> std::result::Result<&'a SyncState, Response> {
    let Some(sync) = st.sync.as_ref() else {
        return Err(StatusCode::NOT_FOUND.into_response());
    };
    if bearer(headers) == Some(sync.token.as_str()) {
        Ok(sync)
    } else {
        Err(error_response(StatusCode::UNAUTHORIZED, "unauthorized"))
    }
}

/// Authorization: Bearer の token
fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
}

fn error_response(status: StatusCode, message: &str) -> Response {
    (status, Json(serde_json::json!({ "error": message }))).into_response()
}

/// TUI からの書き込み
async fn api_sync_op(State(st): State<Shared>, headers: HeaderMap, Json(op): Json<Op>) -> Response {
    if let Err(denied) = authorize(&st, &headers) {
        return denied;
    }
    let db = st.db.lock().unwrap();
    match op.apply(&db).and_then(|_| db.rev()) {
        Ok(rev) => Json(OpResponse { rev }).into_response(),
        Err(e) => AppError(e).into_response(),
    }
}

/// kpop.db の通し番号と、再生ログの最後の rowid
async fn api_sync_state(State(st): State<Shared>, headers: HeaderMap) -> Response {
    let sync = match authorize(&st, &headers) {
        Ok(sync) => sync,
        Err(denied) => return denied,
    };
    let result = (|| -> Result<sync::State> {
        let rev = st.db.lock().unwrap().rev()?;
        let (_, plays_max_rowid) = sync_plays(&st)?.version()?;
        let listenbrainz_error = sync.listenbrainz_error.lock().unwrap().clone();
        Ok(sync::State { rev, plays_max_rowid, listenbrainz_error })
    })();
    match result {
        Ok(state) => Json(state).into_response(),
        Err(e) => AppError(e).into_response(),
    }
}

/// kpop.db 全体の写し。通し番号はヘッダーに入れる
async fn api_sync_snapshot(State(st): State<Shared>, headers: HeaderMap) -> Response {
    let sync = match authorize(&st, &headers) {
        Ok(sync) => sync,
        Err(denied) => return denied,
    };
    let path = std::env::temp_dir().join(format!(
        "kpop-snapshot-{}-{}.db",
        std::process::id(),
        sync.snapshot_seq.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| -> Result<(i64, Vec<u8>)> {
        st.db.lock().unwrap().snapshot_to(&path)?;
        // 通し番号は写しそのものから読む（取ったあとに書き込みが入ってもずれない）
        let rev = Database::open_readonly(&path)?.rev()?;
        Ok((rev, std::fs::read(&path)?))
    })();
    let _ = std::fs::remove_file(&path);
    match result {
        Ok((rev, bytes)) => (
            [
                (header::CONTENT_TYPE, "application/vnd.sqlite3".to_string()),
                (HeaderName::from_static(sync::REV_HEADER), rev.to_string()),
            ],
            bytes,
        )
            .into_response(),
        Err(e) => AppError(e).into_response(),
    }
}

#[derive(Deserialize)]
struct PlaysQuery {
    after: i64,
    limit: usize,
}

/// 再生ログのうち rowid が after より後の行
async fn api_sync_plays(State(st): State<Shared>, headers: HeaderMap, Query(q): Query<PlaysQuery>) -> Response {
    if let Err(denied) = authorize(&st, &headers) {
        return denied;
    }
    let result = (|| -> Result<PlaysPage> {
        let plays = sync_plays(&st)?;
        Ok(PlaysPage {
            upto_count: plays.count_upto(q.after)?,
            rows: plays.rows_after(q.after, q.limit.clamp(1, 50_000))?,
        })
    })();
    match result {
        Ok(page) => Json(page).into_response(),
        Err(e) => AppError(e).into_response(),
    }
}

/// 同期で使う再生ログ。DB の正を持つときは必ず開いている
fn sync_plays(st: &AppState) -> Result<std::sync::MutexGuard<'_, PlayDb>> {
    let plays = st.plays.as_ref().context("plays.db is not open")?;
    Ok(plays.lock().unwrap())
}

// ========== ブラウザからの書き込み（[web] edit_token があるときだけ） ==========
//
// どれも body は JSON だけ（axum の Json が Content-Type: application/json 以外を 415 で断る）。
// 別サイトのページからは、ブラウザが JSON や Authorization ヘッダー付きの送信の前に
// 送ってよいか確かめ（preflight）、kpop-web は CORS を許していないので本体は送られない。
// そのうえで edit_token を Bearer で要る。

/// 説明・Full Credits・ジャンルの説明の長さの上限（文字数）
const MAX_NOTE_CHARS: usize = 20_000;
/// 1曲のジャンルの数の上限
const MAX_GENRES: usize = 20;

/// /api/edit/* の入り口。ブラウザから書けない設定なら 404、token が合わなければ 401
fn authorize_edit(st: &AppState, headers: &HeaderMap) -> std::result::Result<(), Response> {
    let Some(token) = st.edit_token.as_deref() else {
        return Err(StatusCode::NOT_FOUND.into_response());
    };
    if bearer(headers) == Some(token) {
        Ok(())
    } else {
        Err(error_response(StatusCode::UNAUTHORIZED, "unauthorized"))
    }
}

/// 曲が DB にあるか確かめる（無ければ 404）
fn require_song(db: &Database, artist: &str, track: &str) -> std::result::Result<(), Response> {
    match db.song_exists(artist, track) {
        Ok(true) => Ok(()),
        Ok(false) => Err(error_response(StatusCode::NOT_FOUND, "song not found")),
        Err(e) => Err(AppError(e).into_response()),
    }
}

/// 前後の空白を落とし、空なら None
fn non_empty(s: &str) -> Option<&str> {
    Some(s.trim()).filter(|s| !s.is_empty())
}

/// token が合っているか（ブラウザで token を覚えるときに確かめる）
async fn api_edit_check(State(st): State<Shared>, headers: HeaderMap) -> Response {
    match authorize_edit(&st, &headers) {
        Ok(()) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(denied) => denied,
    }
}

#[derive(Deserialize)]
struct EditNoteRequest {
    artist: String,
    track: String,
    /// 曲の説明。送ったときだけ書き換える（空なら消す）
    #[serde(default)]
    description: Option<String>,
    /// Full Credits（Credits に登録しない Synth なども載った、貼ったままのクレジット）。
    /// 送ったときだけ書き換える（空なら消す）
    #[serde(default)]
    credits_text: Option<String>,
}

/// 曲の説明か Full Credits を書き換える。返すのは書き換えたあとの TrackNote（消えたら null）
async fn api_edit_note(
    State(st): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<EditNoteRequest>,
) -> Response {
    if let Err(denied) = authorize_edit(&st, &headers) {
        return denied;
    }
    if req.description.is_none() && req.credits_text.is_none() {
        return error_response(StatusCode::BAD_REQUEST, "nothing to change");
    }
    if [&req.description, &req.credits_text].into_iter().flatten().any(|t| t.chars().count() > MAX_NOTE_CHARS) {
        return error_response(StatusCode::BAD_REQUEST, "text is too long");
    }
    let db = st.db.lock().unwrap();
    if let Err(denied) = require_song(&db, &req.artist, &req.track) {
        return denied;
    }
    let result = (|| {
        if let Some(description) = &req.description {
            db.set_track_description(&req.artist, &req.track, non_empty(description))?;
        }
        if let Some(text) = &req.credits_text {
            db.set_track_credits_text(&req.artist, &req.track, non_empty(text))?;
        }
        db.get_track_note(&req.artist, &req.track)
    })();
    drop(db);
    if let (Some(translate), Some(_)) = (&st.translate, &req.description) {
        let _ = translate.wake.send(());
    }
    match result {
        Ok(note) => Json(note).into_response(),
        Err(e) => AppError(e).into_response(),
    }
}

#[derive(Deserialize)]
struct EditTrackGenresRequest {
    artist: String,
    track: String,
    /// 曲のジャンル（並びのまま保存する）。空なら消す
    genres: Vec<String>,
}

/// ジャンル名を整える（前後の空白と頭の # を落とす）。空なら None。
/// 入力規則（空白・カンマを含まないなど。models::check_genre_name）に合わなければ断る
fn clean_genre(name: &str) -> std::result::Result<Option<String>, &'static str> {
    let name = name.trim().trim_start_matches('#').trim();
    if name.is_empty() {
        return Ok(None);
    }
    check_genre_name(name)?;
    Ok(Some(name.to_string()))
}

/// 曲のジャンルだけを書き換える（TrackData のほかの列には触らない）。返すのは書き換えたあとのジャンル
async fn api_edit_track_genres(
    State(st): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<EditTrackGenresRequest>,
) -> Response {
    if let Err(denied) = authorize_edit(&st, &headers) {
        return denied;
    }
    let mut genres: Vec<String> = Vec::new();
    for name in &req.genres {
        match clean_genre(name) {
            // 大文字・小文字だけ違うものは1つにする（最初のものを残す）
            Ok(Some(g)) if !genres.iter().any(|x| x.to_lowercase() == g.to_lowercase()) => genres.push(g),
            Ok(_) => {}
            Err(msg) => return error_response(StatusCode::BAD_REQUEST, msg),
        }
    }
    if genres.len() > MAX_GENRES {
        return error_response(StatusCode::BAD_REQUEST, "too many genres");
    }
    let db = st.db.lock().unwrap();
    if let Err(denied) = require_song(&db, &req.artist, &req.track) {
        return denied;
    }
    let result = db
        .set_track_genres(&req.artist, &req.track, &genres)
        .and_then(|_| db.get_song_add(&req.artist, &req.track));
    match result {
        Ok(td) => Json(serde_json::json!({ "genres": td.and_then(|t| t.genres).unwrap_or_default() })).into_response(),
        Err(e) => AppError(e).into_response(),
    }
}

#[derive(Deserialize)]
struct EditGenreNoteRequest {
    genre: String,
    /// Markdown。送ったときだけ書き換える（空なら消す）
    #[serde(default)]
    description: Option<String>,
    /// 時期・地域・種類（View > Genre）。3つとも送ったときだけ書き換える（空の欄は消す）
    #[serde(default)]
    era: Option<String>,
    #[serde(default)]
    region: Option<String>,
    #[serde(default)]
    kind: Option<String>,
}

/// ジャンルの説明か時期・地域・種類を書き換える。曲か説明などのあるジャンルだけ（無ければ 404）。
/// 返すのは書き換えたあとの説明など（消えたら null）
async fn api_edit_genre_note(
    State(st): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<EditGenreNoteRequest>,
) -> Response {
    if let Err(denied) = authorize_edit(&st, &headers) {
        return denied;
    }
    let info_sent = [&req.era, &req.region, &req.kind].iter().filter(|v| v.is_some()).count();
    if info_sent != 0 && info_sent != 3 {
        return error_response(StatusCode::BAD_REQUEST, "send era, region and type together");
    }
    if req.description.is_none() && info_sent == 0 {
        return error_response(StatusCode::BAD_REQUEST, "nothing to change");
    }
    if req.description.as_ref().is_some_and(|d| d.chars().count() > MAX_NOTE_CHARS) {
        return error_response(StatusCode::BAD_REQUEST, "description is too long");
    }
    // Markdown は頭の字下げにも意味があるので、落とすのは末尾の空白だけ
    let description = req.description.as_deref().map(|d| Some(d.trim_end()).filter(|d| !d.trim().is_empty()));
    let info = if info_sent == 3 {
        let clean = |v: &Option<String>| clean_genre_info(v.as_deref().unwrap_or(""));
        match (clean(&req.era), clean(&req.region), clean(&req.kind)) {
            (Ok(era), Ok(region), Ok(kind)) => Some((era, region, kind)),
            (Err(msg), _, _) | (_, Err(msg), _) | (_, _, Err(msg)) => return error_response(StatusCode::BAD_REQUEST, msg),
        }
    } else {
        None
    };
    let db = st.db.lock().unwrap();
    let result = (|| {
        if !db.genre_counts()?.iter().any(|(g, _)| *g == req.genre) {
            return Ok(None);
        }
        if let Some(description) = description {
            db.set_genre_description(&req.genre, description)?;
        }
        if let Some((era, region, kind)) = &info {
            db.set_genre_info(&req.genre, era.as_deref(), region.as_deref(), kind.as_deref())?;
        }
        Ok(Some(db.get_genre_note(&req.genre)?.map(GenreNoteView::from)))
    })();
    match result {
        Ok(Some(note)) => Json(note).into_response(),
        Ok(None) => error_response(StatusCode::NOT_FOUND, "genre not found"),
        Err(e) => AppError(e).into_response(),
    }
}

#[derive(Deserialize)]
struct EditGenreNameRequest {
    from: String,
    to: String,
}

/// ジャンル名を変える（曲のジャンルと、説明・時期・地域・種類の行）。to が既にあるジャンルなら曲はそちらにまとめる。
/// 名前の規則は曲のジャンルと同じ（頭の # は落とす）。返すのは `{genre, songs}`（新しい名前と書き換えた曲の数）
async fn api_edit_genre_name(
    State(st): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<EditGenreNameRequest>,
) -> Response {
    if let Err(denied) = authorize_edit(&st, &headers) {
        return denied;
    }
    let to = match clean_genre(&req.to) {
        Ok(Some(to)) => to,
        Ok(None) => return error_response(StatusCode::BAD_REQUEST, "genre name is empty"),
        Err(msg) => return error_response(StatusCode::BAD_REQUEST, msg),
    };
    if to == req.from {
        return error_response(StatusCode::BAD_REQUEST, "nothing to change");
    }
    let db = st.db.lock().unwrap();
    let result = (|| {
        if !db.genre_counts()?.iter().any(|(g, _)| *g == req.from) {
            return Ok(Err(error_response(StatusCode::NOT_FOUND, "genre not found")));
        }
        // まとめる先にも説明などがあると、どちらを残すか決められない
        if db.get_genre_note(&req.from)?.is_some() && db.get_genre_note(&to)?.is_some() {
            return Ok(Err(error_response(
                StatusCode::CONFLICT,
                "both genres have a description or era/region/type; clear one of them first",
            )));
        }
        let songs = db.rename_genre(&req.from, &to)?;
        Ok(Ok(Json(serde_json::json!({ "genre": to, "songs": songs })).into_response()))
    })();
    match result {
        Ok(Ok(res) | Err(res)) => res,
        Err(e) => AppError(e).into_response(),
    }
}

// ========== 曲の説明の日本語訳 ==========

/// 訳すものが無いときに、念のため見直す間隔（起こされればすぐ動く）
const TRANSLATE_RECHECK: Duration = Duration::from_secs(60 * 60);

/// 訳せなかったときに、やり直すまで待つ長さ（失敗した回数ごと。最後のものを繰り返す）
const TRANSLATE_RETRY: [Duration; 4] = [
    Duration::from_secs(60),
    Duration::from_secs(10 * 60),
    Duration::from_secs(60 * 60),
    Duration::from_secs(6 * 60 * 60),
];

/// 日本語訳の無い説明を、1件ずつ Claude Code で訳して入れる。
/// 説明が書き換わると起こされる。訳せなかったものは TRANSLATE_RETRY だけ待ってやり直す
fn spawn_translator(st: Shared, translator: ClaudeTranslator, woken: mpsc::Receiver<()>) {
    std::thread::spawn(move || {
        let Some(state) = st.translate.as_ref() else { return };
        loop {
            let pending = st.db.lock().unwrap().untranslated_descriptions().unwrap_or_else(|e| {
                eprintln!("translate: {e:#}");
                Vec::new()
            });
            let mut wait = TRANSLATE_RECHECK;
            for (artist, track, source) in pending {
                let key = (artist, track);
                let waiting = state.failures.lock().unwrap().get(&key).and_then(|f| {
                    (f.source == source).then(|| f.retry_at.saturating_duration_since(Instant::now()))
                });
                if let Some(left) = waiting.filter(|left| !left.is_zero()) {
                    wait = wait.min(left);
                    continue;
                }
                let (artist, track) = &key;
                match translator.translate(&source) {
                    Ok(ja) => {
                        state.failures.lock().unwrap().remove(&key);
                        match st.db.lock().unwrap().set_description_ja(artist, track, &source, &ja) {
                            Ok(true) => println!("translate: {artist} - {track}"),
                            // 訳している間に説明が書き換わった。次の周で訳し直す
                            Ok(false) => wait = Duration::ZERO,
                            Err(e) => eprintln!("translate: {artist} - {track}: {e:#}"),
                        }
                    }
                    Err(e) => {
                        let mut failures = state.failures.lock().unwrap();
                        let attempts = failures
                            .get(&key)
                            .filter(|f| f.source == source)
                            .map_or(0, |f| f.attempts)
                            + 1;
                        let delay = TRANSLATE_RETRY[(attempts as usize - 1).min(TRANSLATE_RETRY.len() - 1)];
                        eprintln!(
                            "translate: {artist} - {track}: {e:#} (retry in {}m)",
                            delay.as_secs() / 60
                        );
                        wait = wait.min(delay);
                        failures.insert(key, TranslateFailure { source, attempts, retry_at: Instant::now() + delay });
                    }
                }
            }
            match woken.recv_timeout(wait) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
            // 続けて起こされた分はまとめて1周で済ませる
            while woken.try_recv().is_ok() {}
        }
    });
}

/// ListenBrainz の再生を1分ごとに取り込む（TUI を閉じている間も）
fn spawn_listenbrainz_sync(user: String, plays_path: PathBuf, error: Arc<Mutex<Option<String>>>) {
    std::thread::spawn(move || {
        let plays = match PlayDb::open(&plays_path) {
            Ok(plays) => plays,
            Err(e) => {
                *error.lock().unwrap() = Some(format!("{e:#}"));
                return;
            }
        };
        // ListenBrainz 側の件数。変わっていなければ再生を取りに行かない
        let mut known_count = None;
        loop {
            let result = (|| -> Result<usize> {
                let latest = plays.last_listenbrainz_at()?;
                match kpop_tui::plays::fetch_listenbrainz(&user, known_count, latest)? {
                    None => Ok(0),
                    Some(update) => {
                        let n = plays.insert_listenbrainz(&update.plays)?;
                        known_count = Some(update.count);
                        Ok(n)
                    }
                }
            })();
            match result {
                Ok(n) => {
                    *error.lock().unwrap() = None;
                    if n > 0 {
                        println!("ListenBrainz: {} new plays", n);
                    }
                }
                Err(e) => {
                    eprintln!("ListenBrainz: {e:#}");
                    *error.lock().unwrap() = Some(format!("{e:#}"));
                }
            }
            std::thread::sleep(LISTENBRAINZ_SYNC_INTERVAL);
        }
    });
}
