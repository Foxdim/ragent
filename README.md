# Ragent

Ragent, bir proje klasöründe çalışan Rust tabanlı kodlama ajanıdır. `fox` komutuyla terminalden veya Türkçe web arayüzünden kullanılır. Kodu yerel olarak indeksleyebilir, bir değişikliği belirli bir role verebilir ya da işi planlama, uygulama ve test adımlarına bölebilirsiniz.

Kod araması için sohbet modeli gerekmez. Sohbet ve ajan görevleri için OpenAI uyumlu Chat Completions veya Anthropic Messages API'si gerekir. Ragent kendi sohbet modeli sunucusunu kurmaz.

## Kurulum

Git ve platformunuza uygun derleme araçlarını hazırlayın: Linux'ta bir C derleyicisi, macOS'te Xcode Command Line Tools, Windows'ta Visual Studio C++ Build Tools. Kurucu eksikse Rust ve Node.js'i indirir. İlk kurulum Chromium, npm paketleri ve Bekko modelini indirmek için internet kullanır. Node.js 24 önerilir; eski Node.js 22 sürümlerinde `node:sqlite` varsayılan olarak açık olmayabilir.

```sh
git clone https://github.com/Foxdim/ragent.git
cd ragent
./install.sh --vscode
```

Windows PowerShell'de depo klasöründen:

```powershell
.\install.ps1 --vscode
```

VS Code kullanmıyorsanız `--vscode` seçeneğini kaldırın. Linux'ta Chromium sistem kitaplıkları eksikse `./install.sh --with-deps` kullanabilirsiniz. Bu seçenek sistem paketleri için yönetici izni isteyebilir.

## İlk Çalıştırma

**Üzerinde çalışacağınız projenin klasörüne geçin.** Kurulum klasörü ile ajanın çalışma klasörü farklı olabilir.

```sh
~/.ragent/bin/fox
```

