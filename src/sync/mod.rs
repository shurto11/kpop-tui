//! サーバー（dynabook の kpop-web）に置いた DB と TUI のやりとり。
//!
//! - サーバーの kpop.db / plays.db が正。TUI は両方の写しを手元に持ち、読むのは写しから
//! - TUI の書き込みは、まずサーバーへ送り（Op）、通ったら写しにも同じ書き込みをする
//! - kpop.db は変更の通し番号（sync_rev）が変わっていたら丸ごと取り直す（gzip で 1MB 未満）
//! - plays.db は追記だけなので、手元の最後の rowid より後の行だけを取る
//!
//! サーバーに届かない間は写しを読むだけになり、書き込みはエラーになる。

mod client;
mod store;

pub use client::{describe, pull, PlaysPull, PullRequest, Pulled, Remote};
pub use store::Store;

use std::collections::HashMap;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::models::{ArtistData, CreditData, TrackData, WriterData};
use crate::plays::PlayRow;

/// 書き込み（Op）を送る
pub const PATH_OP: &str = "/api/sync/op";
/// 今の通し番号など（State）
pub const PATH_STATE: &str = "/api/sync/state";
/// kpop.db の写し。通し番号はヘッダー REV_HEADER
pub const PATH_SNAPSHOT: &str = "/api/sync/snapshot";
/// 再生ログの差分（PlaysPage）。?after=<rowid>&limit=<件数>
pub const PATH_PLAYS: &str = "/api/sync/plays";
/// 写しの通し番号を入れるヘッダー
pub const REV_HEADER: &str = "x-kpop-rev";

/// サーバーの今の状態
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct State {
    /// kpop.db の通し番号
    pub rev: i64,
    /// play_log の最後の rowid
    pub plays_max_rowid: i64,
    /// サーバーでの ListenBrainz の同期が失敗していれば、その内容
    pub listenbrainz_error: Option<String>,
}

/// 再生ログの差分
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaysPage {
    /// rowid が after 以下の行の件数。TUI の写しの件数と違えば、写しが食い違っている
    pub upto_count: i64,
    pub rows: Vec<PlayRow>,
}

/// Op を受け付けたあとの通し番号
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpResponse {
    pub rev: i64,
}

/// TUI からの書き込み。Database の書き込みメソッド1つに1つ対応する
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    InsertSong { song: CreditData },
    DeleteCreditsByArtistTrack { artist: String, track: String },
    UpdateAlbumByArtistTrack { artist: String, track: String, album: Option<String> },
    InsertCreditsBatch { songs: Vec<CreditData> },
    UpdateWriterCount { name: String },
    UpsertSongAdd { data: TrackData },
    ToggleAoty { artist: String, track: String },
    ToggleSoty { artist: String, track: String },
    UpsertArtist { data: ArtistData },
    DeleteArtist { artist: String },
    UpdateArtistsOrder { artists: Vec<ArtistData> },
    UpsertWriter { data: WriterData },
    ToggleWriterAka { name_a: String, name_b: String },
    DismissAkaPair { name_a: String, name_b: String },
    SetWriterGeniusIds { pairs: Vec<(String, u64)> },
    /// current_names は (ID, 名前) の組。tag 付きの enum では u64 をキーにした map を読めないため
    SyncAkaForGeniusIds { ids: Vec<u64>, current_names: Vec<(u64, String)> },
}

impl Op {
    /// サーバー側で DB に書き込む（戻り値は TUI 側で写しに書いたときのものを使うので捨てる）
    pub fn apply(&self, db: &Database) -> Result<()> {
        match self {
            Op::InsertSong { song } => db.insert_song(song).map(drop),
            Op::DeleteCreditsByArtistTrack { artist, track } => {
                db.delete_credits_by_artist_track(artist, track).map(drop)
            }
            Op::UpdateAlbumByArtistTrack { artist, track, album } => {
                db.update_album_by_artist_track(artist, track, album.as_deref())
            }
            Op::InsertCreditsBatch { songs } => db.insert_credits_batch(songs).map(drop),
            Op::UpdateWriterCount { name } => db.update_writer_count(name),
            Op::UpsertSongAdd { data } => db.upsert_song_add(data),
            Op::ToggleAoty { artist, track } => db.toggle_aoty(artist, track).map(drop),
            Op::ToggleSoty { artist, track } => db.toggle_soty(artist, track).map(drop),
            Op::UpsertArtist { data } => db.upsert_artist(data),
            Op::DeleteArtist { artist } => db.delete_artist(artist),
            Op::UpdateArtistsOrder { artists } => db.update_artists_order(artists),
            Op::UpsertWriter { data } => db.upsert_writer(data),
            Op::ToggleWriterAka { name_a, name_b } => db.toggle_writer_aka(name_a, name_b).map(drop),
            Op::DismissAkaPair { name_a, name_b } => db.dismiss_aka_pair(name_a, name_b),
            Op::SetWriterGeniusIds { pairs } => db.set_writer_genius_ids(pairs),
            Op::SyncAkaForGeniusIds { ids, current_names } => {
                let current_names: HashMap<u64, String> = current_names.iter().cloned().collect();
                db.sync_aka_for_genius_ids(ids, &current_names).map(drop)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn op_round_trips_through_json() {
        let ops = vec![
            Op::ToggleAoty { artist: "IVE".into(), track: "LOVE DIVE".into() },
            Op::UpdateAlbumByArtistTrack { artist: "a".into(), track: "t".into(), album: None },
            Op::SetWriterGeniusIds { pairs: vec![("Ryan S. Jhun".into(), 42)] },
            Op::SyncAkaForGeniusIds {
                ids: vec![42],
                current_names: vec![(42, "Ryan S. Jhun".to_string())],
            },
        ];
        for op in ops {
            // 送るときと同じく文字列を通す（HashMap<u64, _> のキーは文字列になる）
            let json = serde_json::to_string(&op).unwrap();
            let back: Op = serde_json::from_str(&json).unwrap();
            assert_eq!(serde_json::to_string(&back).unwrap(), json);
        }
    }
}
