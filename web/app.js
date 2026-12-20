'use strict';

/* ========== 小さなDOMヘルパー ========== */

function el(tag, props, ...kids) {
  const node = document.createElement(tag);
  if (props) {
    for (const [k, v] of Object.entries(props)) {
      if (v === null || v === undefined || v === false) continue;
      if (k === 'class') node.className = v;
      else if (k === 'text') node.textContent = v;
      else if (k === 'html') node.innerHTML = v;
      else if (k.startsWith('on')) node.addEventListener(k.slice(2), v);
      else node.setAttribute(k, v);
    }
  }
  for (const kid of kids.flat()) {
    if (kid === null || kid === undefined || kid === false) continue;
    node.append(kid.nodeType ? kid : document.createTextNode(String(kid)));
  }
  return node;
}

const app = document.getElementById('app');

function setContent(...nodes) {
  app.replaceChildren(...nodes.flat().filter(Boolean));
}

function showLoading(msg) {
  setContent(el('div', { class: 'loading', text: msg || 'Loading…' }));
}

function showError(e) {
  setContent(el('div', { class: 'error', text: String(e && e.message ? e.message : e) }));
}

async function api(path, params) {
  const url = new URL(path, location.origin);
  if (params) {
    for (const [k, v] of Object.entries(params)) {
      if (v !== undefined && v !== null && v !== '') url.searchParams.set(k, v);
    }
  }
  const res = await fetch(url);
  if (!res.ok) {
    let detail = res.statusText;
    try { detail = (await res.json()).error || detail; } catch (_) {}
    throw new Error(`${res.status}: ${detail}`);
  }
  return res.json();
}

/* ========== 登録済みWriter名（太字表示用） ========== */

let writerNamesPromise = null;

/** WriterDataに登録済みの名前のSet。セッション中1回だけ取得する */
function writerNames() {
  if (!writerNamesPromise) {
    writerNamesPromise = api('/api/writer-names').then((names) => new Set(names));
  }
  return writerNamesPromise;
}

/* ========== 表示ユーティリティ ========== */

const ROLE_ORDER = { lyricist: 1, composer: 2, arranger: 3, writer: 4 };

function roleClass(role) {
  const r = (role || '').toLowerCase();
  return ROLE_ORDER[r] ? `role-${r}` : '';
}

function fmtDuration(sec) {
  if (sec === null || sec === undefined) return '';
  return `${Math.floor(sec / 60)}:${String(sec % 60).padStart(2, '0')}`;
}

function fmtRelease(t) {
  if (t.is_title) return 'Title';
  if (t.is_prerelease) return 'Pre';
  return '-';
}

function fmtGenres(genres) {
  return genres && genres.length ? genres.map((g) => `#${g}`).join(' ') : '';
}

function genreLink(genre) {
  return `#/genre/${encodeURIComponent(genre)}`;
}

/** ジャンルを #Pop のリンクにして並べる（ジャンルのページへ） */
function genreLinks(genres) {
  return (genres || []).flatMap((g, i) => [
    i ? ' ' : null,
    el('a', { href: genreLink(g), class: 'genre-link', text: `#${g}` }),
  ]).filter(Boolean);
}

/** 再生回数。0回は空欄（TUIと同じ） */
function fmtPlays(n) {
  return n ? String(n) : '';
}

/** 年の下2桁（2024 → '24） */
function shortYear(y) {
  return `'${String(y % 100).padStart(2, '0')}`;
}

function calcAge(birth) {
  const m = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(birth || '');
  if (!m) return null;
  const [y, mo, d] = [+m[1], +m[2], +m[3]];
  const now = new Date();
  let age = now.getFullYear() - y;
  if (now.getMonth() + 1 < mo || (now.getMonth() + 1 === mo && now.getDate() < d)) age -= 1;
  return age;
}

function songLink(artist, track) {
  return `#/song/${encodeURIComponent(artist)}/${encodeURIComponent(track)}`;
}

function writerLink(name) {
  return `#/writer/${encodeURIComponent(name)}`;
}

/** action を渡すと見出しの右端に置く（編集ボタンなど） */
function panel(title, count, body, extraClass, action) {
  const head = el('h2', { text: title });
  if (count !== null && count !== undefined) {
    head.append(' ', el('span', { class: 'count', text: `(${count})` }));
  }
  // action は見出しの右に並べるもの（1つか配列。✎ 編集は右端に寄る）
  const actions = [action].flat().filter(Boolean);
  if (actions.length) {
    head.classList.add('with-action');
    head.append(...actions);
  }
  return el('section', { class: `panel ${extraClass || ''}` }, head, body);
}

/* ========== テーブル（大量行を段階的に描画） ========== */

const CHUNK = 120;

/**
 * cols:    [{label, cls}]
 * rows:    データ配列
 * cellsOf: (row) => [cell]  cell は文字列 or {text, cls, href}
 * textOf:  (row) => 絞り込み用の文字列（省略可）
 */
function dataTable(cols, rows, cellsOf, textOf) {
  const wrap = el('div', { class: 'table-wrap' });
  const tbody = el('tbody');
  const ths = cols.map((c) => el('th', { class: c.cls || '', text: c.label }));
  const table = el('table', null, el('thead', null, el('tr', null, ths)), tbody);
  wrap.append(table);
  wrap.ths = ths;

  const state = { rows, shown: 0 };
  const sentinel = el('div');

  function appendChunk() {
    const next = state.rows.slice(state.shown, state.shown + CHUNK);
    const frag = document.createDocumentFragment();
    for (const row of next) {
      const tr = el('tr');
      cellsOf(row).forEach((cell, i) => {
        const spec = typeof cell === 'object' && cell !== null ? cell : { text: cell };
        const cls = [cols[i].cls || '', spec.cls || ''].filter(Boolean).join(' ');
        const td = el('td', { class: cls });
        if (spec.nodes) td.append(...spec.nodes);
        else if (spec.href) td.append(el('a', { href: spec.href, class: 'link-row', text: spec.text ?? '' }));
        else td.textContent = spec.text ?? '';
        tr.append(td);
      });
      frag.append(tr);
    }
    tbody.append(frag);
    state.shown += next.length;
    if (state.shown >= state.rows.length) sentinel.remove();
    else wrap.append(sentinel);
  }

  const io = new IntersectionObserver((entries) => {
    if (entries.some((e) => e.isIntersecting)) appendChunk();
  }, { rootMargin: '400px' });
  io.observe(sentinel);

  appendChunk();

  // 絞り込み時に中身を差し替える
  wrap.setRows = (newRows) => {
    state.rows = newRows;
    state.shown = 0;
    tbody.replaceChildren();
    appendChunk();
  };
  wrap.textOf = textOf;
  return wrap;
}

/* 並べ替えキー（TUIの TrackSortKey と同じ）: 数値 < 文字列。空欄(null)は昇順・降順どちらでも末尾 */
const sortNum = (v) => ({ k: 0, v });
const sortText = (s) => (s ? { k: 1, v: String(s).toLowerCase() } : null);

function compareSortKeys(a, b, desc) {
  if (a === null && b === null) return 0;
  if (a === null) return 1;
  if (b === null) return -1;
  const c = a.k !== b.k ? a.k - b.k : a.v < b.v ? -1 : a.v > b.v ? 1 : 0;
  return desc ? -c : c;
}

/** 同じ値どうしは渡された並びのまま（Array.prototype.sort は安定） */
function sortRows(rows, keyOf, desc) {
  return rows
    .map((r) => [keyOf(r), r])
    .sort((x, y) => compareSortKeys(x[0], y[0], desc))
    .map(([, r]) => r);
}

/**
 * 絞り込み入力 + テーブル をまとめたビュー
 * sort: { keys: [(row) => key | null を列ごとに。null の列は並べ替えない], state: {col, desc} | null }
 *       見出しを押すとその列で昇順、もう一度押すと降順（TUIの s と同じ）。state は呼び出し側が持ち続ける
 */
function filterableTable(opts) {
  const { title, cols, rows: baseRows, cellsOf, textOf, chips, sort } = opts;
  let rows = baseRows;
  const countEl = el('span', { class: 'count', text: `(${rows.length})` });
  const table = dataTable(cols, rows, cellsOf, textOf);

  const applyFilter = () => {
    const q = input.value.trim().toLowerCase();
    const filtered = q ? rows.filter((r) => textOf(r).toLowerCase().includes(q)) : rows;
    table.setRows(filtered);
    countEl.textContent = `(${filtered.length}${q ? ` / ${rows.length}` : ''})`;
  };

  const input = el('input', {
    type: 'search',
    placeholder: 'filter…',
    oninput: applyFilter,
  });

  if (sort) {
    const applySort = () => {
      const st = sort.state;
      rows = st ? sortRows(baseRows, sort.keys[st.col], st.desc) : baseRows;
      table.ths.forEach((th, i) => {
        const on = st && st.col === i;
        th.textContent = on ? `${cols[i].label} ${st.desc ? '▼' : '▲'}` : cols[i].label;
        th.classList.toggle('sorted', !!on);
      });
    };
    table.ths.forEach((th, i) => {
      if (!sort.keys[i]) return;
      th.classList.add('sortable');
      th.addEventListener('click', () => {
        const st = sort.state;
        const desc = !!(st && st.col === i && !st.desc);
        sort.state = { col: i, desc };
        if (sort.onChange) sort.onChange(sort.state);
        applySort();
        applyFilter();
      });
    });
    applySort();
    if (sort.state) table.setRows(rows);
  }

  const toolbar = el('div', { class: 'toolbar' }, input, chips || null);
  const head = el('h2', { text: title });
  head.append(' ', countEl);

  return [toolbar, el('section', { class: 'panel' }, head, table)];
}

