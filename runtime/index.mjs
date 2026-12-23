import fs from 'node:fs';
import path from 'node:path';
import { homedir } from 'node:os';
import crypto from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { createRequire } from 'node:module';

process.removeAllListeners('warning');
const require = createRequire(import.meta.url);

const MODEL_ID = 'hotchpotch/bekko-embedding-v1-a8m';
const REVISION = 'c721113d59a1d91b447450324f51c4b3332c924a';
const DIM = 384;
const HOME_CACHE = path.join(homedir(), '.ragent');
const HF_CACHE = path.join(HOME_CACHE, 'hf');

const MAX_FILE_BYTES = 512 * 1024;
const MAX_FILE_CHARS = 200_000;
const CHUNK_LINES = 40;
const CHUNK_OVERLAP = 5;
const CHUNK_MAX_CHARS = 4000;
const MAX_CHUNKS_PER_FILE = 200;
const MAX_FILES = 2000;
const MAX_TOTAL_CHUNKS = 20000;
let batchSize = 8;
let topK = 8;
let sharedRoot;
const SNIPPET_LINES = 12;

const SECRET_RE = /(^|\.)(env|pem|key|p12|pfx|keystore)(\..*)?$|^id_(rsa|ed25519|ecdsa|dsa)|password|secret|credential|^\.npmrc$|^\.pypirc$|^\.aws$/i;
const BINARY_RE = /(?:\0|[^\u0009\u000a\u000d\u0020-\u007e\u00a0-\u{10ffff}])/u;
const IGNORED_DIRS = new Set(['.git', '.ragent', 'node_modules', 'target', 'dist', 'build', 'vendor', 'coverage', '__pycache__', 'venv', '.venv']);

const TS_LANGS = {
  '.js': 'javascript', '.mjs': 'javascript', '.cjs': 'javascript',
  '.jsx': 'javascript',
  '.ts': 'typescript', '.tsx': 'tsx',
  '.rs': 'rust', '.py': 'python', '.go': 'go', '.java': 'java',
  '.c': 'c', '.h': 'c', '.cpp': 'cpp', '.hpp': 'cpp', '.cc': 'cpp',
  '.rb': 'ruby', '.php': 'php', '.html': 'html', '.css': 'css',
  '.scss': 'scss', '.sql': 'sql', '.sh': 'bash', '.lua': 'lua',
  '.kt': 'kotlin', '.swift': 'swift', '.dart': 'dart', '.ex': 'elixir',
  '.scala': 'scala', '.cs': 'c_sharp',
};

function fail(msg) {
  console.error(`HATA: ${msg}`);
  process.exit(1);
}

function readStdin() {
  return new Promise((resolve, reject) => {
    let data = '';
    process.stdin.setEncoding('utf8');
    process.stdin.on('data', (c) => (data += c));
    process.stdin.on('end', () => resolve(data));
    process.stdin.on('error', reject);
  });
}

function sha1(text) {
  return crypto.createHash('sha1').update(text).digest('hex');
}

function mainGitRoot(ws) {
  const dotGit = path.join(ws, '.git');
  let st;
  try {
    st = fs.lstatSync(dotGit);
  } catch {
    return ws;
  }
  if (st.isDirectory()) return ws;
  if (!st.isFile()) return ws;
  try {
    const content = fs.readFileSync(dotGit, 'utf8');
    const m = content.match(/^gitdir:\s*(.+)\s*$/m);
    if (!m) return ws;
    let gitdir = path.resolve(ws, m[1].trim());
    try {
      const commondir = fs.readFileSync(path.join(gitdir, 'commondir'), 'utf8').trim();
      gitdir = path.resolve(gitdir, commondir);
    } catch {
      return ws;
    }
    const root = path.resolve(gitdir, '..');
    if (root !== ws && fs.existsSync(path.join(root, '.git')) && fs.statSync(path.join(root, '.git')).isDirectory()) return root;
  } catch {}
  return ws;
}

function workspaceDir() {
  const ws = fs.realpathSync(process.cwd());
  return { ws, root: sharedRoot ?? mainGitRoot(ws) };
}

