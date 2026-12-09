//! サーバーとの通信（TUI 側、blocking）

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use reqwest::blocking::{Client, RequestBuilder, Response};

use super::{Op, OpResponse, PlaysPage, State, PATH_OP, PATH_PLAYS, PATH_SNAPSHOT, PATH_STATE, REV_HEADER};
use crate::plays::PlayRow;

/// 再生ログを1回に取る件数（初回は全件の約7万行を数回に分けて取る）
const PLAYS_PAGE: usize = 20_000;

/// サーバー（kpop-web）
#[derive(Clone)]
pub struct Remote {
    base: String,
    token: String,
    http: Client,
}

impl Remote {
    pub fn new(url: &str, token: &str) -> Result<Self> {
        Ok(Self {
            base: url.trim_end_matches('/').to_string(),
            token: token.to_string(),
            http: Client::builder()
                // 届かないときに書き込みで長く待たせない
                .connect_timeout(Duration::from_secs(3))
                .timeout(Duration::from_secs(60))
                .user_agent("kpop-tui")
                .build()?,
        })
    }

    pub fn url(&self) -> &str {
        &self.base
    }

    fn get(&self, path: &str) -> RequestBuilder {
        self.http.get(format!("{}{}", self.base, path)).bearer_auth(&self.token)
    }

    /// 書き込みを送る。サーバーが受け付けたら Ok
    pub fn send_op(&self, op: &Op) -> Result<OpResponse> {
        let res = self
            .http
            .post(format!("{}{}", self.base, PATH_OP))
            .bearer_auth(&self.token)
            .timeout(Duration::from_secs(20))
            .json(op)
            .send()?;
        Ok(check(res)?.json()?)
    }

    pub fn state(&self) -> Result<State> {
        Ok(check(self.get(PATH_STATE).send()?)?.json()?)
    }

    /// kpop.db の写しを dest に書く。戻り値はその通し番号
    pub fn snapshot(&self, dest: &Path) -> Result<i64> {
        let mut res = check(self.get(PATH_SNAPSHOT).send()?)?;
        let rev = res
            .headers()
            .get(REV_HEADER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok())
            .context("Snapshot came without its rev")?;
        let mut file = std::fs::File::create(dest)?;
        res.copy_to(&mut file)?;
        Ok(rev)
    }

    /// rowid が after より後の再生を limit 件まで
    pub fn plays(&self, after: i64, limit: usize) -> Result<PlaysPage> {
        let res = self
            .get(PATH_PLAYS)
            .query(&[("after", after.to_string()), ("limit", limit.to_string())])
            .send()?;
        Ok(check(res)?.json()?)
    }
}

/// 2xx 以外ならエラーにする。サーバーは {"error": "..."} を返す
fn check(res: Response) -> Result<Response> {
    let status = res.status();
    if status.is_success() {
        return Ok(res);
    }
    let body = res.text().unwrap_or_default();
    let msg = serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_string))
        .unwrap_or(body);
    bail!("{} {}", status, msg.trim())
}

/// 画面に出す短い説明。届かない・時間切れは URL 入りの長い文にしない
pub fn describe(e: &anyhow::Error) -> String {
    match e.downcast_ref::<reqwest::Error>() {
        Some(re) if re.is_connect() => "unreachable".to_string(),
        Some(re) if re.is_timeout() => "timed out".to_string(),
        Some(re) => {
            let s = re.to_string();
            match re.url() {
                Some(url) => s.replace(&format!(" ({url})"), ""),
                None => s,
            }
        }
        None => format!("{e:#}"),
    }
}

/// 1回の取り込みで要る、手元の写しの状態
pub struct PullRequest {
    /// 手元の kpop.db を取ったときの通し番号。まだ取っていなければ None
    pub known_rev: Option<i64>,
    /// 手元の play_log の最後の rowid と件数
    pub plays_max_rowid: i64,
    pub plays_count: i64,
    /// kpop.db の写しを書く場所（kpop.db と同じディレクトリ）
    pub snapshot_path: PathBuf,
}

/// 取り込んだもの。写しへの反映はメインスレッドで行う
pub struct Pulled {
    /// kpop.db を取り直したら、その通し番号（写しは PullRequest::snapshot_path にある）
    pub snapshot_rev: Option<i64>,
    pub plays: PlaysPull,
    pub listenbrainz_error: Option<String>,
}

/// 再生ログの差分
pub struct PlaysPull {
    /// 手元の写しがサーバーと食い違っていたので、空にしてから rows を入れる
    pub reset: bool,
    pub rows: Vec<PlayRow>,
}

/// サーバーから、変わった分を取ってくる（UI を止めないよう別スレッドで呼ぶ）
pub fn pull(remote: &Remote, req: &PullRequest) -> Result<Pulled> {
    let state = remote.state()?;

    let snapshot_rev = if req.known_rev != Some(state.rev) {
        Some(remote.snapshot(&req.snapshot_path)?)
    } else {
        None
    };

    let mut plays = PlaysPull { reset: false, rows: Vec::new() };
    let mut after = req.plays_max_rowid;
    let mut first = true;
    loop {
        let page = remote.plays(after, PLAYS_PAGE)?;
        // 手元の行がサーバーの同じ範囲と数が合わなければ、最初から取り直す
        if first {
            first = false;
            if page.upto_count != req.plays_count {
                plays.reset = true;
                after = 0;
                continue;
            }
        }
        let full = page.rows.len() == PLAYS_PAGE;
        if let Some(last) = page.rows.last() {
            after = last.rowid;
        }
        plays.rows.extend(page.rows);
        if !full {
            break;
        }
    }

    Ok(Pulled { snapshot_rev, plays, listenbrainz_error: state.listenbrainz_error })
}