/* ========== 曲詳細（Home / 曲検索 共通） ========== */

function trackDataPanel(d, refresh) {
  const td = d.track_data;
  const credit = d.credits[0] || {};
  if (!td && !d.credits.length) {
    return panel('TrackData', null, el('div', { class: 'empty', text: 'No data' }));
  }

  const dl = el('dl', { class: 'kv' });
  const add = (label, value, cls) => {
    if (value === '' || value === null || value === undefined) return;
    dl.append(el('dt', { text: label }), el('dd', { class: cls || '', text: value }));
  };

  add('Album', credit.album || '', td && td.is_aoty ? 'gold' : '');
  add('Label', d.artist_label || '');
  add('Date', credit.date || '');
  if (td && td.genres && td.genres.length) {
    dl.append(el('dt', { text: 'Genre' }), el('dd', { class: 'genre' }, genreLinks(td.genres)));
  }
  if (td) {
    add('Duration', fmtDuration(td.duration));
    add('BPM', td.bpm || '');
    add('Release', fmtRelease(td));
  }

  const flags = el('dd', null,
    el('span', { class: `badge ${td && td.is_aoty ? 'on' : ''}`, text: 'AOTY' }),
    ' ',
    el('span', { class: `badge ${td && td.is_soty ? 'on' : ''}`, text: 'SOTY' })
  );
  dl.append(el('dt', { text: 'Award' }), flags);

  const body = el('div', { class: 'panel-body' }, dl);
  if (td && td.spotify) {
    body.append(
      el('a', { class: 'spotify-link', href: td.spotify, target: '_blank', rel: 'noopener' }, '▶ Spotifyで開く')
    );
  }
  const slot = el('div', null, body);
  const editBtn = d.editable ? editButton('✎ ジャンル') : null;
  if (editBtn) {
    const close = () => { editBtn.hidden = false; slot.replaceChildren(body); };
    editBtn.addEventListener('click', () => {
      editBtn.hidden = true;
      withEditToken(slot, () => slot.replaceChildren(genreEditor(d, refresh, close)), close);
    });
  }
  return panel('TrackData', null, slot, null, editBtn);
}

function artPanel(d) {
  const inner = d.art_url
    ? el('img', { class: 'art', src: d.art_url, alt: `${d.artist} - ${d.track}`, loading: 'lazy' })
    : el('div', { class: 'art-placeholder', text: '♪' });
  return panel('Art', null, el('div', { class: 'panel-body' }, inner));
}

function dropsPanel(d) {
  const box = el('div', { class: 'panel-body drops' });
  if (!d.around_day.length) {
    return panel('Around-The-Day Drops', null, el('div', { class: 'empty', text: 'No data' }));
  }
  for (const group of d.around_day) {
    box.append(el('div', { class: 'md', text: group.md }));
    if (!group.items.length) {
      box.append(el('ul', null, el('li', { class: 'faint', text: '(none)' })));
      continue;
    }
    const ul = el('ul');
    for (const it of group.items) {
      ul.append(
        el('li', null,
          el('span', { class: 'year', text: it.year }),
          el('a', { href: songLink(it.artist, it.track), class: 'link-row', text: `${it.artist} - ${it.track}` })
        )
      );
    }
    box.append(ul);
  }
  return panel('Around-The-Day Drops', null, box);
}

function creditsPanel(d) {
  const known = new Set(d.known_writers);
  const table = d.credits.length
    ? dataTable(
      [{ label: 'Role', cls: 'nowrap' }, { label: 'Name' }, { label: 'Count', cls: 'num nowrap' }],
      d.credits,
      (c) => [
        { text: c.role || '', cls: roleClass(c.role) },
        { text: c.name || '', href: c.name ? writerLink(c.name) : null, cls: known.has(c.name) ? 'known' : '' },
        { text: c.count === null || c.count === undefined ? '' : String(c.count) },
      ]
    )
    : el('div', { class: 'empty', text: 'クレジットが登録されていません' });
  return panel('Credits', d.credits.length, table, 'credits-panel');
}

/**
 * Full Credits: Melon などから貼った詳しいクレジット（Credits に登録しない Synth なども）。
 * 貼ったまま保存して出すだけで、Credits（credit_data）には触らない
 */
function fullCreditsPanel(d, refresh) {
  const text = d.note && d.note.credits_text;
  if (!text && !d.editable) return null;
  const view = text
    ? el('div', { class: 'panel-body note-text', text })
    : el('div', { class: 'empty', text: '貼ったクレジットはまだありません' });
  const slot = el('div', null, view);
  const editBtn = d.editable ? editButton() : null;
  if (editBtn) {
    const close = () => { editBtn.hidden = false; slot.replaceChildren(view); };
    editBtn.addEventListener('click', () => {
      editBtn.hidden = true;
      withEditToken(slot, () => slot.replaceChildren(
        noteEditor(d, refresh, close, 'credits_text', 'Melon などのクレジットを貼る（Synth なども。空にして保存すると消える）')
      ), close);
    });
  }
  return panel('Full Credits', null, slot, 'full-credits-panel', editBtn);
}

/** 曲の画面の下半分。広い画面では左に Credits、右に Description と Full Credits */
function songNotes(d, refresh) {
  const right = [descriptionPanel(d, refresh), fullCreditsPanel(d, refresh)].filter(Boolean);
  return el('div', { class: `song-notes ${right.length ? '' : 'solo'}` }, creditsPanel(d), right);
}

function descriptionPanel(d, refresh) {
  const text = d.note && d.note.description;
  if (!text && !d.editable) return null;
  const view = el('div');
  const slot = el('div', null, view);
  // 原文 / 日本語 の切り替えは見出しの「Description」のすぐ右（訳が入ってから出す）
  const toggleSlot = el('span', { class: 'lang-toggle-slot' });
  // 曲を描き直したり別の画面に移ったりしたら slot は外れる（訳を待つのもやめる）
  showDescription(view, toggleSlot, d, () => slot.isConnected);
  const editBtn = d.editable ? editButton() : null;
  if (editBtn) {
    const close = () => { editBtn.hidden = false; toggleSlot.hidden = false; slot.replaceChildren(view); };
    editBtn.addEventListener('click', () => {
      editBtn.hidden = true;
      toggleSlot.hidden = true;
      withEditToken(slot, () => slot.replaceChildren(
        noteEditor(d, refresh, close, 'description', '曲の説明を貼る（空にして保存すると消える）')
      ), close);
    });
  }
  return panel('Description', null, slot, 'note-panel', [toggleSlot, editBtn]);
}

/* 説明の表示言語（'orig' 原文 / 'ja' 日本語訳）。端末ごとに覚える。既定は日本語 */
const DESC_LANG_KEY = 'kpop.descLang';

function descLang() {
  try { return localStorage.getItem(DESC_LANG_KEY) === 'orig' ? 'orig' : 'ja'; } catch (_) { return 'ja'; }
}

function setDescLang(lang) {
  try { localStorage.setItem(DESC_LANG_KEY, lang); } catch (_) {}
}

/** 日本語訳を待つとき、見に行く間隔と、あきらめるまでの長さ */
const TRANSLATION_POLL_MS = 3000;
const TRANSLATION_WAIT_MS = 5 * 60 * 1000;

/**
 * 説明を view に描く。日本語訳があれば toggleSlot（見出しの右）に 原文 / 日本語 の切り替えを出す。
 * 訳を待っている間（サーバーが Claude Code で訳している）は見に行き、入ったら描き直す
 */
