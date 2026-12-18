use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result};
use regex::Regex;
use scraper::{Html, Selector};
use serde_json::Value;

use crate::models::{BpmTrackInfo, Config, Credit, ScrapedSongInfo};

/// GeniusのURL生成（ブラウザで開く用・検索結果の照合用）
pub fn make_url(artist: &str, track: &str) -> String {
    let artist_clean = clean_text(artist);
    let track_clean = clean_text(track);
    format!("https://genius.com/{}-{}-lyrics", artist_clean, track_clean)
}

/// テキストをURLに適した形式にクリーンアップ
fn clean_text(text: &str) -> String {
    let mut result = text.to_lowercase();

    // 韓国語削除 (U+AC00-U+D7A3)
    result = result
        .chars()
        .filter(|c| !('\u{AC00}'..='\u{D7A3}').contains(c))
        .collect();

    // 括弧を空白に変換
    result = result.replace(['(', ')'], " ");

    // 特殊文字を削除
    result = result.replace(['.', ',', ':', '\''], "");

    // & を and に変換
    result = result.replace('&', "and");

    // æ を削除
    result = result.replace('æ', "");

    // 空白を - に変換
    result = result.split_whitespace().collect::<Vec<_>>().join("-");

    // 連続する - を1つにまとめる
    let re = Regex::new(r"-+").unwrap();
    result = re.replace_all(&result, "-").to_string();

    // 先頭と末尾の - を削除
    result.trim_matches('-').to_string()
}

// ========== Genius 公式 API ==========
//
// 曲ページ（genius.com/...-lyrics）とサイト内 API（genius.com/api/...）は Cloudflare のチャレンジで
// ブラウザ以外を 403 で弾くようになったので、公式 API（api.genius.com、要アクセストークン）を使う。
// 公式 API は URL から曲を引けないので、検索で song ID を見つけてから /songs/{id} を取る。

const GENIUS_API: &str = "https://api.genius.com";
const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/115.0.0.0 Safari/537.36";

/// Genius 公式 API のクライアント
pub struct GeniusApi {
    client: reqwest::blocking::Client,
    token: String,
}

impl GeniusApi {
    /// トークンは config.toml の [genius] access_token、空なら環境変数 GENIUS_ACCESS_TOKEN
    pub fn new(config: &Config) -> Result<Self> {
        let token = match config.genius.access_token.trim() {
            "" => std::env::var("GENIUS_ACCESS_TOKEN").unwrap_or_default().trim().to_string(),
            t => t.to_string(),
        };
        if token.is_empty() {
            anyhow::bail!("Genius access_token is not set in config.toml [genius]");
        }
        // タイムアウトなしだとハングした1本がワーカーを永久に止める
        let client = reqwest::blocking::Client::builder()
            .user_agent(BROWSER_UA)
            .timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self { client, token })
    }

    /// GET して "response" の中身を返す。429（レート制限）は少し待って1回だけやり直す
    fn get(&self, path: &str, params: &[(&str, &str)]) -> Result<Value> {
        let url = reqwest::Url::parse_with_params(&format!("{}{}", GENIUS_API, path), params)?;
        let mut retried = false;
        loop {
            let response = self
                .client
                .get(url.clone())
                .bearer_auth(&self.token)
                .send()
                .context("Failed to reach Genius API")?;
            let status = response.status();
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS && !retried {
                retried = true;
                std::thread::sleep(Duration::from_secs(5));
                continue;
            }
            if status == reqwest::StatusCode::UNAUTHORIZED {
                anyhow::bail!("Genius API rejected the access_token (401)");
            }
            if !status.is_success() {
                anyhow::bail!("HTTP {} from Genius API", status);
            }
            let body = response.text().context("Failed to read Genius API response")?;
            let mut v: Value = serde_json::from_str(&body).context("Invalid JSON from Genius API")?;
            return Ok(v["response"].take());
        }
    }

    /// 曲を検索して、ヒットした曲（簡易版の song）を返す
    fn search(&self, query: &str) -> Result<Vec<Value>> {
        let mut resp = self.get("/search", &[("q", query), ("per_page", "20")])?;
        Ok(resp["hits"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .filter(|h| h["type"] == "song")
            .map(|h| h["result"].take())
            .collect())
    }

    /// 曲の詳細（クレジット・アルバム・リリース日を含む）
    fn song(&self, song_id: u64) -> Result<Value> {
        let mut resp = self.get(&format!("/songs/{}", song_id), &[("text_format", "plain")])?;
        let song = resp["song"].take();
        if song.is_null() {
            anyhow::bail!("Song {} not found in Genius API", song_id);
        }
        Ok(song)
    }
}

/// Geniusページ存在確認の結果
#[derive(Debug)]
pub enum GeniusCheck {
    /// 曲が見つかり、情報が取れた。
    /// failed_url は、名前から組み立てたURLと実際の曲のURLが違った場合の「外れたURL」
    Found {
        url: String,
        info: Box<ScrapedSongInfo>,
        failed_url: Option<String>,
    },
    /// 検索で見つからなかった。tried は名前から組み立てたURL（一覧の表示・ブラウザで開く用）
    NotFound { tried: Vec<String> },
    /// 通信失敗・タイムアウト・トークン不備・その他ステータス。曲が無いこととは区別する
    NetworkError(String),
}

/// 曲名から `(feat. ...)` / `(with ...)` を除去
fn strip_feat(track: &str) -> String {
    let re = Regex::new(r"(?i)\s*[\(\[]\s*(feat\.?|ft\.?|with)\s[^\)\]]*[\)\]]").unwrap();
    re.replace_all(track, "").trim().to_string()
}

/// 曲名の ` - ...` 以降を除去（"SIGN - Japanese Ver." → "SIGN"）
fn strip_dash_suffix(track: &str) -> String {
    match track.find(" - ") {
        Some(pos) => track[..pos].trim().to_string(),
        None => track.trim().to_string(),
    }
}

/// アーティスト名から2人目以降を落とす（"A & B" / "A, B" → "A"）
fn primary_artist(artist: &str) -> String {
    let re = Regex::new(r"\s*(,|&|feat\.?|ft\.?|with)\s+").unwrap();
    match re.find(artist) {
        Some(m) => artist[..m.start()].trim().to_string(),
        None => artist.trim().to_string(),
    }
}

/// 括弧を「空白に変換」ではなく「そのまま削除」する。
/// clean_text は `(` を空白にするので "ALL(H)OURS" → "all-h-ours" になるが、
/// Geniusの実際のスラッグは "allhours"。両方試す必要がある
fn strip_parens(s: &str) -> String {
    s.replace(['(', ')', '[', ']', '（', '）'], "")
}

/// 末尾の括弧グループを丸ごと落とす（"Touch (Y2K Unit)" → "Touch"）。
/// Geniusはバージョン表記を入れないことが多い
fn strip_trailing_parens(s: &str) -> String {
    let re = Regex::new(r"\s*[\(\[（][^\)\]）]*[\)\]）]\s*$").unwrap();
    re.replace(s, "").trim().to_string()
}

/// 曲名の芯（feat.・" - ..."・末尾の括弧を落としたもの）
fn title_core(track: &str) -> String {
    strip_trailing_parens(&strip_dash_suffix(&strip_feat(track)))
}

/// アクセント付きラテン文字をASCIIに落とす（"México" → "Mexico"）。
/// clean_textはASCII以外を素通しするので、そのままではスラッグが合わない
fn fold_accents(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'Á' | 'À' | 'Â' | 'Ä' | 'Ã' | 'Å' => 'A',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'É' | 'È' | 'Ê' | 'Ë' => 'E',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'Í' | 'Ì' | 'Î' | 'Ï' => 'I',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
            'Ó' | 'Ò' | 'Ô' | 'Ö' | 'Õ' => 'O',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'Ú' | 'Ù' | 'Û' | 'Ü' => 'U',
            'ñ' => 'n',
            'Ñ' => 'N',
            'ç' => 'c',
            'Ç' => 'C',
            other => other,
        })
        .collect()
}

