//! ブラウザ版のクレジット欄に貼った文章（Melon のアルバム紹介など）を読み取る。
//!
//! 書式は事務所ごとにばらばらなので、行の頭にある見出しで Role を決める:
//!
//! ```text
//! Korean Lyrics by 서지음
//! Composed by Nick Hahn, Sophia Brenan
//! Composition : Monro, Ylva Dimberg
//! Instrumental and Programming: 250
//! 작사 : 서지음 / 작곡 : 라이언전
//! 작사 황현(MonoTree)
//! ```
//!
//! 見出しの分からない行（Producer, Mixed by, 曲紹介の文など）は読み取らない。
//! 読み取った名前は、DB にある名前（Genius 式の "Seo Ji Eum (서지음)" など）の候補と一緒に返し、
//! どれに当てるかはブラウザで選ぶ。

use std::sync::OnceLock;

use regex::Regex;

/// 見出し（小文字・空白1つ）→ Role。Role は ranking::ROLES と同じ
const LABELS: &[(&str, &str)] = &[
    ("lyrics", "lyricist"),
    ("lyric", "lyricist"),
    ("lyricist", "lyricist"),
    ("lyricists", "lyricist"),
    ("korean lyrics", "lyricist"),
    ("korean lyric", "lyricist"),
    ("english lyrics", "lyricist"),
    ("japanese lyrics", "lyricist"),
    ("chinese lyrics", "lyricist"),
    ("rap making", "lyricist"),
    ("rap lyrics", "lyricist"),
    ("words", "lyricist"),
    ("작사", "lyricist"),
    ("가사", "lyricist"),
    ("랩 메이킹", "lyricist"),
    ("랩메이킹", "lyricist"),
    ("composition", "composer"),
    ("composed", "composer"),
    ("composer", "composer"),
    ("composers", "composer"),
    ("music", "composer"),
    ("작곡", "composer"),
    ("arrangement", "arranger"),
    ("arranged", "arranger"),
    ("arranger", "arranger"),
    ("arrangers", "arranger"),
    ("instrumental and programming", "arranger"),
    ("instrumental & programming", "arranger"),
    ("편곡", "arranger"),
    ("written", "writer"),
    ("writer", "writer"),
    ("writers", "writer"),
    ("songwriter", "writer"),
    ("songwriters", "writer"),
    ("songwriting", "writer"),
    ("words and music", "writer"),
    ("words & music", "writer"),
];

/// 貼った文章の1行
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedLine {
    pub text: String,
    /// 読み取った (Role, 名前)。空なら読み取らなかった行
    pub credits: Vec<(&'static str, String)>,
}

/// 貼った文章を1行ずつ読み取る（空行は飛ばす）
pub fn parse(text: &str) -> Vec<ParsedLine> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| ParsedLine { text: line.to_string(), credits: parse_line(line) })
        .collect()
}

/// 読み取った (Role, 名前) を全部（同じ組は1つにまとめる）
pub fn credits(lines: &[ParsedLine]) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    for c in lines.iter().flat_map(|l| &l.credits) {
        if !out.contains(c) {
            out.push(c.clone());
        }
    }
    out
}