function showDescription(view, toggleSlot, d, alive) {
  const note = d.note || {};
  toggleSlot.replaceChildren();
  if (!note.description) {
    view.replaceChildren(el('div', { class: 'empty', text: '説明はまだありません' }));
    return;
  }
  const body = el('div', { class: 'panel-body note-text' });
  if (note.description_ja) {
    const buttons = {
      orig: el('button', { type: 'button', text: '原文' }),
      ja: el('button', { type: 'button', text: '日本語' }),
    };
    const show = (lang) => {
      body.textContent = lang === 'orig' ? note.description : note.description_ja;
      for (const [k, b] of Object.entries(buttons)) b.setAttribute('aria-pressed', String(k === lang));
    };
    for (const [lang, b] of Object.entries(buttons)) {
      b.addEventListener('click', () => { setDescLang(lang); show(lang); });
    }
    show(descLang());
    toggleSlot.replaceChildren(
      el('span', { class: 'lang-toggle', role: 'group', 'aria-label': '説明の言語' }, buttons.orig, buttons.ja)
    );
    view.replaceChildren(body);
    return;
  }
  body.textContent = note.description;
  const statusText = {
    pending: '日本語訳を作っています…',
    failed: '日本語訳に失敗しました。しばらくしてから自動でやり直します',
  }[d.translation];
  const status = statusText ? el('div', { class: `translate-status ${d.translation}`, text: statusText }) : null;
  body.prepend(...(status ? [status] : []));
  view.replaceChildren(body);
  if (d.translation === 'pending') waitForTranslation(view, toggleSlot, d, alive, status, Date.now());
}

function waitForTranslation(view, toggleSlot, d, alive, status, started) {
  setTimeout(async () => {
    if (!alive()) return;
    let fresh = null;
    try { fresh = await api('/api/note', { artist: d.artist, track: d.track }); } catch (_) {}
    if (!alive()) return;
    if (fresh && fresh.translation !== 'pending') {
      d.note = fresh.note;
      d.translation = fresh.translation;
      showDescription(view, toggleSlot, d, alive);
      return;
    }
    if (Date.now() - started > TRANSLATION_WAIT_MS) {
      status.textContent = '日本語訳に時間がかかっています。あとで開き直してください';
      return;
    }
    waitForTranslation(view, toggleSlot, d, alive, status, started);
  }, TRANSLATION_POLL_MS);
}

/* ========== ブラウザからの書き込み（曲の説明・Full Credits） ========== */

const EDIT_TOKEN_KEY = 'kpop.editToken';

function editToken() {
  try { return localStorage.getItem(EDIT_TOKEN_KEY) || ''; } catch (_) { return ''; }
}

function setEditToken(token) {
  try {
    if (token) localStorage.setItem(EDIT_TOKEN_KEY, token);
    else localStorage.removeItem(EDIT_TOKEN_KEY);
  } catch (_) {}
}

/** token が無い・違う */
class AuthError extends Error {}

/**
 * 書き込み用の API。サーバーは JSON しか受け付けず、[web] edit_token を Bearer で要る。
 * 401 なら覚えていた token を忘れる
 */
async function editApi(method, path, body) {
  const token = editToken();
  if (!token) throw new AuthError('no token');
  const opts = { method, headers: { Authorization: `Bearer ${token}` } };
  if (body !== undefined) {
    opts.headers['Content-Type'] = 'application/json';
    opts.body = JSON.stringify(body);
  }
  const res = await fetch(path, opts);
  if (res.status === 401) {
    setEditToken('');
    throw new AuthError('unauthorized');
  }
  if (!res.ok) {
    let detail = res.statusText;
    try { detail = (await res.json()).error || detail; } catch (_) {}
    throw new Error(`${res.status}: ${detail}`);
  }
  return res.json();
}

function editButton(label) {
  return el('button', { type: 'button', class: 'edit-btn', text: label || '✎ 編集' });
}

function showEditError(msg, e) {
  msg.textContent = e instanceof AuthError
    ? 'token が違います。「やめる」から開き直して入れ直してください'
    : String(e && e.message ? e.message : e);
  msg.classList.add('error');
}

/** token を覚えていなければ入力欄を出し、サーバーで確かめてから open() */
function withEditToken(slot, open, cancel) {
  if (editToken()) { open(); return; }
  const input = el('input', {
    type: 'password', placeholder: 'edit token', autocomplete: 'off', autocapitalize: 'off', spellcheck: 'false',
  });
  const msg = el('div', { class: 'edit-msg' });
  const submit = async () => {
    const token = input.value.trim();
    if (!token) return;
    setEditToken(token);
    try {
      await editApi('GET', '/api/edit/check');
      open();
    } catch (e) {
      setEditToken('');
      showEditError(msg, e instanceof AuthError ? new Error('token が違います') : e);
    }
  };
  input.addEventListener('keydown', (e) => { if (e.key === 'Enter') submit(); });
  slot.replaceChildren(el('div', { class: 'panel-body editor' },
    el('div', { class: 'edit-msg', text: '書き込むには token が要ります（このブラウザに覚えます）' }),
    input,
    el('div', { class: 'edit-actions' },
      el('button', { type: 'button', class: 'btn primary', text: '覚える', onclick: submit }),
      el('button', { type: 'button', class: 'btn', text: 'やめる', onclick: cancel })
    ),
    msg
  ));
  input.focus();
}

/** 説明・Full Credits の編集。貼ったものをそのまま保存する（field は 'description' か 'credits_text'） */
function noteEditor(d, refresh, close, field, placeholder) {
  return textEditor({
    value: d.note && d.note[field],
    placeholder,
    close,
    onSave: async (text) => {
      await editApi('PUT', '/api/edit/note', { artist: d.artist, track: d.track, [field]: text });
      await refresh();
    },
  });
}

/** 文章の編集欄（保存 / やめる）。onSave(text) が失敗したら欄に残してエラーを出す */
function textEditor({ value, placeholder, rows, hint, onSave, close }) {
  const area = el('textarea', { rows: rows || '10', placeholder });
  area.value = value || '';
  const msg = el('div', { class: 'edit-msg' });
  const save = el('button', { type: 'button', class: 'btn primary', text: '保存' });
  save.addEventListener('click', async () => {
    save.disabled = true;
    msg.classList.remove('error');
    msg.textContent = '保存中…';
    try {
      await onSave(area.value);
    } catch (e) {
      showEditError(msg, e);
      save.disabled = false;
    }
  });
  requestAnimationFrame(() => area.focus());
  return el('div', { class: 'panel-body editor' },
    area,
    hint ? el('div', { class: 'edit-hint', text: hint }) : null,
    el('div', { class: 'edit-actions' }, save, el('button', { type: 'button', class: 'btn', text: 'やめる', onclick: close })),
    msg
  );
}

/** ジャンルの編集で、何も打っていないときに出す候補の数 */
const GENRE_CANDIDATES = 15;

/**
 * ジャンル名の入力規則（サーバー・TUI の models::check_genre_name と同じ）。合わなければ理由。
 * 空白は使えない（Baltimore Club ではなく BaltimoreClub とつなげる）
 */
function genreNameError(name) {
  if (/\s/.test(name)) return `ジャンル名に空白は使えません（「${name}」→「${name.replace(/\s+/g, '')}」のようにつなげる）`;
  if ([...name].length > 40) return `ジャンル名が長すぎます（40文字まで）: ${name}`;
  return null;
}

/**
 * 曲のジャンルの編集。ジャンルはタグで並べて × で外し、入力欄で Enter かカンマを押すと足す。
 * 今あるジャンルを候補に出し、大文字・小文字だけ違う名前は今ある書き方にそろえる（HIPHOP と HipHop を作らない）
 */
