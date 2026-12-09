//! TUI が持つ DB。読むのは手元の kpop.db（サーバーがあればその写し）から、
//! 書き込みはサーバーへ送ってから手元にも同じものを書く。
//!
//! 読み込みは Deref で Database のメソッドをそのまま使う。書き込みメソッドは同じ名前で
//! ここに置いてあり、`app.db.upsert_artist(..)` はこちらが呼ばれる。
//! TUI から DB に書くときは必ず Store を通すこと（&Database に渡して書くとサーバーに届かない）。

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Deref;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};

use super::client::describe;
use super::{Op, Remote};
use crate::db::Database;
use crate::models::{ArtistData, CreditData, TrackData, WriterData};

pub struct Store {
    db: Database,
    path: PathBuf,
    remote: Option<Remote>,
    /// サーバーに通った書き込みの回数。取り込み中の写しが、その間の書き込みより古くないかの判定に使う
    writes: Cell<u64>,
}

impl Deref for Store {
    type Target = Database;

    fn deref(&self) -> &Database {
        &self.db
    }
}

impl Store {
    /// path の kpop.db を開く。remote があれば、それがサーバーの写しになる
    pub fn open(path: &Path, remote: Option<Remote>) -> Result<Self> {
        Ok(Self {
            db: Database::open(path)?,
            path: path.to_path_buf(),
            remote,
            writes: Cell::new(0),
        })
    }

    pub fn remote(&self) -> Option<&Remote> {
        self.remote.as_ref()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn writes(&self) -> u64 {
        self.writes.get()
    }

    /// 取ってきた写し（kpop.db と同じディレクトリに置いたもの）で手元の kpop.db を置き換える
    pub fn replace_with(&mut self, snapshot: &Path) -> Result<()> {
        std::fs::rename(snapshot, &self.path)?;
        self.db = Database::open(&self.path)?;
        Ok(())
    }

    /// サーバーがあれば書き込みを送る。届かなかったら手元にも書かない
    fn send(&self, op: Op) -> Result<()> {
        let Some(remote) = &self.remote else {
            return Ok(());
        };
        remote
            .send_op(&op)
            .map_err(|e| anyhow!("server: {}", describe(&e)))?;
        self.writes.set(self.writes.get() + 1);
        Ok(())
    }

    pub fn insert_song(&self, song: &CreditData) -> Result<i64> {
        self.send(Op::InsertSong { song: song.clone() })?;
        self.db.insert_song(song)
    }

    pub fn delete_credits_by_artist_track(&self, artist: &str, track: &str) -> Result<Vec<CreditData>> {
        self.send(Op::DeleteCreditsByArtistTrack { artist: artist.into(), track: track.into() })?;
        self.db.delete_credits_by_artist_track(artist, track)
    }

    pub fn update_album_by_artist_track(&self, artist: &str, track: &str, album: Option<&str>) -> Result<()> {
        self.send(Op::UpdateAlbumByArtistTrack {
            artist: artist.into(),
            track: track.into(),
            album: album.map(str::to_string),
        })?;
        self.db.update_album_by_artist_track(artist, track, album)
    }

    pub fn insert_credits_batch(&self, songs: &[CreditData]) -> Result<usize> {
        if !songs.is_empty() {
            self.send(Op::InsertCreditsBatch { songs: songs.to_vec() })?;
        }
        self.db.insert_credits_batch(songs)
    }

    pub fn update_writer_count(&self, name: &str) -> Result<()> {
        self.send(Op::UpdateWriterCount { name: name.into() })?;
        self.db.update_writer_count(name)
    }

    pub fn upsert_song_add(&self, data: &TrackData) -> Result<()> {
        self.send(Op::UpsertSongAdd { data: data.clone() })?;
        self.db.upsert_song_add(data)
    }

    pub fn toggle_aoty(&self, artist: &str, track: &str) -> Result<bool> {
        self.send(Op::ToggleAoty { artist: artist.into(), track: track.into() })?;
        self.db.toggle_aoty(artist, track)
    }

    pub fn toggle_soty(&self, artist: &str, track: &str) -> Result<bool> {
        self.send(Op::ToggleSoty { artist: artist.into(), track: track.into() })?;
        self.db.toggle_soty(artist, track)
    }

    pub fn upsert_artist(&self, data: &ArtistData) -> Result<()> {
        self.send(Op::UpsertArtist { data: data.clone() })?;
        self.db.upsert_artist(data)
    }

    pub fn delete_artist(&self, artist: &str) -> Result<()> {
        self.send(Op::DeleteArtist { artist: artist.into() })?;
        self.db.delete_artist(artist)
    }

    pub fn update_artists_order(&self, artists: &[ArtistData]) -> Result<()> {
        self.send(Op::UpdateArtistsOrder { artists: artists.to_vec() })?;
        self.db.update_artists_order(artists)
    }

    pub fn upsert_writer(&self, data: &WriterData) -> Result<()> {
        self.send(Op::UpsertWriter { data: data.clone() })?;
        self.db.upsert_writer(data)
    }

    pub fn toggle_writer_aka(&self, name_a: &str, name_b: &str) -> Result<bool> {
        self.send(Op::ToggleWriterAka { name_a: name_a.into(), name_b: name_b.into() })?;
        self.db.toggle_writer_aka(name_a, name_b)
    }

    pub fn dismiss_aka_pair(&self, name_a: &str, name_b: &str) -> Result<()> {
        self.send(Op::DismissAkaPair { name_a: name_a.into(), name_b: name_b.into() })?;
        self.db.dismiss_aka_pair(name_a, name_b)
    }

    pub fn set_writer_genius_ids(&self, pairs: &[(String, u64)]) -> Result<()> {
        self.send(Op::SetWriterGeniusIds { pairs: pairs.to_vec() })?;
        self.db.set_writer_genius_ids(pairs)
    }

    pub fn sync_aka_for_genius_ids(
        &self,
        ids: &[u64],
        current_names: &HashMap<u64, String>,
    ) -> Result<Vec<(String, String)>> {
        self.send(Op::SyncAkaForGeniusIds {
            ids: ids.to_vec(),
            current_names: current_names.iter().map(|(id, name)| (*id, name.clone())).collect(),
        })?;
        self.db.sync_aka_for_genius_ids(ids, current_names)
    }
}
