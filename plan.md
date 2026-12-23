# PLAN.md — `ragent` : Minimal-Prefill, Hız Odaklı Rust Ajanı

Bu belge ilk tasarımın arşividir. Güncel kurulum, çoklu ajan ve güvenlik davranışları için [README.md](README.md) dosyasına bakın.

## Kurulum ve kullanım

- Depoyu klonlayıp kök dizininde Linux/macOS için `./install.sh --vscode`, Windows PowerShell için `./install.ps1 --vscode` çalıştır. Kaynaktan derleme için Linux'ta C derleyicisi, macOS'te Xcode Command Line Tools, Windows'ta Visual Studio C++ Build Tools gerekir. Linux'ta Chromium sistem kitaplıkları eksikse `--with-deps` seçeneği sistem paketlerini kurar ve yönetici izni isteyebilir.
- Kurulum Rust ve Node.js 22.13+ eksikse indirir (`--package-only` Rust derleyicisi gerektirmez). Kilitli paketler, Chromium ve Bekko A8M ilk kurulumda internet kullanır. `--vscode` isteğe bağlıdır; `ragent.vsix` üretir. `code --install-extension ragent.vsix` ile kur.
- VS Code komut paletinde `Ragent: Sohbeti Aç`, `Ragent: Tarayıcıda Aç`, `Ragent: Kodu İndeksle` ve `Ragent: Kodda Anlamsal Ara` kullanılabilir. Eklenti, güvenilen bir proje klasörü gerektirir. `ragent.port` ve `ragent.binary` kullanıcı ayarlarıdır. Remote SSH ile kurulum ve uzantı uzak makinede olmalıdır.
- Çalışmak istediğin klasörde `~/.ragent/bin/ragent` (Windows: `& "$HOME\.ragent\bin\ragent.exe"`) çalıştır. GUI `http://127.0.0.1:4321` adresinde açılabilir. `--port`, `RAGENT_PORT` veya `~/.ragent/config.toml` ile değiştir. Terminal için `--cli` ekle.
- **Model ekle** ile OpenAI uyumlu Chat Completions veya Anthropic Messages seç. API kök adresine sürüm yolunu dahil et, ör. `https://api.openai.com/v1` veya `https://api.anthropic.com/v1`. Model listesini getir veya model kimliğini yaz. Birden çok modeli kaydedebilirsin. GUI anahtarı sekme kapanınca silinir. Resmi adreslerde `OPENAI_API_KEY` ve `ANTHROPIC_API_KEY`, ayarlı sağlayıcıda `RAGENT_API_KEY` kullanılır. CLI: `--provider anthropic --model MODEL` veya `--provider openai --base-url URL --model MODEL`.
- `/index`, `/search dosya izinleri`, `/browser https://example.org`, `/proje`, `/dosyalar` ve `/git` sohbet modeli olmadan çalışır. Bekko CPU üzerinde yerel çalışır; `~/.ragent/hf` ve `~/.ragent/workspaces` önbelleklerini kullanır. `.gitignore` ve gizli dosya filtreleri uygulanır. Playwright geçici tarayıcıyla onaylı sayfadan metin okur, kullanıcı profilini paylaşmaz.
- Oturumlar `.agent/sessions` altında tutulur. Bu dizini Git dışında tut. Ajanın erişebildiği dosya ve araç çıktıları sonraki sohbetlerde seçili API'ye gönderilebilir. Yalnızca güvendiğin projelerde çalıştır, gizli bilgi içeren dosyaları erişilebilir tutma. Kabuk komutları bir güvenlik alanıyla sınırlandırılmaz.

## İlk tasarım notları (yol haritası, mevcut özellik garantisi değildir)

Hedef: Yerel modellerde (llama.cpp / LM Studio / vLLM / Ollama OpenAI uyumlu endpoint) en düşük gecikmeyle çalışan kodlama + sistem ajanı. Tek binary, Windows öncelikli.

---

## 0. Tasarım İlkeleri (öncelik sırasıyla)