function genreEditor(d, refresh, close) {
  let genres = [...((d.track_data && d.track_data.genres) || [])];
  let known = []; // [{ genre, songs, has_note, era, region, kind }]（曲の多い順）
  const chips = el('div', { class: 'genre-chips' });
  const input = el('input', {
    type: 'text',
    placeholder: 'ジャンルを足す（Enter）',
    autocapitalize: 'off',
    autocomplete: 'off',
    enterkeyhint: 'enter',
  });
  const candidates = el('div', { class: 'genre-candidates' });
  const msg = el('div', { class: 'edit-msg' });
  const save = el('button', { type: 'button', class: 'btn primary', text: '保存' });

  const same = (a, b) => a.toLowerCase() === b.toLowerCase();
  const tidy = (s) => s.trim().replace(/^#+/, '').trim();
  const draw = () => {
    chips.replaceChildren(...genres.map((g) => el('span', { class: 'genre-chip' },
      `#${g}`,
      el('button', {
        type: 'button',
        'aria-label': `${g} を外す`,
        text: '×',
        onclick: () => { genres = genres.filter((x) => x !== g); draw(); },
      })
    )));
    if (!genres.length) chips.append(el('span', { class: 'faint', text: 'ジャンルなし' }));
    // 候補: 何も打っていなければ曲の多いものから GENRE_CANDIDATES 個、打っていれば名前に含むもの全部
    const q = tidy(input.value).toLowerCase();
    const rest = known.filter((k) => !genres.some((g) => same(g, k.genre)) && (!q || k.genre.toLowerCase().includes(q)));
    candidates.replaceChildren(...rest.slice(0, q ? rest.length : GENRE_CANDIDATES).map((k) => el('button', {
      type: 'button',
      class: 'genre-candidate',
      text: `#${k.genre}`,
      onclick: () => { add(k.genre); input.focus(); },
    })));
  };
  // 入力規則に合わない名前があれば理由を出す（足さずに入力欄に残す）
  const ruleError = (raw) => {
    const bad = raw.split(/[,、，]/).map(tidy).filter(Boolean).map(genreNameError).find(Boolean);
    msg.classList.toggle('error', !!bad);
    msg.textContent = bad || '';
    return bad;
  };
  // カンマ（全角・読点も）で区切って足す。規則に合わない名前があれば何も足さない
  const add = (raw) => {
    if (ruleError(raw)) return false;
    for (const part of raw.split(/[,、，]/)) {
      const name = tidy(part);
      if (!name) continue;
      const found = known.find((k) => same(k.genre, name));
      const genre = found ? found.genre : name;
      if (!genres.some((g) => same(g, genre))) genres.push(genre);
    }
    input.value = '';
    draw();
    return true;
  };
  input.addEventListener('keydown', (e) => {
    if (e.isComposing || e.keyCode === 229) return; // 変換中の Enter は確定だけ
    if (e.key === 'Enter' || e.key === ',') {
      e.preventDefault();
      add(input.value);
    }
  });
  // スマホのキーボードは keydown でカンマが分からないことがあるので、入力でも見る
  input.addEventListener('input', () => {
    if (/[,、，]/.test(input.value)) add(input.value);
    else { ruleError(input.value); draw(); }
  });
  save.addEventListener('click', async () => {
    if (tidy(input.value) && !add(input.value)) return;
    save.disabled = true;
    msg.classList.remove('error');
    msg.textContent = '保存中…';
    try {
      await editApi('PUT', '/api/edit/track-genres', { artist: d.artist, track: d.track, genres });
      await refresh();
    } catch (e) {
      showEditError(msg, e);
      save.disabled = false;
    }
  });
  api('/api/genres').then((rows) => { known = rows; draw(); }).catch(() => {});
  draw();
  requestAnimationFrame(() => input.focus());
  return el('div', { class: 'panel-body editor' },
    chips,
    input,
    candidates,
    el('div', { class: 'edit-actions' }, save, el('button', { type: 'button', class: 'btn', text: 'やめる', onclick: close })),
    msg
  );
}

/* ========== Plays 枠（曲検索。TUIの SearchTrack の Plays と同じ） ========== */

/** 最初に再生した月から今月までの [{y, m, n}]（再生の無い月は0） */
function monthSeries(monthly) {
  const keys = Object.keys(monthly).filter((k) => /^\d{4}-\d{2}$/.test(k)).sort();
  if (!keys.length) return [];
  const now = new Date();
  const toNum = (k) => +k.slice(0, 4) * 12 + (+k.slice(5, 7) - 1);
  const last = Math.max(toNum(keys[keys.length - 1]), now.getFullYear() * 12 + now.getMonth());
  const out = [];
  for (let i = toNum(keys[0]); i <= last; i++) {
    const y = Math.floor(i / 12);
    const m = (i % 12) + 1;
    out.push({ y, m, n: monthly[`${y}-${String(m).padStart(2, '0')}`] || 0 });
  }
  return out;
}

/**
 * row の中に labels（{x: 0〜1 の位置, text, cls}）を順に置く。前に置いたものと重なるもの・枠からはみ出すものは飛ばす。
 * center なら x を中心に（はみ出すときは内側へずらす）、そうでなければ x を左端にする。最大 limit 個
 */
function placeLabels(row, labels, { center, limit }) {
  row.replaceChildren();
  const box = row.getBoundingClientRect();
  if (!box.width) return;
  const placed = [];
  for (const lb of labels) {
    if (placed.length >= limit) break;
    const span = el('span', { class: lb.cls || '', text: lb.text });
    span.style.left = `${lb.x * 100}%`;
    if (center) span.style.transform = 'translateX(-50%)';
    row.append(span);
    let r = span.getBoundingClientRect();
    if (center && r.left < box.left) {
      span.style.left = '0';
      span.style.transform = 'none';
    } else if (center && r.right > box.right) {
      span.style.left = 'auto';
      span.style.right = '0';
      span.style.transform = 'none';
    }
    r = span.getBoundingClientRect();
    const overlaps = placed.some((p) => !(r.right + 4 <= p.left || p.right + 4 <= r.left));
    if (overlaps || r.right > box.right + 0.5) span.remove();
    else placed.push(r);
  }
}

function playsPanel(monthly) {
  const series = monthSeries(monthly || {});
  const total = series.reduce((a, s) => a + s.n, 0);
  if (!series.length) {
    return panel('Plays', null, el('div', { class: 'panel-body faint', text: '(none)' }), 'plays-panel');
  }

  // 年ごとの横棒。最多の回数は Writer の Yearly と同じく強調
  const years = [];
  for (const s of series) {
    const last = years[years.length - 1];
    if (last && last.y === s.y) last.n += s.n;
    else years.push({ y: s.y, n: s.n });
  }
  const maxYear = Math.max(...years.map((y) => y.n));
  const yearRows = el('div', { class: 'hbars' },
    years.flatMap((y) => [
      el('span', { class: 'hbar-label', text: shortYear(y.y) }),
      el('div', { class: 'hbar-track' },
        el('div', { class: 'hbar', style: y.n ? `width:max(2px, ${(y.n / maxYear) * 100}%)` : 'width:0' })
      ),
      el('span', { class: `hbar-val ${y.n === maxYear ? 'top' : ''}`, text: String(y.n) }),
    ])
  );

  // 月ごとの縦棒（右端が今月）
  const n = series.length;
  const maxMonth = Math.max(...series.map((s) => s.n));
  const gap = n <= 48 ? 2 : n <= 120 ? 1 : 0;
  const monthBars = el('div', { class: 'mbars', style: `gap:${gap}px` },
    series.map((s) =>
      el('div', {
        class: 'mbar',
        title: `${s.y}-${String(s.m).padStart(2, '0')}: ${s.n}`,
        style: s.n ? `height:max(1px, ${(s.n / maxMonth) * 100}%)` : 'height:0',
      })
    )
  );
  const countRow = el('div', { class: 'mlabels counts' });
  const axisRow = el('div', { class: 'mlabels axis' });

  // 多い月から3つまで、棒の下に回数を書く（重なる月は飛ばして次に多い月へ）
  const topLabels = series
    .map((s, i) => ({ s, i }))
    .filter(({ s }) => s.n > 0)
    .sort((a, b) => b.s.n - a.s.n)
    .map(({ s, i }) => ({ x: (i + 0.5) / n, text: String(s.n), cls: s.n === maxMonth ? 'top' : '' }));
  // 目盛り: 各年の1月に年を書く。左端が1月でなければ左端にもその年
  const axisLabels = series
    .map((s, i) => ({ s, i }))
    .filter(({ s, i }) => s.m === 1 || i === 0)
    .map(({ s, i }) => ({ x: i / n, text: shortYear(s.y) }));

  const layout = () => {
    placeLabels(countRow, topLabels, { center: true, limit: 3 });
    placeLabels(axisRow, axisLabels, { center: false, limit: Infinity });
  };
  new ResizeObserver(layout).observe(monthBars);

  const body = el('div', { class: 'panel-body plays' }, yearRows, monthBars, countRow, axisRow);
  return panel('Plays', total || null, body, 'plays-panel');
}

function songHead(d, labelText) {
  const soty = d.track_data && d.track_data.is_soty;
  return el('div', { class: 'song-head' },
    labelText ? el('span', { class: 'label', text: labelText }) : null,
    el('span', { class: 'artist', text: d.artist }),
    el('span', { class: 'sep', text: '—' }),
    el('span', { class: `track ${soty ? 'soty' : ''}`, text: d.track })
  );
}

function renderSongDetail(d, labelText) {
  if (!d.found) {
    setContent(
      songHead(d, labelText),
      el('div', { class: 'empty', text: 'データが見つかりませんでした' })
    );
    return;
  }
  const withPlays = d.monthly_plays !== null && d.monthly_plays !== undefined;
  // 書き込んだあとに同じ曲を取り直して描き直す（Home でも今日の曲を選び直さない）
  const refresh = async () => {
    const fresh = await api('/api/search/track', { artist: d.artist, track: d.track });
    if (!withPlays) fresh.monthly_plays = null;
    fresh.is_random_fallback = d.is_random_fallback;
    const y = window.scrollY;
    renderSongDetail(fresh, labelText);
    window.scrollTo(0, y);
  };
  setContent(
    songHead(d, labelText),
    el('div', { class: `grid ${withPlays ? 'grid-4' : 'grid-3'}` },
      artPanel(d), trackDataPanel(d, refresh), dropsPanel(d), withPlays ? playsPanel(d.monthly_plays) : null
    ),
    songNotes(d, refresh)
  );
}

/* ========== 画面: ジャンル ========== */

/** ジャンルのページの曲の並べ替え。画面を出ても残す（既定は新しい順） */
let genreSongSort = null;

async function screenGenre(name) {
  showLoading();
  renderGenre(await api('/api/genre', { name }));
}

function renderGenre(d) {
  // 書き込んだあとに取り直して描き直す
  const refresh = async () => {
    const fresh = await api('/api/genre', { name: d.genre });
    const y = window.scrollY;
    renderGenre(fresh);
    window.scrollTo(0, y);
  };
  const songs = [...d.songs].sort((a, b) => (b.date || '').localeCompare(a.date || ''));
  const songsView = songs.length
    ? filterableTable({
      title: 'Songs',
      cols: [
        { label: 'Date', cls: 'nowrap' },
        { label: 'Artist' },
        { label: 'Track' },
        { label: 'Album', cls: 'col-lo' },
        { label: 'Genre', cls: 'col-mid' },
        { label: 'BPM', cls: 'num nowrap col-mid' },
        { label: 'Plays', cls: 'num nowrap' },
      ],
      rows: songs,
      cellsOf: (t) => [
        t.date || '',
        { text: t.artist, href: songLink(t.artist, t.track) },
        { text: t.track, cls: t.is_soty ? 'gold' : '', href: songLink(t.artist, t.track) },
        { text: t.album || '', cls: t.is_aoty ? 'gold' : '' },
        { nodes: genreLinks(t.genres), cls: 'genre' },
        t.bpm || '',
        fmtPlays(t.plays),
      ],
      textOf: (t) => [t.date, t.artist, t.track, t.album, fmtGenres(t.genres), t.bpm].join(' '),
      sort: {
        keys: [
          (t) => sortText(t.date),
          (t) => sortText(t.artist),
          (t) => sortText(t.track),
          (t) => sortText(t.album),
          (t) => sortText(fmtGenres(t.genres)),
          (t) => (/^\d+$/.test(t.bpm || '') ? sortNum(+t.bpm) : sortText(t.bpm)),
          (t) => sortNum(t.plays || 0),
        ],
        state: genreSongSort,
        onChange: (state) => { genreSongSort = state; },
      },
    })
    : panel('Songs', 0, el('div', { class: 'empty', text: 'このジャンルの曲はありません' }));
  setContent(
    viewTabs('genres'),
    genreHead(d),
    genreInfoPanels(d, refresh),
    genreNotePanel(d, refresh),
    songsView
  );
}

/**
 * ジャンルのページの見出し。書けるときは「✎ 名前」でジャンル名を変えられる
 * （曲のジャンルと説明・Era / Region / Type をまとめて書き換え、新しい名前のページに移る）。
 * 既にあるジャンル名にすると曲はそちらにまとめる
 */
function genreHead(d) {
  const head = el('div', { class: 'song-head' },
    el('span', { class: 'label', text: 'Genre' }),
    el('span', { class: 'genre-title', text: `#${d.genre}` })
  );
  // 書けるのは説明と同じく、曲か説明などのあるジャンルだけ
  if (!(d.editable && (d.songs.length > 0 || !!d.note))) return head;
  const editBtn = editButton('✎ 名前');
  const slot = el('div', { class: 'genre-rename' });
  head.append(editBtn, slot);
  const close = () => { slot.replaceChildren(); editBtn.hidden = false; };

  const open = () => {
    const input = el('input', {
      type: 'text',
      maxlength: '40',
      autocomplete: 'off',
      autocapitalize: 'off',
      spellcheck: 'false',
      enterkeyhint: 'done',
      'aria-label': 'ジャンル名',
    });
    input.value = d.genre;
    const msg = el('div', { class: 'edit-msg' });
    const save = el('button', { type: 'button', class: 'btn primary', text: '保存' });
    let known = []; // /api/genres（まとめる先を調べる）
    // 保存できる名前なら返す。できなければ null で、理由は msg に出す
    const check = () => {
      const name = input.value.trim().replace(/^#+/, '').trim();
      msg.classList.remove('error');
      msg.textContent = '';
      const fail = (text) => { msg.textContent = text; msg.classList.add('error'); save.disabled = true; return null; };
      if (!name || name === d.genre) { save.disabled = true; return null; }
      const err = genreNameError(name) || (name.includes(',') ? 'ジャンル名にカンマは使えません' : null);
      if (err) return fail(err);
      const target = known.find((g) => g.genre === name);
      if (target) {
        if (d.note && (target.has_note || target.era || target.region || target.kind)) {
          return fail(`#${name} にも説明か Era / Region / Type があるので、まとめられません（どちらかを消してから）`);
        }
        msg.textContent = `#${name}（${target.songs}曲）にまとめます`;
      } else {
        const similar = known.find((g) => g.genre !== d.genre && g.genre.toLowerCase() === name.toLowerCase());
        if (similar) msg.textContent = `大文字・小文字だけ違う #${similar.genre} があります（まとめるなら同じ書き方に）`;
      }
      save.disabled = false;
      return name;
    };
    api('/api/genres').then((rows) => { known = rows; check(); }).catch(() => {});
    const submit = async () => {
      const name = check();
      if (!name) return;
      save.disabled = true;
      msg.classList.remove('error');
      msg.textContent = '保存中…';
      try {
        const res = await editApi('PUT', '/api/edit/genre-name', { from: d.genre, to: name });
        // 前の名前のページは空になるので、履歴ごと新しい名前のページに置き換える
        location.replace(genreLink(res.genre));
      } catch (e) {
        showEditError(msg, e);
        save.disabled = false;
      }
    };
    input.addEventListener('input', check);
    input.addEventListener('keydown', (e) => {
      if (e.isComposing || e.keyCode === 229) return; // 変換中の Enter は確定だけ
      if (e.key === 'Enter') { e.preventDefault(); submit(); }
      if (e.key === 'Escape') close();
    });
    save.addEventListener('click', submit);
    slot.replaceChildren(el('div', { class: 'editor' },
      input,
      el('div', { class: 'edit-actions' }, save, el('button', { type: 'button', class: 'btn', text: 'やめる', onclick: close })),
      msg
    ));
    check();
    input.focus();
    input.select();
  };
  editBtn.addEventListener('click', () => {
    editBtn.hidden = true;
    withEditToken(slot, open, close);
  });
  return head;
}

/* ========== ジャンルの時期・地域・種類（ジャンルのページの Description の上の3つの枠で書く） ========== */

/** 枠と View > Genre の列の並び（見出しは英語） */
const GENRE_INFO_FIELDS = [
  { key: 'era', label: 'Era' },
  { key: 'region', label: 'Region' },
  { key: 'kind', label: 'Type' },
];

/**
 * 時期・地域・種類の3つの枠（Description の上。広い画面では横に並ぶ）。
 * どの枠の ✎ 編集を押しても3つとも入力欄に替わり、枠の下の「保存」でまとめて保存する（空にした欄は消える）
 */
function genreInfoPanels(d, refresh) {
  const note = d.note;
  const hasInfo = GENRE_INFO_FIELDS.some(({ key }) => note && note[key]);
  // 書けるのは説明と同じく、曲か説明などのあるジャンルだけ
  const canEdit = d.editable && (d.songs.length > 0 || !!note);
  if (!hasInfo && !canEdit) return null;

  const fields = GENRE_INFO_FIELDS.map(({ key, label }) => {
    const value = (note && note[key]) || '';
    const view = el('div', { class: `panel-body${value ? '' : ' faint'}`, text: value || '—' });
    const slot = el('div', null, view);
    const editBtn = canEdit ? editButton() : null;
    return { key, label, value, view, slot, editBtn, node: panel(label, null, slot, 'genre-info-panel', editBtn) };
  });
  // token の入力欄と、保存・やめる（3つの枠の下。編集していないときは空）
  const actions = el('div', { class: 'genre-info-actions' });

  const close = () => {
    for (const f of fields) {
      f.slot.replaceChildren(f.view);
      if (f.editBtn) f.editBtn.hidden = false;
    }
    actions.replaceChildren();
  };

  const startEditing = (focusKey) => {
    const inputs = fields.map((f) => {
      // 候補はほかのジャンルに書いた値（表記をそろえるため）
      const list = el('datalist', { id: `genre-${f.key}-list` });
      const input = el('input', {
        type: 'text',
        list: list.id,
        maxlength: '60',
        autocomplete: 'off',
        enterkeyhint: 'done',
        'aria-label': f.label,
      });
      input.value = f.value;
      f.slot.replaceChildren(el('div', { class: 'panel-body editor' }, input, list));
      return { key: f.key, input, list };
    });
    api('/api/genres').then((rows) => {
      for (const { key, list } of inputs) {
        const values = [...new Set(rows.map((g) => g[key]).filter(Boolean))].sort((a, b) => a.localeCompare(b));
        list.replaceChildren(...values.map((v) => el('option', { value: v })));
      }
    }).catch(() => {});

    const msg = el('div', { class: 'edit-msg' });
    const save = el('button', { type: 'button', class: 'btn primary', text: '保存' });
    const submit = async () => {
      save.disabled = true;
      msg.classList.remove('error');
      msg.textContent = '保存中…';
      try {
        const body = { genre: d.genre };
        for (const { key, input } of inputs) body[key] = input.value;
        await editApi('PUT', '/api/edit/genre-note', body);
        await refresh();
      } catch (e) {
        showEditError(msg, e);
        save.disabled = false;
      }
    };
    save.addEventListener('click', submit);
    for (const { input } of inputs) {
      input.addEventListener('keydown', (e) => {
        if (e.isComposing || e.keyCode === 229) return; // 変換中の Enter は確定だけ
        if (e.key === 'Enter') { e.preventDefault(); submit(); }
        if (e.key === 'Escape') close();
      });
    }
    actions.replaceChildren(
      el('div', { class: 'edit-actions' }, save, el('button', { type: 'button', class: 'btn', text: 'やめる', onclick: close })),
      msg
    );
    (inputs.find((i) => i.key === focusKey) || inputs[0]).input.focus();
  };

  for (const f of fields) {
    if (!f.editBtn) continue;
    f.editBtn.addEventListener('click', () => {
      for (const g of fields) g.editBtn.hidden = true;
      withEditToken(actions, () => startEditing(f.key), close);
    });
  }
  return el('div', { class: 'genre-info' }, el('div', { class: 'genre-info-grid' }, fields.map((f) => f.node)), actions);
}

/** ジャンルの説明（Markdown。サーバーで HTML にしたものを出す） */
function genreNotePanel(d, refresh) {
  const note = d.note;
  // note は時期・地域・種類だけのこともある（説明は無い）
  const hasText = !!(note && note.description);
  const canEdit = d.editable && (d.songs.length > 0 || !!note);
  if (!hasText && !canEdit) return null;
  const view = hasText ? markdownBody(note.html) : el('div', { class: 'empty', text: '説明はまだありません' });
  const slot = el('div', null, view);
  const editBtn = canEdit ? editButton() : null;
  if (editBtn) {
    const close = () => { editBtn.hidden = false; slot.replaceChildren(view); };
    editBtn.addEventListener('click', () => {
      editBtn.hidden = true;
      withEditToken(slot, () => slot.replaceChildren(textEditor({
        value: note && note.description,
        rows: '14',
        placeholder: `#${d.genre} の説明（Markdown。空にして保存すると消える）`,
        hint: 'Markdown で書ける: # 見出し / **太字** / - 箇条書き / [リンク](https://…) / | 表 |。改行はそのまま改行になる',
        close,
        onSave: async (text) => {
          await editApi('PUT', '/api/edit/genre-note', { genre: d.genre, description: text });
          await refresh();
        },
      })), close);
    });
  }
  return panel('Description', null, slot, 'note-panel', editBtn);
}

/** サーバーが Markdown から作った HTML（生の HTML や javascript: のリンクは落としてある）。外へのリンクは新しいタブで */
function markdownBody(html) {
  const body = el('div', { class: 'panel-body markdown', html });
  for (const a of body.querySelectorAll('a[href^="http"]')) {
    a.target = '_blank';
    a.rel = 'noopener noreferrer';
  }
  return body;
}

/* ========== 画面: Home ========== */

async function screenHome() {
  showLoading();
  const d = await api('/api/home');
  if (!d.artist) {
    setContent(el('div', { class: 'empty', text: 'データがありません' }));
    return;
  }
  renderSongDetail(d, d.is_random_fallback ? 'New Track' : "Today's Drops");
}

/* ========== 画面: 曲検索 ========== */

async function screenSearchTrack() {
  const artistInput = el('input', { type: 'text', placeholder: 'artist…', autocapitalize: 'off', autocomplete: 'off' });
  const trackInput = el('input', { type: 'text', placeholder: 'track…', autocapitalize: 'off', autocomplete: 'off' });
  const artistList = el('ul', { class: 'suggests' });
  const trackList = el('ul', { class: 'suggests' });

  const fillSuggests = (list, items, onPick) => {
    list.replaceChildren(
      ...items.map((s) => el('li', null, el('button', { type: 'button', text: s, onclick: () => onPick(s) })))
    );
  };

  const refreshArtists = debounce(async () => {
    const items = await api('/api/suggest/artists', { q: artistInput.value.trim() });
    fillSuggests(artistList, items, (name) => {
      artistInput.value = name;
      artistList.replaceChildren();
      refreshTracks();
      trackInput.focus();
    });
  }, 150);

  const refreshTracks = debounce(async () => {
    const artist = artistInput.value.trim();
    if (!artist) { trackList.replaceChildren(); return; }
    const items = await api('/api/suggest/tracks', { artist, q: trackInput.value.trim() });
    fillSuggests(trackList, items, (track) => {
      location.hash = songLink(artist, track);
    });
  }, 150);

  artistInput.addEventListener('input', refreshArtists);
  trackInput.addEventListener('input', refreshTracks);
  trackInput.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && artistInput.value.trim() && trackInput.value.trim()) {
      location.hash = songLink(artistInput.value.trim(), trackInput.value.trim());
    }
  });

  setContent(
    searchModes('track'),
    el('section', { class: 'panel' },
      el('h2', { text: 'Song Search' }),
      el('div', { class: 'panel-body' },
        el('div', { class: 'field' }, el('label', { text: 'Artist' }), artistInput, artistList),
        el('div', { class: 'field' }, el('label', { text: 'Track' }), trackInput, trackList)
      )
    )
  );
  artistInput.focus();
  refreshArtists();
}