/// 曲名・アーティスト名から考えられる Genius の URL を組み立てる。
/// Spotifyの曲名には `(feat. X)` や `- Japanese Ver.` が付いていてそのままでは合わず、
/// 括弧入りのアーティスト名もスラッグの作り方が2通りあるため、段階的に削って数本作る。
/// 検索結果のうち URL がこれと一致するものを最優先で採る。重複は除き、最大5本まで。
pub fn genius_url_candidates(artist: &str, track: &str) -> Vec<String> {
    let no_feat = strip_feat(track);
    let no_dash = strip_dash_suffix(&no_feat);
    let main_artist = primary_artist(artist);

    // 末尾の括弧を落とした形（"Touch (Y2K Unit)" → "Touch"）
    let no_paren_suffix = strip_trailing_parens(&no_dash);

    let variants: Vec<(String, String)> = vec![
        // (1) そのまま
        (artist.to_string(), track.to_string()),
        // (2) 括弧を削除したアーティスト名（"ALL(H)OURS" → "allhours"）
        (strip_parens(artist), track.to_string()),
        // (3) feat. 除去
        (artist.to_string(), no_feat.clone()),
        // (4) " - ..." 以降を除去（"SIGN - Japanese Ver." → "SIGN"）
        (artist.to_string(), no_dash.clone()),
        // (5) 末尾の括弧グループを除去（"Touch (Y2K Unit)" → "Touch"）
        (artist.to_string(), no_paren_suffix.clone()),
        // (6) 括弧削除 ＋ 曲名も整理
        (strip_parens(artist), no_paren_suffix.clone()),
        // (7) 主アーティストのみ
        (main_artist, no_paren_suffix),
    ];

    let mut urls = Vec::new();
    for (a, t) in variants {
        if a.trim().is_empty() || t.trim().is_empty() {
            continue;
        }
        // アクセントを残した形と落とした形の両方を試す（"México" → "mexico"）
        for (a, t) in [
            (a.clone(), t.clone()),
            (fold_accents(&a), fold_accents(&t)),
        ] {
            let url = make_url(&a, &t);
            if !urls.contains(&url) {
                urls.push(url);
            }
        }
        if urls.len() >= 5 {
            break;
        }
    }
    urls.truncate(5);
    urls
}

/// 曲名どうしの近さ。小さいほど近く、合わなければ None
fn title_rank(genius_title: &str, track: &str) -> Option<u8> {
    let (g, t) = (name_key(genius_title), name_key(track));
    if g.is_empty() || t.is_empty() {
        return None;
    }
    // 記号・大文字小文字・括弧の並び順の違いだけ（"SIGN (Japanese Ver.)" と "SIGN - Japanese Ver."）
    if g == t || name_parts_key(genius_title) == name_parts_key(track) {
        return Some(0);
    }
    // feat. やバージョン表記の有無だけ（"Touch" と "Touch (Y2K Unit)"）
    let (gc, tc) = (name_key(&title_core(genius_title)), name_key(&title_core(track)));
    if !gc.is_empty() && gc == tc {
        return Some(1);
    }
    // 韓国語と英語の併記が片方だけ（"풍선인간 (Aerotherapy)" と "Aerotherapy"）
    if name_parts_key(genius_title).contains(&t) || name_parts_key(track).contains(&g) {
        return Some(2);
    }
    None
}

/// 検索結果から曲を選ぶ。
/// 上位には翻訳・ローマ字表記のページ（"Genius-..." の URL）が並ぶので除き、次の順で選ぶ:
///   1. URL が名前から組み立てた候補（genius_url_candidates）と一致する（候補の順）
///   2. アーティスト名が合い、曲名が近い（title_rank の順。同じなら検索順）
fn pick_song<'a>(hits: &'a [Value], artist: &str, track: &str) -> Option<&'a Value> {
    let hits: Vec<&Value> = hits
        .iter()
        .filter(|h| {
            let url = h["url"].as_str().unwrap_or("");
            !url.is_empty() && !url.starts_with("https://genius.com/Genius-")
        })
        .collect();

    // Genius の URL は先頭が大文字（"Nmixx-..."）、組み立てた方は全部小文字
    for candidate in genius_url_candidates(artist, track) {
        if let Some(h) = hits
            .iter()
            .find(|h| h["url"].as_str().is_some_and(|u| u.eq_ignore_ascii_case(&candidate)))
        {
            return Some(h);
        }
    }

    // 共演曲は先頭のアーティストだけで照合する（"CHAERYEONG & ITZY" → "chaeryeong"）
    let artist_key = name_key(&primary_artist(artist));
    if artist_key.is_empty() {
        return None;
    }
    hits.into_iter()
        .filter(|h| name_key(h["artist_names"].as_str().unwrap_or("")).contains(&artist_key))
        .filter_map(|h| Some((title_rank(h["title"].as_str()?, track)?, h)))
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, h)| h)
}

/// 見つかった曲
#[derive(Debug, Clone)]
pub struct SongHit {
    pub id: u64,
    pub url: String,
}

/// アーティスト名・曲名から Genius の曲を探す。
/// まずそのまま検索し、だめなら主アーティストと曲名の芯（feat.・バージョン表記なし）で検索し直す
pub fn find_song(api: &GeniusApi, artist: &str, track: &str, cancel: &AtomicBool) -> Result<Option<SongHit>> {
    let mut queries = vec![format!("{} {}", artist, track)];
    let simple = format!("{} {}", primary_artist(artist), title_core(track));
    if !queries.contains(&simple) {
        queries.push(simple);
    }

    let mut translations: Vec<u64> = Vec::new();
    for query in queries {
        if cancel.load(Ordering::Relaxed) {
            anyhow::bail!("Cancelled");
        }
        let hits = api.search(&query)?;
        if let Some(hit) = pick_song(&hits, artist, track).and_then(song_hit) {
            return Ok(Some(hit));
        }
        for id in translation_ids(&hits, artist, track) {
            if !translations.contains(&id) {
                translations.push(id);
            }
        }
    }

    // "With" のようなありふれた曲名だと、検索結果に翻訳ページだけが出て本家が出ないことがある
    // （同じクエリでも出たり出なかったりする）。翻訳ページの song には本家への translation_of があるので辿る
    for id in translations.into_iter().take(2) {
        if cancel.load(Ordering::Relaxed) {
            anyhow::bail!("Cancelled");
        }
        let originals = translation_originals(&api.song(id)?);
        if let Some(hit) = pick_song(&originals, artist, track).and_then(song_hit) {
            return Ok(Some(hit));
        }
    }
    Ok(None)
}

fn song_hit(h: &Value) -> Option<SongHit> {
    Some(SongHit { id: h["id"].as_u64()?, url: h["url"].as_str()?.to_string() })
}

/// 検索結果のうち、この曲の翻訳・ローマ字表記のページ（"izna - SIGN (Romanized)"）の song ID
fn translation_ids(hits: &[Value], artist: &str, track: &str) -> Vec<u64> {
    let artist_key = name_key(&primary_artist(artist));
    if artist_key.is_empty() {
        return Vec::new();
    }
    hits.iter()
        .filter(|h| h["url"].as_str().is_some_and(|u| u.starts_with("https://genius.com/Genius-")))
        .filter(|h| {
            let Some((a, t)) = h["title"].as_str().and_then(|t| t.split_once(" - ")) else {
                return false;
            };
            name_key(a).contains(&artist_key) && title_rank(t, track).is_some()
        })
        .filter_map(|h| h["id"].as_u64())
        .collect()
}

/// 翻訳ページの song から、翻訳元（本家）の song を取り出す
fn translation_originals(song: &Value) -> Vec<Value> {
    song["song_relationships"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["relationship_type"] == "translation_of")
        .flat_map(|r| r["songs"].as_array().cloned().unwrap_or_default())
        .collect()
}

