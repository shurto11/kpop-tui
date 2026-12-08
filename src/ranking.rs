//! Ranking > Writer: 作家を、関わった曲数か、その曲の再生回数の合計で並べる。
//! WriterSearch の Statistics の plays 行の順位もここで数える。

use std::collections::{HashMap, HashSet};

use crate::plays::TrackKey;

/// Role の絞り込みの候補（credit_data の role）
pub const ROLES: [&str; 4] = ["lyricist", "composer", "arranger", "writer"];

/// 作家が1つの Role で関わった曲1つ（Database::get_writer_credits）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriterCredit {
    /// WriterAka の primary name
    pub writer: String,
    pub role: String,
    pub artist: String,
    pub track: String,
}

/// 何で並べるか
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RankBy {
    /// 関わった曲数
    Songs,
    /// 関わった曲の再生回数の合計
    Plays,
}

impl RankBy {
    pub fn toggled(self) -> Self {
        match self {
            RankBy::Songs => RankBy::Plays,
            RankBy::Plays => RankBy::Songs,
        }
    }
}

/// 1人の作家の曲数と再生回数
#[derive(Debug, Clone, PartialEq)]
pub struct WriterRank {
    /// WriterAka の primary name
    pub name: String,
    /// 関わった曲数
    pub songs: usize,
    /// 曲数の順位（同数は同順位）。WriterSearch の Statistics の順位と同じ
    pub songs_rank: usize,
    /// 関わった曲の再生回数の合計
    pub plays: i64,
    /// 再生回数の順位（同数は同順位）
    pub plays_rank: usize,
    /// いちばん再生した曲とその回数。1回も再生していなければ None
    pub top: Option<(TrackKey, i64)>,
}

/// 作家を by の多い順に並べる（同数なら、もう一方の多い順、名前順）。
/// role が Some ならその Role で関わった曲だけを数え、その Role の曲が無い作家は入れない。
/// counts は PlayDb::play_counts
pub fn rank_writers(
    credits: &[WriterCredit],
    counts: &HashMap<TrackKey, i64>,
    role: Option<&str>,
    by: RankBy,
) -> Vec<WriterRank> {
    // Role 違いで同じ曲が何行もあるので、作家ごとに曲でまとめる
    let mut by_writer: HashMap<&str, HashSet<(&str, &str)>> = HashMap::new();
    for c in credits.iter().filter(|c| role.is_none_or(|r| c.role == r)) {
        by_writer.entry(&c.writer).or_default().insert((&c.artist, &c.track));
    }

    let mut writers: Vec<WriterRank> = by_writer
        .into_iter()
        .map(|(name, tracks)| {
            let mut tracks: Vec<(TrackKey, i64)> = tracks
                .into_iter()
                .map(|(artist, track)| {
                    let key = (artist.to_string(), track.to_string());
                    let n = counts.get(&key).copied().unwrap_or(0);
                    (key, n)
                })
                .collect();
            tracks.sort_by(|(ka, a), (kb, b)| b.cmp(a).then_with(|| ka.cmp(kb)));
            WriterRank {
                name: name.to_string(),
                songs: tracks.len(),
                songs_rank: 0,
                plays: tracks.iter().map(|(_, n)| n).sum(),
                plays_rank: 0,
                top: tracks.into_iter().next().filter(|(_, n)| *n > 0),
            }
        })
        .collect();

    let songs_ranks = ranks_desc(&writers.iter().map(|w| w.songs as i64).collect::<Vec<_>>());
    let plays_ranks = ranks_desc(&writers.iter().map(|w| w.plays).collect::<Vec<_>>());
    for (w, (s, p)) in writers.iter_mut().zip(songs_ranks.into_iter().zip(plays_ranks)) {
        w.songs_rank = s;
        w.plays_rank = p;
    }

    writers.sort_by(|a, b| {
        let (primary, secondary) = match by {
            RankBy::Songs => ((a.songs as i64, b.songs as i64), (a.plays, b.plays)),
            RankBy::Plays => ((a.plays, b.plays), (a.songs as i64, b.songs as i64)),
        };
        primary
            .1
            .cmp(&primary.0)
            .then_with(|| secondary.1.cmp(&secondary.0))
            .then_with(|| a.name.cmp(&b.name))
    });
    writers
}

/// 値の大きい順の順位。同じ値は同じ順位（1, 2, 2, 4）。Database::get_writer_ranks と同じ数え方
fn ranks_desc(values: &[i64]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by(|&a, &b| values[b].cmp(&values[a]));
    let mut ranks = vec![0; values.len()];
    for (pos, &i) in order.iter().enumerate() {
        ranks[i] = match pos.checked_sub(1).map(|p| order[p]) {
            Some(prev) if values[prev] == values[i] => ranks[prev],
            _ => pos + 1,
        };
    }
    ranks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn credit(writer: &str, role: &str, artist: &str, track: &str) -> WriterCredit {
        WriterCredit {
            writer: writer.into(),
            role: role.into(),
            artist: artist.into(),
            track: track.into(),
        }
    }

    fn key(artist: &str, track: &str) -> TrackKey {
        (artist.into(), track.into())
    }

    fn summary(ranked: &[WriterRank]) -> Vec<(&str, usize, usize, i64, usize)> {
        ranked
            .iter()
            .map(|w| (w.name.as_str(), w.songs, w.songs_rank, w.plays, w.plays_rank))
            .collect()
    }

    fn sample() -> (Vec<WriterCredit>, HashMap<TrackKey, i64>) {
        let credits = vec![
            // A は同じ曲に2つの Role で入っている。曲数・再生回数は1曲分
            credit("A", "lyricist", "x", "1"),
            credit("A", "composer", "x", "1"),
            credit("A", "composer", "x", "2"),
            credit("B", "lyricist", "x", "1"),
            credit("C", "composer", "y", "3"),
            credit("C", "composer", "y", "4"),
            credit("C", "arranger", "y", "5"),
            credit("D", "writer", "y", "6"),
        ];
        let counts = HashMap::from([(key("x", "1"), 10), (key("x", "2"), 5), (key("y", "3"), 15)]);
        (credits, counts)
    }

    #[test]
    fn ranks_by_plays_with_ties_sharing_a_rank() {
        let (credits, counts) = sample();
        let ranked = rank_writers(&credits, &counts, None, RankBy::Plays);
        assert_eq!(
            summary(&ranked),
            vec![
                // 同じ15回なら曲数の多い C が先。順位は同じ
                ("C", 3, 1, 15, 1),
                ("A", 2, 2, 15, 1),
                ("B", 1, 3, 10, 3),
                ("D", 1, 3, 0, 4),
            ]
        );
    }

    #[test]
    fn ranks_by_songs_breaking_ties_by_plays() {
        let (credits, counts) = sample();
        let ranked = rank_writers(&credits, &counts, None, RankBy::Songs);
        let names: Vec<&str> = ranked.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, vec!["C", "A", "B", "D"]);
    }

    #[test]
    fn role_filter_counts_only_that_role() {
        let (credits, counts) = sample();
        let ranked = rank_writers(&credits, &counts, Some("composer"), RankBy::Plays);
        assert_eq!(summary(&ranked), vec![("A", 2, 1, 15, 1), ("C", 2, 1, 15, 1)]);
    }

    #[test]
    fn top_is_most_played_track_or_none() {
        let (credits, counts) = sample();
        let ranked = rank_writers(&credits, &counts, None, RankBy::Plays);
        assert_eq!(ranked[0].top, Some((key("y", "3"), 15)));
        assert_eq!(ranked[3].top, None);
    }
}
