use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use crate::db::Database;
use crate::models::{ArtistData, BpmTrackInfo, Config, GenreNote, GenreSummary, ScrapedSongInfo, TrackData, TrackNote, CreditData, WriterData};
use crate::plays::{ListenBrainzUpdate, PlayDb, TrackKey};
use crate::ranking::{rank_writers, RankBy, WriterCredit, WriterRank, ROLES};
use crate::sync::{self, PullRequest, Pulled, Store};

/// サーバーに変わった分を見に行く間隔（再生は ListenBrainz からサーバーに1分ごとに入る）
const SERVER_SYNC_INTERVAL: Duration = Duration::from_secs(60);

/// ListenBrainz を見に行く間隔。再生は曲を聴き終わってから届くので、この程度で十分追いつく
/// （毎回は件数だけを見て、増えていたときだけ再生を取る）
const LISTENBRAINZ_SYNC_INTERVAL: Duration = Duration::from_secs(60);

/// 操作モード
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Insert,
    Search,
    Visual,  // ViewArtistData用: 並び替え・削除
}

/// 画面の種類
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    // メインメニュー
    MainMenu,
    // Input
    InputMenu,
    InputAutoAdd,
    InputCreditData,
    InputTrackData,
    InputArtistData,
    InputWriterData,
    InputWriterAka,
    // Search
    SearchMenu,
    SearchWriter,
    SearchWriterResult { name: String },
    SearchTrack,
    SearchTrackResult { artist: String, track: String },
    // View
    ViewMenu,
    ViewLog,
    ViewCreditData,
    ViewTrackData,
    ViewGenre,
    ViewGenreResult { genre: String },
    ViewArtistData,
    ViewWriterData,
    // Ranking
    RankingMenu,
    RankingWriter,
    // Quiz
    Quiz,
    QuizResult,
    QuizFinal,
}

/// 文章の枠（ブラウザ版で書いたものを読むだけ。TUI からは書き換えない）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotePanel {
    /// 曲の説明（日本語訳があれば既定は訳）
    Description,
    /// 貼ったままの詳しいクレジット
    FullCredits,
    /// ジャンルの説明（Markdown）
    GenreDescription,
}

/// メニュー項目
#[derive(Debug, Clone)]
pub struct MenuItem {
    pub label: String,
    pub screen: Screen,
}

/// アプリケーション状態
pub struct App {
    /// kpop.db。[server] があればサーバーの写しで、書き込みはサーバーにも送る
    pub db: Store,
    pub config: Config,
    pub running: bool,
    pub mode: Mode,
    pub screen: Screen,
    pub screen_stack: Vec<(Screen, usize, usize, usize)>, // (screen, list_index, list_offset, menu_index)

    // メニュー選択
    pub menu_index: usize,
    pub menu_items: Vec<MenuItem>,

    // リスト表示
    pub list_index: usize,
    pub list_offset: usize,
    pub visible_rows: usize,  // 表示可能な行数（描画時に更新）

    // テキスト入力
    pub input_buffer: String,
    pub input_cursor: usize,
    pub input_label: String,

    // 補完
    pub suggestions: Vec<String>,
    pub suggestion_index: usize,

    // フォーム入力（複数フィールド）
    pub form_fields: Vec<FormField>,
    pub form_index: usize,

    // データ表示
    pub credits: Vec<CreditData>,
    pub artists: Vec<ArtistData>,
    pub writers: Vec<WriterData>,
    pub tracks: Vec<TrackData>,
    pub track_filter: TrackFilter,
    /// ViewTrackDataの選択中の列（TRACK_COLUMNSの添字）
    pub track_column: usize,
    /// ViewTrackDataの並び替え: (列, 降順か)。Noneなら既定の並び
    pub track_sort: Option<(usize, bool)>,

    // View > Genre
    /// ジャンルの一覧。曲の多い順
    pub genres: Vec<GenreSummary>,
    /// ViewGenreResult: そのジャンルの曲（新しい順）
    pub genre_songs: Vec<TrackData>,
    /// ViewGenreResult: ジャンルの説明
    pub genre_note: Option<GenreNote>,

    // 文章の枠（曲の Description・Full Credits、ジャンルの説明）
    /// 曲の画面（MainMenu などのメニュー・SearchTrackResult）に出している曲の説明と Full Credits
    pub song_note: Option<TrackNote>,
    /// 曲の説明を原文で出すか（日本語訳があるときだけ効く。既定は訳。画面を出ても残す）
    pub note_original: bool,
    /// Tabで選んでいる枠。0 は一覧（Credits・メニュー・曲）、i は note_panels()[i - 1]
    pub note_focus: usize,
    /// 枠ごとのスクロール位置（note_panels() の並び）。描くときに末尾を超えないよう詰める
    pub note_scroll: [u16; 2],
    /// 枠ごとの見えている行数（描くときに入れる。半ページ送りに使う）
    pub note_height: [u16; 2],

    // 検索結果
    pub search_results: Vec<CreditData>,
    pub search_track_data: Option<TrackData>,
    pub search_artist_label: Option<String>,
    pub writer_stats: Vec<(String, i64)>,
    pub writer_yearly: Vec<(String, i64)>,
    pub writer_aoty_count: i64,
    pub writer_soty_count: i64,
    pub writer_total_count: i64,
    pub search_writer_data: Option<WriterData>,
    pub writer_ranks: Vec<(String, i64)>,
    /// SearchWriterResultの作家の再生回数と順位（Statisticsのplays行）。曲が1つも無ければNone
    pub search_writer_rank: Option<WriterRank>,
    pub writer_data_names: std::collections::HashSet<String>,

    // View内検索
    pub search_query: String,
    pub search_match_indices: Vec<usize>,
    pub search_match_pos: usize, // search_match_indices内の現在位置

    // 入力中のデータ
    pub current_artist: String,
    pub current_track: String,
    // 編集時のSOTY/AOTY保持
    pub edit_is_soty: bool,
    pub edit_is_aoty: bool,

    // メッセージ
    pub message: Option<String>,
    pub error: Option<String>,

    // gg用の待機状態
    pub pending_g: bool,
    // jj用の待機状態（インサートモード）
    pub pending_j: bool,
    // Suggestions選択中（インサートモードでCtrl+p）
    pub selecting_suggestion: bool,

    // ViewArtistData用: undo/redo
    pub artist_undo_stack: Vec<ArtistAction>,
    pub artist_redo_stack: Vec<ArtistAction>,
    // ViewArtistData用: インライン編集
    pub editing_field: Option<usize>,  // 0=Label, 1=Memo
    pub edit_buffer: String,
    pub edit_cursor: usize,

    // ローディング状態
    pub loading: bool,
    pub loading_message: String,
    pub scrape_receiver: Option<mpsc::Receiver<Result<ScrapedSongInfo, String>>>,
    pub tick: usize,

    // songbpm.comバックグラウンド検索
    pub bpm_receiver: Option<mpsc::Receiver<Result<Vec<BpmTrackInfo>, String>>>,
    pub bpm_matches: Vec<BpmTrackInfo>,
    pub bpm_pending_matches: Vec<BpmTrackInfo>,

    // Spotify再生状態
    pub spotify_playing: bool,
    pub spotify_url: String,
    pub spotify_receiver: Option<mpsc::Receiver<Result<String, String>>>,

    // フォーム上部の表示専用ラベル（j/kで選択不可）
    pub form_header: String,

    // アルバムアートASCII表示
    pub album_art_cache: HashMap<String, crate::scraper::AsciiArt>,
    pub album_art_receiver: Option<mpsc::Receiver<Result<(String, crate::scraper::AsciiArt), String>>>,
    pub album_art_current: Option<crate::scraper::AsciiArt>,

    // WriterAka: 単語一致ペア (name_a, name_b, is_aka)
    pub aka_pairs: Vec<(String, String, bool)>,

    // Around-The-Day Drops: (MM-DD, Vec<(year, artist, track)>)
    pub around_day_drops: Vec<(String, Vec<(String, String, String)>)>,

    // Today's Drops用: MainMenuでロードしたartist/trackを保持
    pub home_artist: String,
    pub home_track: String,
    /// 今日の曲が見つからず、ランダムフォールバックした場合true
    pub is_random_fallback: bool,

    // ViewLog: 削除確認待ち
    pub pending_delete_index: Option<usize>,
    // ViewLog: 削除Undo用スタック
    pub log_undo_stack: Vec<CreditData>,
    // ViewLog: アルバム名インライン編集中
    pub editing_log_album: bool,
    // InputTrackData: BPM検索用アーティスト名の入力中（edit_bufferを使う）
    pub editing_bpm_artist: bool,