1. **Prefix cache kutsaldır.** Yerel sunucuda en büyük hız kazancı KV-cache yeniden kullanımıdır. Mesaj listesi **append-only**; geçmişteki hiçbir mesaj turlar arasında değiştirilmez. System prompt + tool şemaları byte-byte sabit (zaman damgası, rastgele id, sıralama değişimi yok).
2. **İlk istek < 1.000 token** (hedef), sert tavan 1.500.
3. **Üretim (decode) en yavaş kısımdır** (özellikle CPU offload'lu MoE'lerde). Model az token üretmeli: kısa tool argümanları, `edit` ile küçük yama, gevezelik yok, düşünme (thinking) kapatılabilir.
4. **Tool çıktısı küçük ve ucuz.** Her çıktı sert limitli; model gerekirse sayfalayarak daha fazlasını ister.
5. **Lazy context.** Baştan hiçbir şey yüklenmez; `info` tool'u ile istenince gelir.
6. **Basitlik.** Az crate, az soyutlama, tek dosya = tek tool.

---

## 1. Varsayımlar

- Ragent bir LLM sunucusu sağlamaz. Kullanıcı OpenAI uyumlu Chat Completions veya Anthropic Messages sağlayıcısını seçer.
- `cache_prompt`, `id_slot` gibi sunucuya özel alanlar `extra_body` ile config'ten geçirilir; desteklemeyen sunucu bunları yok sayar.
- Model native tool calling destekler; desteklemezse `tool_mode = "json"`.
- Tek kullanıcı, tek oturum, tek slot (paralel ajan yok).
- Windows'ta varsayılan shell PowerShell; config'ten `cmd` veya `bash` seçilebilir.
- TUI yok; satır tabanlı renkli CLI.

---

## 2. Mimari

```
            ┌──────────────┐
  CLI/REPL  │     ui       │  renkli satır çıktısı, metrik satırı, Ctrl+C
            └──────┬───────┘
                   │
            ┌──────▼───────┐        ┌────────────┐
            │    agent     │◄──────►│  session   │  .agent/sessions/*.jsonl
            │ loop+context │        └────────────┘
            └──┬────────┬──┘
               │        │
      ┌────────▼──┐  ┌──▼──────────┐   ┌──────────────┐
      │    llm    │  │ tools (reg.)│──►│ permissions  │
      │ SSE+json  │  │ ls read grep│   └──────────────┘
      │ fallback  │  │ edit write  │
      └─────┬─────┘  │ run info mem│
            │        └─────────────┘
     OpenAI-compatible HTTP            config (toml + env + flags)
```

### Modüller

| Modül         | Sorumluluk                                                                                                                    |
| ------------- | ----------------------------------------------------------------------------------------------------------------------------- |
| `config`      | `config.toml` + env + CLI flag birleştirme. Öncelik: flag > env > toml > varsayılan                                           |
| `llm`         | HTTP client (reqwest, keep-alive, tek bağlantı), SSE ayrıştırıcı, tool_call delta birleştirici, JSON fallback, metrik çıkarma |
| `agent`       | Döngü, mesaj listesi (append-only), token tahmini, compaction                                                                 |
| `tools/*`     | Her tool ayrı dosya, `Tool` trait'i, `registry.rs`                                                                            |
| `permissions` | `ask / auto / deny`, çalışma dizini sınırı                                                                                    |
| `session`     | JSONL kayıt, `--resume`                                                                                                       |
| `ui`          | Çıktı, onay istemi, metrik satırı                                                                                             |

```
ragent/
├─ Cargo.toml
├─ run.bat
├─ config.toml
├─ README.md
└─ src/
   ├─ main.rs
   ├─ config.rs
   ├─ llm/{mod.rs, sse.rs, fallback.rs}
   ├─ agent/{mod.rs, context.rs, compact.rs}
   ├─ tools/{mod.rs, registry.rs, ls.rs, read.rs, grep.rs, edit.rs, write.rs, run.rs, info.rs, mem.rs}
   ├─ permissions.rs
   ├─ session.rs
   └─ ui.rs
```