/// 1行。"작사 : A / 작곡 : B" のように1行に見出しが2つ以上あれば、それぞれ読む
fn parse_line(line: &str) -> Vec<(&'static str, String)> {
    static SEGMENT_SEP: OnceLock<Regex> = OnceLock::new();
    let sep = SEGMENT_SEP.get_or_init(|| Regex::new(r"\s+/\s+|\s*\|\s*").unwrap());
    let segments: Vec<&str> = sep.split(line).collect();
    if segments.len() > 1 {
        let parsed: Vec<Vec<(&'static str, String)>> = segments.iter().map(|s| parse_segment(s)).collect();
        if parsed.iter().filter(|p| !p.is_empty()).count() >= 2 {
            return parsed.into_iter().flatten().collect();
        }
    }
    parse_segment(line)
}

/// 「見出し by / : 名前, 名前」か「작사 名前」
fn parse_segment(segment: &str) -> Vec<(&'static str, String)> {
    static WITH_SEP: OnceLock<Regex> = OnceLock::new();
    static KOREAN: OnceLock<Regex> = OnceLock::new();
    let with_sep = WITH_SEP.get_or_init(|| {
        Regex::new(r"(?i)^[-–—•·*\s]*(?P<label>[^:：]+?)\s*(?:\bby\b\s*[:：]?|[:：])\s*(?P<names>\S.*)$").unwrap()
    });
    // 韓国語の見出しは区切り無しでも書かれる（"작사 서지음"）
    let korean = KOREAN.get_or_init(|| {
        Regex::new(r"^[-–—•·*\s]*(?P<label>(?:작사|작곡|편곡|가사|랩\s?메이킹)(?:\s*[/·,&]\s*(?:작사|작곡|편곡))*)\s+(?P<names>\S.*)$")
            .unwrap()
    });

    let caps = [with_sep, korean].into_iter().find_map(|re| {
        let caps = re.captures(segment)?;
        let roles = label_roles(&caps["label"])?;
        Some((roles, caps["names"].to_string()))
    });
    let Some((roles, names)) = caps else {
        return Vec::new();
    };
    let names = split_names(&names);
    roles
        .iter()
        .flat_map(|role| names.iter().map(move |name| (*role, name.clone())))
        .collect()
}

/// 見出しの Role。"Lyrics & Composition" や "작사/작곡" のように並べたものは全部（どれか分からなければ None）
fn label_roles(label: &str) -> Option<Vec<&'static str>> {
    let normalize = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let lookup = |s: &str| LABELS.iter().find(|(l, _)| *l == normalize(s)).map(|(_, role)| *role);

    if let Some(role) = lookup(label) {
        return Some(vec![role]);
    }
    static LABEL_SEP: OnceLock<Regex> = OnceLock::new();
    let sep = LABEL_SEP.get_or_init(|| Regex::new(r"(?i)\s*[/·,&]\s*|\s+and\s+").unwrap());
    let mut roles = Vec::new();
    for part in sep.split(label) {
        let role = lookup(part)?;
        if !roles.contains(&role) {
            roles.push(role);
        }
    }
    (roles.len() > 1).then_some(roles)
}