    // AutoAdd状態
    pub auto_add_rows: Vec<AutoAddRow>,
    pub auto_add_phase: AutoAddPhase,
    /// true なら「最新曲より新しいものだけ」で切らず、お気に入りを全件候補にする（r で取り直したとき）
    pub auto_add_all: bool,
    pub auto_add_next_id: u64,
    pub auto_add_rx: Option<mpsc::Receiver<AutoAddMsg>>,
    /// ワーカーへの中断指示。go_to/go_backと Esc で立てる
    pub auto_add_cancel: Arc<AtomicBool>,
    /// インライン編集中のフィールド: 0=Track, 1=Artist
    pub auto_add_editing: Option<usize>,
    /// Tabで下のTrackData枠にフォーカスしているか
    pub auto_add_detail_focus: bool,
    /// TrackData枠の選択中フィールド（AUTO_ADD_DETAIL_FIELDSの添字）
    pub auto_add_detail_index: usize,
    /// チェック済み件数 / 全体（進捗表示用）
    pub auto_add_done: usize,
    pub auto_add_total: usize,
    /// BPM取得ワーカー（Geniusチェックとは別サイトなので並行して走らせる）
    pub auto_add_bpm_rx: Option<mpsc::Receiver<AutoAddMsg>>,
    pub auto_add_bpm_cancel: Arc<AtomicBool>,

    // Quiz状態
    pub quiz_questions: Vec<(String, String, String)>, // (artist, track, spotify_url)
    pub quiz_current: usize,
    pub quiz_score: usize,
    pub quiz_last_correct: bool,
    pub quiz_last_answer: String,
    pub quiz_last_actual: String,

    // 再生回数（ViewTrackDataのPlays列）
    pub plays: PlayDb,
    pub play_counts: HashMap<TrackKey, i64>,
    /// play_countsを数えたときの再生ログとTrackDataの状態（PlayDb::counts_key）。
    /// 数えるのに0.3秒ほどかかるので、変わっていなければ数え直さない
    play_counts_key: Option<u64>,
    /// RankingWriter: 曲数・再生回数のどちらで並べるか。画面を出ても残す
    pub ranking_by: RankBy,
    /// RankingWriter: Roleの絞り込み。0は全Role、1以降はROLES[i - 1]。画面を出ても残す
    pub ranking_role: usize,
    /// RankingWriter: ranking_by・ranking_roleで並べた作家
    pub writer_ranking: Vec<WriterRank>,
    /// RankingWriter: 全作家の関わった曲。並べ替えるたびにDBを引かないよう、画面に入るときに読んでおく
    writer_credits: Vec<WriterCredit>,
    /// SearchTrackのPlays枠: 表示曲の月ごとの再生回数（"YYYY-MM" → 回数）
    pub track_monthly_plays: BTreeMap<String, i64>,
    pub listenbrainz_rx: Option<mpsc::Receiver<Result<Option<ListenBrainzUpdate>, String>>>,
    pub listenbrainz_next_sync: Option<Instant>,
    /// 取り込み済みの ListenBrainz 側の再生の件数。変わっていなければ再生を取りに行かない
    pub listenbrainz_count: Option<u64>,
    /// 直近の同期の失敗。ViewTrackDataのタイトルに出す
    pub listenbrainz_error: Option<String>,
    /// サーバーからの取り込み（[server] があるときだけ）。結果と、始めたときの書き込みの回数
    server_rx: Option<mpsc::Receiver<(Result<Pulled, String>, u64)>>,
    server_next_sync: Option<Instant>,
    /// 手元の kpop.db を取ったときのサーバーの通し番号。まだ取っていなければ None
    server_rev: Option<i64>,
    /// サーバーに届かないなど、取り込みに失敗していればその内容（ヘッダーに出す）
    pub server_error: Option<String>,
}

/// AutoAdd: 各行のGenius確認状態
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoAddStatus {
    /// 未チェック
    Pending,
    /// チェック中
    Checking,
    /// Geniusページあり
    Ok,
    /// 全候補URLが404
    NotFound,
    /// ネットワークエラー
    NetError,
    /// 既にcredit_dataにある
    Duplicate,
    /// artist_dataに未登録
    NoArtist,
}

/// AutoAdd: 追加候補1曲分
#[derive(Debug, Clone)]
pub struct AutoAddRow {
    /// 安定ID（配列インデックスではない。結果配送に使う）
    pub id: u64,
    /// 編集のたびに+1。古い結果を捨てるために使う
    pub seq: u32,
    pub track: String,
    pub artist: String,
    /// 表示用（複数アーティスト曲）
    pub artists_all: Vec<String>,
    pub added_at: String,
    pub status: AutoAddStatus,
    /// DBに入れる実際のアーティスト名（Genius名優先で解決したもの）
    pub resolved_artist: Option<String>,
    /// チェック成功時のスクレイプ結果。追加時に再取得しないためのキャッシュ
    pub info: Option<ScrapedSongInfo>,
    /// 実際に当たったGeniusのURL（候補のうちどれが通ったか）
    pub genius_url: Option<String>,
    /// Spotifyから取れたアルバム名（Geniusが拾えなかった場合のフォールバック）
    pub spotify_album: Option<String>,
    /// Spotifyから取れたリリース日（同上）
    pub spotify_date: Option<String>,

    // ✗だったときの値。✓になった後も残して表示する
    pub failed_track: Option<String>,
    pub failed_artist: Option<String>,
    pub failed_url: Option<String>,

    // TrackData用
    /// お気に入りのSpotify URL（TrackDataのspotifyに入れる。BPM候補の照合にも使う）
    pub spotify_url: Option<String>,
    /// Spotify APIの曲の長さ（秒）
    pub duration_sec: Option<i64>,
    pub bpm_status: AutoAddBpmStatus,
    /// songbpmの検索に使う名前。最初はSpotify名、Rで行の現在の名前に差し替える
    pub bpm_query_artist: String,
    pub bpm_query_track: String,
    pub bpm_matches: Vec<BpmTrackInfo>,
    /// 選択中の候補
    pub bpm_match_index: usize,
    /// 先頭候補がお気に入りとSpotify IDで一致したか
    pub bpm_exact: bool,
    /// bpm_options()のうち選択中のもの
    pub bpm_choice: usize,
    /// RELEASE_OPTIONSのうち選択中のもの
    pub release: usize,
}

/// AutoAddのTrackData枠で選べるフィールド
pub const AUTO_ADD_DETAIL_FIELDS: [&str; 3] = ["Candidate", "BPM", "Release"];

/// TrackDataのReleaseの選択肢（InputTrackDataと同じ）
pub const RELEASE_OPTIONS: [&str; 3] = ["-", "Title", "Pre"];

impl AutoAddRow {
    /// 選択中の候補
    pub fn bpm_match(&self) -> Option<&BpmTrackInfo> {
        self.bpm_matches.get(self.bpm_match_index)
    }

    /// BPMの選択肢。InputTrackDataと同じく半分・そのまま・倍・MIXX。
    /// 候補がなければ "-"（空欄）とMIXXだけ
    pub fn bpm_options(&self) -> Vec<String> {
        match self.bpm_match().and_then(|m| m.bpm.clone()) {
            Some(b) => match b.parse::<i64>() {
                Ok(n) => vec![(n / 2).to_string(), b, (n * 2).to_string(), "MIXX".to_string()],
                Err(_) => vec![b, "MIXX".to_string()],
            },
            None => vec!["-".to_string(), "MIXX".to_string()],
        }
    }

    /// 候補を切り替えたときの初期選択（数値ならそのままの値）
    pub fn default_bpm_choice(&self) -> usize {
        let numeric = self
            .bpm_match()
            .and_then(|m| m.bpm.as_ref())
            .is_some_and(|b| b.parse::<i64>().is_ok());
        if numeric { 1 } else { 0 }
    }

    /// DBに入れるBPM。"-" は未入力
    pub fn bpm_value(&self) -> Option<String> {
        self.bpm_options()
            .get(self.bpm_choice)
            .filter(|b| b.as_str() != "-")
            .cloned()
    }
}

/// AutoAdd: 各行のBPM取得状態
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoAddBpmStatus {
    Pending,
    Fetching,
    Found,
    NotFound,
    Error,
}

/// AutoAdd: 画面の進行状態
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoAddPhase {
    Idle,
    Fetching,
    Checking,
    Ready,
    Empty,
}

/// AutoAdd: ワーカースレッドからのメッセージ
#[derive(Debug)]
pub enum AutoAddMsg {
    /// お気に入り取得完了
    Liked(Result<Vec<crate::spotify::LikedTrack>, String>),
    /// 1行のGenius確認完了
    Checked {
        id: u64,
        seq: u32,
        result: crate::scraper::GeniusCheck,
    },
    /// スキャン全体の中断
    Aborted(String),
    /// 1行のBPM取得完了。(候補, 先頭がSpotify IDで一致したか)
    Bpm {
        id: u64,
        result: Result<(Vec<BpmTrackInfo>, bool), String>,
    },
}

/// TrackDataフィルタ
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackFilter {
    All,
    Soty,
    Aoty,
}

/// ViewTrackDataの列
pub const TRACK_COLUMNS: [&str; 10] =
    ["Artist", "Label", "Date", "Album", "Track", "Genre", "Dur", "BPM", "Rel", "Plays"];