/// アーティスト名・曲名で Genius を検索して曲情報を取る（CreditData の手入力用）
pub fn fetch_genius(artist: &str, track: &str, config: &Config) -> Result<ScrapedSongInfo> {
    let api = GeniusApi::new(config)?;
    let hit = find_song(&api, artist, track, &AtomicBool::new(false))?
        .ok_or_else(|| anyhow::anyhow!("Not found on Genius: {} - {}", artist, track))?;
    song_info(&api.song(hit.id)?)
}

/// AutoAdd 用: 曲を探して情報を取る。見つからないこととエラーを区別して返す
pub fn check_genius(artist: &str, track: &str, config: &Config, cancel: &AtomicBool) -> GeniusCheck {
    let api = match GeniusApi::new(config) {
        Ok(api) => api,
        Err(e) => return GeniusCheck::NetworkError(e.to_string()),
    };
    let guess = make_url(artist, track);

    let hit = match find_song(&api, artist, track, cancel) {
        Ok(Some(hit)) => hit,
        Ok(None) => return GeniusCheck::NotFound { tried: vec![guess] },
        Err(e) => return GeniusCheck::NetworkError(e.to_string()),
    };
    if cancel.load(Ordering::Relaxed) {
        return GeniusCheck::NetworkError("Cancelled".to_string());
    }

    let song = match api.song(hit.id) {
        Ok(song) => song,
        Err(e) => return GeniusCheck::NetworkError(e.to_string()),
    };
    match song_info(&song) {
        Ok(info) => GeniusCheck::Found {
            // 名前から組み立てたURLで当たらなかったら、その外れたURLを残す
            failed_url: (!hit.url.eq_ignore_ascii_case(&guess)).then_some(guess),
            url: hit.url,
            info: Box::new(info),
        },
        // 曲名・アーティスト名が空＝実質見つからなかった扱い
        Err(_) => GeniusCheck::NotFound { tried: vec![guess] },
    }
}

/// API の song から曲情報を作る
fn song_info(song: &Value) -> Result<ScrapedSongInfo> {
    let text = |v: &Value| v.as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());

    let artist = text(&song["primary_artist"]["name"]);
    let track = text(&song["title"]);
    let (Some(artist), Some(track)) = (artist, track) else {
        anyhow::bail!("Genius song has no artist or title");
    };

    Ok(ScrapedSongInfo {
        artist,
        album: text(&song["album"]["name"]),
        date: release_date(song),
        track,
        credits: song_credits(song),
    })
}

/// リリース日（"2024-01-01"）。年や月だけのものは採らない
fn release_date(song: &Value) -> Option<String> {
    let c = &song["release_date_components"];
    let ymd = (c["year"].as_i64(), c["month"].as_u64(), c["day"].as_u64());
    let date = match ymd {
        (Some(y), Some(m), Some(d)) => chrono::NaiveDate::from_ymd_opt(y as i32, m as u32, d as u32),
        _ => song["release_date"]
            .as_str()
            .and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()),
    };
    date.map(|d| d.format("%Y-%m-%d").to_string())
}

/// 作詞・作曲・編曲・Writer のクレジットを Genius artist ID 付きで取り出す。
/// "Written By" は writer_artists に、Composer / Lyricist / Arranger などは
/// custom_performances に見出しごとに入っている。
/// 作曲のクレジットがあれば Writer は外し、Lyricist → Composer → Arranger → Writer の順に並べる
fn song_credits(song: &Value) -> Vec<Credit> {
    let mut credits: Vec<Credit> = Vec::new();
    let mut push = |role: &str, a: &Value| {
        let Some(name) = a["name"].as_str().map(str::trim).filter(|n| !n.is_empty()) else {
            return;
        };
        if credits.iter().any(|c| c.role == role && c.name == name) {
            return;
        }
        credits.push(Credit {
            role: role.to_string(),
            name: name.to_string(),
            genius_id: a["id"].as_u64(),
        });
    };

    for a in song["writer_artists"].as_array().into_iter().flatten() {
        push("writer", a);
    }
    for cp in song["custom_performances"].as_array().into_iter().flatten() {
        let Some(role) = role_from_label(cp["label"].as_str().unwrap_or("")) else {
            continue;
        };
        for a in cp["artists"].as_array().into_iter().flatten() {
            push(role, a);
        }
    }

    if credits.iter().any(|c| c.role == "composer") {
        credits.retain(|c| c.role != "writer");
    }
    credits.sort_by_key(|c| role_order(&c.role));
    credits
}

/// 役割を正規化
fn normalize_role(role: &str) -> Option<&'static str> {
    match role {
        "lyricist" | "lyric" | "lyrics" | "lyrics by" => Some("lyricist"),
        "composer" | "composed by" | "music by" | "music" => Some("composer"),
        "arranger" | "arranged by" | "arrangement" => Some("arranger"),
        "writer" | "written by" | "writing" => Some("writer"),
        _ => None,
    }
}

/// 役割のソート順序（Lyricist → Composer → Arranger → Writer）
fn role_order(role: &str) -> u8 {
    match role {
        "lyricist" => 0,
        "composer" => 1,
        "arranger" => 2,
        "writer" => 3,
        _ => 99,
    }
}

// ========== Genius artist ID ==========
//
// クレジット名は Genius 側の改名で変わる（"Haewon (NMIXX)" → "HAEWON (해원)"）が、artist ID は変わらない。
// 同じ ID の名前どうしを WriterAka に自動で紐付けるため、取り込み時に ID も取っておく。

/// 曲にクレジットされている Genius アーティスト
#[derive(Debug, Clone)]
pub struct GeniusArtist {
    pub id: u64,
    pub name: String,
    /// 作詞・作曲・編曲・Writer のどれかでクレジットされているか。
    /// エンジニアやレーベルまで別名照合の対象にすると API を無駄に叩くので、絞り込みに使う
    pub is_writer: bool,
}

/// Genius のクレジット欄の見出し（"Composers" など）を DB の役割名にする
fn role_from_label(label: &str) -> Option<&'static str> {
    let label = label.trim().to_lowercase();
    let role = if label.ends_with('s') && label != "lyrics" {
        label.trim_end_matches('s')
    } else {
        &label
    };
    normalize_role(role)
}

/// 曲にクレジットされているアーティスト（作家・プロデューサー・その他の役割すべて）を ID 付きで取得
pub fn fetch_song_artists(api: &GeniusApi, song_id: u64) -> Result<Vec<GeniusArtist>> {
    Ok(song_artists(&api.song(song_id)?))
}

fn song_artists(song: &Value) -> Vec<GeniusArtist> {
    let mut out: Vec<GeniusArtist> = Vec::new();
    let mut push = |a: &Value, is_writer: bool| {
        let (Some(id), Some(name)) = (a["id"].as_u64(), a["name"].as_str()) else {
            return;
        };
        if let Some(e) = out.iter_mut().find(|e| e.id == id) {
            e.is_writer |= is_writer;
        } else {
            out.push(GeniusArtist { id, name: name.to_string(), is_writer });
        }
    };

    for a in song["writer_artists"].as_array().into_iter().flatten() {
        push(a, true);
    }
    for a in song["producer_artists"].as_array().into_iter().flatten() {
        push(a, false);
    }
    // 作詞・作曲・編曲などの個別の役割はこちらに入る
    for cp in song["custom_performances"].as_array().into_iter().flatten() {
        let is_writer = role_from_label(cp["label"].as_str().unwrap_or("")).is_some();
        for a in cp["artists"].as_array().into_iter().flatten() {
            push(a, is_writer);
        }
    }
    out
}