/* ========== 画面: Writer検索 ========== */

async function screenSearchWriter() {
  const input = el('input', { type: 'text', placeholder: 'writer name…', autocapitalize: 'off', autocomplete: 'off' });
  const list = el('ul', { class: 'suggests' });

  const refresh = debounce(async () => {
    const items = await api('/api/suggest/writers', { q: input.value.trim() });
    list.replaceChildren(
      ...items.map((s) =>
        el('li', null, el('button', { type: 'button', text: s, onclick: () => { location.hash = writerLink(s); } }))
      )
    );
  }, 150);

  input.addEventListener('input', refresh);
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && input.value.trim()) location.hash = writerLink(input.value.trim());
  });

  setContent(
    searchModes('writer'),
    el('section', { class: 'panel' },
      el('h2', { text: 'Writer Search' }),
      el('div', { class: 'panel-body' }, el('div', { class: 'field' }, input, list))
    )
  );
  input.focus();
  refresh();
}

function searchModes(active) {
  return el('nav', { class: 'search-modes' },
    el('a', { href: '#/search/writer', class: active === 'writer' ? 'active' : '', text: 'Writer' }),
    el('a', { href: '#/search/track', class: active === 'track' ? 'active' : '', text: 'Song' })
  );
}

/* ========== 画面: Writer検索結果 ========== */