function openDb(root) {
  const dir = path.join(root, '.ragent');
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  const dbPath = path.join(dir, 'index.db');
  for (const file of [dir, dbPath, dbPath+'-wal', dbPath+'-shm', dbPath+'-journal']) {
    if (fs.lstatSync(file, {throwIfNoEntry:false})?.isSymbolicLink()) throw Error('Geçersiz indeks yolu');
  }
  let db;
  try {
    db = new DatabaseSync(dbPath);
    db.exec('SELECT count(*) FROM sqlite_master');
  } catch (error) {
    db?.close();
    if (![11, 26].includes(error.errcode)) throw error;
    try { fs.rmSync(dbPath, { force: true }); } catch {}
    try { fs.rmSync(dbPath + '-wal', { force: true }); fs.rmSync(dbPath + '-shm', { force: true }); } catch {}
    db = new DatabaseSync(dbPath);
  }
  db.exec(`
    PRAGMA busy_timeout = 10000;
    PRAGMA journal_mode = WAL;
    PRAGMA foreign_keys = ON;
    CREATE TABLE IF NOT EXISTS files (
      path TEXT PRIMARY KEY,
      hash TEXT NOT NULL,
      mtime REAL NOT NULL DEFAULT 0,
      size INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE IF NOT EXISTS chunks (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      file_path TEXT NOT NULL REFERENCES files(path) ON DELETE CASCADE,
      start_line INTEGER NOT NULL,
      end_line INTEGER NOT NULL,
      text TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS idx_chunks_file ON chunks(file_path);
    CREATE TABLE IF NOT EXISTS vectors (
      chunk_id INTEGER PRIMARY KEY REFERENCES chunks(id) ON DELETE CASCADE,
      dim INTEGER NOT NULL,
      vec TEXT NOT NULL
    );
    CREATE VIRTUAL TABLE IF NOT EXISTS chunks_fts USING fts5(text, content='chunks', content_rowid='id');
    CREATE TRIGGER IF NOT EXISTS chunks_ai AFTER INSERT ON chunks BEGIN
      INSERT INTO chunks_fts(rowid, text) VALUES (new.id, new.text);
    END;
    CREATE TRIGGER IF NOT EXISTS chunks_ad AFTER DELETE ON chunks BEGIN
      INSERT INTO chunks_fts(chunks_fts, rowid, text) VALUES ('delete', old.id, old.text);
    END;
  `);
  return db;
}

function dbFileHash(db, rel) {
  const row = db.prepare('SELECT hash FROM files WHERE path = ?').get(rel);
  return row ? row.hash : null;
}

function dbRemoveFile(db, rel) {
  db.prepare('DELETE FROM chunks WHERE file_path = ?').run(rel);
  db.prepare('DELETE FROM files WHERE path = ?').run(rel);
}

function dbInsert(db, rel, hash, st, chunks, vecs) {
  db.prepare(
    'INSERT INTO files(path, hash, mtime, size) VALUES(?,?,?,?) ON CONFLICT(path) DO UPDATE SET hash=excluded.hash, mtime=excluded.mtime, size=excluded.size'
  ).run(rel, hash, st.mtimeMs, st.size);
  db.prepare('DELETE FROM chunks WHERE file_path = ?').run(rel);
  const insChunk = db.prepare('INSERT INTO chunks(file_path, start_line, end_line, text) VALUES(?,?,?,?)');
  const insVec = db.prepare('INSERT INTO vectors(chunk_id, dim, vec) VALUES(?,?,?)');
  chunks.forEach((c, i) => {
    const r = insChunk.run(rel, c.startLine, c.endLine, c.text);
    const vec = vecs[i];
    if (vec) insVec.run(Number(r.lastInsertRowid), vec.length, JSON.stringify(vec));
  });
}

function dbSearchFts(db, terms) {
  try {
    const rows = db
      .prepare(
        `SELECT c.file_path AS rel, c.start_line, c.text, bm25(chunks_fts) AS score
         FROM chunks_fts JOIN chunks c ON c.id = chunks_fts.rowid
         WHERE chunks_fts MATCH ? ORDER BY score LIMIT ?`
      )
      .all(terms, topK * 4);
    return rows;
  } catch {
    return [];
  }
}

