import fs from 'node:fs';
import path from 'node:path';
import { homedir } from 'node:os';
import crypto from 'node:crypto';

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
const BATCH = 8;
const TOP_K = 8;
const SNIPPET_LINES = 12;

const SECRET_RE = /(^|\.)(env|pem|key|p12|pfx|keystore)(\..*)?$|^id_(rsa|ed25519|ecdsa|dsa)|password|secret|credential|^\.npmrc$|^\.pypirc$|^\.aws$/i;
const BINARY_RE = /(?:\0|[^\u0009\u000a\u000d\u0020-\u007e\u00a0-\u{10ffff}])/u;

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

function workspaceDir() {
  const ws = fs.realpathSync(process.cwd());
  const hash = crypto.createHash('sha1').update(ws).digest('hex').slice(0, 16);
  const dir = path.join(HOME_CACHE, 'workspaces', hash);
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  return { ws, dir };
}

function loadJson(file, fallback) {
  try {
    return JSON.parse(fs.readFileSync(file, 'utf8'));
  } catch {
    return fallback;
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
  for (let i = 0; i < texts.length; i += BATCH) {
    const out = await extractor(texts.slice(i, i + BATCH), { pooling: 'mean', normalize: true });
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

function isSkipped(rel) {
  if (!rel || path.isAbsolute(rel) || rel.split(/[\\/]/).includes('..')) return true;
  return rel.split(/[\\/]/).some((part) => !part || part === '.git' || SECRET_RE.test(part));
}

async function buildIndex(extractor, files) {
  const { ws, dir } = workspaceDir();
  const indexFile = path.join(dir, 'index.json');
  const index = loadJson(indexFile, {});
  const next = {};
  const wanted = new Set();
  let indexed = 0, reused = 0, skipped = 0, chunks = 0, truncated = false;

  for (const rel of files.slice(0, MAX_FILES)) {
    if (isSkipped(rel)) { skipped++; continue; }
    const abs = path.resolve(ws, rel);
    let st;
    let real;
    try {
      st = fs.lstatSync(abs);
      real = fs.realpathSync(abs);
    } catch { skipped++; continue; }
    if (st.isSymbolicLink() || !st.isFile() || st.size > MAX_FILE_BYTES || !real.startsWith(ws + path.sep)) { skipped++; continue; }
    if (wanted.has(rel) || chunks >= MAX_TOTAL_CHUNKS) { truncated = true; continue; }
    wanted.add(rel);
    let text;
    try {
      text = fs.readFileSync(abs, 'utf8');
    } catch { skipped++; continue; }
    if (text.length > MAX_FILE_CHARS || BINARY_RE.test(text)) { skipped++; continue; }
    const hash = sha1(text);
    const prev = index[rel];
    if (prev && prev.hash === hash && prev.chunks?.length) {
      next[rel] = prev;
      chunks += prev.chunks.length;
      reused++;
      continue;
    }
    const fileChunks = chunkText(text);
    if (!fileChunks.length) continue;
    chunks += fileChunks.length;
    const vecs = await embed(extractor, fileChunks.map((c) => c.text));
    next[rel] = { hash, chunks: fileChunks, vecs };
    indexed++;
  }

  fs.writeFileSync(indexFile, JSON.stringify(next), { mode: 0o600 });
  const deleted = Object.keys(index).filter((k) => !(k in next)).length;
  return { indexed, reused, skipped, chunks, deleted, truncated, total: Object.keys(next).length };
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

async function cmdIndex() {
  const input = JSON.parse(await readStdin());
  if (!Array.isArray(input.files)) fail('stdin JSON içinde "files" dizisi gerekli');
  const extractor = await getExtractor();
  const r = await buildIndex(extractor, input.files);
  console.log(`İndeksleme tamam: ${r.indexed} dosya işlendi, ${r.reused} dosya yeniden kullanıldı, ${r.skipped} dosya atlandı.`);
  console.log(`Toplam ${r.total} dosya, ${r.chunks} parça saklanıyor (${r.deleted} eski kayıt silindi).`);
  if (r.truncated) console.log('Uyarı: dosya/parça sınırlarına ulaşıldı, bazı dosyalar atlandı.');
}

function dot(a, b) {
  let s = 0;
  for (let i = 0; i < a.length; i++) s += a[i] * b[i];
  return s;
}

async function cmdSearch() {
  const input = JSON.parse(await readStdin());
  if (!Array.isArray(input.files) || typeof input.query !== 'string' || !input.query.trim()) {
    fail('stdin JSON içinde "files" dizisi ve "query" metni gerekli');
  }
  const extractor = await getExtractor();
  await buildIndex(extractor, input.files);
  const { dir } = workspaceDir();
  const index = loadJson(path.join(dir, 'index.json'), {});
  const entries = Object.entries(index);
  if (!entries.length) {
    console.log('İndeks boş; arama yapılacak parça yok.');
    return;
  }
  const [qv] = await embed(extractor, [input.query.trim()]);
  const scored = [];
  for (const [rel, rec] of entries) {
    rec.chunks.forEach((c, i) => scored.push({ rel, c, score: dot(qv, rec.vecs[i]) }));
  }
  scored.sort((a, b) => b.score - a.score);
  const top = scored.slice(0, TOP_K);
  console.log(`Sorgu: ${input.query.trim()}`);
  console.log(`${scored.length} parça içinde en ilgili ${top.length} sonuç:\n`);
  for (const { rel, c, score } of top) {
    const snippet = c.text.split('\n').slice(0, SNIPPET_LINES).join('\n');
    console.log(`--- ${rel}:${c.startLine} (skor ${score.toFixed(3)})`);
    console.log(snippet);
    console.log('');
  }
}

const cmd = process.argv[2];
try {
  if (cmd === 'setup') await cmdSetup();
  else if (cmd === 'index') await cmdIndex();
  else if (cmd === 'search') await cmdSearch();
  else fail(`geçersiz komut: ${cmd ?? '(boş)'} — kullanış: index.mjs setup|index|search`);
} catch (err) {
  fail(err?.message ? String(err.message) : String(err));
}