/// 名前照合用のキー。大文字小文字・空白・記号・ゼロ幅文字の違いを無視する
pub fn name_key(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 括弧の外と各括弧の中を別々にキー化して並べ替えたもの。
/// "KIGGEN (키겐)" と "키겐 (Kiggen)" のように並び順だけが違う表記を同じとみなすために使う
fn name_parts_key(name: &str) -> Vec<String> {
    let mut keys: Vec<String> = name
        .split(['(', ')'])
        .map(name_key)
        .filter(|k| !k.is_empty())
        .collect();
    keys.sort();
    keys
}

/// 2つのクレジット名が表記揺れの範囲で同じか（大文字小文字・空白・記号・括弧の並び順の違い）
pub fn same_credit_name(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (ka, kb) = (name_key(a), name_key(b));
    if ka.is_empty() || kb.is_empty() {
        return false;
    }
    ka == kb || name_parts_key(a) == name_parts_key(b)
}

/// クレジット名に当たるアーティストを探す（完全一致を優先し、なければ表記揺れを許す）
pub fn match_artist<'a>(name: &str, artists: &'a [GeniusArtist]) -> Option<&'a GeniusArtist> {
    artists
        .iter()
        .find(|a| a.name == name)
        .or_else(|| artists.iter().find(|a| same_credit_name(&a.name, name)))
}

/// 過去データの ID 補完用: 曲の song ID を探す
pub fn find_song_id(api: &GeniusApi, artist: &str, track: &str) -> Result<Option<u64>> {
    Ok(find_song(api, artist, track, &AtomicBool::new(false))?.map(|h| h.id))
}

/// アーティストの別名（Genius の "Also known as"）。改名前の名前が残っていることが多い
pub fn fetch_alternate_names(api: &GeniusApi, artist_id: u64) -> Result<Vec<String>> {
    let resp = api.get(&format!("/artists/{}", artist_id), &[])?;
    Ok(resp["artist"]["alternate_names"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(|s| s.to_string()))
        .collect())
}

/// アーティストが Genius に登録している Instagram のユーザー名。無ければ None
pub fn fetch_artist_instagram(api: &GeniusApi, artist_id: u64) -> Result<Option<String>> {
    let resp = api.get(&format!("/artists/{}", artist_id), &[])?;
    Ok(resp["artist"]["instagram_name"].as_str().and_then(instagram_handle))
}

/// Genius の instagram_name を Instagram のユーザー名にそろえる。
/// たまに "@name" や URL で入っているので外し、使えない文字が残るものは捨てる
fn instagram_handle(raw: &str) -> Option<String> {
    let s = raw.trim();
    let s = match s.find("instagram.com/") {
        Some(i) => s[i + "instagram.com/".len()..].split(['/', '?', '#']).next().unwrap_or(""),
        None => s,
    };
    let s = s.trim_start_matches('@');
    let valid = !s.is_empty()
        && s.len() <= 30
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
        && !s.starts_with('.')
        && !s.ends_with('.')
        && !s.contains("..");
    valid.then(|| s.to_string())
}

/// 名前から Genius のアーティストページの URL 末尾を組み立てる（"Ido (DEU)" → "Ido-deu"）
fn artist_slug(name: &str) -> String {
    let ascii: String = fold_accents(name)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || c.is_whitespace() || *c == '-')
        .collect();
    let slug = ascii.split_whitespace().collect::<Vec<_>>().join("-").to_lowercase();
    let mut chars = slug.chars();
    match chars.next() {
        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
        None => String::new(),
    }
}

/// 旧名のアーティストページを開いて、今の artist ID を返す。
/// 改名・統合されたページは旧 URL から新 URL へ 301 で飛ぶので、
/// 別名リストに旧名が残っていない改名（"Ido (DEU)" → "Ido (Producer)"）も辿れる。
/// よくある名前だと同名の別人のページに当たるので、呼び出し側で曲のクレジットに含まれるか確かめること。
/// 公式 API には名前から引く手段が無いのでページを直接開く。Cloudflare に弾かれている間は None になる
pub fn resolve_artist_by_old_name(api: &GeniusApi, name: &str) -> Result<Option<u64>> {
    let slug = artist_slug(name);
    if slug.is_empty() {
        return Ok(None);
    }
    // reqwest は既定でリダイレクトを辿る。トークンはページ側に送らない
    let response = api
        .client
        .get(format!("https://genius.com/artists/{}", slug))
        .header("Accept-Language", "en-US,en;q=0.9")
        .send()
        .context("Failed to fetch page")?;
    if !response.status().is_success() {
        return Ok(None);
    }
    let html = response.text().context("Failed to read response")?;
    let re = Regex::new(r"Artist ID&quot;,&quot;value&quot;:(\d+)").unwrap();
    Ok(re.captures(&html).and_then(|c| c[1].parse().ok()))
}

/// songbpm.comから「アーティスト 曲名」のBPM候補を取得。
/// アーティストページを先頭から辿ると10件ずつのページングで
/// 曲数の多いアーティストだと数十秒かかるため、曲単位で引く。
pub fn search_songbpm(artist: &str, track: &str) -> Result<Vec<BpmTrackInfo>> {
    let client = songbpm_client()?;
    let found = collect_songbpm_candidates(&client, artist, track)?;
    Ok(sort_by_release_date(&client, found))
}

/// AutoAdd用。songbpmはSpotify URLでは検索できないので名前で引き、
/// お気に入りの曲とSpotify IDが一致する候補があれば先頭に置く。
/// 戻り値の bool は一致したかどうか。一致しなければ通常どおりリリース日順
pub fn search_songbpm_for_spotify(
    artist: &str,
    track: &str,
    spotify_url: Option<&str>,
) -> Result<(Vec<BpmTrackInfo>, bool)> {
    let client = songbpm_client()?;
    let mut found = collect_songbpm_candidates(&client, artist, track)?;

    let target = spotify_url.and_then(spotify_track_id);
    let exact = target.and_then(|id| {
        found
            .iter()
            .position(|t| t.spotify_url.as_deref().and_then(spotify_track_id) == Some(id))
    });
    match exact {
        // 一致すればそれで確定なので、リリース日の取得（候補数ぶんのリクエスト）は省く
        Some(idx) => {
            let hit = found.remove(idx);
            found.insert(0, hit);
            Ok((found, true))
        }
        None => Ok((sort_by_release_date(&client, found), false)),
    }
}

/// SpotifyのトラックURLからIDを取り出す
pub fn spotify_track_id(url: &str) -> Option<&str> {
    url.split("/track/").nth(1)?.split(['?', '/']).next().filter(|id| !id.is_empty())
}

fn songbpm_client() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/115.0.0.0 Safari/537.36")
        .timeout(std::time::Duration::from_secs(15))
        .build()?)
}

/// songbpm.comからBPM候補を集める（並べ替え前）
fn collect_songbpm_candidates(
    client: &reqwest::blocking::Client,
    artist: &str,
    track: &str,
) -> Result<Vec<BpmTrackInfo>> {
    // アーティストページは曲名順に並び、?after=<曲名slug> で目的の曲の位置へ直接飛べる。
    // ただしslugの付け方が一定でなく（"fromis9" / "g-i-dle"）、同じアーティストが
    // 複数slugに分かれていることもある（"all-h-ours" と "allhours"）ので両方引く。
    // 検索もあいまいで上位5件しか返らず、"ALL(H)OURS DANG DANG" のように
    // アーティスト名を含めると目的の曲が落ちることがあるので、曲名のみの検索も合わせる
    let mut requests: Vec<SongbpmRequest> = Vec::new();
    let track_slug = songbpm_slug(track);
    if !track_slug.is_empty() {
        let compact = songbpm_slug(artist).replace('-', "");
        for artist_slug in [songbpm_slug(artist), compact] {
            if artist_slug.is_empty() {
                continue;
            }
            let url = format!("https://songbpm.com/@{}?after={}", artist_slug, track_slug);
            if !requests.iter().any(|r| matches!(r, SongbpmRequest::ArtistPage(u) if *u == url)) {
                requests.push(SongbpmRequest::ArtistPage(url));
            }
        }
    }
    requests.push(SongbpmRequest::Search(format!("{} {}", artist, track)));
    requests.push(SongbpmRequest::Search(track.to_string()));
    let found = search_songbpm_queries(client, &requests, artist, track)?;
    if !found.is_empty() {
        return Ok(found);
    }

    // それでも落ちる曲がある（"ENHYPEN Bloody Paradise" は外れ、
    // "ENHYPEN Paradise" なら当たる）ので、アーティスト＋曲名の単語1つずつで再検索
    let mut words: Vec<String> = Vec::new();
    for w in normalize_track_name(track).split_whitespace() {
        if w.len() >= 2 && !words.iter().any(|x| x == w) {
            words.push(w.to_string());
        }
    }
    if words.len() < 2 {
        return Ok(found);
    }
    let requests: Vec<SongbpmRequest> = words
        .iter()
        .take(4)
        .map(|w| SongbpmRequest::Search(format!("{} {}", artist, w)))
        .collect();
    search_songbpm_queries(client, &requests, artist, track)
}