async function getExtractor() {
  const { pipeline, env } = await import('@huggingface/transformers');
  env.cacheDir = HF_CACHE;
  return pipeline('feature-extraction', MODEL_ID, {
    device: 'cpu',
    dtype: 'fp32',
    revision: REVISION,
    cache_dir: HF_CACHE,
  });
}

function meanPool(out) {
  const d = out.dims;
  if (!d) return out;
  let data = out.data;
  if (d.length === 2) {
    const cols = d[1];
    const pooled = new Array(cols).fill(0);
    for (let i = 0; i < data.length; i++) pooled[i % cols] += data[i];
    data = pooled;
  }
  let norm = 0;
  for (const v of data) norm += v * v;
  norm = Math.sqrt(norm) || 1;
  return Array.from(data, (v) => v / norm);
}

async function embed(extractor, texts) {
  const vecs = [];
  for (let i = 0; i < texts.length; i += batchSize) {
    const out = await extractor(texts.slice(i, i + batchSize), { pooling: 'mean', normalize: true });
    const last = out.dims[out.dims.length - 1];
    if (last !== DIM) fail(`beklenmeyen vektör boyutu: ${out.dims}`);
    const rows = out.dims.length === 2 ? out.tolist() : [out.tolist()];
    for (const row of rows) vecs.push(meanPool(row));
  }
  return vecs;
}

function chunkText(text) {
  const lines = text.split(/\r?\n/);
  const chunks = [];
  let start = 0;
  while (start < lines.length && chunks.length < MAX_CHUNKS_PER_FILE) {
    let end = Math.min(start + CHUNK_LINES, lines.length);
    let chars = lines.slice(start, end).reduce((n, l) => n + l.length + 1, 0);
    while (end - start > 1 && chars > CHUNK_MAX_CHARS) {
      end--;
      chars = lines.slice(start, end).reduce((n, l) => n + l.length + 1, 0);
    }
    const body = lines.slice(start, end).join('\n').slice(0, CHUNK_MAX_CHARS);
    if (body.trim()) chunks.push({ startLine: start + 1, endLine: end, text: body });
    if (end >= lines.length) break;
    start = Math.max(end - CHUNK_OVERLAP, start + 1);
  }
  return chunks;
}

let tsParser = null;
let tsTried = false;

async function getTsParser() {
  if (tsTried) return tsParser;
  tsTried = true;
  try {
    const wsMod = await import('web-tree-sitter');
    const { Parser, Language } = wsMod.default ?? wsMod;
    let wasmDir = null;
    try {
      const pkgPath = require.resolve('tree-sitter-wasms/package.json');
      wasmDir = path.join(path.dirname(pkgPath), 'out');
      if (!fs.existsSync(wasmDir)) wasmDir = null;
    } catch {}
    if (!wasmDir) {
      console.error('UYARI: tree-sitter WASM bulunamadı; satır penceresi parçalama kullanılacak.');
      return null;
    }
    await Parser.init();
    const parser = new Parser();
    parser._languages = {};
    for (const [ext, lang] of Object.entries(TS_LANGS)) {
      try {
        const wasmPath = path.join(wasmDir, `tree-sitter-${lang}.wasm`);
        if (!fs.existsSync(wasmPath)) continue;
        const language = await Language.load(fs.readFileSync(wasmPath));
        parser._languages[ext] = language;
      } catch {}
    }
    tsParser = parser;
    return tsParser;
  } catch {
    console.error('UYARI: tree-sitter yüklenemedi; satır penceresi parçalama kullanılacak.');
    return null;
  }
}

function tsChunk(rel, text) {
  const ext = path.extname(rel).toLowerCase();
  const language = tsParser?._languages?.[ext];
  if (!language) return null;
  try {
    tsParser.setLanguage(language);
    const tree = tsParser.parse(text);
    const root = tree.rootNode;
    const chunks = [];
    let i = 0;
    while (i < root.namedChildCount && chunks.length < MAX_CHUNKS_PER_FILE) {
      let startNode = root.namedChild(i);
      let endIdx = startNode.endIndex;
      let j = i + 1;
      while (j < root.namedChildCount) {
        const next = root.namedChild(j);
        if (next.endIndex - startNode.startIndex > CHUNK_MAX_CHARS) break;
        endIdx = next.endIndex;
        j++;
      }
      const startLine = text.slice(0, startNode.startIndex).split('\n').length;
      const endLine = text.slice(0, endIdx).split('\n').length;
      const body = text.slice(startNode.startIndex, endIdx);
      if (body.length > CHUNK_MAX_CHARS) {
        for (const part of chunkText(body)) {
          chunks.push({ startLine: startLine + part.startLine - 1, endLine: startLine + part.endLine - 1, text: part.text });
        }
      } else if (body.trim()) chunks.push({ startLine, endLine, text: body });
      i = j;
    }
    tree.delete?.();
    return chunks.length ? chunks : null;
  } catch {
    return null;
  }
}

