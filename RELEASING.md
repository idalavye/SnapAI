# SnapAI'ı yayınlama

Yeni bir SnapAI sürümünün sen hiçbir şey derlemeden Mac'ine nasıl ulaştığı ve bunu mümkün kılan bir defalık kurulum. Süreç Vision'ınkiyle aynıdır.

## 1. Ne elde ediyorsun

`vX.Y.Z` etiketi push edersin. GitHub, SnapAI'yi kendi Mac'inde derler, Developer ID sertifikanla imzalar, notarize eder, denetler ve bu depoda (`idalavye/SnapAI`) `vX.Y.Z` release'i olarak yayınlar:

| Dosya | Ne için |
| --- | --- |
| `SnapAI-X.Y.Z-arm64.dmg` | Kurulum: aç, SnapAI'yi Applications'a sürükle. |
| `SnapAI-X.Y.Z-arm64.zip` | Aynı uygulama; uygulama içi güncelleme bunu indirir. |
| `SHA256SUMS.txt` | İkisinin sağlama toplamları. |

Hiçbir Mac'inde sertifika durmaz; imzalayan tek yer GitHub'dır.

## 2. Bir defalık Apple kurulumu

Vision için yaptıysan **yeniden yapma**: Developer ID Application sertifikası hesabına aittir, aynı `.p12` SnapAI'yi de imzalar. Aynı beş değeri bölüm 3'te bu depoya ekle, yeter.

İlk kez yapıyorsan Vision'daki `RELEASING.md` bölüm 2'yi izle (sertifika isteği → Developer ID Application → `.p12` dışa aktarma → `base64 -i … | pbcopy`, uygulamaya özel parola, Team ID). Uygulamaya özel parolanın adını "SnapAI notarization" koyabilirsin.

## 3. Bir defalık GitHub kurulumu

`idalavye/SnapAI` → **Settings** → **Secrets and variables** → **Actions** → **New repository secret**:

| Secret adı | Değer |
| --- | --- |
| `CSC_LINK` | `.p12` dosyasının base64 metni |
| `CSC_KEY_PASSWORD` | `.p12` parolası |
| `APPLE_ID` | Apple hesabının e-postası |
| `APPLE_APP_SPECIFIC_PASSWORD` | uygulamaya özel parola |
| `APPLE_TEAM_ID` | 10 karakterlik Team ID |

Biri eksikse koşu ilk adımda durur ve adını söyler. Depo açık olduğu için ayrı bir token gerekmez.

## 4. Sürüm çıkarma

Tek sürüm numarası `Cargo.toml`'dadır (`[package] version`); `scripts/bundle.sh` onu `Info.plist`'e, derleme `CARGO_PKG_VERSION` ile ikiliye yazar.

1. Karar: `node scripts/bump-version.mjs --check`. Son `v*` etiketinden beri `src/`, `assets/` ya da `Cargo.toml` değişmediyse "no release" der. İlk sürümde numarayı değiştirmez.
2. Yükselt: `node scripts/bump-version.mjs` (patch), `--minor` ya da `--major`. `Cargo.toml`, `Cargo.lock` ve `CHANGELOG.md` (`## Unreleased` → `## X.Y.Z - tarih`) güncellenir. Unreleased boşsa durur.
3. `git commit -am "chore: bump version to X.Y.Z"`, sonra `git tag vX.Y.Z`.
4. Önce dalı push et: `git push origin main`. Sonra etiketi **tek başına**: `git push origin vX.Y.Z`. **Etiketin push'u sürümün kendisidir.**
5. **Actions** sekmesinden izle: koruma → betik ve Rust testleri → sertifika → paketleme, imza, notarization, staple → denetim → yayın. Denetimler geçmeden hiçbir şey yayınlanmaz.

### Sürüm notları

Tek kaynak `CHANGELOG.md`. Kullanıcının fark edeceği her değişiklik yapıldığı sırada `## Unreleased` altına tek satır (`- `, İngilizce) yazılır. İş akışı o sürümün satırlarını release açıklamasına koyar; uygulama "güncelleme var" bildiriminde onu, güncellemeden sonraki ilk açılışta da paketin içindeki kopyayı ("what's new") gösterir. Bir sürümün notları: `node scripts/changelog.mjs --notes X.Y.Z`.

Release ve dosya adlarını değiştirme: uygulama güncellemeyi `vX.Y.Z` etiketinden, `SnapAI-X.Y.Z-arm64.zip` ve `SHA256SUMS.txt` adlarından tanır. Draft, pre-release ve `-beta` gibi ekli etiketler kimseye önerilmez.

## 5. Uygulama içi güncelleme

- Yalnızca paketlenmiş uygulama (`dev.snapai.app`) sorar; `cargo run` ve CLI sormaz. `[updates] auto = true` (varsayılan) ile açılıştan ~20 sn sonra, sonra günde bir kez `GET api.github.com/repos/idalavye/SnapAI/releases/latest` gönderilir: kimliksiz, sürüm numarasız.
- Yeni sürüm bulunca bir bildirim çıkar ve menü öğesi **Update to X.Y.Z and Relaunch** olur. Elle: menü → **Check for Updates…** ya da `snapai update` / `snapai update --install`.
- Kurulum: zip, `SHA256SUMS.txt`'teki satırıyla eşleşirse uygulamanın yanındaki özel bir klasöre (`.snapai-update-<pid>`, yalnızca sana açık) açılır. Yeni `SnapAI.app` şunların hepsi tutmazsa reddedilir: geçerli imza (`--deep --strict`), Developer ID, çalışan uygulamayla **aynı Team ID**, aynı bundle id, notarization ve teklif edilen sürüm. Sonra küçük bir betik SnapAI'nin kapanmasını bekler, eskiyi kenara alır, yenisini yerine koyar ve açar; olmazsa eskiyi geri koyar.
- Kendini değiştiremiyorsa (disk imajından çalışıyor, klasör yazılamıyor, Developer ID imzası yok) nedenini söyler ve release sayfasını açar. Yönetici parolası istemez.
- Aynı imza ve bundle id kaldığı için Screen Recording izni güncellemeden sonra korunur.

## 6. Paketi kendi Mac'inde denemek

```bash
scripts/package.sh
```

`target/release-out` altına aynı dosyaları üretir; `bundle.sh`'nin bulduğu kimlikle (Apple Development, SnapAI Dev ya da ad-hoc) imzalar, notarize etmez. Yalnızca paketlemeyi denemek içindir.

## 7. Sorun giderme

- **Koruma adımı başarısız:** etiket `Cargo.toml` sürümüyle uyuşmuyor, `CHANGELOG.md`'de o sürümün satırı yok ya da bir secret eksik.
- **Notarization reddedildi:** koşu kaydında Apple'ın günlüğü vardır; çoğunlukla yanlış uygulamaya özel parola ya da Team ID.
- **Başarısız koşu:** hiçbir şey yayınlanmamıştır. Düzelt, etiketi sil (`git tag -d vX.Y.Z && git push origin :refs/tags/vX.Y.Z`), yeniden etiketle, tek başına push et.
- **Uygulama kimliği `dev.snapai.app`:** değiştirme; Screen Recording izni ve güncellemenin denetimi buna bağlı.
