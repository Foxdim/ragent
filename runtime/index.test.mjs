import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const CLI = path.join(path.dirname(fileURLToPath(import.meta.url)), 'index.mjs');

function run(args, input, cwd) {
  return execFileSync(process.execPath, [CLI, ...args], {
    input,
    cwd,
    encoding: 'utf8',
    timeout: 10 * 60_000,
    stdio: ['pipe', 'pipe', 'pipe'],
  });
}

function makeWorkspace() {
  const ws = fs.mkdtempSync(path.join(os.tmpdir(), 'ragent-ws-'));
  fs.mkdirSync(path.join(ws, 'src'));
  fs.writeFileSync(
    path.join(ws, 'src', 'main.rs'),
    Array.from({ length: 60 }, (_, i) => `fn f${i}() { println!("merhaba dünya ${i}"); }`).join('\n')
  );
  fs.writeFileSync(path.join(ws, 'src', 'notes.txt'), 'kullanıcı adı ve şifre doğrulama fonksiyonu burada tanımlı\n'.repeat(3));
  fs.symlinkSync('/etc/passwd', path.join(ws, 'link.txt'));
  fs.symlinkSync('/etc', path.join(ws, 'extdir'));
  fs.writeFileSync(path.join(ws, '.env'), 'API_KEY=gizli');
  fs.writeFileSync(path.join(ws, 'passwords.txt'), 's1\ns2');
  fs.mkdirSync(path.join(ws, '.ragent'));
  fs.writeFileSync(path.join(ws, '.ragent', 'index.db'), 'eski');
  fs.mkdirSync(path.join(ws, 'node_modules'));
  fs.writeFileSync(path.join(ws, 'node_modules', 'x.js'), 'export const x = 1;');
  return ws;
}

test('setup, index, search ve SQLite kalıcılığı gerçek model ile çalışır', { timeout: 10 * 60_000 }, () => {
  const ws = makeWorkspace();
  const files = ['src/main.rs', 'src/notes.txt', 'link.txt', 'extdir/hosts', '.env', 'passwords.txt', '../etc/passwd'];

  const setup = run(['setup'], '', ws);
  assert.match(setup, /Duman testi başarılı/);

  const idx = run(['index'], JSON.stringify({ files }), ws);
  assert.match(idx, /İndeksleme tamam/);
  assert.match(idx, /2 dosya işlendi/);
  assert.match(idx, /Tree-sitter: 1 dosya/);
  assert.match(idx, /5 dosya atlandı/);

  assert.ok(fs.existsSync(path.join(ws, '.ragent', 'index.db')), 'index.db workspace içinde oluşmalı');

  const again = run(['index'], JSON.stringify({ files }), ws);
  assert.match(again, /2 dosya yeniden kullanıldı/);

  const out = run(['search'], JSON.stringify({ files, query: 'println ile ekrana yazan fonksiyonlar' }), ws);
  assert.match(out, /src\/main\.rs:\d+/);
  assert.ok(!out.includes('.env'));
  assert.ok(!out.includes('passwords'));
  assert.ok(!out.includes('/etc/passwd'));

  const kw = run(['search_code'], JSON.stringify({ files, query: 'şifre doğrulama', topK: 1 }), ws);
  assert.match(kw, /en ilgili 1 sonuç/);
  assert.match(kw, /notes\.txt/);

  fs.rmSync(ws, { recursive: true, force: true });
});

test('içerik değişimi ve silinen dosyalar SQLite üzerinde incremental güncellenir', { timeout: 10 * 60_000 }, () => {
  const ws = makeWorkspace();
  fs.rmSync(path.join(ws, '.ragent'), { recursive: true, force: true });
  const files = ['src/main.rs', 'src/notes.txt'];

  const first = run(['index'], JSON.stringify({ files }), ws);
  assert.match(first, /2 dosya işlendi/);
  assert.ok(fs.existsSync(path.join(ws, '.ragent', 'index.db')));

  fs.writeFileSync(path.join(ws, 'src', 'main.rs'), 'fn yeni() { println!("değişti"); }\n');
  const upd = run(['index'], JSON.stringify({ files }), ws);
  assert.match(upd, /1 dosya işlendi/);
  assert.match(upd, /1 dosya yeniden kullanıldı/);

  const gone = run(['index'], JSON.stringify({ files: ['src/notes.txt'] }), ws);
  assert.match(gone, /1 eski kayıt silindi/);

  const out = run(['search'], JSON.stringify({ files: ['src/notes.txt'], query: 'kullanıcı adı doğrulama' }), ws);
  assert.match(out, /notes\.txt/);
  assert.ok(!out.includes('main.rs'));

  fs.rmSync(ws, { recursive: true, force: true });
});

test('git worktree içinde çalışınca veritabanı ana deposun kökünde tutulur', { timeout: 10 * 60_000 }, () => {
  const base = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'ragent-git-')));
  const main = path.join(base, 'main');
  fs.mkdirSync(main);
  execFileSync('git', ['init', '-q'], { cwd: main });
  fs.writeFileSync(path.join(main, 'app.py'), 'def selam():\n    return "merhaba"\n');
  execFileSync('git', ['add', '.'], { cwd: main });
  execFileSync('git', ['-c', 'user.email=t@t', '-c', 'user.name=t', 'commit', '-qm', 'init'], { cwd: main });
  const wt = path.join(base, 'wt');
  execFileSync('git', ['worktree', 'add', '-q', '-b', 'feat', wt], { cwd: main });
  fs.writeFileSync(path.join(wt, 'app.py'), 'def selam():\n    return "selam dünya"\n');

  const out = run(['index'], JSON.stringify({ files: ['app.py'] }), wt);
  assert.match(out, /İndeksleme tamam/);
  assert.ok(fs.existsSync(path.join(main, '.ragent', 'index.db')), 'db ana depo kökünde olmalı');
  assert.ok(!fs.existsSync(path.join(wt, '.ragent', 'index.db')), 'worktree kökünde db açılmamalı');

  fs.rmSync(base, { recursive: true, force: true });
});

test('geçersiz komut sıfır olmayan çıkış kodu döner', () => {
  assert.throws(() => execFileSync(process.execPath, [CLI, 'bogus'], { encoding: 'utf8', stdio: ['pipe', 'pipe', 'pipe'] }), (e) => e.status !== 0);
});