Windows karşılığı: `& "$HOME\.ragent\bin\fox.exe"`. Tarayıcıdan [127.0.0.1:4321](http://127.0.0.1:4321) adresini açın. Başka bir port için `--port 4322` kullanın.

İlk deneme için sohbet alanına `/proje` yazın. Ardından `/index` ve `/search_code dosya izinleri` komutlarını deneyin. İndeksleme CPU'da çalışır; ilk tarama sonraki aramalardan daha uzun sürebilir.

Sohbet için **Model ekle** ekranında sağlayıcıyı seçin, API kök adresini sürüm yoluyla birlikte girin ve modeli seçin. Örneğin yerel bir OpenAI uyumlu sunucu `http://127.0.0.1:8000/v1` adresinde çalışabilir. Uzak sağlayıcılar için HTTPS gerekir. Web arayüzü model profilini tarayıcıya kaydeder, girilen API anahtarını yalnızca sekme belleğinde tutar.

## Terminal

```sh
~/.ragent/bin/fox --cli
~/.ragent/bin/fox '/git'
~/.ragent/bin/fox --mode ask 'Oturumlar nerede saklanıyor?'
~/.ragent/bin/fox --mode code --role backend 'Sağlık kontrolü rotası ekle'
~/.ragent/bin/fox --mode goal 'Sağlık kontrolünü uygula, test et ve belgele'
~/.ragent/bin/fox --resume
```

`--resume` son terminal oturumunu, `--resume ID` belirli bir oturumu yükler. Etkileşimli terminalden `/exit` ile çıkılır. Mod belirtilmeyen standart sohbet `general` rolüyle kodlama yetkisine sahiptir. Sadece inceleme için her görevin başında `/ask` kullanın.

### Komutlar

| Komut | İşlev |
| --- | --- |
| `/proje`, `/dosyalar`, `/git` | Proje özeti, dosya ağacı veya Git durumu |
| `/index` | Değişen kaynak dosyalarını indeksler ve silinen kayıtları temizler |
| `/search sorgu` | Bekko A8M ile anlamsal arama |
| `/search_code sorgu` | Anlamsal benzerlik ile SQLite FTS5 sonuçlarını birleştirir |
| `/browser URL` | Açık onaydan sonra geçici Chromium oturumunda sayfayı okur |
| `/ask soru` | Manager ile salt okunur inceleme; kaynak dosyası yazma ve terminal komutu yoktur |
| `/code [rol] görev` | Rol belirtilmezse görev metnine göre bir rol seçer |
| `/goal hedef` | Planlama, uygulama, test ve dokümantasyon akışını başlatır |

Mod komutları yeni görev oturumu başlatır; sonraki mesajların modunu kalıcı olarak değiştirmez. Ask modunda da oturum kaydı, çalışma alanı dosyaları ve arama indeksi oluşturulabilir.

## Ajanlar

`manager` kod yazmaz veya kabuk komutu çalıştırmaz. `ask_agent` ile salt okunur görüş alabilir. Kod modunda `delegate_task` ile uygulama görevi verebilir ve `write_shared` ile ortak belgeleri düzenleyebilir. Alt roller `planner`, `backend`, `frontend`, `general`, `tester` ve `docs` olarak tanımlıdır. Devir zinciri en fazla iki adım sürer; aynı zincirde bir role geri dönüş engellenir.

Goal akışı şu şekilde çalışır:

1. Planner bir API sözleşmesi ve en fazla üç bağımsız uygulama görevi içeren JSON planı üretir. Geçersiz plan çalıştırılmaz.
2. Backend, Frontend ve General yalnızca planda atanmışsa çalışır. Görevler aynı çalışma klasörünü kullanır; otomatik olarak ayrı Git worktree'leri oluşturulmaz. Yerel model istekleri süreç içinde sırayla çalışır.
3. Tester'ın son `run` komutu sıfır koduyla çıkmalı ve raporun ilk satırı `PASS` olmalıdır. Başarısız rapor uygulama ajanlarına geri gönderilir. En fazla üç uygulama/test turu yapılır.
4. Başarıdan sonra Docs rapor hazırlar. Rol çıktıları ve ortak özet `.ragent` altında tutulur.

Bu kontrol, modelin doğru testleri seçtiğini garanti etmez. Birleştirmeden önce değişiklikleri ve çalıştırılan komutları inceleyin.

## Yapılandırma

Kullanıcı ayarları `~/.ragent/config.toml` dosyasındadır. Örnek: [config.toml](config.toml). Farklı bir dosya için `--config YOL` kullanın. Sağlayıcı, adres ve model için `FOX_PROVIDER`, `FOX_BASE_URL`, `FOX_MODEL`; anahtar için `FOX_API_KEY` kullanılabilir. Resmî sağlayıcı adreslerinde `OPENAI_API_KEY` veya `ANTHROPIC_API_KEY` da desteklenir. Anahtarları depoya koymayın.

İlk çalıştırmada proje kökünde `.ragent/config.json` oluşturulur. Örnek ayarlar:

```json
{
  "roles": {
    "planner": { "write": "deny", "exec": "deny" },
    "backend": { "max_attempts": 3, "exec": "ask" }
  },
  "orchestrator": { "max_parallel": 2, "max_delegation_depth": 2, "max_test_rounds": 3 },
  "index": { "paths": ["src", "tests"], "exclude": ["src/generated"], "top_k": 8, "batch_size": 8 }
}
```

Roller `provider`, `base_url`, `model` ve `fallback_model` ayarlarını destekler. Rol izinleri kullanıcı izinlerini kısıtlayabilir, genişletemez. `--write` ve `--exec` için `ask` (varsayılan), `deny` veya `auto` kullanılabilir. Otomatik onayı yalnızca güvendiğiniz projelerde kullanın. **Kabuk komutları bir sandbox içinde çalışmaz.**

### Yerel Veriler

| Konum | İçerik |
| --- | --- |
| `.agent/sessions/` | Çalışma klasöründeki JSONL sohbet geçmişi |
| `.ragent/PROJECT.md`, `.ragent/CHANGE.md`, `.ragent/contracts.md` | Ortak proje bilgisi, rapor ve sözleşmeler |
| `.ragent/agents/<rol>/` | Role ait `PROJECT.md` ve `CHANGE.md` |
| `.ragent/index.db` | Kaynak kod parçaları, FTS5 indeksi ve 384 boyutlu vektörler |
| `~/.ragent/hf/` | Bekko model önbelleği |

Git worktree'leri ana deponun `.ragent` dizinini paylaşır. Arama, çağrıldığı klasörün dosyalarıyla ortak indeksi günceller. Farklı dalların indekslerini aynı anda yenilemeyin. Tree-sitter dil desteği olmayan dosyalarda satır tabanlı parçalama kullanılır.

## Uzak Erişim

Varsayılan dinleme adresi `127.0.0.1` ve port `4321`'dir. Yerel erişimde de parola istemek için `FOX_GUI_PASSWORD` tanımlayın. `--host` ile yerel olmayan bir IP seçildiğinde parola verilmemişse `~/.ragent/gui-password` dosyasında bir parola oluşturulur ve sonraki açılışlarda yeniden kullanılır.

Fox doğrudan TLS sağlamaz. **HTTP portunu internete açmayın.** Uzak erişim için güvenli tünel veya ağ erişimi sınırlandırılmış bir HTTPS ters vekili kullanın. Vekil, WebSocket yükseltmesini desteklemeli ve `X-Forwarded-Proto: https` ayarlamalıdır. Oturum çerezi sekiz saat geçerlidir; `HttpOnly` ve `SameSite=Strict` kullanır. API isteklerinde parola Bearer başlığıyla da iletilebilir. Parolayı URL'ye eklemeyin.

Güvenmediğiniz bir depoda ajan çalıştırmayın. Proje ayarlarını ve rol sağlayıcılarını inceleyin. Modelin okuduğu dosyalar ve araç çıktıları seçilen API'ye gönderilebilir. Oturumlar, raporlar ve indeks hassas içerik barındırabilir.

## VS Code

`--vscode` ile kurulumdan sonra depo klasöründe `code --install-extension ragent.vsix` çalıştırın. Güvenilen bir proje açın ve komut paletinde `Ragent:` arayın. Sohbet, tarayıcı, mod seçimi, indeks ve iki arama komutu kullanılabilir.

`ragent.binary` yerel çalıştırılabilir dosyayı, `ragent.port` portu, `ragent.url` harici GUI adresini belirler. Harici URL yalnızca arayüzü açmak içindir; terminal görevleri ve indeksleme eklentinin çalıştığı makinede `fox` kullanır. Parolalı sunucuda **Ragent: Arayüz Token'ı** ile parolayı VS Code SecretStorage'a kaydedin. Tarayıcı oturumu ayrıca giriş gerektirir.

## Geliştirme

Depo kökünde, güncel Rust stable ve Node.js 24 ile:

```sh
npm ci
npx playwright install chromium --only-shell
cargo build --locked
cargo test --locked
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
node --test runtime/index.test.mjs
npm run test:gui
npm run vsix
```

İndeks testleri gerçek Bekko modelini kullanır ve ilk çalıştırmada indirme yapabilir. GUI ve CLI testleri yerel bir deneme sunucusu kullanır; ücretli API gerektirmez. `npm run vsix` yerel `ragent.vsix` paketini üretir. Kaynaktan çalıştırmak için `./run.sh` veya `run.bat` kullanın.

## Lisans

[MIT + NO CLAUDE License (MITNC-1.0)](LICENSE). Standart MIT lisansından farklı kullanım ve dağıtım koşulları içerir.
