# Ragent

Ragent, bir proje klasöründe çalışan Rust tabanlı kodlama ajanıdır. `ragent` komutuyla terminalden veya Türkçe web arayüzünden kullanılır. Kodu yerel olarak indeksleyebilir, bir değişikliği belirli bir role verebilir ya da işi planlama, uygulama ve test adımlarına bölebilirsiniz.

Kod araması için sohbet modeli gerekmez. Sohbet ve ajan görevleri için OpenAI uyumlu Chat Completions veya Anthropic Messages API'si gerekir. Ragent kendi sohbet modeli sunucusunu kurmaz.

## Kurulum

Git ve platformunuza uygun derleme araçlarını hazırlayın: Linux'ta bir C derleyicisi, macOS'te Xcode Command Line Tools, Windows'ta Visual Studio C++ Build Tools. Kurucu eksikse Rust ve Node.js'i indirir. İlk kurulum Chromium, npm paketleri ve Bekko modelini indirmek için internet kullanır. `node:sqlite` için Node.js 22.13+ (22.x) veya 23.4+ gerekir; Node.js 24 önerilir. Yalnızca `ragent.vsix` üretmek için `npm ci --include=dev` ardından `npm run vsix` çalıştırın. Bu işlem Rust gerektirmez.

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
~/.ragent/bin/ragent
```

Windows karşılığı: `& "$HOME\.ragent\bin\ragent.exe"`. Tarayıcıdan [127.0.0.1:4321](http://127.0.0.1:4321) adresini açın. Başka bir port için `--port 4322` kullanın.

İlk deneme için sohbet alanına `/proje` yazın. Ardından `/index` ve `/search_code dosya izinleri` komutlarını deneyin. İndeksleme CPU'da çalışır; ilk tarama sonraki aramalardan daha uzun sürebilir.

Sohbet için **Model ekle** ekranında sağlayıcıyı seçin, API kök adresini sürüm yoluyla birlikte girin ve modeli seçin. Örneğin yerel bir OpenAI uyumlu sunucu `http://127.0.0.1:8000/v1` adresinde çalışabilir. Uzak sağlayıcılar için HTTPS gerekir. Web arayüzü model profilini tarayıcıya kaydeder, girilen API anahtarını yalnızca sekme belleğinde tutar.

## Terminal

```sh
~/.ragent/bin/ragent --cli
~/.ragent/bin/ragent '/git'
~/.ragent/bin/ragent --mode ask 'Oturumlar nerede saklanıyor?'
~/.ragent/bin/ragent --mode code --role backend 'Sağlık kontrolü rotası ekle'
~/.ragent/bin/ragent --mode goal 'Sağlık kontrolünü uygula, test et ve belgele'
~/.ragent/bin/ragent --resume
```

`--resume` bu projedeki son konuşmayı, `--resume ID` belirli bir konuşmayı yükler. Etkileşimli terminalden `/exit` ile çıkılır. Mod belirtilmeyen standart sohbette görev metnine göre bir uzman seçilir. Sadece inceleme için her görevin başında `/ask` kullanın.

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

`manager` kaynak kodunu okuyamaz, yazamaz veya kabuk komutu çalıştıramaz. Diğer yerleşik roller `planner`, `architect`, `researcher`, `backend`, `frontend`, `database`, `devops`, `tester`, `reviewer`, `security`, `docs` ve `general` rolleridir. Devir zinciri en fazla iki adım sürer; aynı zincirde bir role geri dönüş engellenir. **Rol ve model ayarları** ekranında **Yeni rol** ile özel bir rol oluşturup kaydedin. **Bu rolü çalıştır** seçeneği `/code rol-adı` komutunu sohbet alanına ekler.

Goal akışı şu şekilde çalışır:

1. Planner en fazla 32 görev içeren bir JSON planı üretir. Eksik veya döngüsel bağımlılıklar reddedilir. Çok görevli planlarda Architect mimari öneri hazırlar.
2. Bağımlılığı tamamlanan en fazla üç görev aynı anda çalışır. İlk commit'i olan Git depolarında yazan görevler ayrı worktree kullanır. Core, dosya kapsamını kontrol edip yamayı çalışma dizinine uygular; commit oluşturmaz. Aynı dosyaya yazan görevler veya Git dışındaki yazma işlemleri sırayla çalışır. Çakışma halinde Goal iki, Code bir ek düzeltme dener.
3. Tester'ın son `run` komutu sıfır koduyla çıkmalı ve raporun ilk satırı `PASS` olmalıdır. Birden fazla görev veya dosya için Reviewer, riskli değişikliklerde Security de inceleme yapar. Başarısız rapor uygulama ajanlarına geri gönderilir. En fazla üç uygulama/test turu yapılır.
4. Başarıdan sonra Docs rapor hazırlar. Rol çıktıları ve ortak özet `.ragent` altında tutulur.

