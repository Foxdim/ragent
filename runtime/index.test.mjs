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

test('setup, index ve search gerçek model ile çalışır', { timeout: 10 * 60_000 }, () => {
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

  const setup = run(['setup'], '', ws);
  assert.match(setup, /Duman testi başarılı/);

  const files = ['src/main.rs', 'src/notes.txt', 'link.txt', 'extdir/hosts', '.env', 'passwords.txt', '../etc/passwd'];
  const idx = run(['index'], JSON.stringify({ files }), ws);
  assert.match(idx, /İndeksleme tamam/);
  assert.match(idx, /2 dosya işlendi/);
  assert.match(idx, /5 dosya atlandı/);

  const out = run(['search'], JSON.stringify({ files, query: 'println ile ekrana yazan fonksiyonlar' }), ws);
  assert.match(out, /src\/main\.rs:\d+/);
  assert.ok(!out.includes('.env'));
  assert.ok(!out.includes('passwords'));
  assert.ok(!out.includes('/etc/passwd'));

  const again = run(['search'], JSON.stringify({ files, query: 'şifre doğrulama' }), ws);
  assert.match(again, /notes\.txt/);

  fs.rmSync(ws, { recursive: true, force: true });
});

test('geçersiz komut sıfır olmayan çıkış kodu döner', () => {
  assert.throws(() => execFileSync(process.execPath, [CLI, 'bogus'], { encoding: 'utf8', stdio: ['pipe', 'pipe', 'pipe'] }), (e) => e.status !== 0);
});