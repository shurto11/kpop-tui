use serde::{Deserialize, Serialize};

/// クレジットデータ（Geniusからスクレイピング、Writer/Roleごとに1行）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreditData {
    pub id: Option<i64>,
    pub artist: String,
    pub label: Option<String>,
    pub date: Option<String>,
    pub album: Option<String>,
    pub track: String,
    pub role: Option<String>,
    pub name: Option<String>,
    pub count: Option<i64>,
    pub created_at: Option<String>,
    pub is_aoty: bool,
    pub is_soty: bool,
}

impl CreditData {
    pub fn new(artist: String, track: String) -> Self {
        Self {
            id: None,
            artist,
            label: None,
            date: None,
            album: None,
            track,
            role: None,
            name: None,
            count: None,
            created_at: None,
            is_aoty: false,
            is_soty: false,
        }
    }
}

/// 曲の説明と Full Credits（ブラウザ版で Melon などから貼ったもの）。曲ごとに1行
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackNote {
    pub artist: String,
    pub track: String,
    pub description: Option<String>,
    /// description の日本語訳（kpop-web が Claude Code で訳す）。説明を書き換えると消え、訳し直される
    pub description_ja: Option<String>,
    /// Full Credits（ブラウザ版で貼った詳しいクレジット。Credits に登録しない Synth なども）。貼ったまま出すだけ
    pub credits_text: Option<String>,
    pub updated_at: Option<String>,
}

/// ジャンルの説明（ブラウザ版のジャンルのページで書く Markdown）と、時期・地域・種類（View > Genre で書く）。
/// ジャンルごとに1行。どれか1つでもあれば行がある
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenreNote {
    /// track_data.genres に書いたままの名前（大文字・小文字も区別する）
    pub genre: String,
    pub description: Option<String>,
    /// 時期（1980年代後半 など。書いたまま）
    pub era: Option<String>,
    /// 地域（米国・ボルチモア など）
    pub region: Option<String>,
    /// 種類（Bass Music など）
    pub kind: Option<String>,
    pub updated_at: Option<String>,
}

/// View > Genre の1行
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenreSummary {
    pub genre: String,
    /// そのジャンルの曲の数
    pub songs: i64,
    /// 説明を書いてあるか
    pub has_note: bool,
    pub era: Option<String>,
    pub region: Option<String>,
    pub kind: Option<String>,
}

/// ジャンルの時期・地域・種類の文字数の上限
pub const MAX_GENRE_INFO_CHARS: usize = 60;

/// ジャンルの時期・地域・種類を整える（空白・改行は1つの空白にまとめる）。空なら None、長すぎればエラー
pub fn clean_genre_info(value: &str) -> Result<Option<String>, &'static str> {
    let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if value.chars().count() > MAX_GENRE_INFO_CHARS {
        return Err("era, region and type must be 60 characters or fewer");
    }
    Ok(Some(value).filter(|v| !v.is_empty()))
}

/// トラックデータ（曲ごとに1行）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackData {
    pub id: Option<i64>,
    pub artist: String,
    pub label: Option<String>,
    pub date: Option<String>,
    pub album: Option<String>,
    pub track: String,
    pub duration: Option<i64>,
    pub bpm: Option<String>,
    pub spotify: Option<String>,
    pub is_title: bool,
    pub is_prerelease: bool,
    pub is_aoty: bool,
    pub is_soty: bool,
    pub genres: Option<Vec<String>>,
}

impl TrackData {
    pub fn new(track: String, artist: String) -> Self {
        Self {
            id: None,
            artist,
            label: None,
            date: None,
            album: None,
            track,
            duration: None,
            bpm: None,  // String: 数値 or "MIXX"
            spotify: None,
            is_title: false,
            is_prerelease: false,
            is_aoty: false,
            is_soty: false,
            genres: None,
        }
    }
}

/// genres文字列 → Vec
pub fn parse_genres(s: &str) -> Vec<String> {
    s.split(',').map(|g| g.trim().to_string()).filter(|g| !g.is_empty()).collect()
}

/// ジャンル名の長さの上限（文字数）
pub const MAX_GENRE_CHARS: usize = 40;

