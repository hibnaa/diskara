//! User interface texts in Turkish and English.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Turkish,
    English,
}
macro_rules! texts {
    ($($name:ident: $tr:literal, $en:literal;)*) => {
        pub struct Texts { pub lang: Lang, $(pub $name: &'static str,)* }
        static TURKISH: Texts = Texts { lang: Lang::Turkish, $($name: $tr,)* };
        static ENGLISH: Texts = Texts { lang: Lang::English, $($name: $en,)* };
        #[cfg(test)]
        const ALL: &[(&str, &str, &str)] = &[$((stringify!($name), $tr, $en),)*];
    };
}
impl Lang {
    pub fn texts(self) -> &'static Texts {
        match self {
            Lang::Turkish => &TURKISH,
            Lang::English => &ENGLISH,
        }
    }
}
texts! {
    page_files: "Dosya Arama", "File Search";
    page_content: "İçerik Arama", "Content Search";
    page_disk: "Disk Analizi", "Disk Analysis";
    page_settings: "Ayarlar", "Settings";

    all_disks: "Tüm diskler", "All disks";
    choose_folder: "Klasör seç…", "Choose folder…";
    history: "Geçmiş", "History";
    history_empty: "Geçmiş boş", "No history yet";
    history_clear: "Geçmişi temizle", "Clear history";
    search: "Ara", "Search";
    cancel: "İptal", "Cancel";
    pause: "Duraklat", "Pause";
    resume: "Sürdür", "Resume";

    files_hint: "Dosya adı, *.pdf, ext:rs, size:>10mb, dm:today …", "File name, *.pdf, ext:rs, size:>10mb, dm:today …";
    files_empty: "Aramak için yazmaya başlayın. Örnek: rapor ext:pdf;docx size:>1mb dm:2026", "Start typing to search. Example: report ext:pdf;docx size:>1mb dm:2026";
    case: "Büyük/küçük harf", "Match case";
    whole_name: "Tam ad", "Whole name";
    whole_word: "Tam kelime", "Whole word";
    regex: "Regex", "Regex";
    hidden: "Gizli dosyalar", "Hidden files";
    kinds_all: "Dosya ve klasör", "Files and folders";
    kinds_files: "Yalnızca dosyalar", "Files only";
    kinds_folders: "Yalnızca klasörler", "Folders only";
    size: "Boyut", "Size";
    modified: "Değiştirilme", "Modified";
    created: "Oluşturulma", "Created";
    any: "Herhangi", "Any";
    today: "Bugün", "Today";
    week: "Son 7 gün", "Last 7 days";
    month: "Son 30 gün", "Last 30 days";
    year: "Son 365 gün", "Last 365 days";
    name: "Ad", "Name";
    folder: "Klasör", "Folder";
    results: "sonuç", "results";
    searching: "Aranıyor…", "Searching…";
    bad_regex: "Geçersiz düzenli ifade", "Invalid regular expression";
    bad_size: "Geçersiz boyut", "Invalid size";
    bad_date: "Geçersiz tarih", "Invalid date";
    not_found: "Konum okunamadı", "The location could not be read";

    open: "Aç", "Open";
    reveal: "Konumunu aç", "Open location";
    copy_path: "Yolu kopyala", "Copy path";
    copy_name: "Adı kopyala", "Copy name";
    copy_line: "Satırı kopyala", "Copy line";
    search_here: "Burada dosya ara", "Search files here";
    content_here: "Burada içerik ara", "Search content here";
    analyze_here: "Disk kullanımını analiz et", "Analyze disk usage";
    exclude_here: "Bu klasörü indeksten hariç tut", "Exclude this folder from the index";
    copied: "Kopyalandı", "Copied";
    clipboard_failed: "Pano kullanılamadı", "The clipboard could not be used";
    open_failed: "Açılamadı", "Could not open";

    content_hint: "Dosyaların içinde ara", "Search inside files";
    content_empty: "Bir metin yazın, konum seçin ve Enter'a basın.", "Type a text, choose a location and press Enter.";
    extensions_hint: "Uzantılar: rs, txt (boş: hepsi)", "Extensions: rs, txt (empty: all)";
    excludes_hint: "Hariç: node_modules, target", "Exclude: node_modules, target";
    gitignore: ".gitignore", ".gitignore";
    encoding: "Kodlama", "Encoding";
    automatic: "Otomatik", "Automatic";
    size_limit: "En büyük dosya", "Largest file";
    unlimited: "Sınırsız", "Unlimited";
    matches: "eşleşme", "matches";
    in_files: "dosyada", "files";
    searched: "tarandı", "searched";
    skipped_binary: "ikili atlandı", "binary skipped";
    unreadable: "okunamadı", "unreadable";
    truncated: "sonuç sınırına ulaşıldı", "result limit reached";
    preparing: "Dosya listesi hazırlanıyor…", "Preparing the file list…";
    preview: "Önizleme", "Preview";
    preview_failed: "Dosya okunamadı veya değişti.", "The file could not be read or has changed.";

    analyze: "Analiz et", "Analyze";
    disk_empty: "Bir disk veya klasör seçip Analiz et'e basın. Klasörü pencereye de bırakabilirsiniz.", "Choose a disk or folder and press Analyze. You can also drop a folder here.";
    disk_filter: "Filtre: ext:mp4, size:>100mb …", "Filter: ext:mp4, size:>100mb …";
    tab_tree: "Klasörler", "Folders";
    tab_map: "Harita", "Map";
    tab_files: "En büyük dosyalar", "Largest files";
    tab_folders: "En büyük klasörler", "Largest folders";
    tab_types: "Dosya türleri", "File types";
    share: "Oran", "Share";
    on_disk: "Diskte", "On disk";
    files: "Dosya", "Files";
    folders: "Klasör", "Folders";
    file_type: "Tür", "Type";
    no_extension: "(uzantısız)", "(no extension)";
    export: "Dışa aktar", "Export";
    export_folders: "klasörler", "folders";
    export_all: "tüm dosyalar", "all files";
    exported: "Kaydedildi", "Saved";
    export_failed: "Dışa aktarılamadı", "Export failed";
    analyzing: "Analiz ediliyor…", "Analyzing…";
    outdated: "İndeks yenilendi. Yeniden analiz edin.", "The index was rebuilt. Analyze again.";
    denied: "erişilemeyen klasör", "inaccessible folders";
    excluded: "hariç tutulan", "excluded";
    links: "sabit bağlantı", "hard links";
    up: "Üst klasör", "Parent folder";
    media: "Medya", "Media";
    archives: "Arşiv ve disk imajı", "Archives and disk images";
    programs: "Program ve kitaplık", "Programs and libraries";
    other: "Diğer", "Other";

    appearance: "Görünüm", "Appearance";
    theme: "Tema", "Theme";
    system: "Sistem", "System";
    light: "Açık", "Light";
    dark: "Koyu", "Dark";
    contrast: "Yüksek karşıtlık", "High contrast";
    language: "Dil", "Language";
    renderer: "Çizim (yeniden başlatınca geçerli)", "Rendering (after restart)";
    cpu: "İşlemci (CPU)", "Processor (CPU)";
    gpu: "Gerekince ekran kartı (GPU)", "Graphics card (GPU) when needed";
    indexed: "İndekslenen diskler", "Indexed disks";
    index_on: "İndeksleniyor", "Indexed";
    index_off: "Kapalı", "Off";
    rebuild: "Yeniden tara", "Rescan";
    fast_scan: "Hızlı tara (yönetici)", "Fast scan (administrator)";
    exclusions: "Hariç tutulanlar", "Exclusions";
    exclusions_hint: "Klasör yolu veya ad kalıbı, ör. node_modules, *.cache", "Folder path or name pattern, e.g. node_modules, *.cache";
    add: "Ekle", "Add";
    remove: "Kaldır", "Remove";
    limits: "Kaynak sınırları", "Resource limits";
    cpu_limit: "İşlemci payı", "Processor share";
    memory_limit: "İndeks belleği", "Index memory";
    io_limit: "İçerik okuma hızı", "Content read speed";
    battery: "Pilde daha az çalış", "Work less on battery";
    on: "Açık", "On";
    off: "Kapalı", "Off";
    privacy: "Gizlilik", "Privacy";
    privacy_note: "Tüm veriler bu bilgisayarda kalır. Uygulama ağa bağlanmaz.", "All data stays on this computer. The application never connects to the network.";
    keep_history: "Arama geçmişini sakla", "Keep search history";
    index_files: "İndeks dosyaları", "Index files";
    index_delete: "Sil ve yeniden oluştur", "Delete and rebuild";
    about: "Hakkında", "About";

    entries: "öğe", "items";
    loading: "yükleniyor", "loading";
    scanning: "taranıyor", "scanning";
    rescanning: "yenileniyor", "refreshing";
    live: "güncel", "up to date";
    static_: "izlenemiyor, düzenli taranıyor", "not watchable, scanned periodically";
    offline: "bağlı değil", "offline";
    full: "bellek sınırı doldu", "memory limit reached";
    no_index: "İndekslenen disk yok", "No indexed disks";
    memory: "Bellek", "Memory";
    disk: "Disk", "Disk";
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_text_exists_in_both_languages() {
        for (name, tr, en) in ALL {
            assert!(!tr.trim().is_empty() && !en.trim().is_empty(), "{name}");
        }
        assert_eq!(Lang::Turkish.texts().search, "Ara");
        assert_eq!(Lang::English.texts().search, "Search");
    }
}
