<img src="assets/diskara.png" width="72" alt="">

# Diskara

Dosya arama, içerik arama ve disk kullanım analizini tek ve küçük bir masaüstü programında birleştirir. Rust ile, [Nativyra](https://github.com/hibnaa/Nativyra) arayüz kütüphanesi üzerinde yazılmıştır. Bütün veriler bilgisayarınızda kalır.

*English: [README.md](README.md)*

**[0.1.0 sürümünü indirin](https://github.com/hibnaa/diskara/releases/latest)** (Windows ve Linux). Bu ilk sürümdür. Windows 11 üzerinde denendi, Linux paketi deneyseldir.

## Özellikler

- **Dosya arama:** Yazarken sonuç verir. Kelime, `"tam ifade"`, joker (`*.pdf`) ve düzenli ifade destekler. Filtreler birlikte kullanılabilir: `rapor ext:pdf;docx size:>1mb dm:hafta`. Türkçe harflerde büyük/küçük ayrımını ve i/ı farkını yok sayar.
- **İçerik arama:** Metin veya düzenli ifade, tam kelime, uzantı, `.gitignore` ve özel hariç tutmalar. UTF-8, UTF-16, Windows-1254 ve 1252 kodlamalarını tanır, ikili dosyaları atlar. Sonuçlar arama sürerken satır numarası ve bağlamla gelir.
- **Disk analizi:** Klasör ağacı, harita, en büyük dosya ve klasörler, türlere göre toplamlar. Mantıksal boyutu ve diskte kaplanan alanı ayrı gösterir, sabit bağlantıları bir kez sayar. CSV ve JSON olarak dışa aktarır.
- **Kaynak kullanımı:** İşlemci payı, bellek ve okuma hızı sınırlanabilir. Tarama duraklatılabilir, düşük öncelikle çalışır, pilde yavaşlar.

## Ölçümler

Tek makine: Ryzen 5 5600, 32 GB, NVMe, Windows 11, yaklaşık 3,5 milyon öğeli sistem diski.

| | |
|---|---|
| Bütün adlarda yaygın bir kelimeyi arama | 2,7 ms (P50), 3,2 ms (P99) |
| Kayıtlı indeksle açılış | 0,25 sn |
| İlk tarama | Windows önbelleğine göre 17–77 sn |
| Boştayken bellek | 250 MiB, bir çekirdeğin %0,2'si |
| Bütün diskin analizi | 1,1 sn |
| Program boyutu | 8,8 MB, tek dosya |

Koşullar ve komutlar: [docs/benchmarks](docs/benchmarks/README.md).

## Kurulum

1. Sisteminize uygun paketi [son sürümden](https://github.com/hibnaa/diskara/releases/latest) indirin.
2. İstediğiniz klasöre çıkarıp `diskara.exe` dosyasını çalıştırın.

Kurulum ve yönetici izni gerekmez. Dosyalar imzalı olmadığından Windows SmartScreen bilinmeyen yayımcı uyarısı gösterebilir. İndirdiğiniz paketi sürüm sayfasındaki `SHA256SUMS` ile karşılaştırabilirsiniz:

```powershell
Get-FileHash diskara-0.1.0-windows-x64.zip
```

Kaldırmak için klasörü ve `%LOCALAPPDATA%\Diskara` klasörünü silin.

### Kaynaktan derleme

Rust 1.98 veya üstüyle:

```sh
git clone https://github.com/hibnaa/diskara
git clone https://github.com/hibnaa/Nativyra
git -C Nativyra checkout "$(cat diskara/nativyra.rev)"
cd diskara
cargo build --release -p diskara
```

Program `target/release/diskara` dosyasıdır.

## Kısayollar

| Tuş | İşlev |
|---|---|
| Ctrl+1 … Ctrl+4 | Sayfa değiştir |
| Ctrl+F, Ctrl+O | Arama alanı, klasör seç |
| ↑ ↓ PgUp PgDn | Sonuçlarda gezin (yazarken de) |
| Enter, Ctrl+Enter | Aç, konumunu aç |
| Ctrl+C | Yolu kopyala |
| ← → | Klasörü kapat, aç |
| Esc | Temizle, iptal et, haritada yukarı çık |
| F5 | Yeniden ara veya analiz et |

## Gizlilik

Telemetri ve ağ kodu yoktur. İndekslenen disklerdeki dosya adları kullanıcı profilinizde saklanır ve ayarlardan silinebilir. Ayrıntılar: [SECURITY.md](SECURITY.md).

[Katkı](CONTRIBUTING.md) · [Mimari](ARCHITECTURE.md) · [Yol haritası](ROADMAP.md) · Lisans: [Apache-2.0](LICENSE) · [Kütüphane lisansları](THIRD-PARTY-LICENSES.txt)