/// ViewTrackDataの並び替えキー。空欄は昇順・降順どちらでも末尾に置く
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum TrackSortKey {
    Num(i64),
    Text(String),
    Empty,
}

impl TrackSortKey {
    fn text(s: Option<&str>) -> Self {
        match s {
            Some(s) if !s.is_empty() => Self::Text(s.to_lowercase()),
            _ => Self::Empty,
        }
    }
}

/// ArtistData操作（undo/redo用）
#[derive(Debug, Clone)]
pub enum ArtistAction {
    Move { from: usize, to: usize },
    Delete { index: usize, data: ArtistData },
    Edit { index: usize, old: ArtistData, new: ArtistData },
}

/// フォームフィールド
#[derive(Debug, Clone)]
pub struct FormField {
    pub label: String,
    pub value: String,
    pub cursor: usize,
    /// 選択肢（空ならテキスト入力、非空ならリスト選択型）
    pub options: Vec<String>,
    /// 選択中のインデックス（リスト選択型用）
    pub selected: usize,
}

impl FormField {
    pub fn new(label: &str) -> Self {
        Self {
            label: label.to_string(),
            value: String::new(),
            cursor: 0,
            options: Vec::new(),
            selected: 0,
        }
    }

    pub fn with_value(label: &str, value: &str) -> Self {
        Self {
            label: label.to_string(),
            value: value.to_string(),
            cursor: value.len(),
            options: Vec::new(),
            selected: 0,
        }
    }

    pub fn select(label: &str, options: Vec<&str>, default: usize) -> Self {
        let opts: Vec<String> = options.iter().map(|s| s.to_string()).collect();
        let value = opts.get(default).cloned().unwrap_or_default();
        Self {
            label: label.to_string(),
            value,
            cursor: 0,
            options: opts,
            selected: default,
        }
    }

    pub fn is_select(&self) -> bool {
        !self.options.is_empty()
    }
}

impl App {
    pub fn new(db: Store, plays: PlayDb, config: Config) -> Self {
        let menu_items = vec![
            MenuItem {
                label: "Input".to_string(),
                screen: Screen::InputMenu,
            },
            MenuItem {
                label: "Search".to_string(),
                screen: Screen::SearchMenu,
            },
            MenuItem {
                label: "View".to_string(),
                screen: Screen::ViewMenu,
            },
            MenuItem {
                label: "Ranking".to_string(),
                screen: Screen::RankingMenu,
            },
            MenuItem {
                label: "Quiz".to_string(),
                screen: Screen::Quiz,
            },
        ];

        let mut app = Self {
            db,
            config,
            running: true,
            mode: Mode::Normal,
            screen: Screen::MainMenu,
            screen_stack: Vec::new(),
            menu_index: 0,
            menu_items,
            list_index: 0,
            list_offset: 0,
            visible_rows: 20,  // デフォルト値、描画時に更新
            input_buffer: String::new(),
            input_cursor: 0,
            input_label: String::new(),
            suggestions: Vec::new(),
            suggestion_index: 0,
            form_fields: Vec::new(),
            form_index: 0,
            credits: Vec::new(),
            artists: Vec::new(),
            writers: Vec::new(),
            tracks: Vec::new(),
            track_filter: TrackFilter::All,
            track_column: 0,
            track_sort: None,
            genres: Vec::new(),
            genre_songs: Vec::new(),
            genre_note: None,
            song_note: None,
            note_original: false,
            note_focus: 0,
            note_scroll: [0; 2],
            note_height: [0; 2],
            search_results: Vec::new(),
            search_track_data: None,
            search_artist_label: None,
            writer_stats: Vec::new(),
            writer_yearly: Vec::new(),
            writer_aoty_count: 0,
            writer_soty_count: 0,
            writer_total_count: 0,
            search_writer_data: None,
            writer_ranks: Vec::new(),
            search_writer_rank: None,
            writer_data_names: std::collections::HashSet::new(),
            search_query: String::new(),
            search_match_indices: Vec::new(),
            search_match_pos: 0,
            current_artist: String::new(),
            current_track: String::new(),
            edit_is_soty: false,
            edit_is_aoty: false,
            message: None,
            error: None,
            pending_g: false,
            pending_j: false,
            selecting_suggestion: false,
            artist_undo_stack: Vec::new(),
            artist_redo_stack: Vec::new(),
            editing_field: None,
            edit_buffer: String::new(),
            edit_cursor: 0,
            loading: false,
            loading_message: String::new(),
            scrape_receiver: None,
            tick: 0,
            bpm_receiver: None,
            bpm_matches: Vec::new(),
            bpm_pending_matches: Vec::new(),
            spotify_playing: false,
            spotify_url: String::new(),
            spotify_receiver: None,
            form_header: String::new(),
            album_art_cache: HashMap::new(),
            album_art_receiver: None,
            album_art_current: None,
            aka_pairs: Vec::new(),
            around_day_drops: Vec::new(),
            home_artist: String::new(),
            home_track: String::new(),
            is_random_fallback: false,
            pending_delete_index: None,
            log_undo_stack: Vec::new(),
            editing_log_album: false,
            editing_bpm_artist: false,
            auto_add_rows: Vec::new(),
            auto_add_phase: AutoAddPhase::Idle,
            auto_add_all: false,
            auto_add_next_id: 0,
            auto_add_rx: None,
            auto_add_cancel: Arc::new(AtomicBool::new(false)),
            auto_add_editing: None,
            auto_add_detail_focus: false,
            auto_add_detail_index: 0,
            auto_add_done: 0,
            auto_add_total: 0,
            auto_add_bpm_rx: None,
            auto_add_bpm_cancel: Arc::new(AtomicBool::new(false)),
            quiz_questions: Vec::new(),
            quiz_current: 0,
            quiz_score: 0,
            quiz_last_correct: false,
            quiz_last_answer: String::new(),
            quiz_last_actual: String::new(),
            plays,
            play_counts: HashMap::new(),
            play_counts_key: None,
            ranking_by: RankBy::Songs,
            ranking_role: 0,
            writer_ranking: Vec::new(),
            writer_credits: Vec::new(),
            track_monthly_plays: BTreeMap::new(),
            listenbrainz_rx: None,
            listenbrainz_next_sync: None,
            listenbrainz_count: None,
            listenbrainz_error: None,
            server_rx: None,
            server_next_sync: None,
            server_rev: None,
            server_error: None,
        };
        app.load_screen_data();
        app
    }

    /// ViewTrackDataの一覧を読み直し、track_filterで絞り込んでtrack_sortの列で並べ替える
    pub fn load_tracks(&mut self) {
        let mut tracks = self.db.get_all_track_data().unwrap_or_default();
        match self.track_filter {
            TrackFilter::All => {}
            TrackFilter::Soty => tracks.retain(|t| t.is_soty),
            TrackFilter::Aoty => tracks.retain(|t| t.is_aoty),
        }
        self.tracks = match self.track_sort {
            Some((column, desc)) => sort_tracks(tracks, column, desc, &self.play_counts),
            None => tracks,
        };
    }

    /// 曲ごとの再生回数（ViewTrackDataのPlays列など）を数え直す。
    /// 再生ログもTrackDataも前回から変わっていなければ前回の結果を使う
    pub fn refresh_play_counts(&mut self) {
        let tracks = self.db.get_all_track_data().unwrap_or_default();
        let key = self.plays.counts_key(&tracks).ok();
        if key.is_some() && key == self.play_counts_key {
            return;
        }
        match self.plays.play_counts(&tracks) {
            Ok(counts) => {
                self.play_counts = counts;
                self.play_counts_key = key;
            }
            Err(_) => {
                self.play_counts = HashMap::new();
                self.play_counts_key = None;
            }
        }
    }

    /// SearchWriterResultのplays行と曲リストのPlays列を数え直す
    pub fn refresh_writer_result_plays(&mut self) {
        let Screen::SearchWriterResult { name } = &self.screen else {
            return;
        };
        let primary = self.db.get_primary_name(name).unwrap_or_else(|_| name.clone());
        self.refresh_play_counts();
        let credits = self.db.get_writer_credits().unwrap_or_default();
        self.search_writer_rank = rank_writers(&credits, &self.play_counts, None, RankBy::Plays)
            .into_iter()
            .find(|w| w.name == primary);
    }