### Tool trait

```rust
#[async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    fn schema(&self) -> serde_json::Value;      // başlangıçta bir kez üretilir, sabit sıralı
    fn kind(&self) -> Kind;                      // Read | Write | Exec  (izin sistemi için)
    async fn call(&self, args: Value, ctx: &Ctx) -> Result<String>;  // çıktı zaten kırpılmış
}
```

Yeni tool = yeni dosya + `registry.rs`'e tek satır.

---

## 3. Hız Stratejisi (yerel model odaklı)

### 3.1 KV-cache dostu istek yapısı

- `messages[0]` system, `tools` dizisi sıralı ve sabit. Oturum boyunca değişmez.
- Her turda yalnızca **sona ekleme** yapılır. Önceki assistant/tool mesajları dokunulmadan kalır.
- İstek gövdesine config'ten `extra_body` birleştirilir. Önerilen varsayılan (llama.cpp):
  ```toml
  [llm.extra_body]
  cache_prompt = true
  ```
  İsteğe bağlı: `id_slot = 0`, `chat_template_kwargs = { enable_thinking = false }`.
- Sunucu tarafı öneri (README'ye yaz): `--cache-reuse 256`, `-np 1`, `--flash-attn`.

### 3.2 Compaction = nadir ve toplu

- Compaction cache'i bozar, bu yüzden **her turda değil, bir kez büyük** yapılır.
- Tetik: tahmini context > `ctx_size * 0.80`. Hedef: `ctx_size * 0.35`.
- Yöntem (LLM çağrısı yok, ucuz ve hızlı):
  1. Baş sabit kalır: system + tools + ilk user mesajı.
  2. Son `keep_turns` (varsayılan 6) tur sabit kalır.
  3. Aradaki tool çıktıları `[elided: read src/a.rs 1-80 → 3.2k chr]` stub'ına çevrilir; assistant metinleri korunur, çok uzunsa kırpılır.
  4. Hâlâ hedefin üstündeyse aradaki en eski turlar atılır, yerine tek satır `[N tur atıldı]` konur.
- Compaction sonrası ilk istek tek seferlik cache miss yaşar; kabul edilen maliyet.
- Opsiyonel (M5+): `compact_mode = "llm"` ile model özeti.

### 3.3 Decode'u azaltma

- System prompt: "Kısa yaz. Açıklama yapma, işi yap." kuralı.
- `edit` küçük `old/new` bloklarıyla; tüm dosyayı yeniden yazmak son çare.
- `max_tokens` varsayılan 2048 (config'ten).
- Aynı turdaki bağımsız tool_calls **paralel** çalıştırılır.
- Salt-okunur tool'lar tool_call argümanı tamamlanır tamamlanmaz (stream bitmeden) başlatılabilir (M4 optimizasyonu).

### 3.4 Ağ/İstemci

- Tek `reqwest::Client`, HTTP keep-alive, gzip kapalı (lokal), `tcp_nodelay`.
- SSE akışı satır satır ayrıştırılır, token geldikçe ekrana basılır.

### 3.5 Metrikler (başarı ölçütü)

Her istek sonrası tek satır:

```
[#3] prompt 912 (cache 880) | gen 74 | prefill 0.18s (5.1k t/s) | decode 31.4 t/s | ttft 0.21s
```

Kaynaklar: `usage.prompt_tokens`, `usage.completion_tokens`, llama.cpp `timings` alanı (`prompt_n`, `cache_n`, `prompt_per_second`, `predicted_per_second`) varsa; yoksa istemci tarafı ölçüm (ttft, toplam süre).
`--stats` ile oturum sonu özeti: toplam prompt/gen token, ortalama cache isabet oranı.

---

## 4. Token Bütçesi

| Bileşen                            | Hedef    | Tavan     |
| ---------------------------------- | -------- | --------- |
| System prompt                      | 220      | 350       |
| Tool şemaları (8 tool)             | 550      | 800       |
| Chat template yükü                 | ~30      | 50        |
| İlk user mesajı                    | değişken | –         |
| **İlk istek toplamı (boş sohbet)** | **~800** | **1.500** |

Bütçeyi aşan değişiklik testte fail eder (bkz. §10).

### System prompt (taslak, ~200 token)

```
Sen `ragent`, terminalde çalışan kodlama ajanısın. Dizin: {cwd}. OS: {os}.
Kurallar:
- Kısa yaz. Önce araçla bak, sonra yap. Varsayma.
- Dosyayı tamamen okuma; ls/grep ile bul, read ile aralık oku.
- Değişiklik için edit kullan (küçük, tam eşleşen old/new). write sadece yeni dosya.
- Çıktı "[devam: ...]" ile bitiyorsa, gerekirse o parametrelerle tekrar çağır.
- Proje bilgisi, git, ortam, kurallar için info(topic) çağır.
- Kalıcı bilgi için mem kullan.
- İş bitince tek cümleyle özetle.
```

`{cwd}` ve `{os}` oturum başında bir kez doldurulur, sonra sabittir.

---

## 5. Tool Şemaları (kompakt)

Açıklamalar bilerek çok kısa; parametre adları 1 kelime.

```json
[
  {
    "type": "function",
    "function": {
      "name": "ls",
      "description": "Dizin ağacı",
      "parameters": {
        "type": "object",
        "properties": {
          "path": { "type": "string" },
          "depth": { "type": "integer" }
        },
        "required": ["path"]
      }
    }
  },
  {
    "type": "function",
    "function": {
      "name": "read",
      "description": "Dosya satır aralığı oku",
      "parameters": {
        "type": "object",
        "properties": {
          "path": { "type": "string" },
          "start": { "type": "integer" },
          "end": { "type": "integer" }
        },
        "required": ["path"]
      }
    }
  },
  {
    "type": "function",
    "function": {
      "name": "grep",
      "description": "Regex ara (gitignore uyumlu)",
      "parameters": {
        "type": "object",
        "properties": {
          "pattern": { "type": "string" },
          "path": { "type": "string" },
          "glob": { "type": "string" }
        },
        "required": ["pattern"]
      }
    }
  },
  {
    "type": "function",
    "function": {
      "name": "edit",
      "description": "old→new tam eşleşme yaması",
      "parameters": {
        "type": "object",
        "properties": {
          "path": { "type": "string" },
          "old": { "type": "string" },
          "new": { "type": "string" }
        },
        "required": ["path", "old", "new"]
      }
    }
  },
  {
    "type": "function",
    "function": {
      "name": "write",
      "description": "Yeni dosya yaz",
      "parameters": {
        "type": "object",
        "properties": {
          "path": { "type": "string" },
          "content": { "type": "string" }
        },
        "required": ["path", "content"]
      }
    }
  },
  {
    "type": "function",
    "function": {
      "name": "run",
      "description": "Shell komutu çalıştır",
      "parameters": {
        "type": "object",
        "properties": {
          "cmd": { "type": "string" },
          "timeout": { "type": "integer" }
        },
        "required": ["cmd"]
      }
    }
  },
  {
    "type": "function",
    "function": {
      "name": "info",
      "description": "Bilgi çek: env|git|project|tools|rules",
      "parameters": {
        "type": "object",
        "properties": { "topic": { "type": "string" } },
        "required": ["topic"]
      }
    }
  },
  {
    "type": "function",
    "function": {
      "name": "mem",
      "description": "Kalıcı not: get|set|list",
      "parameters": {
        "type": "object",
        "properties": {
          "op": { "type": "string" },
          "key": { "type": "string" },
          "value": { "type": "string" }
        },
        "required": ["op"]
      }
    }
  }
]
```

> `note`/`recall` tek `mem` tool'unda birleştirildi (şema tasarrufu).

### Davranış ve limitler

| Tool    | Limit                                                            | Notlar                                                                                                                                                                                                                                                                |
| ------- | ---------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ls`    | 200 satır, `depth` varsayılan 2                                  | `ignore` crate ile `.gitignore` uyumlu; büyük klasörler `dir/ (1.2k dosya)` olarak özetlenir                                                                                                                                                                          |
| `read`  | 200 satır / 4.000 karakter                                       | Satır numarası öneki `N│`; kesilirse `[devam: start=201]`                                                                                                                                                                                                             |
| `grep`  | 50 eşleşme, satır başı 200 karakter                              | `dosya:satır:metin`; fazlası `[devam: +N eşleşme, glob/path daralt]`                                                                                                                                                                                                  |
| `edit`  | `old` dosyada **tam 1 kez** geçmeli                              | 0 veya >1 eşleşmede hata + yakın satır ipucu; başarıda `ok` + etkilenen satır aralığı (diff basılmaz)                                                                                                                                                                 |
| `write` | Var olan dosyayı ezmez (`overwrite` yok; ezmek için önce `edit`) | Başarıda `ok N satır`                                                                                                                                                                                                                                                 |
| `run`   | Varsayılan timeout 60 sn, çıktı 4.000 karakter                   | Baş 1.5k + son 2k, ortada `[... N karakter atlandı ...]`; çıkış kodu her zaman sonda                                                                                                                                                                                  |
| `info`  | 2.000 karakter                                                   | Konular: `env` (OS, shell, cwd, kurulu araçlar), `git` (branch, kısa status, son 5 commit), `project` (kök dosya listesi, dil/araç tespiti, README ilk 30 satır), `tools` (araç detayları ve örnekler), `rules` (proje özel kurallar: `.agent/rules.md`, `AGENTS.md`) |
| `mem`   | Değer 500 karakter                                               | `.agent/notes.json`                                                                                                                                                                                                                                                   |

`info(topic)` bilinmeyen konuda mevcut konuları listeler.

---

## 6. Ajan Döngüsü

```
loop {
    resp = llm.chat(messages, tools)       // stream
    append(assistant)
    if resp.tool_calls.is_empty() { break }
    results = join_all(tool_calls.map(run_with_permission))   // paralel
    append(tool results)                                       // sadece sona ekle
    if est_tokens > ctx_size*0.80 { compact() }
}
```

- **Ctrl+C**: aktif HTTP isteğini ve çalışan alt süreci iptal eder (`tokio::select!` + `CancellationToken`), oturum açık kalır; yarım assistant mesajı atılır, geçmiş tutarlı kalır.
- **Hata dayanıklılığı**: ağ hatasında 2 deneme (üstel bekleme); tool hatası modele düz metin olarak döner (`err: ...`), ajan çökmez.
- **Döngü koruması**: aynı tool + aynı argüman 3 kez üst üste → modele `err: tekrar` döner; tur başına `max_steps` (varsayılan 40).
- **Token tahmini**: `chars/3.5` (ASCII ağırlıklı) ve gerçek `usage.prompt_tokens` geldikçe düzeltme katsayısı (hafif kalibrasyon).

---

## 7. JSON Fallback Modu (`tool_mode = "json"`)

Native tool calling olmayan modeller için. Şema `tools` alanında gitmez; system prompt'a **tek satırlık** kısa liste eklenir:

```
Araç çağırmak için SADECE tek satır JSON yaz: {"t":"read","a":{"path":"x","start":1,"end":50}}
Araçlar: ls(path,depth) read(path,start,end) grep(pattern,path,glob) edit(path,old,new) write(path,content) run(cmd,timeout) info(topic) mem(op,key,value)
Araç yoksa düz metinle cevapla.
```

- Ayrıştırıcı: yanıtta ilk dengeli `{...}` bloğunu bulur, `t`/`a` alanlarını okur; hatalıysa modele `err: json` döner (1 yeniden deneme).
- Tool sonucu `user` rolünde `<r>...</r>` olarak eklenir.
- Native modda token ve hız daha iyi; json modu yalnızca uyumluluk içindir.

---

## 8. İzin Sistemi

| Tür   | Tool'lar                            | Varsayılan        |
| ----- | ----------------------------------- | ----------------- |
| Read  | ls, read, grep, info, mem(get/list) | her zaman serbest |
| Write | edit, write, mem(set)               | `ask`             |
| Exec  | run                                 | `ask`             |

- Modlar: `ask` (y/n/a=hep), `auto`, `deny`. Config + `--write=auto --exec=ask` flag'leri.
- **Çalışma dizini sınırı**: path çözümlenir (`canonicalize`), dizin dışına yazma varsayılan kapalı (`allow_outside = false`). Okuma dizin dışına serbest sayılabilir ancak config'ten kısıtlanabilir.
- `run` için basit tehlikeli kalıp uyarısı (`rm -rf`, `format`, `del /s`, `Remove-Item -Recurse` vb.): `auto` modda bile onay ister.
- Onay istemi tek satır: `edit src/a.rs (3 satır) [y/n/a]`

---

## 9. Config ve Başlatıcı

### `config.toml`

```toml
[llm]
provider    = "openai"           # openai | anthropic
base_url    = ""                 # env: RAGENT_BASE_URL
model       = ""                 # env: RAGENT_MODEL
temperature = 0.2
max_tokens  = 2048
ctx_size    = 32768              # compaction eşiği için
tool_mode   = "native"           # "native" | "json"
timeout_s   = 300

[agent]
max_steps  = 40
keep_turns = 6

[permissions]
write = "ask"                    # ask | auto | deny
exec  = "ask"
allow_outside = false

[shell]
windows = "powershell"           # powershell | cmd | bash
```

Env eşlemesi: `RAGENT_BASE_URL`, `RAGENT_API_KEY`, `RAGENT_MODEL`, `RAGENT_CTX`.
CLI: `ragent [PROMPT] [--resume [ID]] [--model M] [--base-url U] [--write MODE] [--exec MODE] [--json-mode] [--stats] [--config PATH]`
Argümansız çalışırsa interaktif REPL; `PROMPT` verilirse tek seferlik.

### `run.bat`

```bat
@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"

where cargo >nul 2>nul
if errorlevel 1 (
  echo [HATA] cargo bulunamadi. Rust kur: https://rustup.rs
  exit /b 1
)

set BIN=target\release\ragent.exe
set NEEDBUILD=0
if not exist "%BIN%" set NEEDBUILD=1
if %NEEDBUILD%==0 (
  powershell -NoProfile -Command "$b=(Get-Item '%BIN%').LastWriteTime; $s=Get-ChildItem -Recurse src,Cargo.toml | Sort LastWriteTime -Desc | Select -First 1; if($s.LastWriteTime -gt $b){exit 1}else{exit 0}"
  if errorlevel 1 set NEEDBUILD=1
)
if %NEEDBUILD%==1 (
  echo [ragent] derleniyor...
  cargo build --release || exit /b 1
)

"%BIN%" %*
```

- Çalışma dizini olarak **çağrıldığı dizin** kullanılmalı: `run.bat` içinde `cd` yapılırsa ajan yanlış dizinde başlar. Çözüm: `set RAGENT_CWD=%CD%` başta kaydedilir, `cd` sonrası binary `RAGENT_CWD`'yi çalışma dizini olarak alır.

---

## 10. Test Stratejisi

- **Birim**: SSE ayrıştırıcı (parçalı tool_call delta'ları), JSON fallback ayrıştırıcı, edit eşleşme kuralları, çıktı kırpma, path sınırı, compaction.
- **Entegrasyon**: `axum` ile yazılmış mock OpenAI-uyumlu sunucu (dev-dependency); senaryolar: düz cevap, tek tool, paralel tool, hatalı tool, kesilen akış, 429/500 yeniden deneme.
- **Bütçe testi**: `ragent --dry-run-prompt` ilk isteği basar; testte tahmini token < 1.500 doğrulanır (CI'da regresyon bekçisi).
- **Cache testi**: ardışık iki isteğin `messages` prefix'inin byte-byte aynı olduğu doğrulanır (sorun çıkaran en yaygın hata).
- **Manuel kabul**: gerçek llama-server üzerinde ilk istek prompt_tokens < 1.500, ikinci turda `cache_n` ≈ önceki prompt uzunluğu.

---

## 11. Milestone'lar

| #                  | Kapsam                                                                                                | Çıktı / Kabul                                                 |
| ------------------ | ----------------------------------------------------------------------------------------------------- | ------------------------------------------------------------- |
| **M1**             | `config`, `llm` client + SSE streaming, tek soru-cevap, metrik satırı, `run.bat`                      | `run.bat "merhaba"` akışlı cevap verir ve metrik satırı basar |
| **M2**             | Tool trait + registry, `ls/read/grep`, ajan döngüsü (paralel tool_calls), Ctrl+C iptal                | Ajan repoyu tool'larla gezip soruyu cevaplar                  |
| **M3**             | `edit/write/run`, izin sistemi, çalışma dizini sınırı                                                 | Ajan küçük bir değişikliği onayla uygular                     |
| **M4**             | `info`, `mem`, compaction, cache-prefix testi, bütçe testi, stats özeti                               | İlk istek < 1.500 token; 2. turda cache isabeti görülür       |
| **M5**             | JSON fallback, `--resume`, mock sunucu entegrasyon testleri, README                                   | Tüm testler yeşil; native olmayan modelde çalışır             |
| **M6 (opsiyonel)** | Stream sırasında salt-okunur tool'ları erken başlatma, LLM tabanlı compaction, `repo-map` info konusu | Ölçülebilir gecikme düşüşü                                    |

Her milestone sonunda: derlenen kod, README güncellemesi, çalıştırma örneği.

---

## 12. Riskler

| Risk                                        | Etki                   | Önlem                                                                                  |
| ------------------------------------------- | ---------------------- | -------------------------------------------------------------------------------------- |
| Küçük modellerin tool çağrı kalitesi düşük  | Hatalı argüman, döngü  | Kısa ve net şema, hata mesajında düzeltme ipucu, tekrar koruması, JSON fallback        |
| Compaction cache'i bozar                    | Tek seferlik yavaşlama | Nadir, toplu compaction (§3.2)                                                         |
| Sunucu `cache_prompt`/`id_slot` desteklemez | Cache kazancı yok      | `extra_body` opsiyonel; metrikte `cache` 0 görünür, README'de sunucu önerileri         |
| Windows yol/shell farkları                  | Komutlar bozulur       | Path soyutlama, shell config'i, `info env` ile modele shell türünü bildirme            |
| `edit` eşleşmesi küçük modellerde sık kaçar | Çok tur harcanır       | Hata mesajında en yakın satırlar, `read` ile aralık doğrulama önerisi                  |
| Thinking modelleri uzun düşünür             | Decode süresi şişer    | `extra_body` ile thinking kapatma, `max_tokens` tavanı, metrikte gen token görünürlüğü |
| Token tahmini hatalı                        | Erken/geç compaction   | `usage` ile kalibrasyon, pay bırakma (%80 eşik)                                        |

---

## 13. Bağımlılıklar (gerekçeli)

| Crate                                    | Neden                              |
| ---------------------------------------- | ---------------------------------- |
| tokio                                    | async runtime, iptal, paralel tool |
| reqwest (`rustls-tls`, `stream`, `json`) | HTTP + SSE gövdesi                 |
| futures-util                             | stream işleme                      |
| serde, serde_json, toml                  | config, API, JSONL                 |
| clap (derive)                            | CLI                                |
| anyhow, thiserror                        | hata yönetimi                      |
| ignore                                   | gitignore uyumlu gezinme (ls/grep) |
| regex                                    | grep deseni                        |
| tokio-util                               | `CancellationToken`                |
| async-trait                              | Tool trait                         |
| owo-colors (veya `crossterm` style)      | renkli çıktı                       |
| axum (dev-dep)                           | mock sunucu                        |

`tracing` yalnızca `--debug` için; zorunlu değil. Başka crate eklemeden önce gerekçe README'de not edilir.