async function screenWriterResult(name) {
  showLoading();
  const d = await api('/api/search/writer', { name });

  if (!d.found) {
    setContent(
      searchModes('writer'),
      el('div', { class: 'empty', text: `"${name}" は見つかりませんでした` })
    );
    return;
  }

  // Writer Data
  const dl = el('dl', { class: 'kv' });
  const add = (k, v) => { if (v) dl.append(el('dt', { text: k }), el('dd', { text: v })); };
  add('Name', d.name);
  if (d.aliases.length) add('AKA', d.aliases.join(', '));
  const wd = d.writer_data;
  if (wd) {
    add('Real Name', wd.real_name);
    if (wd.birth_date) {
      const age = calcAge(wd.birth_date);
      add('Birth Date', age === null ? wd.birth_date : `${wd.birth_date} (${age})`);
    }
    add('Birth Place', wd.birth_place);
    add('Occupation', wd.occupation);
    add('Agency', wd.agency);
    add('Debut', wd.debut);
    add('Memo', wd.memo);
  }
  const writerBody = el('div', { class: 'panel-body' },
    wd || d.aliases.length ? dl : el('span', { class: 'faint', text: 'No writer data registered' })
  );
  const writerPanel = panel('Writer Data', null, writerBody);

  // Statistics
  const statTable = el('table', null,
    el('thead', null, el('tr', null,
      el('th', { text: 'Role' }), el('th', { class: 'num', text: 'Sum' }), el('th', { class: 'num', text: 'Rank' })
    )),
    el('tbody', null, d.stats.map((s) =>
      el('tr', null,
        el('td', { class: s.role === 'plays' ? 'stat-plays' : roleClass(s.role), text: s.role }),
        el('td', { class: 'num', text: String(s.count) }),
        el('td', { class: 'num', text: s.count > 0 ? String(s.rank) : '-' })
      )
    ))
  );
  const statsPanel = panel('Statistics', null, el('div', { class: 'table-wrap' }, statTable));

  // Yearly（TUIと同じく 2022–2026）
  const yearMap = new Map(d.yearly.map((y) => [y.year, y.count]));
  const years = [];
  for (let y = 2022; y <= 2026; y++) years.push(String(y));
  const max = Math.max(1, ...years.map((y) => yearMap.get(y) || 0));
  const bars = el('div', { class: 'bars' },
    years.map((y) => {
      const c = yearMap.get(y) || 0;
      return el('div', { class: 'bar-col' },
        el('span', { class: 'bar-val', text: String(c) }),
        el('div', { class: 'bar', style: `height:${(c / max) * 100}%` }),
        el('span', { class: 'bar-label', text: `'${y.slice(2)}` })
      );
    })
  );
  const yearlyPanel = panel('Yearly', null, el('div', { class: 'panel-body' }, bars));

  // 曲リスト
  const sorted = [...d.songs];
  const songsTable = dataTable(
    [
      { label: 'Artist' },
      { label: 'Track' },
      { label: 'Role', cls: 'nowrap' },
      { label: 'Date', cls: 'nowrap col-mid' },
      { label: 'Plays', cls: 'num nowrap' },
    ],
    sorted,
    (s) => [
      { text: s.artist, href: songLink(s.artist, s.track) },
      { text: s.track, cls: s.is_soty ? 'gold' : '', href: songLink(s.artist, s.track) },
      { text: s.role || '', cls: roleClass(s.role) },
      { text: s.date || '' },
      fmtPlays(s.plays),
    ]
  );

  // Instagram の埋め込みは開いたときだけここに入れる
  const igSlot = el('div', { class: 'ig-slot' });

  setContent(
    el('div', { class: 'song-head' },
      el('span', { class: 'label', text: 'Writer' }),
      el('span', { class: 'artist', text: d.name })
    ),
    el('div', { class: 'grid grid-3' }, writerPanel, statsPanel, yearlyPanel),
    igSlot,
    panel('Songs', d.songs.length, songsTable)
  );

  // Genius を引くので少し待つことがある。画面は先に出しておく
  api('/api/writer/instagram', { name: d.name })
    .then((r) => {
      if (!r.handle) return;
      dl.append(el('dt', { text: 'Instagram' }), el('dd', null, instagramControls(r.handle, igSlot)));
      writerBody.replaceChildren(dl);
    })
    .catch(() => {});
}