/// ジャンル名の入力規則（TUI の TrackData のフォームとブラウザ版で同じ）。合わなければその理由。
/// 空白は使えない（`Baltimore Club` ではなく `BaltimoreClub` とつなげる）。カンマは区切りなので使えない
pub fn check_genre_name(name: &str) -> Result<(), &'static str> {
    if name.chars().any(char::is_whitespace) {
        return Err("genre must not contain spaces (write BaltimoreClub, not Baltimore Club)");
    }
    if name.contains(',') || name.chars().any(char::is_control) {
        return Err("genre must not contain commas or control characters");
    }
    if name.chars().count() > MAX_GENRE_CHARS {
        return Err("genre is too long");
    }
    Ok(())
}

/// Vec → DB保存用文字列
pub fn genres_to_string(genres: &[String]) -> String {
    genres.join(",")
}

/// Vec → 表示用 "#EDM #House"
pub fn genres_display(genres: &[String]) -> String {
    genres.iter().map(|g| format!("#{}", g)).collect::<Vec<_>>().join(" ")
}

/// アーティストデータ
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtistData {
    pub id: Option<i64>,
    pub artist: String,
    pub label: Option<String>,
    pub memo: Option<String>,
    pub sort_order: Option<i64>,
}

impl ArtistData {
    pub fn new(artist: String) -> Self {
        Self {
            id: None,
            artist,
            label: None,
            memo: None,
            sort_order: None,
        }
    }
}

/// ライターデータ
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WriterData {
    pub id: Option<i64>,
    pub name: String,
    pub real_name: Option<String>,
    pub birth_date: Option<String>,
    pub birth_place: Option<String>,
    pub occupation: Option<String>,
    pub agency: Option<String>,
    pub debut: Option<String>,
    pub memo: Option<String>,
}

impl WriterData {
    pub fn new(name: String) -> Self {
        Self {
            id: None,
            name,
            real_name: None,
            birth_date: None,
            birth_place: None,
            occupation: None,
            agency: None,
            debut: None,
            memo: None,
        }
    }
}

/// クレジット情報（スクレイピング用）
#[derive(Debug, Clone)]
pub struct Credit {
    pub role: String,
    pub name: String,
    /// Genius の artist ID。名前は改名で変わるが ID は変わらないので、別名の自動紐付けに使う。
    /// API が取れなかったときは None（後から --backfill-genius-ids で埋められる）
    pub genius_id: Option<u64>,
}

/// Geniusからスクレイピングした曲情報
#[derive(Debug, Clone)]
pub struct ScrapedSongInfo {
    pub artist: String,
    pub album: Option<String>,
    pub date: Option<String>,
    pub track: String,
    pub credits: Vec<Credit>,
}

/// 役割の種類
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Lyricist,
    Composer,
    Arranger,
    Writer,
}

impl Role {
    pub fn as_str(&self) -> &'static str {
        match self {
            Role::Lyricist => "lyricist",
            Role::Composer => "composer",
            Role::Arranger => "arranger",
            Role::Writer => "writer",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "lyricist" | "lyrics" | "lyrics by" => Some(Role::Lyricist),
            "composer" | "composed by" | "music by" => Some(Role::Composer),
            "arranger" | "arranged by" | "arrangement" => Some(Role::Arranger),
            "writer" | "written by" => Some(Role::Writer),
            _ => None,
        }
    }
}

/// songbpm.comからのトラック情報
#[derive(Debug, Clone)]
pub struct BpmTrackInfo {
    pub artist: String,
    pub track_name: String,
    pub duration: Option<String>,
    pub bpm: Option<String>,
    pub spotify_url: Option<String>,
}

/// 設定ファイル
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub genius: GeniusConfig,
    pub database: DatabaseConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listenbrainz: Option<ListenBrainzConfig>,
    /// TUI 側: DB を持つサーバー（dynabook の kpop-web）。あれば手元の kpop.db はその写しになる
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<ServerConfig>,
    /// サーバー側（kpop-web）: TUI からの書き込みと同期を受け付ける
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web: Option<WebConfig>,
    /// サーバー側（kpop-web）: ブラウザで貼った曲の説明を Claude Code で日本語に訳す
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translate: Option<TranslateConfig>,
}