/// 候補をSpotifyのリリース日の古い順に並べる。
/// 同じ曲がコンピレーション等で別IDとして複数登録されているので、
/// 最も古いもの（オリジナル）を先頭にする。日付が取れないものは末尾
fn sort_by_release_date(
    client: &reqwest::blocking::Client,
    tracks: Vec<BpmTrackInfo>,
) -> Vec<BpmTrackInfo> {
    if tracks.len() < 2 {
        return tracks;
    }
    let dates: Vec<Option<String>> = std::thread::scope(|s| {
        let handles: Vec<_> = tracks
            .iter()
            .map(|t| {
                s.spawn(move || {
                    t.spotify_url
                        .as_deref()
                        .and_then(|url| fetch_spotify_release_date(client, url))
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().ok().flatten()).collect()
    });

    let mut paired: Vec<(Option<String>, BpmTrackInfo)> = dates.into_iter().zip(tracks).collect();
    // ISO 8601なので文字列比較で日付順になる。同日は元の順を保つ
    paired.sort_by(|(a, _), (b, _)| match (a, b) {
        (Some(a), Some(b)) => a.cmp(b),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
    paired.into_iter().map(|(_, t)| t).collect()
}

/// Spotifyの埋め込みページ（認証不要）からトラックのリリース日を取得
fn fetch_spotify_release_date(client: &reqwest::blocking::Client, track_url: &str) -> Option<String> {
    let id = spotify_track_id(track_url)?;
    let html = client
        .get(format!("https://open.spotify.com/embed/track/{}", id))
        .send()
        .ok()?
        .error_for_status()
        .ok()?
        .text()
        .ok()?;
    let doc = Html::parse_document(&html);
    let selector = Selector::parse("script#__NEXT_DATA__").ok()?;
    let json_text = doc.select(&selector).next()?.text().collect::<String>();
    let json: serde_json::Value = serde_json::from_str(&json_text).ok()?;
    json["props"]["pageProps"]["state"]["data"]["entity"]["releaseDate"]["isoString"]
        .as_str()
        .map(|s| s.to_string())
}

/// songbpm.comへの1リクエスト
enum SongbpmRequest {
    /// 検索クエリ
    Search(String),
    /// アーティストページのURL
    ArtistPage(String),
}

/// songbpm.comのslug（小文字、英数字以外は "-" 区切り）
fn songbpm_slug(text: &str) -> String {
    text.to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// 複数リクエストを並列で投げ、アーティスト・曲名で絞った結果を返す。
/// 全リクエストが失敗した場合のみエラー
fn search_songbpm_queries(
    client: &reqwest::blocking::Client,
    requests: &[SongbpmRequest],
    artist: &str,
    track: &str,
) -> Result<Vec<BpmTrackInfo>> {
    let responses: Vec<Result<Vec<BpmTrackInfo>>> = std::thread::scope(|s| {
        let handles: Vec<_> = requests
            .iter()
            .map(|r| {
                s.spawn(move || match r {
                    SongbpmRequest::Search(q) => fetch_songbpm_search(client, q),
                    SongbpmRequest::ArtistPage(url) => fetch_songbpm_page(client, url),
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|_| Err(anyhow::anyhow!("songbpm search panicked"))))
            .collect()
    });

    let mut results: Vec<BpmTrackInfo> = Vec::new();
    let mut last_err = None;
    let mut any_ok = false;
    for r in responses {
        match r {
            Ok(v) => {
                any_ok = true;
                results.extend(v);
            }
            Err(e) => last_err = Some(e),
        }
    }
    if !any_ok {
        if let Some(e) = last_err {
            return Err(e);
        }
    }

    // 検索結果には他アーティストの曲も混ざるので絞る
    let target = normalize_artist_for_bpm(artist);
    let mut seen = std::collections::HashSet::new();
    let by_artist: Vec<BpmTrackInfo> = results
        .into_iter()
        .filter(|t| {
            // 正規化で空になる名前（ハングルのみ等）は判定できないので通す
            if target.is_empty() {
                return true;
            }
            let a = normalize_artist_for_bpm(&t.artist);
            if !a.is_empty() && (a.contains(&target) || target.contains(&a)) {
                return true;
            }
            // グループ名義のソロ曲は曲名側に名前が入る
            // 例: IVE "Force (ANYUJIN Solo)"
            normalize_artist_for_bpm(&t.track_name).contains(&target)
        })
        // 複数の検索で同じ曲が重複するので除く。
        // Spotify IDが違えば別の版（コンピレーション等）なので残す
        .filter(|t| {
            seen.insert((
                t.track_name.clone(),
                t.bpm.clone(),
                t.duration.clone(),
                t.spotify_url.clone(),
            ))
        })
        .collect();

    Ok(find_all_tracks_in_bpm_data(&by_artist, track)
        .into_iter()
        .cloned()
        .collect())
}

/// songbpm.comのアーティストページを1ページ取得して結果カードをパース。
/// slugが存在しなければ404でエラーになる
fn fetch_songbpm_page(client: &reqwest::blocking::Client, url: &str) -> Result<Vec<BpmTrackInfo>> {
    let html = client
        .get(url)
        .header("Accept-Language", "en-US,en;q=0.9")
        .send()
        .context("Failed to fetch songbpm page")?
        .error_for_status()
        .context("songbpm page not found")?
        .text()
        .context("Failed to read songbpm response")?;

    parse_songbpm_html(&html)
}

/// songbpm.comに検索クエリを投げて結果カードをパース
fn fetch_songbpm_search(client: &reqwest::blocking::Client, query: &str) -> Result<Vec<BpmTrackInfo>> {
    // SvelteKitのCSRFチェックがあり、Originがないと403になる。
    // 成功すると302で /searches/<id> の結果ページへ飛ぶ
    let html = client
        .post("https://songbpm.com/searches")
        .header("Origin", "https://songbpm.com")
        .header("Accept-Language", "en-US,en;q=0.9")
        .form(&[("query", query)])
        .send()
        .context("Failed to search songbpm")?
        .error_for_status()
        .context("songbpm search failed")?
        .text()
        .context("Failed to read songbpm response")?;

    parse_songbpm_html(&html)
}

/// アーティスト名の照合用正規化（"(G)I-DLE" と "i-dle" を近づけるため空白も除去）
fn normalize_artist_for_bpm(name: &str) -> String {
    normalize_track_name(name).replace(' ', "")
}

/// songbpm.comのHTMLをパースしてトラック情報を抽出
fn parse_songbpm_html(html: &str) -> Result<Vec<BpmTrackInfo>> {
    let document = Html::parse_document(html);

    // トラックカードのコンテナ: div.bg-card
    let card_selector = Selector::parse("div.bg-card")
        .map_err(|e| anyhow::anyhow!("Invalid card selector: {:?}", e))?;

    // テキスト要素
    let span_selector = Selector::parse("span")
        .map_err(|e| anyhow::anyhow!("Invalid span selector: {:?}", e))?;

    let p_selector = Selector::parse("p")
        .map_err(|e| anyhow::anyhow!("Invalid p selector: {:?}", e))?;

    // Spotifyリンク
    let spotify_selector = Selector::parse("a[href*='open.spotify.com']")
        .map_err(|e| anyhow::anyhow!("Invalid spotify selector: {:?}", e))?;

    let mut tracks: Vec<BpmTrackInfo> = Vec::new();

    for card in document.select(&card_selector) {
        // 1番目のpタグ = アーティスト名、2番目 = 曲名
        let ps: Vec<_> = card.select(&p_selector).collect();
        let (artist, track_name) = if ps.len() >= 2 {
            (
                ps[0].text().collect::<String>().trim().to_string(),
                ps[1].text().collect::<String>().trim().to_string(),
            )
        } else {
            continue;
        };

        if track_name.is_empty() {
            continue;
        }

        // Key, Duration, BPM を span から抽出
        let mut duration: Option<String> = None;
        let mut bpm: Option<String> = None;

        let spans: Vec<_> = card.select(&span_selector).collect();
        for (i, span) in spans.iter().enumerate() {
            let text = span.text().collect::<String>().trim().to_string();
            match text.as_str() {
                "Duration" => {
                    if let Some(next_span) = spans.get(i + 1) {
                        let val = next_span.text().collect::<String>().trim().to_string();
                        if !val.is_empty() {
                            duration = Some(val);
                        }
                    }
                }
                "BPM" => {
                    if let Some(next_span) = spans.get(i + 1) {
                        let val = next_span.text().collect::<String>().trim().to_string();
                        if !val.is_empty() { bpm = Some(val); }
                    }
                }
                _ => {}
            }
        }

        // Spotify URL を取得
        let spotify_url = card
            .select(&spotify_selector)
            .next()
            .and_then(|el| el.value().attr("href"))
            .map(|s| s.to_string());

        tracks.push(BpmTrackInfo {
            artist,
            track_name,
            duration,
            bpm,
            spotify_url,
        });
    }

    Ok(tracks)
}

/// アーティスト名を正規化（括弧内韓国語の除去・残存韓国語文字の除去）
/// 例: "Billlie (빌리)" → "Billlie", "(G)I-DLE" → "(G)I-DLE"（韓国語のない括弧は保持）
pub fn normalize_artist_name(name: &str) -> String {
    let name = strip_feat_and_stray_parens(name);
    // 括弧内に韓国語が1文字以上含まれるグループを除去
    let re = Regex::new(r"\s*[\(\[（【][^\)\]）】]*[\u{AC00}-\u{D7A3}][^\)\]）】]*[\)\]）】]").unwrap();
    let result = re.replace_all(&name, "");
    // 残った韓国語文字（ハングル音節ブロック）を除去
    let result: String = result
        .chars()
        .filter(|c| !('\u{AC00}'..='\u{D7A3}').contains(c))
        .collect();
    result.trim().to_string()
}

/// ゼロ幅文字、"(Ft. ...)" グループ（入れ子の括弧を含む）、対応する開き括弧のない ")" を除去
/// 例: "MASHIRO (Ft. BOBBY (바비))" → "MASHIRO", "MASHIRO)" → "MASHIRO"
fn strip_feat_and_stray_parens(name: &str) -> String {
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

/// トラック名をマッチング用に正規化
pub fn normalize_track_name(name: &str) -> String {
    let mut result = name.to_lowercase();

    // 括弧を削除（中身は残す）
    result = result.replace(['(', ')', '（', '）', '[', ']'], "");

    // ASCII英数字とスペースのみ残す（ハングル・漢字・特殊文字すべて除去）
    result = result
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || c.is_ascii_whitespace())
        .collect();

    // 空白を正規化
    result = result.split_whitespace().collect::<Vec<_>>().join(" ");
    result.trim().to_string()
}

/// BPMデータからトラック名で全マッチを検索
pub fn find_all_tracks_in_bpm_data<'a>(
    tracks: &'a [BpmTrackInfo],
    target: &str,
) -> Vec<&'a BpmTrackInfo> {
    let normalized_target = normalize_track_name(target);

    // 完全一致を集める
    let exact: Vec<_> = tracks.iter().filter(|t| {
        normalize_track_name(&t.track_name) == normalized_target
    }).collect();
    if !exact.is_empty() {
        return exact;
    }

    // 部分一致（ターゲットがBPMデータのトラック名に含まれる、またはその逆）
    tracks.iter().filter(|t| {
        let normalized = normalize_track_name(&t.track_name);
        normalized.contains(&normalized_target) || normalized_target.contains(&normalized)
    }).collect()
}

/// ASCIIアートの1ピクセル（文字 + RGB色）
pub type AsciiPixel = (char, u8, u8, u8);
/// ASCIIアート全体（行×列）
pub type AsciiArt = Vec<Vec<AsciiPixel>>;

/// Spotify oEmbed APIからアルバムアートのサムネイルURLだけを取得（ブラウザ版用）
pub fn fetch_album_art_url(spotify_url: &str) -> Result<String> {
    let client = reqwest::blocking::Client::builder()
        .user_agent("Mozilla/5.0")
        // ネットワーク断でHTTPハンドラを止めないよう必ず打ち切る
        .timeout(std::time::Duration::from_secs(8))
        .build()?;

    let oembed_url = format!(
        "https://open.spotify.com/oembed?url={}",
        urlencoding_manual(spotify_url)
    );

    let body = client
        .get(&oembed_url)
        .send()
        .context("Failed to fetch oEmbed")?
        .text()
        .context("Failed to read oEmbed response")?;

    let json: serde_json::Value =
        serde_json::from_str(&body).context("Failed to parse oEmbed JSON")?;

    json["thumbnail_url"]
        .as_str()
        .map(|s| s.to_string())
        .ok_or_else(|| anyhow::anyhow!("No thumbnail_url in oEmbed response"))
}

/// Spotify oEmbed APIからアルバムアートを取得してカラーASCIIアートに変換
pub fn fetch_album_art_ascii(spotify_url: &str, width: u32, height: u32) -> Result<AsciiArt> {
    let client = reqwest::blocking::Client::builder()
        .user_agent("Mozilla/5.0")
        .build()?;

    // oEmbed API呼び出し
    let oembed_url = format!(
        "https://open.spotify.com/oembed?url={}",
        urlencoding_manual(spotify_url)
    );

    let response = client
        .get(&oembed_url)
        .send()
        .context("Failed to fetch oEmbed")?;

    let body = response.text().context("Failed to read oEmbed response")?;
    let json: serde_json::Value = serde_json::from_str(&body)
        .context("Failed to parse oEmbed JSON")?;

    let thumbnail_url = json["thumbnail_url"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("No thumbnail_url in oEmbed response"))?;

    // サムネイル画像をダウンロード
    let img_bytes = client
        .get(thumbnail_url)
        .send()
        .context("Failed to fetch thumbnail")?
        .bytes()
        .context("Failed to read thumbnail bytes")?;

    // 画像をデコード＆リサイズ
    let img = image::load_from_memory(&img_bytes)
        .context("Failed to decode image")?
        .resize_exact(width, height, image::imageops::FilterType::Lanczos3)
        .to_rgb8();

    // ASCII文字セット（暗い→明るい、ターミナルdark bg向け反転）
    let ascii_chars: &[u8] = b" .:-=+*#%@";

    let mut lines: AsciiArt = Vec::with_capacity(height as usize);
    for y in 0..height {
        let mut row: Vec<AsciiPixel> = Vec::with_capacity(width as usize);
        for x in 0..width {
            let pixel = img.get_pixel(x, y);
            let r = pixel[0];
            let g = pixel[1];
            let b = pixel[2];
            // ITU-R BT.601 輝度計算
            let luminance = 0.299 * r as f64
                + 0.587 * g as f64
                + 0.114 * b as f64;
            let idx = ((luminance / 255.0) * (ascii_chars.len() - 1) as f64).round() as usize;
            let idx = idx.min(ascii_chars.len() - 1);
            row.push((ascii_chars[idx] as char, r, g, b));
        }
        lines.push(row);
    }

    Ok(lines)
}

/// 最低限のURLエンコード
fn urlencoding_manual(url: &str) -> String {
    let mut result = String::with_capacity(url.len() * 2);
    for c in url.chars() {
        match c {
            ' ' => result.push_str("%20"),
            ':' | '/' | '?' | '=' | '&' | '#' | '.' | '-' | '_' | '~'
            | 'a'..='z' | 'A'..='Z' | '0'..='9' => result.push(c),
            _ => {
                let mut buf = [0u8; 4];
                let encoded = c.encode_utf8(&mut buf);
                for b in encoded.bytes() {
                    result.push_str(&format!("%{:02X}", b));
                }
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_artist_name() {
        assert_eq!(normalize_artist_name("Billlie (빌리)"), "Billlie");
        assert_eq!(normalize_artist_name("Billlie"), "Billlie");
        assert_eq!(normalize_artist_name("IVE 아이브"), "IVE");
        assert_eq!(normalize_artist_name("(G)I-DLE"), "(G)I-DLE");
        assert_eq!(normalize_artist_name("aespa [에스파]"), "aespa");
        assert_eq!(normalize_artist_name("MASHIRO (Ft. BOBBY (바비))"), "MASHIRO");
        assert_eq!(normalize_artist_name("pH-1 (Ft. g0nny (거니))"), "pH-1");
        assert_eq!(normalize_artist_name("MASHIRO)"), "MASHIRO");
        assert_eq!(normalize_artist_name("\u{200B}pH-1 & KEITA"), "pH-1 & KEITA");
        assert_eq!(normalize_artist_name("ALL(H)OURS"), "ALL(H)OURS");
        assert_eq!(normalize_artist_name("KAI (EXO)"), "KAI (EXO)");
    }

    #[test]
    fn test_clean_text() {
        assert_eq!(clean_text("BTS"), "bts");
        assert_eq!(clean_text("New Jeans"), "new-jeans");
        assert_eq!(clean_text("(G)I-DLE"), "g-i-dle");
        assert_eq!(clean_text("IVE 아이브"), "ive");
        assert_eq!(clean_text("Tom & Jerry"), "tom-and-jerry");
    }

    #[test]
    fn test_make_url() {
        let url = make_url("NewJeans", "Hype Boy");
        assert_eq!(url, "https://genius.com/newjeans-hype-boy-lyrics");
    }

    #[test]
    fn test_release_date() {
        let full = serde_json::json!({"release_date_components": {"year": 2024, "month": 1, "day": 5}});
        assert_eq!(release_date(&full), Some("2024-01-05".to_string()));
        let year_only = serde_json::json!({"release_date_components": {"year": 2024, "month": null, "day": null}});
        assert_eq!(release_date(&year_only), None);
        let string_only = serde_json::json!({"release_date": "2023-12-25"});
        assert_eq!(release_date(&string_only), Some("2023-12-25".to_string()));
        assert_eq!(release_date(&serde_json::json!({})), None);
    }
}

/// live テスト用: config.toml のトークン（無ければ環境変数 GENIUS_ACCESS_TOKEN）
#[cfg(test)]
fn live_config() -> Config {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("config.toml");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| toml::from_str(&s).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod genius_id_tests {
    use super::*;

    #[test]
    fn credit_name_variants() {
        assert!(same_credit_name("ANNIE (ALLDAY PROJECT)", "Annie (ALLDAY PROJECT)"));
        assert!(same_credit_name("DEE.P (KOR)", "Dee.P (KOR)"));
        assert!(same_credit_name("KIGGEN (키겐)", "키겐 (Kiggen)"));
        assert!(same_credit_name("Andrew Choi (앤드류최)", "앤드류 최 (Andrew Choi)"));
        assert!(same_credit_name("pH-1", "\u{200B}pH-1"));
        assert!(!same_credit_name("SEORA", "SEORA (설아) (KOR)"));
        assert!(!same_credit_name("Ido (DEU)", "Ido (Producer)"));
        assert!(!same_credit_name("!!!", "???"));
    }

    #[test]
    fn match_artist_prefers_exact_name() {
        let artists = vec![
            GeniusArtist { id: 1, name: "Annie (ALLDAY PROJECT)".into(), is_writer: true },
            GeniusArtist { id: 2, name: "ANNIE (ALLDAY PROJECT)".into(), is_writer: true },
        ];
        assert_eq!(match_artist("ANNIE (ALLDAY PROJECT)", &artists).map(|a| a.id), Some(2));
        assert_eq!(match_artist("annie (allday project)", &artists).map(|a| a.id), Some(1));
        assert!(match_artist("TARZZAN", &artists).is_none());
    }

    #[test]
    fn slug_from_old_name() {
        assert_eq!(artist_slug("Ido (DEU)"), "Ido-deu");
        assert_eq!(artist_slug("Haewon (NMIXX)"), "Haewon-nmixx");
        assert_eq!(artist_slug("TARZZAN (ALLDAY PROJECT)"), "Tarzzan-allday-project");
        assert_eq!(artist_slug("J.Y. Park"), "Jy-park");
        assert_eq!(artist_slug("조우찬 (WooChan)"), "Woochan");
        assert_eq!(artist_slug("해원"), "");
    }

    #[test]
    fn instagram_handle_from_genius() {
        assert_eq!(instagram_handle("lyricist_danke").as_deref(), Some("lyricist_danke"));
        assert_eq!(instagram_handle(" @eden_yh ").as_deref(), Some("eden_yh"));
        assert_eq!(instagram_handle("https://www.instagram.com/hitmanb72/?hl=ko").as_deref(), Some("hitmanb72"));
        assert_eq!(instagram_handle("instagram.com/ryan.s.jhun").as_deref(), Some("ryan.s.jhun"));
        assert_eq!(instagram_handle(""), None);
        assert_eq!(instagram_handle("two words"), None);
        assert_eq!(instagram_handle("../embed"), None);
        assert_eq!(instagram_handle(".."), None);
    }

    #[test]
    fn role_labels() {
        assert_eq!(role_from_label("Composers"), Some("composer"));
        assert_eq!(role_from_label("Lyrics"), Some("lyricist"));
        assert_eq!(role_from_label("Mixing Engineer"), None);
    }

    #[test]
    #[ignore]
    fn live_song_artists_and_old_names() {
        let api = GeniusApi::new(&live_config()).unwrap();
        let id = find_song_id(&api, "NMIXX", "Love Me Like This").unwrap().expect("song");
        let artists = fetch_song_artists(&api, id).unwrap();
        let haewon = artists.iter().find(|a| a.id == 3046012).expect("HAEWON");
        println!("{} {:?}", id, haewon);
        assert!(fetch_alternate_names(&api, 3046012).unwrap().iter().any(|n| n == "Haewon (NMIXX)"));
        // 検索の上位に翻訳ページが並ぶ曲も見つかる
        assert!(find_song_id(&api, "CORTIS", "ACAI").unwrap().is_some());
    }

    #[test]
    #[ignore]
    fn live_fetch_attaches_ids() {
        let info = fetch_genius("NMIXX", "Love Me Like This", &live_config()).unwrap();
        println!("{} / {} album={:?} date={:?}", info.artist, info.track, info.album, info.date);
        for c in &info.credits {
            println!("{} {} {:?}", c.role, c.name, c.genius_id);
        }
        assert!(!info.credits.is_empty());
        assert!(info.credits.iter().all(|c| c.genius_id.is_some()));
    }
}

#[cfg(test)]
mod autoadd_tests {
    use super::*;

    #[test]
    fn candidates_strip_suffixes() {
        let c = genius_url_candidates("izna", "SIGN - Japanese Ver.");
        println!("izna/SIGN: {:?}", c);
        assert!(c.iter().any(|u| u.ends_with("izna-sign-lyrics")));

        let c = genius_url_candidates("LISA", "Rockstar (feat. Foo)");
        println!("LISA: {:?}", c);
        assert!(c.iter().any(|u| u.ends_with("lisa-rockstar-lyrics")));

        let c = genius_url_candidates("A & B", "Song");
        println!("A&B: {:?}", c);
        assert!(c.len() <= 3);
    }

    #[test]
    fn title_variants() {
        assert_eq!(title_rank("SIGN (Japanese Ver.)", "SIGN - Japanese Ver."), Some(0));
        assert_eq!(title_rank("Aerotherapy (풍선인간)", "풍선인간 (Aerotherapy)"), Some(0));
        assert_eq!(title_rank("Touch", "Touch (Y2K Unit)"), Some(1));
        assert_eq!(title_rank("Rockstar", "Rockstar (feat. Foo)"), Some(1));
        assert_eq!(title_rank("풍선인간 (Aerotherapy)", "Aerotherapy"), Some(2));
        assert_eq!(title_rank("Touch My Body", "Touch"), None);
    }

    fn hit(id: u64, url: &str, artist_names: &str, title: &str) -> Value {
        serde_json::json!({"id": id, "url": url, "artist_names": artist_names, "title": title})
    }

    #[test]
    fn pick_skips_translations_and_prefers_url_match() {
        let hits = vec![
            hit(1, "https://genius.com/Genius-romanizations-izna-sign-romanized-lyrics", "Genius Romanizations", "izna - SIGN (Romanized)"),
            hit(2, "https://genius.com/Izna-sign-lyrics", "izna (이즈나)", "SIGN"),
            hit(3, "https://genius.com/Izna-sign-japanese-ver-lyrics", "izna (이즈나)", "SIGN (Japanese Ver.)"),
        ];
        // 名前から組み立てた URL と一致するものが、検索順より優先される
        let picked = pick_song(&hits, "izna", "SIGN - Japanese Ver.").unwrap();
        assert_eq!(picked["id"], 3);
        let picked = pick_song(&hits, "izna", "SIGN").unwrap();
        assert_eq!(picked["id"], 2);
    }

    #[test]
    fn pick_by_title_requires_artist() {
        let hits = vec![
            hit(1, "https://genius.com/Other-touch-lyrics", "Other Artist", "Touch"),
            hit(2, "https://genius.com/Verivery-touch-my-body-lyrics", "VERIVERY (베리베리)", "Touch My Body"),
            hit(3, "https://genius.com/Verivery-touch-y2k-lyrics", "VERIVERY (베리베리)", "Touch"),
        ];
        let picked = pick_song(&hits, "VERIVERY", "Touch (Y2K Unit)").unwrap();
        assert_eq!(picked["id"], 3);
        assert!(pick_song(&hits, "NMIXX", "Touch").is_none());
    }

    #[test]
    fn translation_fallback() {
        let hits = vec![
            hit(1, "https://genius.com/Genius-romanizations-rescene-with-romanized-lyrics", "Genius Romanizations", "RESCENE - With (Romanized)"),
            hit(2, "https://genius.com/Genius-english-translations-rescene-with-english-translation-lyrics", "Genius English Translations", "RESCENE - With (English Translation)"),
            hit(3, "https://genius.com/Genius-english-translations-rescene-runaway-english-translation-lyrics", "Genius English Translations", "RESCENE - Runaway (English Translation)"),
            hit(4, "https://genius.com/Urban-rescue-without-you-lyrics", "Urban Rescue", "Without You"),
        ];
        // 本家が検索結果に無い
        assert!(pick_song(&hits, "RESCENE", "With").is_none());
        // 別の曲・別アーティストの翻訳は拾わない
        assert_eq!(translation_ids(&hits, "RESCENE", "With"), vec![1, 2]);
        assert!(translation_ids(&hits, "NMIXX", "With").is_empty());

        let song = serde_json::json!({
            "song_relationships": [
                {"relationship_type": "samples", "songs": []},
                {"relationship_type": "translation_of", "songs": [
                    {"id": 14496511, "url": "https://genius.com/Rescene-with-lyrics", "artist_names": "RESCENE (리센느)", "title": "With"}
                ]}
            ]
        });
        let originals = translation_originals(&song);
        let picked = pick_song(&originals, "RESCENE", "With").and_then(song_hit).unwrap();
        assert_eq!(picked.id, 14496511);
        assert_eq!(picked.url, "https://genius.com/Rescene-with-lyrics");
    }

    #[test]
    fn song_info_from_api() {
        let song = serde_json::json!({
            "title": "Love Me Like This",
            "primary_artist": {"id": 1, "name": "NMIXX"},
            "album": {"name": "expérgo"},
            "release_date_components": {"year": 2023, "month": 3, "day": 20},
            "writer_artists": [{"id": 10, "name": "Writer A"}, {"id": 11, "name": "Composer B"}],
            "producer_artists": [{"id": 12, "name": "Producer C"}],
            "custom_performances": [
                {"label": "Composers", "artists": [{"id": 11, "name": "Composer B"}]},
                {"label": "Lyricists", "artists": [{"id": 10, "name": "Writer A"}]},
                {"label": "Mixing Engineer", "artists": [{"id": 13, "name": "Engineer D"}]}
            ]
        });
        let info = song_info(&song).unwrap();
        assert_eq!(info.artist, "NMIXX");
        assert_eq!(info.track, "Love Me Like This");
        assert_eq!(info.album.as_deref(), Some("expérgo"));
        assert_eq!(info.date.as_deref(), Some("2023-03-20"));
        // 作曲があるので Writer は外れ、Lyricist → Composer の順
        let credits: Vec<(&str, &str, Option<u64>)> = info
            .credits
            .iter()
            .map(|c| (c.role.as_str(), c.name.as_str(), c.genius_id))
            .collect();
        assert_eq!(
            credits,
            vec![("lyricist", "Writer A", Some(10)), ("composer", "Composer B", Some(11))]
        );

        let artists = song_artists(&song);
        assert_eq!(artists.len(), 4);
        assert!(artists.iter().find(|a| a.id == 12).is_some_and(|a| !a.is_writer));
        assert!(artists.iter().find(|a| a.id == 13).is_some_and(|a| !a.is_writer));

        assert!(song_info(&serde_json::json!({"title": "X"})).is_err());
    }

    #[test]
    #[ignore]
    fn live_check() {
        let cfg = live_config();
        let cancel = AtomicBool::new(false);
        for (a, t) in [
            ("oftheblue", "풍선인간 (Aerotherapy)"),
            ("Hearts2Hearts", "Moonride"),
            ("ALL(H)OURS", "DANG DANG"),
            ("izna", "SIGN - Japanese Ver."),
            ("VERIVERY", "Touch (Y2K Unit)"),
            ("CHUNG HA", "México"),
            ("RESCENE", "With"),
        ] {
            let r = check_genius(a, t, &cfg, &cancel);
            match &r {
                GeniusCheck::Found { url, info, failed_url } => {
                    println!("OK   {} / {} -> {} (was: {:?}) date={:?}", a, t, url, failed_url, info.date);
                }
                GeniusCheck::NotFound { tried } => println!("MISS {} / {} tried={:?}", a, t, tried),
                GeniusCheck::NetworkError(e) => println!("NET  {} / {} {}", a, t, e),
            }
        }
    }
}

#[cfg(test)]
mod songbpm_spotify_tests {
    use super::*;

    #[test]
    fn track_id_from_url() {
        assert_eq!(
            spotify_track_id("https://open.spotify.com/track/0a4MMyCrzT0En247IhqZbD"),
            Some("0a4MMyCrzT0En247IhqZbD")
        );
        assert_eq!(
            spotify_track_id("https://open.spotify.com/track/0a4MMyCrzT0En247IhqZbD?si=abc"),
            Some("0a4MMyCrzT0En247IhqZbD")
        );
        assert_eq!(spotify_track_id("https://open.spotify.com/album/xyz"), None);
    }

    #[test]
    #[ignore]
    fn live_search_for_spotify() {
        for (a, t, url) in [
            ("NewJeans", "Hype Boy", "https://open.spotify.com/track/0a4MMyCrzT0En247IhqZbD"),
            ("KiiiKiii", "I DO ME", "https://open.spotify.com/track/4u1F4TxSFHWw8JnhXwMXsh"),
            ("NMIXX", "DASH", "https://open.spotify.com/track/1mXIJLlpAEG3Vab5b21QIM"),
        ] {
            let (found, exact) = search_songbpm_for_spotify(a, t, Some(url)).expect("search");
            println!(
                "{} / {} exact={} first={:?}",
                a,
                t,
                exact,
                found.first().map(|f| (&f.track_name, &f.bpm, &f.spotify_url))
            );
        }
    }
}