/// "A, B，C、D / E" を名前ごとに分ける。"황현(MonoTree)" は DB の書き方に合わせて "황현 (MonoTree)" にする
fn split_names(names: &str) -> Vec<String> {
    static NAME_SEP: OnceLock<Regex> = OnceLock::new();
    static PAREN: OnceLock<Regex> = OnceLock::new();
    let sep = NAME_SEP.get_or_init(|| Regex::new(r"\s*[,，、]\s*|\s+/\s+").unwrap());
    let paren = PAREN.get_or_init(|| Regex::new(r"(\S)\(").unwrap());
    let mut out: Vec<String> = Vec::new();
    for name in sep.split(names) {
        let name = paren.replace_all(name.trim(), "$1 (").into_owned();
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

// ========== 既存の名前に当てる ==========

/// DB にある名前の候補
#[derive(Debug, Clone, PartialEq)]
pub struct NameMatch {
    pub name: String,
    /// その名前で関わった曲の数
    pub songs: i64,
}

/// 候補の数の上限
const MAX_CANDIDATES: usize = 8;

/// 貼った名前に当たりそうな DB の名前（当たりの強い順、同じなら曲の多い順）。
/// known は Database::credit_name_counts（名前, 曲数）。
///
/// - 同じ名前（大文字小文字・空白の違いは無視）
/// - 括弧の外どうしが同じ（"Gigi" と "Gigi (KOR)"）か、DB の名前の括弧の中と同じ（"서지음" と "Seo Ji Eum (서지음)"）
/// - 貼った名前の括弧の中が DB の名前の括弧の外と同じ（"라이언전 (Ryan Jhun)" と "Ryan Jhun"）
/// - 括弧の外の単語が2つ以上、頭から同じ（Genius が短くした "Audun Agnar" と "Audun Agnar Guldbrandsen"）
pub fn candidates(written: &str, known: &[(String, i64)]) -> Vec<NameMatch> {
    let (base, parens) = split_paren(written);
    let whole = key(written);
    let base = key(&base);
    if base.is_empty() {
        return Vec::new();
    }
    let parens: Vec<String> = parens.iter().map(|p| key(p)).collect();
    let words = words(written);

    let mut scored: Vec<(u8, &str, i64)> = known
        .iter()
        .filter_map(|(name, songs)| {
            let (n_base, n_parens) = split_paren(name);
            let n_base = key(&n_base);
            let score = if key(name) == whole {
                3
            } else if n_base == base || n_parens.iter().any(|p| key(p) == base) {
                2
            } else if parens.contains(&n_base) || same_leading_words(&words, &self::words(name)) {
                1
            } else {
                return None;
            };
            Some((score, name.as_str(), *songs))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.2.cmp(&a.2)).then(a.1.cmp(b.1)));
    scored
        .into_iter()
        .take(MAX_CANDIDATES)
        .map(|(_, name, songs)| NameMatch { name: name.to_string(), songs })
        .collect()
}

/// 括弧の外の単語（小文字）
fn words(name: &str) -> Vec<String> {
    split_paren(name).0.split_whitespace().map(str::to_lowercase).collect()
}

/// 短いほうの単語が2つ以上あり、長いほうの頭と同じ
fn same_leading_words(a: &[String], b: &[String]) -> bool {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    short.len() >= 2 && long.starts_with(short)
}

/// 比べるための形（空白を除いて小文字）。覚えた当て先（credit_name_map）のキーにも使う
pub fn key(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect()
}

/// "200 (eback) (이백)" → ("200", ["eback", "이백"])
fn split_paren(name: &str) -> (String, Vec<String>) {
    static PARENS: OnceLock<Regex> = OnceLock::new();
    let re = PARENS.get_or_init(|| Regex::new(r"\(([^()]*)\)").unwrap());
    let base = name.split('(').next().unwrap_or("").trim().to_string();
    let parens = re
        .captures_iter(name)
        .map(|c| c[1].trim().to_string())
        .filter(|p| !p.is_empty())
        .collect();
    (base, parens)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Vec<(&'static str, String)> {
        credits(&parse(text))
    }

    fn pairs(list: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
        list.iter().map(|(r, n)| (*r, n.to_string())).collect()
    }

    #[test]
    fn reads_by_style() {
        // IVE 1st Album のトラックリスト（Melon）
        let text = "02. I AM *\n\
                    Korean Lyrics by 김이나\n\
                    Composed by 라이언전, Kristin Marie Skolem, Audun Agnar Guldbrandsen\n\
                    Arranged by 라이언전, Audun Agnar Guldbrandsen\n\
                    \n\
                    내가 가는 길에 확신을 가지라는 주체적인 삶의 태도를 노래한 곡으로";
        assert_eq!(
            read(text),
            pairs(&[
                ("lyricist", "김이나"),
                ("composer", "라이언전"),
                ("composer", "Kristin Marie Skolem"),
                ("composer", "Audun Agnar Guldbrandsen"),
                ("arranger", "라이언전"),
                ("arranger", "Audun Agnar Guldbrandsen"),
            ])
        );
        let lines = parse(text);
        assert!(lines[0].credits.is_empty(), "曲名の行は読まない");
        assert!(lines[4].credits.is_empty(), "曲紹介の文は読まない");
    }

    #[test]
    fn reads_colon_style_and_skips_unknown_labels() {
        // NewJeans（ADOR）の書き方
        let text = "Producer MIN HEE JIN\n\
                    Co-producer Keyon Kim\n\
                    Composition : Monro, Ylva Dimberg, J.I.D\n\
                    Lyrics: Gigi, Duckbay (Cosmos Studios Stockholm), DANIELLE\n\
                    Instrumental & Programming : Monro, Josh Cumbee\n\
                    Mixed by Someone";
        assert_eq!(
            read(text),
            pairs(&[
                ("composer", "Monro"),
                ("composer", "Ylva Dimberg"),
                ("composer", "J.I.D"),
                ("lyricist", "Gigi"),
                ("lyricist", "Duckbay (Cosmos Studios Stockholm)"),
                ("lyricist", "DANIELLE"),
                ("arranger", "Monro"),
                ("arranger", "Josh Cumbee"),
            ])
        );
    }

    #[test]
    fn reads_korean_labels_and_several_labels_on_one_line() {
        assert_eq!(
            read("작사 : 서지음 / 작곡 : 라이언전, Sophie Rose\n작사 황현(MonoTree)\n랩 메이킹 : 가을, 레이"),
            pairs(&[
                ("lyricist", "서지음"),
                ("composer", "라이언전"),
                ("composer", "Sophie Rose"),
                ("lyricist", "황현 (MonoTree)"),
                ("lyricist", "가을"),
                ("lyricist", "레이"),
            ])
        );
    }

    #[test]
    fn combined_labels_give_every_role() {
        assert_eq!(
            read("작사/작곡: KENZIE\nLyrics & Composition by Ryan"),
            pairs(&[
                ("lyricist", "KENZIE"),
                ("composer", "KENZIE"),
                ("lyricist", "Ryan"),
                ("composer", "Ryan"),
            ])
        );
        assert_eq!(read("Words & Music by A, B"), pairs(&[("writer", "A"), ("writer", "B")]));
    }

    #[test]
    fn music_needs_by_or_colon() {
        // "Music Video ..." を作曲と読まない
        assert!(read("Music Video Director: Rigend Film").is_empty());
        assert_eq!(read("Music by 250"), pairs(&[("composer", "250")]));
    }

    #[test]
    fn names_keep_slashes_inside_affiliations() {
        assert_eq!(
            read("Lyrics: jellybean (153/Joombas) / danke (lalala studio)"),
            pairs(&[("lyricist", "jellybean (153/Joombas)"), ("lyricist", "danke (lalala studio)")])
        );
    }

    fn known() -> Vec<(String, i64)> {
        [
            ("Seo Ji Eum (서지음)", 40),
            ("서지음 (Seo Ji Eum)", 3),
            ("Gigi (KOR)", 12),
            ("Gigi", 1),
            ("250 (이오공)", 9),
            ("Ryan S. Jhun", 30),
            ("13 (KOR)", 2),
            ("Duckbay", 2),
            ("Audun Agnar", 2),
            ("Ryan Tedder", 5),
        ]
        .iter()
        .map(|(n, s)| (n.to_string(), *s))
        .collect()
    }

    fn names(written: &str) -> Vec<String> {
        candidates(written, &known()).into_iter().map(|m| m.name).collect()
    }

    #[test]
    fn matches_hangul_in_parens_and_base_names() {
        // 括弧の外で当たっても中で当たっても同じ強さ。曲の多い（よく使っている）書き方を先に
        assert_eq!(names("서지음"), vec!["Seo Ji Eum (서지음)", "서지음 (Seo Ji Eum)"]);
        assert_eq!(names("250"), vec!["250 (이오공)"]);
        assert_eq!(names("Duckbay (Cosmos Studios Stockholm)"), vec!["Duckbay"]);
        assert!(names("Nobody").is_empty());
    }

    #[test]
    fn exact_name_comes_first_then_more_songs() {
        assert_eq!(names("gigi"), vec!["Gigi", "Gigi (KOR)"]);
        assert_eq!(names("GIGI (kor)"), vec!["Gigi (KOR)", "Gigi"]);
    }

    #[test]
    fn written_parens_match_db_base() {
        assert_eq!(names("라이언전 (Ryan S. Jhun)"), vec!["Ryan S. Jhun"]);
        // 括弧の中どうし（"(KOR)"）では当てない
        assert!(names("Somebody (KOR)").is_empty());
    }

    #[test]
    fn leading_words_match_shortened_names() {
        assert_eq!(names("Audun Agnar Guldbrandsen"), vec!["Audun Agnar"]);
        // 1語だけ同じでは当てない（"Ryan" で "Ryan S. Jhun" や "Ryan Tedder" を出さない）
        assert!(names("Ryan").is_empty());
        assert!(names("Ryan Jhun").is_empty());
    }
}