/* ========== 作家の Instagram ========== */

const IG_OPEN_KEY = 'kpop.instagramOpen';

/** 前回 Posts を開いたままにしていたか */
function instagramOpen() {
  try { return localStorage.getItem(IG_OPEN_KEY) === '1'; } catch (_) { return false; }
}

function setInstagramOpen(open) {
  try { localStorage.setItem(IG_OPEN_KEY, open ? '1' : '0'); } catch (_) {}
}

/**
 * Writer Data の Instagram 行: プロフィールへのリンクと、最近の投稿を開閉するボタン。
 * 埋め込みは開いたときに初めて作る（それまで instagram.com には何も送らない）
 */
function instagramControls(handle, slot) {
  const url = `https://www.instagram.com/${encodeURIComponent(handle)}/`;
  const toggle = el('button', { type: 'button', class: 'ig-toggle' });
  const render = (open) => {
    toggle.textContent = open ? '▾ Posts' : '▸ Posts';
    toggle.setAttribute('aria-expanded', String(open));
    if (open) slot.replaceChildren(instagramPanel(handle, url));
    else slot.replaceChildren();
  };
  toggle.addEventListener('click', () => {
    const open = toggle.getAttribute('aria-expanded') !== 'true';
    setInstagramOpen(open);
    render(open);
  });
  render(instagramOpen());
  return [
    // 列が狭いので、折り返すなら "_" "." のあとで（"@lyricist_" / "danke ↗"）
    el('a', { class: 'ig-link', href: url, target: '_blank', rel: 'noopener noreferrer' },
      `@${handle}`.split(/(?<=[_.])/).flatMap((part, i) => (i ? [el('wbr'), part] : [part])),
      ' ↗'
    ),
    ' ',
    toggle,
  ];
}

function instagramPanel(handle, url) {
  // 高さは埋め込みが知らせてくる（MEASURE）。届くまでは幅から見積もる（ヘッダー + 3×2 のグリッド）
  const frame = el('iframe', {
    class: 'ig-embed',
    src: `${url}embed/`,
    title: `@${handle} on Instagram`,
    scrolling: 'no',
    allowtransparency: 'true',
  });
  requestAnimationFrame(() => {
    const w = frame.clientWidth || 400;
    if (!frame.style.height) frame.style.height = `${Math.round((w * 2) / 3 + 190)}px`;
  });
  return panel('Instagram', null, el('div', { class: 'panel-body' }, frame), 'ig-panel');
}

// 埋め込み（instagram.com/<user>/embed/）は中身の高さを postMessage で知らせてくる。
// 公式の embed.js も同じものを見て iframe の高さを合わせている
window.addEventListener('message', (e) => {
  if (e.origin !== 'https://www.instagram.com') return;
  let msg;
  try { msg = typeof e.data === 'string' ? JSON.parse(e.data) : e.data; } catch (_) { return; }
  const h = msg && msg.type === 'MEASURE' && msg.details && msg.details.height;
  if (!(h > 0)) return;
  for (const frame of document.querySelectorAll('iframe.ig-embed')) {
    if (frame.contentWindow === e.source) frame.style.height = `${h}px`;
  }
});

/* ========== 画面: View ========== */

const VIEW_TABS = [
  ['log', 'Log'],
  ['credits', 'CreditData'],
  ['tracks', 'TrackData'],
  ['genres', 'Genre'],
  ['artists', 'ArtistData'],
  ['writers', 'WriterData'],
];

function viewTabs(active) {
  return el('nav', { class: 'chips' },
    VIEW_TABS.map(([key, label]) =>
      el('a', { href: `#/view/${key}`, class: active === key ? 'active' : '', text: label })
    )
  );
}

/** View > TrackData の並べ替え（{col, desc}）。画面を出ても残す */
let trackSort = null;
/** View > Genre の並べ替え */
let genreSort = null;