    /// RankingWriterのRoleの絞り込み。Noneなら全Role
    pub fn ranking_role(&self) -> Option<&'static str> {
        self.ranking_role.checked_sub(1).map(|i| ROLES[i])
    }

    /// RankingWriterの一覧をranking_by・ranking_roleで並べ直し、先頭に戻る（ViewTrackDataの並べ替えと同じ）
    pub fn rerank_writers(&mut self) {
        self.writer_ranking = rank_writers(&self.writer_credits, &self.play_counts, self.ranking_role(), self.ranking_by);
        self.list_index = 0;
        self.list_offset = 0;
    }

    /// SearchTrackのPlays枠を数え直す
    pub fn refresh_track_plays(&mut self) {
        let Screen::SearchTrackResult { artist, track } = &self.screen else {
            return;
        };
        let tracks = self.db.get_all_track_data().unwrap_or_default();
        let key = (artist.clone(), track.clone());
        self.track_monthly_plays = self.plays.monthly_plays(&tracks, &key).unwrap_or_default();
    }

    /// ListenBrainzの同期をバックグラウンドで始める。
    /// 設定が無い・同期中・前回から間がないときは何もしない
    pub fn maybe_start_listenbrainz_sync(&mut self) {
        // サーバーにつないでいれば、ListenBrainz はサーバーが取り込む（その分は tick_server_sync で写す）
        if self.db.remote().is_some() {
            return;
        }
        let Some(user) = self.config.listenbrainz_user().map(|u| u.to_string()) else {
            return;
        };
        if self.listenbrainz_rx.is_some() || self.listenbrainz_next_sync.is_some_and(|t| Instant::now() < t) {
            return;
        }
        self.listenbrainz_next_sync = Some(Instant::now() + LISTENBRAINZ_SYNC_INTERVAL);

        let known_count = self.listenbrainz_count;
        let latest = self.plays.last_listenbrainz_at().ok().flatten();
        let (tx, rx) = mpsc::channel();
        self.listenbrainz_rx = Some(rx);
        std::thread::spawn(move || {
            let result = crate::plays::fetch_listenbrainz(&user, known_count, latest).map_err(|e| e.to_string());
            let _ = tx.send(result);
        });
    }

    /// ListenBrainzの同期結果を取り込む
    pub fn finish_listenbrainz_sync(&mut self, result: Result<Option<ListenBrainzUpdate>, String>) {
        let inserted = result.and_then(|update| match update {
            // 件数が変わっていない
            None => Ok(0),
            Some(update) => {
                let n = self.plays.insert_listenbrainz(&update.plays).map_err(|e| e.to_string())?;
                self.listenbrainz_count = Some(update.count);
                Ok(n)
            }
        });
        match inserted {
            Ok(n) => {
                self.listenbrainz_error = None;
                if n > 0 {
                    self.refresh_plays_on_screen();
                }
            }
            Err(e) => self.listenbrainz_error = Some(e),
        }
    }

    /// 再生が増えたときに、今の画面の再生回数を数え直す。
    /// 他の画面にいる間は数え直さない（ViewTrackData・SearchTrackなどに入るときに数える）。
    /// RankingWriterは数え直すと並びが変わってカーソルの下の作家が入れ替わるので、入り直すまでそのまま
    fn refresh_plays_on_screen(&mut self) {
        match self.screen {
            Screen::ViewTrackData | Screen::ViewGenreResult { .. } => self.refresh_play_counts(),
            Screen::SearchTrackResult { .. } => self.refresh_track_plays(),
            Screen::SearchWriterResult { .. } => self.refresh_writer_result_plays(),
            _ => {}
        }
    }

    /// サーバーから変わった分を取り込む（メインループから毎回呼ぶ）。
    /// 間隔が空いていれば別スレッドで取りに行き、届いていれば写しに入れる
    pub fn tick_server_sync(&mut self) {
        if let Some(rx) = self.server_rx.take() {
            match rx.try_recv() {
                Ok((result, writes_at_start)) => self.finish_server_sync(result, writes_at_start),
                Err(mpsc::TryRecvError::Empty) => self.server_rx = Some(rx),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.server_error = Some("sync thread disconnected".to_string());
                }
            }
            return;
        }

        let Some(remote) = self.db.remote().cloned() else {
            return;
        };
        if self.server_next_sync.is_some_and(|t| Instant::now() < t) {
            return;
        }
        self.server_next_sync = Some(Instant::now() + SERVER_SYNC_INTERVAL);

        let (plays_count, plays_max_rowid) = self.plays.version().unwrap_or((0, 0));
        let req = PullRequest {
            known_rev: self.server_rev,
            plays_max_rowid,
            plays_count,
            snapshot_path: self.db.path().with_extension("db.download"),
        };
        let writes_at_start = self.db.writes();
        let (tx, rx) = mpsc::channel();
        self.server_rx = Some(rx);
        std::thread::spawn(move || {
            let result = sync::pull(&remote, &req).map_err(|e| sync::describe(&e));
            let _ = tx.send((result, writes_at_start));
        });
    }

    fn finish_server_sync(&mut self, result: Result<Pulled, String>, writes_at_start: u64) {
        let pulled = match result {
            Ok(pulled) => pulled,
            Err(e) => {
                self.server_error = Some(e);
                return;
            }
        };
        self.server_error = None;
        self.listenbrainz_error = pulled.listenbrainz_error;

        if let Some(rev) = pulled.snapshot_rev {
            let snapshot = self.db.path().with_extension("db.download");
            if self.db.writes() != writes_at_start {
                // 取っている間に書き込んだので、この写しにはその分が入っていないかもしれない。すぐ取り直す
                let _ = std::fs::remove_file(&snapshot);
                self.server_next_sync = None;
            } else {
                match self.db.replace_with(&snapshot) {
                    Ok(()) => {
                        self.server_rev = Some(rev);
                        // 初めての起動では写しが空のまま MainMenu を出しているので、Today's Drops を出し直す
                        if matches!(self.screen, Screen::MainMenu) && self.home_artist.is_empty() {
                            self.load_screen_data();
                        }
                    }
                    Err(e) => self.server_error = Some(format!("{e:#}")),
                }
            }
        }

        let plays = pulled.plays;
        let inserted = (|| -> anyhow::Result<usize> {
            if plays.reset {
                self.plays.clear()?;
            }
            self.plays.insert_rows(&plays.rows)
        })();
        match inserted {
            Ok(n) if n > 0 || plays.reset => self.refresh_plays_on_screen(),
            Ok(_) => {}
            Err(e) => self.server_error = Some(format!("{e:#}")),
        }
    }

    /// 画面を遷移
    /// お気に入り取得をバックグラウンドで開始する。
    /// DBは触らない（rusqliteのConnectionは!Syncなのでスレッドに渡せない）。
    pub fn start_auto_add_fetch(&mut self) {
        let (tx, rx) = mpsc::channel();
        // 前のワーカーが生きていても新しいフラグに差し替えることで巻き添えを防ぐ
        let cancel = Arc::new(AtomicBool::new(false));
        self.auto_add_cancel = Arc::clone(&cancel);
        self.auto_add_rx = Some(rx);
        self.auto_add_phase = AutoAddPhase::Fetching;

        std::thread::spawn(move || {
            let result = crate::spotify::fetch_liked_tracks(&cancel).map_err(|e| e.to_string());
            let _ = tx.send(AutoAddMsg::Liked(result));
        });
    }

    /// 指定した行のGenius確認をバックグラウンドで開始する（チェック／再チェック共通）。
    /// 結果は id+seq で返ってくるので、途中で行を消しても別の行に結果が付かない。
    pub fn start_auto_add_check(&mut self, targets: Vec<(u64, u32, String, String)>) {
        if targets.is_empty() {
            self.auto_add_phase = AutoAddPhase::Ready;
            return;
        }

        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.auto_add_cancel = Arc::clone(&cancel);
        self.auto_add_rx = Some(rx);
        self.auto_add_phase = AutoAddPhase::Checking;
        self.auto_add_done = 0;
        self.auto_add_total = targets.len();

        let config = self.config.clone();

        std::thread::spawn(move || {
            let mut consecutive_net_errors = 0;
            let mut last_error = String::new();

            for (id, seq, artist, track) in targets {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }

                let result = crate::scraper::check_genius(&artist, &track, &config, &cancel);

                // ネットワークが落ちている・トークンが無い状態で全件叩き続けても時間の無駄なので、
                // 連続で失敗したらスキャンごと打ち切る
                if let crate::scraper::GeniusCheck::NetworkError(e) = &result {
                    consecutive_net_errors += 1;
                    last_error = e.clone();
                } else {
                    consecutive_net_errors = 0;
                }

                if tx.send(AutoAddMsg::Checked { id, seq, result }).is_err() {
                    return;
                }

                if consecutive_net_errors >= 3 {
                    let _ = tx.send(AutoAddMsg::Aborted(format!("Genius error - {}", last_error)));
                    return;
                }

                // Geniusに連打しない
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
        });
    }

    /// 指定した行のBPM取得をバックグラウンドで開始する。
    /// 前のワーカーは止めるので、取得中の行も呼び出し側でtargetsに含めること。
    /// targets: (id, artist, track, spotify_url)
    pub fn start_auto_add_bpm(&mut self, targets: Vec<(u64, String, String, Option<String>)>) {
        self.auto_add_bpm_cancel.store(true, Ordering::Relaxed);
        if targets.is_empty() {
            self.auto_add_bpm_rx = None;
            return;
        }

        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.auto_add_bpm_cancel = Arc::clone(&cancel);
        self.auto_add_bpm_rx = Some(rx);

        std::thread::spawn(move || {
            for (id, artist, track, spotify_url) in targets {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let result =
                    crate::scraper::search_songbpm_for_spotify(&artist, &track, spotify_url.as_deref())
                        .map_err(|e| e.to_string());
                if tx.send(AutoAddMsg::Bpm { id, result }).is_err() {
                    return;
                }
            }
        });
    }

    /// AutoAdd画面から離れるときの後始末。
    /// ワーカーは receiver を落としただけでは止まらないので、必ずキャンセルフラグを立てる。
    fn clear_auto_add(&mut self) {
        self.auto_add_cancel.store(true, Ordering::Relaxed);
        self.auto_add_rx = None;
        self.auto_add_bpm_cancel.store(true, Ordering::Relaxed);
        self.auto_add_bpm_rx = None;
        self.auto_add_rows.clear();
        self.auto_add_phase = AutoAddPhase::Idle;
        self.auto_add_editing = None;
        self.auto_add_detail_focus = false;
        self.auto_add_detail_index = 0;
        self.auto_add_done = 0;
        self.auto_add_total = 0;
    }

    /// AutoAdd: NoArtistの行をDBと照合し直す（Geniusは叩かない。infoはキャッシュ済み）
    pub fn refresh_auto_add_artists(&mut self) {
        for row in self.auto_add_rows.iter_mut() {
            if row.status != AutoAddStatus::NoArtist {
                continue;
            }
            let Some(info) = row.info.as_ref() else {
                continue;
            };
            let genius_artist = crate::scraper::normalize_artist_name(&info.artist);
            let resolved = if self.db.get_artist(&genius_artist).ok().flatten().is_some() {
                Some(genius_artist)
            } else if self.db.get_artist(&row.artist).ok().flatten().is_some() {
                Some(row.artist.clone())
            } else {
                None
            };
            if resolved.is_some() {
                row.status = AutoAddStatus::Ok;
                row.resolved_artist = resolved;
            }
        }
    }

    pub fn go_to(&mut self, screen: Screen) {
        // InputTrackData以外に遷移する場合はBPM検索を破棄
        if !matches!(screen, Screen::InputTrackData) {
            self.bpm_receiver = None;
        }
        // InputAutoAdd以外に遷移する場合はAutoAdd状態クリア＋ワーカー中断。
        // ただしAutoAddから未登録アーティストの登録に行く場合は、戻ってきて続きをやるので残す
        let auto_add_to_artist = matches!(self.screen, Screen::InputAutoAdd)
            && matches!(screen, Screen::InputArtistData);
        if !matches!(screen, Screen::InputAutoAdd) && !auto_add_to_artist {
            self.clear_auto_add();
        }
        // Quiz系以外に遷移する場合はQuiz状態クリア
        if !matches!(screen, Screen::Quiz | Screen::QuizResult | Screen::QuizFinal) {
            self.quiz_questions.clear();
            self.quiz_current = 0;
            self.quiz_score = 0;
        }
        self.screen_stack.push((self.screen.clone(), self.list_index, self.list_offset, self.menu_index));
        self.screen = screen;
        self.menu_index = 0;
        self.list_index = 0;
        self.list_offset = 0;
        self.mode = Mode::Normal;
        self.input_buffer.clear();
        self.input_cursor = 0;
        self.form_fields.clear();
        self.form_header.clear();
        self.form_index = 0;
        self.current_artist.clear();
        self.current_track.clear();
        self.edit_is_soty = false;
        self.edit_is_aoty = false;
        self.search_query.clear();
        self.search_match_indices.clear();
        self.suggestion_index = 0;
        self.message = None;
        self.error = None;
        self.pending_g = false;
        self.pending_j = false;
        self.selecting_suggestion = false;
        self.reset_note_view();
        if self.screen == Screen::ViewTrackData {
            self.track_filter = TrackFilter::All;
            self.track_column = 0;
            self.track_sort = None;
        }
        self.aka_pairs.clear();
        self.update_menu_items();
        self.load_screen_data();
    }

    /// 前の画面に戻る
    pub fn go_back(&mut self) {
        if let Some((prev, saved_list_index, saved_list_offset, saved_menu_index)) = self.screen_stack.pop() {
            // InputTrackData以外に戻る場合はBPM検索を破棄
            if !matches!(prev, Screen::InputTrackData) {
                self.bpm_receiver = None;
            }
            // InputAutoAdd以外に戻る場合はAutoAdd状態クリア＋ワーカー中断
            if !matches!(prev, Screen::InputAutoAdd) {
                self.clear_auto_add();
            }
            self.screen = prev;
            self.menu_index = saved_menu_index;
            self.list_index = saved_list_index;
            self.list_offset = saved_list_offset;
            self.mode = Mode::Normal;
            self.input_buffer.clear();
            self.form_fields.clear();
            self.form_header.clear();
            self.current_artist.clear();
            self.current_track.clear();
            self.search_query.clear();
            self.search_match_indices.clear();
            self.suggestion_index = 0;
            self.message = None;
            self.error = None;
            self.pending_g = false;
            self.pending_j = false;
            self.selecting_suggestion = false;
            self.reset_note_view();
            self.update_menu_items();
            self.load_screen_data();
            // load_screen_dataがモードを上書きする場合があるのでNormalに戻す
            self.mode = Mode::Normal;
        }
    }

    /// 現在の画面に応じてメニュー項目を更新
    fn update_menu_items(&mut self) {
        self.menu_items = match &self.screen {
            Screen::MainMenu => vec![
                MenuItem {
                    label: "Input".to_string(),
                    screen: Screen::InputMenu,
                },
                MenuItem {
                    label: "Search".to_string(),
                    screen: Screen::SearchMenu,
                },
                MenuItem {
                    label: "View".to_string(),
                    screen: Screen::ViewMenu,
                },
                MenuItem {
                    label: "Ranking".to_string(),
                    screen: Screen::RankingMenu,
                },
                MenuItem {
                    label: "Quiz".to_string(),
                    screen: Screen::Quiz,
                },
            ],
            Screen::InputMenu => vec![
                MenuItem {
                    label: "AutoAdd".to_string(),
                    screen: Screen::InputAutoAdd,
                },
                MenuItem {
                    label: "CreditData".to_string(),
                    screen: Screen::InputCreditData,
                },
                MenuItem {
                    label: "TrackData".to_string(),
                    screen: Screen::InputTrackData,
                },
                MenuItem {
                    label: "ArtistData".to_string(),
                    screen: Screen::InputArtistData,
                },
                MenuItem {
                    label: "WriterData".to_string(),
                    screen: Screen::InputWriterData,
                },
                MenuItem {
                    label: "WriterAka".to_string(),
                    screen: Screen::InputWriterAka,
                },
            ],
            Screen::SearchMenu => vec![
                MenuItem {
                    label: "WriterSearch".to_string(),
                    screen: Screen::SearchWriter,
                },
                MenuItem {
                    label: "TrackSearch".to_string(),
                    screen: Screen::SearchTrack,
                },
            ],
            Screen::ViewMenu => vec![
                MenuItem {
                    label: "Log".to_string(),
                    screen: Screen::ViewLog,
                },
                MenuItem {
                    label: "CreditData".to_string(),
                    screen: Screen::ViewCreditData,
                },
                MenuItem {
                    label: "TrackData".to_string(),
                    screen: Screen::ViewTrackData,
                },
                MenuItem {
                    label: "Genre".to_string(),
                    screen: Screen::ViewGenre,
                },
                MenuItem {
                    label: "ArtistData".to_string(),
                    screen: Screen::ViewArtistData,
                },
                MenuItem {
                    label: "WriterData".to_string(),
                    screen: Screen::ViewWriterData,
                },
            ],
            Screen::RankingMenu => vec![MenuItem {
                label: "Writer".to_string(),
                screen: Screen::RankingWriter,
            }],
            _ => Vec::new(),
        };
    }

    /// 画面データをロード
    fn load_screen_data(&mut self) {
        match &self.screen {
            Screen::MainMenu => {
                // 今日のMM-DDに発売された曲からランダムに1つ選ぶ。無ければ全曲からランダム
                let today = chrono::Local::now().format("%m-%d").to_string();
                let today_track = self.db.get_random_track_by_month_day(&today).unwrap_or(None);
                self.is_random_fallback = today_track.is_none();
                let picked = today_track.or_else(|| self.db.get_newest_track().unwrap_or(None));
                if let Some((artist, track)) = picked {
                    self.home_artist = artist.clone();
                    self.home_track = track.clone();
                    self.search_results = self.db.search_song(&artist, &track).unwrap_or_default();
                    self.search_track_data = self.db.get_song_add(&artist, &track).unwrap_or(None);
                    self.search_artist_label = self.db.get_artist(&artist).ok().flatten().and_then(|a| a.label);
                    self.song_note = self.db.get_track_note(&artist, &track).unwrap_or(None);

                    // Around-The-Day Drops取得（表示曲のリリース日±1日）
                    if let Some(credit) = self.search_results.first() {
                        if let Some(ref date_str) = credit.date {
                            if let Ok(date) = chrono::NaiveDate::parse_from_str(date_str, "%Y-%m-%d") {
                                let prev = date - chrono::Duration::days(1);
                                let next = date + chrono::Duration::days(1);
                                let md_prev = prev.format("%m-%d").to_string();
                                let md_curr = date.format("%m-%d").to_string();
                                let md_next = next.format("%m-%d").to_string();
                                let album = credit.album.as_deref().unwrap_or("");

                                if let Ok(drops) = self.db.get_around_day_drops(
                                    &md_prev, &md_curr, &md_next, &artist, &track, album,
                                ) {
                                    let mds = [md_prev.clone(), md_curr.clone(), md_next.clone()];
                                    let grouped: Vec<(String, Vec<(String, String, String)>)> = mds
                                        .iter()
                                        .map(|md| {
                                            let items: Vec<(String, String, String)> = drops
                                                .iter()
                                                .filter(|(d, _, _)| d.len() >= 10 && &d[5..] == md.as_str())
                                                .map(|(d, a, t)| (d[..4].to_string(), a.clone(), t.clone()))
                                                .collect();
                                            (md.clone(), items)
                                        })
                                        .collect();
                                    self.around_day_drops = grouped;
                                }
                            }
                        }
                    }

                    // アルバムアート取得
                    if let Some(ref td) = self.search_track_data {
                        if let Some(ref url) = td.spotify {
                            if !url.is_empty() {
                                if let Some(cached) = self.album_art_cache.get(url) {
                                    self.album_art_current = Some(cached.clone());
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
                                    self.album_art_current = None;
                                    self.album_art_receiver = Some(rx);
                                }
                            }
                        }
                    }
                }
            }
            Screen::InputMenu | Screen::SearchMenu | Screen::ViewMenu | Screen::RankingMenu => {
                // Today's Dropsデータを復元（SearchTrackResultで上書きされている場合）
                if !self.home_artist.is_empty() {
                    let artist = self.home_artist.clone();
                    let track = self.home_track.clone();
                    // 現在のデータが違う曲なら再ロード
                    let current_matches = self.search_track_data.as_ref()
                        .map_or(false, |td| td.artist == artist && td.track == track);
                    if !current_matches {
                        self.search_results = self.db.search_song(&artist, &track).unwrap_or_default();
                        self.search_track_data = self.db.get_song_add(&artist, &track).unwrap_or(None);
                        self.search_artist_label = self.db.get_artist(&artist).ok().flatten().and_then(|a| a.label);
                        self.song_note = self.db.get_track_note(&artist, &track).unwrap_or(None);

                        // Around-The-Day Drops取得
                        if let Some(credit) = self.search_results.first() {
                            if let Some(ref date_str) = credit.date {
                                if let Ok(date) = chrono::NaiveDate::parse_from_str(date_str, "%Y-%m-%d") {
                                    let prev = date - chrono::Duration::days(1);
                                    let next = date + chrono::Duration::days(1);
                                    let md_prev = prev.format("%m-%d").to_string();
                                    let md_curr = date.format("%m-%d").to_string();
                                    let md_next = next.format("%m-%d").to_string();
                                    let album = credit.album.as_deref().unwrap_or("");

                                    if let Ok(drops) = self.db.get_around_day_drops(
                                        &md_prev, &md_curr, &md_next, &artist, &track, album,
                                    ) {
                                        let mds = [md_prev.clone(), md_curr.clone(), md_next.clone()];
                                        let grouped: Vec<(String, Vec<(String, String, String)>)> = mds
                                            .iter()
                                            .map(|md| {
                                                let items: Vec<(String, String, String)> = drops
                                                    .iter()
                                                    .filter(|(d, _, _)| d.len() >= 10 && &d[5..] == md.as_str())
                                                    .map(|(d, a, t)| (d[..4].to_string(), a.clone(), t.clone()))
                                                    .collect();
                                                (md.clone(), items)
                                            })
                                            .collect();
                                        self.around_day_drops = grouped;
                                    }
                                }
                            }
                        }

                        // アルバムアート取得
                        if let Some(ref td) = self.search_track_data {
                            if let Some(ref url) = td.spotify {
                                if !url.is_empty() {
                                    if let Some(cached) = self.album_art_cache.get(url) {
                                        self.album_art_current = Some(cached.clone());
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
                                        self.album_art_current = None;
                                    self.album_art_receiver = Some(rx);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Screen::ViewLog => {
                self.credits = self.db.get_songs_by_log().unwrap_or_default();
                self.writer_data_names = self.db.get_writer_data_names().unwrap_or_default();
            }
            Screen::ViewCreditData => {
                self.credits = self.db.get_songs_sorted().unwrap_or_default();
                self.writer_data_names = self.db.get_writer_data_names().unwrap_or_default();
            }
            Screen::ViewTrackData => {
                // Plays列で並べ替えるので先に数える
                self.refresh_play_counts();
                self.load_tracks();
            }
            Screen::ViewGenre => {
                self.genres = self.db.genre_summaries().unwrap_or_default();
            }
            Screen::ViewGenreResult { genre } => {
                let genre = genre.clone();
                // Plays列に出す
                self.refresh_play_counts();
                let mut songs = self.db.genre_songs(&genre).unwrap_or_default();
                // 新しい順（ブラウザ版と同じ）。日付の無い曲は末尾、同じ日付は View > TrackData の並びのまま
                songs.sort_by(|a, b| b.date.cmp(&a.date));
                self.genre_songs = songs;
                self.genre_note = self.db.get_genre_note(&genre).unwrap_or(None);
            }
            Screen::ViewArtistData => {
                self.artists = self.db.get_artists_sorted().unwrap_or_default();
            }
            Screen::ViewWriterData => {
                self.writers = self.db.get_writers().unwrap_or_default();
            }
            Screen::RankingWriter => {
                self.refresh_play_counts();
                self.writer_credits = self.db.get_writer_credits().unwrap_or_default();
                // 作家はprimary nameで並ぶので、WriterDataの名前もprimaryに揃えて白くする
                self.writer_data_names = self
                    .db
                    .get_writer_data_names()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|name| self.db.get_primary_name(&name).unwrap_or(name))
                    .collect();
                // カーソルはgo_to（先頭）・go_back（元の位置）が決めるので、ここでは動かさない
                self.writer_ranking =
                    rank_writers(&self.writer_credits, &self.play_counts, self.ranking_role(), self.ranking_by);
            }
            Screen::InputCreditData => {
                self.form_fields = vec![
                    FormField::new("Artist"),
                    FormField::new("Track"),
                ];
                self.form_index = 0;
                self.mode = Mode::Insert;
                // ArtistDataからアーティスト候補をロード（Trackはサジェスチョンなし）
                self.suggestions = self.db.get_artist_data_names().unwrap_or_default();
                self.suggestion_index = 0;
            }
            Screen::InputArtistData => {
                self.form_fields = vec![
                    FormField::new("Artist"),
                    FormField::new("Label"),
                    FormField::new("Memo"),
                ];
                self.form_index = 0;
                self.mode = Mode::Insert;
                // Labelがないアーティストをサジェスチョン
                self.suggestions = self.db.get_artists_without_label().unwrap_or_default();
                self.suggestion_index = 0;
            }
            Screen::InputWriterData => {
                self.form_fields = vec![
                    FormField::new("Name"),
                    FormField::new("RealName"),
                    FormField::new("BirthDate"),
                    FormField::new("BirthPlace"),
                    FormField::new("Occupation"),
                    FormField::new("Agency"),
                    FormField::new("Debut"),
                    FormField::new("Memo"),
                ];
                self.form_index = 0;
                self.mode = Mode::Insert;
                // Nameフィールド用にライター名をロード
                self.suggestions = self.db.get_credit_names().unwrap_or_default();
                self.suggestion_index = 0;
            }
            Screen::InputAutoAdd if !self.auto_add_rows.is_empty() => {
                // InputArtistDataから戻ってきた: 取り直さず、未登録だった行だけ判定し直す
                self.mode = Mode::Normal;
                self.refresh_auto_add_artists();
            }
            Screen::InputAutoAdd => {
                // 画面に入るたびに取り直す。前回のワーカーは go_to 側で中断済み
                self.auto_add_rows.clear();
                self.auto_add_all = false;
                self.auto_add_editing = None;
                self.auto_add_done = 0;
                self.auto_add_total = 0;
                self.list_index = 0;
                self.list_offset = 0;
                self.mode = Mode::Normal;
                self.start_auto_add_fetch();
            }
            Screen::InputWriterAka => {
                self.aka_pairs = compute_aka_pairs(&self.db);
                self.list_index = 0;
                self.list_offset = 0;
                self.mode = Mode::Normal;
            }
            Screen::InputTrackData => {
                // TrackDataがないアーティスト一覧をロード
                if let Ok(artists) = self.db.get_artists_without_add_data() {
                    self.suggestions = artists;
                }
                self.suggestion_index = 0;
                self.input_label = "Artist".to_string();
                self.mode = Mode::Normal;  // Normalモードで選択
            }
            Screen::SearchWriter => {
                self.input_label = "Writer Name".to_string();
                self.mode = Mode::Insert;
            }
            Screen::SearchTrack => {
                if let Ok(artists) = self.db.get_all_artists() {
                    self.suggestions = artists;
                }
                self.suggestion_index = 0;
                self.input_label = "Artist".to_string();
                self.mode = Mode::Insert;
            }
            Screen::SearchWriterResult { name } => {
                self.search_results = self.db.search_songs_by_writer(name).unwrap_or_default();
                self.writer_stats = self.db.get_writer_stats(name).unwrap_or_default();
                self.writer_yearly = self.db.get_writer_yearly_stats(name).unwrap_or_default();
                self.writer_aoty_count = self.db.get_writer_aoty_count(name).unwrap_or(0);
                self.writer_soty_count = self.db.get_writer_soty_count(name).unwrap_or(0);
                self.writer_total_count = self.db.get_writer_total_count(name).unwrap_or(0);
                self.search_writer_data = self.db.get_writer(name).unwrap_or(None);
                self.writer_ranks = self.db.get_writer_ranks(name).unwrap_or_default();
                self.refresh_writer_result_plays();
            }
            Screen::Quiz => {
                // 初回のみ問題をロード（QuizResult→Quiz遷移時はリロードしない）
                if self.quiz_questions.is_empty() {
                    self.quiz_questions = self.db.get_random_tracks_with_spotify(10).unwrap_or_default();
                    self.quiz_current = 0;
                    self.quiz_score = 0;
                }
                // SearchTrackと同じUI: Artist入力 → Track選択
                if let Ok(artists) = self.db.get_all_artists() {
                    self.suggestions = artists;
                }
                self.suggestion_index = 0;
                self.input_label = "Artist".to_string();
                self.mode = Mode::Insert;
                // Spotify自動再生はinput::quiz_auto_playから行う（load_screen_data後に呼ぶ）
            }
            Screen::QuizResult | Screen::QuizFinal => {
                // 結果表示画面: データロード不要
            }
            Screen::SearchTrackResult { artist, track } => {
                self.album_art_current = None;
                self.search_results = self.db.search_song(artist, track).unwrap_or_default();
                self.search_track_data = self.db.get_song_add(artist, track).unwrap_or(None);
                self.search_artist_label = self.db.get_artist(artist).ok().flatten().and_then(|a| a.label);
                self.song_note = self.db.get_track_note(artist, track).unwrap_or(None);
                self.writer_data_names = self.db.get_writer_data_names().unwrap_or_default();

                // Around-The-Day Drops取得
                if let Some(credit) = self.search_results.first() {
                    if let Some(ref date_str) = credit.date {
                        if let Ok(date) = chrono::NaiveDate::parse_from_str(date_str, "%Y-%m-%d") {
                            let prev = date - chrono::Duration::days(1);
                            let next = date + chrono::Duration::days(1);
                            let md_prev = prev.format("%m-%d").to_string();
                            let md_curr = date.format("%m-%d").to_string();
                            let md_next = next.format("%m-%d").to_string();
                            let album = credit.album.as_deref().unwrap_or("");

                            if let Ok(drops) = self.db.get_around_day_drops(
                                &md_prev, &md_curr, &md_next, artist, track, album,
                            ) {
                                let mds = [md_prev.clone(), md_curr.clone(), md_next.clone()];
                                let grouped: Vec<(String, Vec<(String, String, String)>)> = mds
                                    .iter()
                                    .map(|md| {
                                        let items: Vec<(String, String, String)> = drops
                                            .iter()
                                            .filter(|(d, _, _)| d.len() >= 10 && &d[5..] == md.as_str())
                                            .map(|(d, a, t)| (d[..4].to_string(), a.clone(), t.clone()))
                                            .collect();
                                        (md.clone(), items)
                                    })
                                    .collect();
                                self.around_day_drops = grouped;
                            }
                        }
                    }
                }

                // アルバムアート取得
                if let Some(ref td) = self.search_track_data {
                    if let Some(ref url) = td.spotify {
                        if !url.is_empty() {
                            if let Some(cached) = self.album_art_cache.get(url) {
                                self.album_art_current = Some(cached.clone());
                            } else {
                                // バックグラウンドスレッドで取得
                                let url_clone = url.clone();
                                let (tx, rx) = mpsc::channel();
                                std::thread::spawn(move || {
                                    let result = crate::scraper::fetch_album_art_ascii(&url_clone, 20, 10);
                                    let _ = tx.send(match result {
                                        Ok(lines) => Ok((url_clone, lines)),
                                        Err(e) => Err(e.to_string()),
                                    });
                                });
                                self.album_art_current = None;
                                self.album_art_receiver = Some(rx);
                            }
                        }
                    }
                }

                self.refresh_track_plays();
            }
        }
    }

    /// リストの長さを取得
    pub fn list_len(&self) -> usize {
        match &self.screen {
            Screen::ViewLog | Screen::ViewCreditData => self.credits.len(),
            Screen::ViewTrackData => self.tracks.len(),
            Screen::ViewGenre => self.genres.len(),
            Screen::ViewGenreResult { .. } => self.genre_songs.len(),
            Screen::ViewArtistData => self.artists.len(),
            Screen::ViewWriterData => self.writers.len(),
            Screen::RankingWriter => self.writer_ranking.len(),
            Screen::InputWriterAka => self.aka_pairs.len(),
            Screen::InputAutoAdd => self.auto_add_rows.len(),
            Screen::SearchWriterResult { .. } | Screen::SearchTrackResult { .. } => {
                self.search_results.len()
            }
            Screen::Quiz => self.suggestions.len(),
            _ => self.menu_items.len(),
        }
    }

    /// 今の画面にある文章の枠（中身のあるものだけ。Tabで選ぶ順）
    pub fn note_panels(&self) -> Vec<NotePanel> {
        match &self.screen {
            Screen::MainMenu
            | Screen::InputMenu
            | Screen::SearchMenu
            | Screen::ViewMenu
            | Screen::RankingMenu
            | Screen::SearchTrackResult { .. } => {
                let Some(note) = &self.song_note else {
                    return Vec::new();
                };
                let mut panels = Vec::new();
                if note.description.is_some() {
                    panels.push(NotePanel::Description);
                }
                if note.credits_text.is_some() {
                    panels.push(NotePanel::FullCredits);
                }
                panels
            }
            Screen::ViewGenreResult { .. } if self.genre_note.as_ref().is_some_and(|n| n.description.is_some()) => {
                vec![NotePanel::GenreDescription]
            }
            _ => Vec::new(),
        }
    }

    /// Tabで選んでいる文章の枠の、note_panels() の中の位置。一覧を選んでいれば None
    pub fn focused_note(&self) -> Option<usize> {
        self.note_focus.checked_sub(1)
    }

    /// 曲の説明に日本語訳があるか（t で原文と切り替えられるか）
    pub fn has_description_ja(&self) -> bool {
        self.song_note.as_ref().is_some_and(|n| n.description.is_some() && n.description_ja.is_some())
    }

    /// 文章の枠のフォーカスとスクロールを戻す（画面を移るとき）
    fn reset_note_view(&mut self) {
        self.note_focus = 0;
        self.note_scroll = [0; 2];
    }

    /// メッセージを表示
    pub fn show_message(&mut self, msg: &str) {
        self.message = Some(msg.to_string());
        self.error = None;
    }

    /// エラーを表示
    pub fn show_error(&mut self, err: &str) {
        self.error = Some(err.to_string());
        self.message = None;
    }

    /// メッセージをクリア
    pub fn clear_message(&mut self) {
        self.message = None;
        self.error = None;
    }
}

/// TrackDataをTRACK_COLUMNS[column]の値で並べ替える。
/// 同じ値どうしは渡された並び（既定ならアーティスト順・日付順）のまま
fn sort_tracks(
    tracks: Vec<TrackData>,
    column: usize,
    desc: bool,
    play_counts: &HashMap<TrackKey, i64>,
) -> Vec<TrackData> {
    // Artistは五十音順ではなくArtistDataで並べた順（既定の並び）にする
    let mut artist_rank: HashMap<String, i64> = HashMap::new();
    for t in &tracks {
        let next = artist_rank.len() as i64;
        artist_rank.entry(t.artist.clone()).or_insert(next);
    }

    let mut keyed: Vec<(TrackSortKey, TrackData)> = tracks
        .into_iter()
        .map(|t| {
            let key = match TRACK_COLUMNS[column] {
                "Artist" => TrackSortKey::Num(artist_rank[&t.artist]),
                "Label" => TrackSortKey::text(t.label.as_deref()),
                "Date" => TrackSortKey::text(t.date.as_deref()),
                "Album" => TrackSortKey::text(t.album.as_deref()),
                "Track" => TrackSortKey::text(Some(&t.track)),
                "Genre" => TrackSortKey::text(
                    t.genres.as_ref().map(|g| crate::models::genres_display(g)).as_deref(),
                ),
                "Dur" => t.duration.map_or(TrackSortKey::Empty, TrackSortKey::Num),
                // MIXXなど数値でないものは数値の後ろ
                "BPM" => match t.bpm.as_deref().map(|b| b.parse::<i64>()) {
                    Some(Ok(n)) => TrackSortKey::Num(n),
                    _ => TrackSortKey::text(t.bpm.as_deref()),
                },
                "Rel" if t.is_title => TrackSortKey::Num(0),
                "Rel" if t.is_prerelease => TrackSortKey::Num(1),
                "Rel" => TrackSortKey::Empty,
                "Plays" => TrackSortKey::Num(
                    play_counts.get(&(t.artist.clone(), t.track.clone())).copied().unwrap_or(0),
                ),
                _ => TrackSortKey::Empty,
            };
            (key, t)
        })
        .collect();
    keyed.sort_by(|(a, _), (b, _)| match (a, b) {
        (TrackSortKey::Empty, TrackSortKey::Empty) => std::cmp::Ordering::Equal,
        (TrackSortKey::Empty, _) => std::cmp::Ordering::Greater,
        (_, TrackSortKey::Empty) => std::cmp::Ordering::Less,
        _ if desc => b.cmp(a),
        _ => a.cmp(b),
    });
    keyed.into_iter().map(|(_, t)| t).collect()
}

/// WriterAka用: 単語一致でエイリアス候補ペアを自動検出。
/// Genius artist ID が同じペアは取り込み時に自動で紐付くので出さない。
/// ここに残るのは ID で判定できないもの（Genius 側で同じ人のページが分かれている等）
fn compute_aka_pairs(db: &Database) -> Vec<(String, String, bool)> {
    let names = db.get_credit_names().unwrap_or_default();
    let genius_ids = db.get_writer_genius_map().unwrap_or_default();
    let same_genius_id = |a: &str, b: &str| match (genius_ids.get(a), genius_ids.get(b)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    };

    // 各名前から単語を抽出してインデックス構築
    let mut word_to_names: HashMap<String, Vec<String>> = HashMap::new();
    for name in &names {
        for word in extract_name_words(name) {
            let lower = word.to_lowercase();
            let entry = word_to_names.entry(lower).or_default();
            if !entry.contains(name) {
                entry.push(name.clone());
            }
        }
    }

    // 同じ単語を共有するペアを生成
    let mut pairs: Vec<(String, String)> = Vec::new();
    for group in word_to_names.values() {
        if group.len() < 2 { continue; }
        for i in 0..group.len() {
            for j in (i + 1)..group.len() {
                let (a, b) = if group[i] < group[j] {
                    (group[i].clone(), group[j].clone())
                } else {
                    (group[j].clone(), group[i].clone())
                };
                pairs.push((a, b));
            }
        }
    }
    pairs.sort();
    pairs.dedup();

    // 非表示ペアを除外し、Aka状態を確認してAkaペアを先頭にソート
    let mut result: Vec<(String, String, bool)> = pairs
        .into_iter()
        .filter(|(a, b)| !same_genius_id(a, b) && !db.is_aka_dismissed(a, b))
        .map(|(a, b)| {
            let is_aka = db.is_aka_pair(&a, &b).unwrap_or(false);
            (a, b, is_aka)
        })
        .collect();
    result.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)).then(a.1.cmp(&b.1)));
    result
}

/// 名前から単語を抽出（括弧・スペース・カンマで分割、2文字以上）
fn extract_name_words(name: &str) -> Vec<String> {
    const IGNORE_WORDS: &[&str] = &["kor", "jpn", "eng", "chn", "ver", "feat", "remix", "inst"];
    name.split(|c: char| c == '(' || c == ')' || c == ' ' || c == ',')
        .map(|s| s.trim())
        .filter(|s| s.chars().count() >= 2)
        .filter(|s| !IGNORE_WORDS.contains(&s.to_lowercase().as_str()))
        .map(|s| s.to_string())
        .collect()
}

#[cfg(test)]
mod auto_add_row_tests {
    use super::*;

    fn row_with_bpm(bpm: Option<&str>) -> AutoAddRow {
        AutoAddRow {
            id: 0,
            seq: 0,
            track: "t".into(),
            artist: "a".into(),
            artists_all: vec![],
            added_at: String::new(),
            status: AutoAddStatus::Ok,
            resolved_artist: None,
            info: None,
            genius_url: None,
            spotify_album: None,
            spotify_date: None,
            failed_track: None,
            failed_artist: None,
            failed_url: None,
            spotify_url: None,
            duration_sec: None,
            bpm_status: AutoAddBpmStatus::Found,
            bpm_query_artist: String::new(),
            bpm_query_track: String::new(),
            bpm_matches: bpm
                .map(|b| {
                    vec![BpmTrackInfo {
                        artist: "a".into(),
                        track_name: "t".into(),
                        duration: None,
                        bpm: Some(b.into()),
                        spotify_url: None,
                    }]
                })
                .unwrap_or_default(),
            bpm_match_index: 0,
            bpm_exact: false,
            bpm_choice: 0,
            release: 0,
        }
    }

    #[test]
    fn numeric_bpm_defaults_to_as_is() {
        let mut r = row_with_bpm(Some("180"));
        assert_eq!(r.bpm_options(), vec!["90", "180", "360", "MIXX"]);
        r.bpm_choice = r.default_bpm_choice();
        assert_eq!(r.bpm_value().as_deref(), Some("180"));
        r.bpm_choice = 0;
        assert_eq!(r.bpm_value().as_deref(), Some("90"));
    }

    #[test]
    fn no_bpm_is_empty_unless_mixx() {
        let mut r = row_with_bpm(None);
        r.bpm_choice = r.default_bpm_choice();
        assert_eq!(r.bpm_value(), None);
        r.bpm_choice = 1;
        assert_eq!(r.bpm_value().as_deref(), Some("MIXX"));
    }
}

#[cfg(test)]
mod sort_tracks_tests {
    use super::*;

    fn track(artist: &str, name: &str) -> TrackData {
        TrackData::new(name.into(), artist.into())
    }

    fn col(name: &str) -> usize {
        TRACK_COLUMNS.iter().position(|c| *c == name).unwrap()
    }

    fn names(tracks: &[TrackData]) -> Vec<&str> {
        tracks.iter().map(|t| t.track.as_str()).collect()
    }

    #[test]
    fn album_sorts_by_name_keeping_default_order_for_ties() {
        let album = |artist: &str, name: &str, album: Option<&str>| {
            let mut t = track(artist, name);
            t.album = album.map(Into::into);
            t
        };
        let tracks = vec![
            album("x", "a", Some("beta")),
            album("x", "b", Some("Alpha")),
            album("y", "c", None),
            album("y", "d", Some("beta")),
        ];

        let asc = sort_tracks(tracks.clone(), col("Album"), false, &HashMap::new());
        assert_eq!(names(&asc), vec!["b", "a", "d", "c"]);
        let desc = sort_tracks(tracks, col("Album"), true, &HashMap::new());
        assert_eq!(names(&desc), vec!["a", "d", "b", "c"]);
    }

    #[test]
    fn blanks_stay_last_in_both_directions() {
        let mut a = track("x", "a");
        a.bpm = Some("120".into());
        let mut b = track("x", "b");
        b.bpm = Some("MIXX".into());
        let c = track("x", "c");
        let mut d = track("x", "d");
        d.bpm = Some("95".into());
        let tracks = vec![a, b, c, d];

        let asc = sort_tracks(tracks.clone(), col("BPM"), false, &HashMap::new());
        assert_eq!(names(&asc), vec!["d", "a", "b", "c"]);
        let desc = sort_tracks(tracks, col("BPM"), true, &HashMap::new());
        assert_eq!(names(&desc), vec!["b", "a", "d", "c"]);
    }

    #[test]
    fn artist_keeps_artist_data_order_and_reverses_groups() {
        let tracks = vec![track("zz", "1"), track("zz", "2"), track("aa", "3")];

        let asc = sort_tracks(tracks.clone(), col("Artist"), false, &HashMap::new());
        assert_eq!(names(&asc), vec!["1", "2", "3"]);
        let desc = sort_tracks(tracks, col("Artist"), true, &HashMap::new());
        assert_eq!(names(&desc), vec!["3", "1", "2"]);
    }

    #[test]
    fn plays_counts_missing_as_zero() {
        let tracks = vec![track("x", "a"), track("x", "b"), track("x", "c")];
        let plays = HashMap::from([
            (("x".to_string(), "b".to_string()), 5),
            (("x".to_string(), "c".to_string()), 2),
        ]);

        let desc = sort_tracks(tracks, col("Plays"), true, &plays);
        assert_eq!(names(&desc), vec!["b", "c", "a"]);
    }
}