function isSkipped(rel) {
  if (!rel || path.isAbsolute(rel) || rel.split(/[\\/]/).includes('..')) return true;
  return rel.split(/[\\/]/).some((part) => !part || IGNORED_DIRS.has(part) || SECRET_RE.test(part));
}

async function buildIndex(extractor, files) {
  const { ws, root } = workspaceDir();
  const db = openDb(root);
  const next = new Set();
  let indexed = 0, reused = 0, skipped = 0, deleted = 0, truncated = files.length > MAX_FILES;
  let chunks = 0, astFiles = 0;

  const seen = new Set();
  for (const rel of files.slice(0, MAX_FILES)) {
    if (seen.has(rel)) continue;
    seen.add(rel);
    if (isSkipped(rel)) { skipped++; continue; }
    const abs = path.resolve(ws, rel);
    let st;
    let real;
    try {
      st = fs.lstatSync(abs);
      real = fs.realpathSync(abs);
    } catch { skipped++; continue; }
    if (st.isSymbolicLink() || !st.isFile() || st.size > MAX_FILE_BYTES || !real.startsWith(ws + path.sep)) { skipped++; continue; }
    if (chunks >= MAX_TOTAL_CHUNKS) { truncated = true; continue; }
    let text;
    try {
      text = fs.readFileSync(abs, 'utf8');
    } catch { skipped++; continue; }
    if (text.length > MAX_FILE_CHARS || BINARY_RE.test(text)) { skipped++; continue; }
    next.add(rel);
    const ast = Boolean(tsParser?._languages?.[path.extname(rel).toLowerCase()]);
    const hash = sha1(`${MODEL_ID}:${REVISION}:${DIM}:${ast ? 'ast:' : 'lines:'}` + text);
    if (dbFileHash(db, rel) === hash) {
      const row = db.prepare('SELECT COUNT(*) AS n FROM chunks WHERE file_path = ?').get(rel);
      chunks += Number(row.n);
      reused++;
      continue;
    }
    const parsed = tsChunk(rel, text);
    if (parsed) astFiles++;
    const fileChunks = parsed ?? chunkText(text);
    if (!fileChunks.length) { next.delete(rel); continue; }
    if (chunks + fileChunks.length > MAX_TOTAL_CHUNKS) { next.delete(rel); truncated = true; continue; }
    const vecs = await embed(extractor, fileChunks.map((c) => c.text));
    dbInsert(db, rel, hash, st, fileChunks, vecs);
    chunks += fileChunks.length;
    indexed++;
  }

  for (const row of db.prepare('SELECT path FROM files').all()) {
    if (!next.has(row.path)) {
      dbRemoveFile(db, row.path);
      deleted++;
    }
  }

  const totalFiles = Number(db.prepare('SELECT COUNT(*) AS n FROM files').get().n);
  db.close();
  return { indexed, reused, skipped, chunks, deleted, truncated, astFiles, total: totalFiles };
}

function dot(a, b) {
  let s = 0;
  const n = Math.min(a.length, b.length);
  for (let i = 0; i < n; i++) s += a[i] * b[i];
  return s;
}

async function cmdSetup() {
  fs.mkdirSync(HF_CACHE, { recursive: true, mode: 0o700 });
  console.log(`Model indiriliyor/yükleniyor: ${MODEL_ID} (rev ${REVISION.slice(0, 8)})`);
  const extractor = await getExtractor();
  const out = await extractor('ragent duman testi', { pooling: 'mean', normalize: true });
  const vec = meanPool(Array.isArray(out) ? out : out.tolist()[0]);
  if (vec.length !== DIM) fail(`smoke test başarısız, boyut ${vec.length}`);
  console.log(`Duman testi başarılı: ${DIM} boyut, L2 norm=1.`);
  console.log(`Önbellek dizini: ${HOME_CACHE}`);
}