async function screenView(kind, filter) {
  showLoading();

  if (kind === 'log' || kind === 'credits') {
    const [rows, known] = await Promise.all([
      api(kind === 'log' ? '/api/view/log' : '/api/view/credits'),
      writerNames(),
    ]);
    setContent(
      viewTabs(kind),
      filterableTable({
        title: kind === 'log' ? 'Log (新しい順)' : 'CreditData',
        cols: [
          { label: 'Artist' },
          { label: 'Label', cls: 'col-lo' },
          { label: 'Date', cls: 'nowrap col-mid' },
          { label: 'Album', cls: 'col-lo' },
          { label: 'Track' },
          { label: 'Role', cls: 'nowrap' },
          { label: 'Name' },
          { label: 'Cnt', cls: 'num col-lo' },
        ],
        rows,
        cellsOf: (s) => [
          { text: s.artist, href: songLink(s.artist, s.track) },
          s.label || '',
          s.date || '',
          { text: s.album || '', cls: s.is_aoty ? 'gold' : '' },
          { text: s.track, cls: s.is_soty ? 'gold' : '', href: songLink(s.artist, s.track) },
          { text: s.role || '', cls: roleClass(s.role) },
          { text: s.name || '', href: s.name ? writerLink(s.name) : null, cls: known.has(s.name) ? 'known' : '' },
          s.count === null || s.count === undefined ? '' : String(s.count),
        ],
        textOf: (s) => [s.artist, s.label, s.date, s.album, s.track, s.role, s.name].join(' '),
      })
    );
    return;
  }

  if (kind === 'tracks') {
    const f = filter || 'all';
    const rows = await api('/api/view/tracks', { filter: f });
    // Artist は五十音順ではなく ArtistData で並べた順（既定の並び）
    const artistRank = new Map();
    for (const t of rows) if (!artistRank.has(t.artist)) artistRank.set(t.artist, artistRank.size);
    const chips = el('div', { class: 'chips' },
      [['all', 'All'], ['soty', 'SOTY'], ['aoty', 'AOTY']].map(([key, label]) =>
        el('a', {
          href: key === 'all' ? '#/view/tracks' : `#/view/tracks/${key}`,
          class: f === key ? 'active' : '',
          text: label,
        })
      )
    );
    setContent(
      viewTabs('tracks'),
      filterableTable({
        title: f === 'all' ? 'TrackData' : `TrackData [${f.toUpperCase()}]`,
        cols: [
          { label: 'Artist' },
          { label: 'Label', cls: 'col-lo' },
          { label: 'Date', cls: 'nowrap col-mid' },
          { label: 'Album', cls: 'col-lo' },
          { label: 'Track' },
          { label: 'Genre', cls: 'col-lo' },
          { label: 'Dur', cls: 'num nowrap' },
          { label: 'BPM', cls: 'num nowrap col-mid' },
          { label: 'Rel', cls: 'nowrap col-lo' },
          { label: 'Plays', cls: 'num nowrap' },
        ],
        rows,
        cellsOf: (t) => [
          { text: t.artist, href: songLink(t.artist, t.track) },
          t.label || '',
          t.date || '',
          { text: t.album || '', cls: t.is_aoty ? 'gold' : '' },
          { text: t.track, cls: t.is_soty ? 'gold' : '', href: songLink(t.artist, t.track) },
          { nodes: genreLinks(t.genres), cls: 'genre' },
          fmtDuration(t.duration),
          t.bpm || '',
          fmtRelease(t),
          fmtPlays(t.plays),
        ],
        textOf: (t) => [t.artist, t.label, t.date, t.album, t.track, fmtGenres(t.genres), t.bpm].join(' '),
        chips,
        // 並べ替えは All / SOTY / AOTY を切り替えてもそのまま（TUIと同じ）
        sort: {
          keys: [
            (t) => sortNum(artistRank.get(t.artist)),
            (t) => sortText(t.label),
            (t) => sortText(t.date),
            (t) => sortText(t.album),
            (t) => sortText(t.track),
            (t) => sortText(fmtGenres(t.genres)),
            (t) => (t.duration === null || t.duration === undefined ? null : sortNum(t.duration)),
            // MIXX など数値でないものは数値の後ろ
            (t) => (/^\d+$/.test(t.bpm || '') ? sortNum(+t.bpm) : sortText(t.bpm)),
            (t) => (t.is_title ? sortNum(0) : t.is_prerelease ? sortNum(1) : null),
            (t) => sortNum(t.plays || 0),
          ],
          state: trackSort,
          onChange: (state) => { trackSort = state; },
        },
      })
    );
    return;
  }

  if (kind === 'genres') {
    const rows = await api('/api/genres');
    // 時期・地域・種類は見るだけ（書くのはジャンルのページ）。並べ替え・絞り込みに使える
    const infoCols = GENRE_INFO_FIELDS.map(({ label }) => ({ label }));
    setContent(
      viewTabs('genres'),
      filterableTable({
        title: 'Genre',
        cols: [
          // 狭い画面でジャンル名が #Electro / nic のように切れないよう、最小幅を付ける（app.css の .genre-col）
          { label: 'Genre', cls: 'genre-col' },
          ...infoCols,
          { label: 'Songs', cls: 'num nowrap' },
          { label: 'Note', cls: 'nowrap col-mid' },
        ],
        rows,
        cellsOf: (g) => [
          { nodes: genreLinks([g.genre]), cls: 'genre' },
          ...GENRE_INFO_FIELDS.map(({ key }) => g[key] || ''),
          String(g.songs),
          g.has_note ? '✓' : '',
        ],
        textOf: (g) => [g.genre, ...GENRE_INFO_FIELDS.map(({ key }) => g[key] || '')].join(' '),
        sort: {
          keys: [
            (g) => sortText(g.genre),
            ...GENRE_INFO_FIELDS.map(({ key }) => (g) => sortText(g[key])),
            (g) => sortNum(g.songs),
            (g) => (g.has_note ? sortNum(0) : null),
          ],
          state: genreSort,
          onChange: (state) => { genreSort = state; },
        },
      })
    );
    return;
  }

  if (kind === 'artists') {
    const rows = await api('/api/view/artists');
    setContent(
      viewTabs('artists'),
      filterableTable({
        title: 'ArtistData',
        cols: [{ label: 'Artist' }, { label: 'Label' }, { label: 'Memo', cls: 'col-mid' }],
        rows,
        cellsOf: (a) => [a.artist, a.label || '', a.memo || ''],
        textOf: (a) => [a.artist, a.label, a.memo].join(' '),
      })
    );
    return;
  }

  if (kind === 'writers') {
    const rows = await api('/api/view/writers');
    setContent(
      viewTabs('writers'),
      filterableTable({
        title: 'WriterData',
        cols: [
          { label: 'Name' },
          { label: 'RealName', cls: 'col-mid' },
          { label: 'BirthDate', cls: 'nowrap col-lo' },
          { label: 'BirthPlace', cls: 'col-lo' },
          { label: 'Occupation', cls: 'col-lo' },
          { label: 'Agency', cls: 'col-lo' },
          { label: 'Debut', cls: 'col-lo' },
          { label: 'Memo', cls: 'col-lo' },
        ],
        rows,
        cellsOf: (w) => [
          { text: w.name, href: writerLink(w.name) },
          w.real_name || '',
          w.birth_date || '',
          w.birth_place || '',
          w.occupation || '',
          w.agency || '',
          w.debut || '',
          w.memo || '',
        ],
        textOf: (w) => [w.name, w.real_name, w.birth_place, w.occupation, w.agency, w.memo].join(' '),
      })
    );
    return;
  }

  setContent(viewTabs(''), el('div', { class: 'empty', text: 'Unknown view' }));
}

/* ========== 画面: Ranking > Writer ========== */

const RANKING_ROLES = ['lyricist', 'composer', 'arranger', 'writer'];

/** 並べ方と Role の絞り込み。画面を出ても残す（TUIと同じ） */
const rankingState = { by: 'songs', role: 'all' };

function rankingLink(by, role) {
  return `#/ranking/writer/${by}/${role}`;
}

async function screenRanking(by, role) {
  rankingState.by = by === 'plays' ? 'plays' : 'songs';
  rankingState.role = RANKING_ROLES.includes(role) ? role : 'all';
  const byPlays = rankingState.by === 'plays';

  showLoading();
  const rows = await api('/api/ranking/writers', {
    by: rankingState.by,
    role: rankingState.role === 'all' ? '' : rankingState.role,
  });

  const chip = (label, href, active) => el('a', { href, class: active ? 'active' : '', text: label });
  const chips = el('div', { class: 'chips' },
    chip('Songs', rankingLink('songs', rankingState.role), !byPlays),
    chip('Plays', rankingLink('plays', rankingState.role), byPlays),
    el('span', { class: 'chip-sep', text: '│' }),
    chip('All', rankingLink(rankingState.by, 'all'), rankingState.role === 'all'),
    RANKING_ROLES.map((r) => chip(r, rankingLink(rankingState.by, r), rankingState.role === r))
  );

  // 再生回数の順位は、1回も再生していなければ出さない
  const playsRank = (w) => (w.plays > 0 ? String(w.plays_rank) : '-');
  setContent(
    filterableTable({
      title: `Writers${rankingState.role === 'all' ? '' : ` [${rankingState.role}]`}`,
      cols: [
        { label: '#', cls: 'num nowrap' },
        { label: 'Writer' },
        { label: byPlays ? 'Songs' : 'Songs ▼', cls: `num nowrap ${byPlays ? '' : 'sorted'}` },
        { label: byPlays ? 'Plays ▼' : 'Plays', cls: `num nowrap ${byPlays ? 'sorted' : ''}` },
        // もう一方で並べたときの順位（曲数のわりによく聴いている作家などが分かる）
        { label: byPlays ? 'Songs #' : 'Plays #', cls: 'num nowrap col-mid' },
        { label: 'Top Track', cls: 'col-lo' },
        { label: 'Top Plays', cls: 'num nowrap col-lo' },
      ],
      rows,
      cellsOf: (w) => [
        byPlays ? playsRank(w) : String(w.songs_rank),
        { text: w.name, href: writerLink(w.name), cls: w.known ? 'known' : '' },
        String(w.songs),
        String(w.plays),
        byPlays ? String(w.songs_rank) : playsRank(w),
        w.top ? { text: `${w.top.artist} - ${w.top.track}`, href: songLink(w.top.artist, w.top.track) } : '',
        w.top ? String(w.top.plays) : '',
      ],
      textOf: (w) => w.name,
      chips,
    })
  );
}

/* ========== ルーティング ========== */

function debounce(fn, ms) {
  let t;
  return (...args) => {
    clearTimeout(t);
    t = setTimeout(() => fn(...args), ms);
  };
}

function markTab(name) {
  document.querySelectorAll('.tabs a').forEach((a) => {
    a.classList.toggle('active', a.dataset.tab === name);
  });
}

async function route() {
  const hash = location.hash.replace(/^#/, '') || '/';
  const parts = hash.split('/').filter(Boolean).map(decodeURIComponent);

  try {
    if (parts.length === 0) {
      markTab('home');
      await screenHome();
    } else if (parts[0] === 'search') {
      markTab('search');
      if (parts[1] === 'track') await screenSearchTrack();
      else await screenSearchWriter();
    } else if (parts[0] === 'writer') {
      markTab('search');
      await screenWriterResult(parts[1] || '');
    } else if (parts[0] === 'song') {
      markTab('search');
      showLoading();
      const d = await api('/api/search/track', { artist: parts[1] || '', track: parts[2] || '' });
      renderSongDetail(d, null);
    } else if (parts[0] === 'genre') {
      markTab('view');
      await screenGenre(parts[1] || '');
    } else if (parts[0] === 'view') {
      markTab('view');
      await screenView(parts[1] || 'log', parts[2]);
    } else if (parts[0] === 'ranking') {
      markTab('ranking');
      // #/ranking だけなら前回の並べ方・絞り込みで
      if (parts.length < 4) await screenRanking(rankingState.by, rankingState.role);
      else await screenRanking(parts[2], parts[3]);
    } else {
      markTab('home');
      await screenHome();
    }
    window.scrollTo(0, 0);
  } catch (e) {
    showError(e);
  }
}

window.addEventListener('hashchange', route);
route();