Bu kontrol, modelin doğru testleri seçtiğini garanti etmez. Birleştirmeden önce değişiklikleri ve çalıştırılan komutları inceleyin.

## Yapılandırma

Kullanıcı ayarları `~/.ragent/config.toml` dosyasındadır. Örnek: [config.toml](config.toml). Farklı bir dosya için `--config YOL` kullanın. Sağlayıcı, adres ve model için `RAGENT_PROVIDER`, `RAGENT_BASE_URL`, `RAGENT_MODEL`; anahtar için `RAGENT_API_KEY` kullanılabilir. Resmî sağlayıcı adreslerinde `OPENAI_API_KEY` veya `ANTHROPIC_API_KEY` da desteklenir. Anahtarları depoya koymayın.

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
| `~/.ragent/ragent.db` | Projeye göre ayrılan konuşmalar, görevler ve onaylar. Eski `.agent/sessions/` kayıtları içe aktarılır. |
| `.ragent/PROJECT.md`, `.ragent/CHANGE.md`, `.ragent/contracts.md` | Ortak proje bilgisi, rapor ve sözleşmeler |
| `.ragent/agents/<rol>/` | Role ait `PROJECT.md` ve `CHANGE.md` |
| `.ragent/index.db` | Kaynak kod parçaları, FTS5 indeksi ve 384 boyutlu vektörler |
| `~/.ragent/hf/` | Bekko model önbelleği |

Git worktree'leri ana deponun `.ragent` dizinini paylaşır. Arama, çağrıldığı klasörün dosyalarıyla ortak indeksi günceller. Farklı dalların indekslerini aynı anda yenilemeyin. Tree-sitter dil desteği olmayan dosyalarda satır tabanlı parçalama kullanılır.

## Uzak Erişim

Varsayılan dinleme adresi `127.0.0.1` ve port `4321`'dir. Yerel erişimde de giriş zorunludur. `RAGENT_GUI_PASSWORD` tanımlayın veya ilk açılışta yerel kurulum ekranından parola belirleyin. Diskte yalnızca Argon2 özeti `~/.ragent/gui-password` dosyasına yazılır. `RAGENT_PROJECTS` ile ek proje klasörlerini Linux/macOS'te `:`, Windows'ta `;` ile ayırarak tanımlayın.

Ragent doğrudan TLS sağlamaz. **HTTP portunu internete açmayın.** Uzak erişim için güvenli tünel veya WebSocket destekli, ağ erişimi sınırlandırılmış bir HTTPS ters vekili kullanın. Dış adresi `RAGENT_GUI_ORIGIN=https://agent.example.org` biçiminde tanımlayın. `X-Forwarded-Proto` tek başına yeterli değildir. Oturum çerezi sekiz saat geçerlidir; `HttpOnly` ve `SameSite=Strict` kullanır. API isteklerinde parola Bearer başlığıyla da iletilebilir. Parolayı URL'ye eklemeyin.

Güvenmediğiniz bir depoda ajan çalıştırmayın. Proje ayarlarını ve rol sağlayıcılarını inceleyin. Modelin okuduğu dosyalar ve araç çıktıları seçilen API'ye gönderilebilir. Oturumlar, raporlar ve indeks hassas içerik barındırabilir.

## VS Code

`--vscode` ile kurulumdan sonra depo klasöründe `code --install-extension ragent.vsix` çalıştırın. Güvenilen bir proje açın ve komut paletinde `Ragent:` arayın. Sohbet, tarayıcı, mod seçimi, indeks ve iki arama komutu kullanılabilir.

`ragent.binary` yerel çalıştırılabilir dosyayı, `ragent.port` portu, `ragent.url` harici GUI adresini belirler. **Ragent: Arayüz Token'ı** ile parolayı VS Code SecretStorage'a kaydedin. **Ragent: Konuşmaları Aç** aynı sunucudaki proje geçmişini listeler ve seçilen konuşmayı editörde açar. Terminal görevleri ve indeksleme eklentinin çalıştığı makinede `ragent` kullanır. Tarayıcı oturumu ayrıca giriş gerektirir.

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