async function indexInput() {
  const input = JSON.parse(await readStdin());
  if (Number.isInteger(input.batch)) batchSize = Math.max(1, Math.min(32, input.batch));
  if (Number.isInteger(input.topK)) topK = Math.max(1, Math.min(10, input.topK));
  if (input.root) sharedRoot = fs.realpathSync(input.root);
  return input;
}

async function cmdIndex() {
  const input = await indexInput();
  if (!Array.isArray(input.files)) fail('stdin JSON içinde "files" dizisi gerekli');
  const extractor = await getExtractor();
  await getTsParser();
  const r = await buildIndex(extractor, input.files);
  console.log(`İndeksleme tamam: ${r.indexed} dosya işlendi, ${r.reused} dosya yeniden kullanıldı, ${r.skipped} dosya atlandı.`);
  console.log(`Tree-sitter: ${r.astFiles} dosya ayrıştırıldı.`);
  console.log(`Toplam ${r.total} dosya, ${r.chunks} parça saklanıyor (${r.deleted} eski kayıt silindi).`);
  if (r.truncated) console.log('Uyarı: dosya/parça sınırlarına ulaşıldı, bazı dosyalar atlandı.');
}

async function cmdSearch() {
  const input = await indexInput();
  if (!Array.isArray(input.files) || typeof input.query !== 'string' || !input.query.trim()) {
    fail('stdin JSON içinde "files" dizisi ve "query" metni gerekli');
  }
  const query = input.query.trim();
  const extractor = await getExtractor();
  await getTsParser();
  await buildIndex(extractor, input.files);

  const { root } = workspaceDir();
  const db = openDb(root);
  const rows = db
    .prepare('SELECT c.id, c.file_path, c.start_line, c.text, v.vec FROM chunks c JOIN vectors v ON v.chunk_id = c.id')
    .all();
  if (!rows.length) {
    db.close();
    console.log('İndeks boş; arama yapılacak parça yok.');
    return;
  }

  const [qv] = await embed(extractor, [query]);
  const scored = [];
  for (const row of rows) {
    let vec;
    try {
      vec = JSON.parse(row.vec);
    } catch {
      continue;
    }
    scored.push({ rel: row.file_path, startLine: row.start_line, text: row.text, score: dot(qv, vec) });
  }
  scored.sort((a, b) => b.score - a.score);

  const terms = query.split(/\s+/).filter(Boolean).map((t) => `"${t.replace(/"/g, '""')}"`).join(' ');
  const ftsRows = cmd === 'search_code' ? dbSearchFts(db, terms) : [];
  db.close();
  const ftsByChunk = new Map();
  ftsRows.forEach((row, i) => ftsByChunk.set(`${row.rel}:${row.start_line}`, 1 / (i + 1)));

  const combined = scored.map((s) => {
    const kw = ftsByChunk.get(`${s.rel}:${s.startLine}`) ?? 0;
    return { ...s, combined: s.score + kw };
  });
  combined.sort((a, b) => b.combined - a.combined);
  const top = combined.slice(0, topK);

  console.log(`Sorgu: ${query}`);
  console.log(`${scored.length} parça içinde en ilgili ${top.length} sonuç:\n`);
  for (const s of top) {
    const snippet = s.text.split('\n').slice(0, SNIPPET_LINES).join('\n');
    console.log(`--- ${s.rel}:${s.startLine} (skor ${s.combined.toFixed(3)})`);
    console.log(snippet);
    console.log('');
  }
}

const cmd = process.argv[2];
try {
  if (cmd === 'setup') await cmdSetup();
  else if (cmd === 'index') await cmdIndex();
  else if (cmd === 'search' || cmd === 'search_code') await cmdSearch();
  else fail(`geçersiz komut: ${cmd ?? '(boş)'} — kullanış: index.mjs setup|index|search|search_code`);
} catch (err) {
  fail(err?.message ? String(err.message) : String(err));
}