impl Config {
    /// ListenBrainz のユーザー名。設定が無い・空なら None
    pub fn listenbrainz_user(&self) -> Option<&str> {
        self.listenbrainz.as_ref().map(|c| c.user.as_str()).filter(|u| !u.is_empty())
    }

    /// つなぐサーバー。設定が無い・URL が空なら None（手元の kpop.db を直接使う）
    pub fn server(&self) -> Option<&ServerConfig> {
        self.server.as_ref().filter(|s| !s.url.is_empty())
    }

    /// kpop-web が TUI からの書き込みを受け付けるときの token。設定が無い・空なら None（読み取り専用）
    pub fn web_token(&self) -> Option<&str> {
        self.web.as_ref().map(|w| w.token.as_str()).filter(|t| !t.is_empty())
    }

    /// ブラウザから書き込む（曲の説明・クレジットの編集）ときの token。
    /// DB の正を持っていない（web_token が無い）・設定が無い・空なら None（ブラウザからは書けない）
    pub fn web_edit_token(&self) -> Option<&str> {
        self.web_token()?;
        self.web.as_ref().map(|w| w.edit_token.as_str()).filter(|t| !t.is_empty())
    }

    /// 曲の説明を訳すときに使う claude コマンド。
    /// DB の正を持っていない（web_token が無い）・設定が無い・空なら None（訳さない）
    pub fn translate_claude(&self) -> Option<&str> {
        self.web_token()?;
        self.translate.as_ref().map(|t| t.claude.as_str()).filter(|c| !c.is_empty())
    }

    /// 訳すときのモデル（claude --model に渡す）。空なら None（Claude Code の既定）
    pub fn translate_model(&self) -> Option<&str> {
        self.translate.as_ref().map(|t| t.model.as_str()).filter(|m| !m.is_empty())
    }
}

/// TUI がつなぐサーバー
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ServerConfig {
    /// 例: https://dynabook.tail03bd8e.ts.net:8788
    pub url: String,
    /// サーバーの [web] token と同じもの
    pub token: String,
}

/// サーバー側（kpop-web）の設定
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WebConfig {
    /// TUI からの書き込み・同期に要る Bearer token。`openssl rand -hex 32` などで作る
    pub token: String,
    /// ブラウザから曲の説明・クレジットを書き込むときの token（token とは別のもの）。
    /// 空ならブラウザからは書けない
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub edit_token: String,
}

/// 曲の説明の日本語訳（kpop-web）。Claude Code（claude -p）をサブプロセスで動かして訳す。
/// claude はあらかじめサーバーでログインしておく（web/README.md の「説明の日本語訳」）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TranslateConfig {
    /// claude コマンドのパス。systemd から動かすので PATH に頼らず絶対パスで書く。空なら訳さない
    #[serde(default)]
    pub claude: String,
    /// claude --model に渡すモデル（例: "sonnet"）。空なら Claude Code の既定
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GeniusConfig {
    /// 公式 API のアクセストークン（https://genius.com/api-clients で発行する Client Access Token）。
    /// 空なら環境変数 GENIUS_ACCESS_TOKEN を見る
    #[serde(default)]
    pub access_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatabaseConfig {
    pub path: String,
}

/// ListenBrainz（再生回数の同期）。公開 API なのでトークンは要らない
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ListenBrainzConfig {
    pub user: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            genius: GeniusConfig::default(),
            database: DatabaseConfig {
                path: "kpop.db".to_string(),
            },
            listenbrainz: None,
            server: None,
            web: None,
            translate: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genre_names_without_spaces_pass() {
        for name in ["Pop", "BaltimoreClub", "R&B", "DancePop", "ModalInterchangeChord"] {
            assert_eq!(check_genre_name(name), Ok(()), "{name}");
        }
    }

    #[test]
    fn spaces_and_commas_in_genre_names_are_refused() {
        for name in ["Baltimore Club", "Jersey\u{3000}Club", "Pop\tRock", "A,B", "x\u{7}"] {
            assert!(check_genre_name(name).is_err(), "{name:?}");
        }
        assert!(check_genre_name(&"x".repeat(MAX_GENRE_CHARS)).is_ok());
        assert!(check_genre_name(&"x".repeat(MAX_GENRE_CHARS + 1)).is_err());
    }
}
