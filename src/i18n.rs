// SPDX-License-Identifier: AGPL-3.0-only
//! Interface locale, independent of the legacy application identity and theme.
use std::{collections::HashMap, path::PathBuf};
pub const PRODUCT: &str = "Synthesis";
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Locale(usize);
const LANGUAGES: [(&str, &str, &str); 15] = [
    ("fr-FR", "fr", "Français"),
    ("en-US", "", "English"),
    ("de", "de", "Deutsch"),
    ("es-ES", "es", "Español"),
    ("it", "it", "Italiano"),
    ("ca", "ca", "Català"),
    ("nl", "nl", "Nederlands"),
    ("ja", "ja", "日本語"),
    ("pl", "pl", "Polski"),
    ("pt-BR", "pt", "Português"),
    ("ru", "ru", "Русский"),
    ("sl", "sl", "Slovenščina"),
    ("th", "th", "ภาษาไทย"),
    ("tr", "tr", "Türkçe"),
    ("zh-TW", "zh", "繁體中文"),
];
impl Locale {
    pub fn code(self) -> &'static str {
        LANGUAGES[self.0].0
    }
    pub fn label(self) -> &'static str {
        LANGUAGES[self.0].2
    }
    pub fn from_code(code: &str) -> Option<Self> {
        LANGUAGES.iter().position(|l| l.0 == code).map(Self)
    }
    pub fn next(self, reverse: bool) -> Self {
        Self((self.0 + if reverse { LANGUAGES.len() - 1 } else { 1 }) % LANGUAGES.len())
    }
    pub fn path() -> PathBuf {
        crate::history::History::default_path().with_file_name("language.tsv")
    }
    fn decode(text: &str) -> Option<Self> {
        Self::from_code(
            text.strip_suffix('\n')
                .unwrap_or(text)
                .strip_prefix("OSLANG1\t")?,
        )
    }
    pub fn load() -> Self {
        crate::persistence::load_value(&Self::path(), 128, Self::decode)
    }
    pub fn save(self, previous: Self) -> std::io::Result<()> {
        crate::persistence::update_value(
            &Self::path(),
            128,
            Self::decode,
            |stored| crate::persistence::merge_field(stored, &previous, &self),
            |l| Ok(format!("OSLANG1\t{}\n", l.code())),
        )
        .map(|_| ())
    }
    pub fn is_french(self) -> bool {
        self.0 == 0
    }
    /// Position in the closed language list, used by per-locale tables.
    pub(crate) fn index(self) -> usize {
        self.0
    }
}
const EXTENSIONS: &str = include_str!("i18n_extensions.tsv");
/// Column order of catalogs written before the `#langs` header existed.
const LEGACY_COLUMNS: [&str; 4] = ["fr-FR", "en-US", "de", "es-ES"];
type Cells<'a> = [&'a str; LANGUAGES.len()];
/// Rows of an extension catalog, one cell per locale ("" when absent).
/// A `#langs<TAB>code…` header names the locale of each column; without
/// it the legacy French/English/German/Spanish order applies. Unknown
/// codes are ignored so that a newer catalog never breaks an older build.
fn extension_rows(tsv: &str) -> Vec<Cells<'_>> {
    let mut columns: Vec<Option<usize>> = LEGACY_COLUMNS
        .iter()
        .map(|c| Locale::from_code(c).map(Locale::index))
        .collect();
    let mut rows = Vec::new();
    for line in tsv.lines() {
        if let Some(header) = line.strip_prefix("#langs\t") {
            columns = header
                .split('\t')
                .map(|c| Locale::from_code(c.trim()).map(Locale::index))
                .collect();
            continue;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut cells = [""; LANGUAGES.len()];
        for (column, field) in columns.iter().zip(line.split('\t')) {
            if let Some(i) = column {
                cells[*i] = field;
            }
        }
        if !cells[0].is_empty() {
            rows.push(cells);
        }
    }
    rows
}
fn pick<'a>(cells: &Cells<'a>, locale: Locale) -> &'a str {
    [cells[locale.0], cells[1], cells[0]]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}
/// Keyed additions (no French literal lookup), same column order as LANGUAGES.
const KEYED: [(&str, Cells<'static>); 5] = [
    (
        "osynNoPercussion",
        [
            "Sans percussion",
            "No percussion",
            "Keine Schlaginstrumente",
            "Sin percusión",
            "Senza percussioni",
            "Sense percussió",
            "Geen percussie",
            "パーカッションなし",
            "Bez perkusji",
            "Sem percussão",
            "Без ударных",
            "Brez tolkal",
            "ไม่มีเครื่องกระทบ",
            "Perküsyon yok",
            "無打擊樂",
        ],
    ),
    (
        "osynPercussionOn",
        [
            "Percussions : ON",
            "Percussion: ON",
            "Schlagzeug: AN",
            "Percusión: SÍ",
            "Percussioni: ON",
            "Percussió: SÍ",
            "Percussie: AAN",
            "パーカッション：オン",
            "Perkusja: WŁ.",
            "Percussão: LIG.",
            "Ударные: ВКЛ",
            "Tolkala: VKL.",
            "เครื่องกระทบ: เปิด",
            "Perküsyon: AÇIK",
            "打擊樂：開",
        ],
    ),
    (
        "osynPercussionOff",
        [
            "Percussions : OFF",
            "Percussion: OFF",
            "Schlagzeug: AUS",
            "Percusión: NO",
            "Percussioni: OFF",
            "Percussió: NO",
            "Percussie: UIT",
            "パーカッション：オフ",
            "Perkusja: WYŁ.",
            "Percussão: DESL.",
            "Ударные: ВЫКЛ",
            "Tolkala: IZKL.",
            "เครื่องกระทบ: ปิด",
            "Perküsyon: KAPALI",
            "打擊樂：關",
        ],
    ),
    (
        "osynProgramOn",
        [
            "Timbres MIDI : ON",
            "MIDI instruments: ON",
            "MIDI-Klänge: AN",
            "Instrumentos MIDI: SÍ",
            "Strumenti MIDI: ON",
            "Instruments MIDI: SÍ",
            "MIDI-instrumenten: AAN",
            "MIDI音色：オン",
            "Instrumenty MIDI: WŁ.",
            "Instrumentos MIDI: LIG.",
            "Инструменты MIDI: ВКЛ",
            "Inštrumenti MIDI: VKL.",
            "เครื่องดนตรี MIDI: เปิด",
            "MIDI çalgıları: AÇIK",
            "MIDI 樂器：開",
        ],
    ),
    (
        "osynProgramOff",
        [
            "Timbres MIDI : OFF",
            "MIDI instruments: OFF",
            "MIDI-Klänge: AUS",
            "Instrumentos MIDI: NO",
            "Strumenti MIDI: OFF",
            "Instruments MIDI: NO",
            "MIDI-instrumenten: UIT",
            "MIDI音色：オフ",
            "Instrumenty MIDI: WYŁ.",
            "Instrumentos MIDI: DESL.",
            "Инструменты MIDI: ВЫКЛ",
            "Inštrumenti MIDI: IZKL.",
            "เครื่องดนตรี MIDI: ปิด",
            "MIDI çalgıları: KAPALI",
            "MIDI 樂器：關",
        ],
    ),
];
pub(crate) struct Catalog {
    pub locale: Locale,
    keys: HashMap<String, String>,
    literals: HashMap<String, String>,
}
impl Catalog {
    pub fn load(locale: Locale) -> Self {
        let mut keys = HashMap::new();
        keys.insert("synthesia".into(), PRODUCT.into());
        let mut literals = HashMap::new();
        for cells in extension_rows(EXTENSIONS) {
            literals.insert(cells[0].into(), pick(&cells, locale).into());
        }
        for line in include_str!("../assets/ui/labels.tsv").lines() {
            if line.starts_with('#') || line.is_empty() {
                continue;
            }
            let cols: Vec<_> = line.split('\t').collect();
            if let [key, fr, en] = cols.as_slice() {
                let text = if locale.is_french() {
                    *fr
                } else {
                    literals.get(*fr).map(String::as_str).unwrap_or(en)
                }
                .to_owned();
                keys.insert((*key).into(), text.clone());
                literals.entry((*fr).into()).or_insert(text);
            }
        }
        for (k, cells) in KEYED {
            keys.insert(k.into(), pick(&cells, locale).into());
        }
        Self {
            locale,
            keys,
            literals,
        }
    }
    pub fn key<'a>(&'a self, key: &str, fallback: &'a str) -> &'a str {
        self.keys
            .get(key)
            .map(String::as_str)
            .unwrap_or_else(|| self.text(fallback))
    }
    pub fn text<'a>(&'a self, fr: &'a str) -> &'a str {
        self.literals.get(fr).map(String::as_str).unwrap_or(fr)
    }
    #[cfg(test)]
    pub(crate) fn has_literal(&self, key: &str) -> bool {
        self.literals.contains_key(key)
    }
    /// Score feedback is rendered in the active locale. File names and OS
    /// diagnostics remain verbatim; structured counts keep their exact values.
    pub(crate) fn score_message(&self, message: &str) -> String {
        if let Some(t) = self.literals.get(message) {
            return t.clone();
        }
        if self.locale.is_french() {
            return message.to_owned();
        }
        for (prefix, key) in [
            ("Partition enregistrée : ", "Partition enregistrée : %1%"),
            ("Partition exportée : ", "Partition exportée : %1%"),
            ("Partition ouverte : ", "Partition ouverte : %1%"),
            ("Sauvegarde impossible : ", "Sauvegarde impossible : %1%"),
            ("Ouverture impossible : ", "Ouverture impossible : %1%"),
            ("Export impossible : ", "Export impossible : %1%"),
            ("Capture : ", "Capture : %1%"),
        ] {
            if let Some(value) = message.strip_prefix(prefix) {
                return self.text(key).replace("%1%", self.text(value));
            }
        }
        for (suffix, key) in [
            (
                " note(s) copiée(s) · Ctrl+V pour coller",
                "%1% note(s) copiée(s) · Ctrl+V pour coller",
            ),
            (" note(s) collée(s)", "%1% note(s) collée(s)"),
            (
                " note(s) supprimée(s) · Ctrl+Z pour annuler",
                "%1% note(s) supprimée(s) · Ctrl+Z pour annuler",
            ),
        ] {
            if let Some(n) = message
                .strip_suffix(suffix)
                .filter(|n| n.parse::<usize>().is_ok())
            {
                return self.text(key).replace("%1%", n);
            }
        }
        if message.starts_with("Partition importée : ")
            || message.starts_with("Capture quantifiée : ")
        {
            let mut out = Vec::new();
            for chunk in message.split([',', ';']).map(str::trim) {
                let translated = if let Some(value) = chunk
                    .strip_prefix("Partition importée : ")
                    .and_then(|v| v.strip_suffix(" notes"))
                {
                    self.text("Partition importée : %1% notes")
                        .replace("%1%", value)
                } else if let Some(value) = chunk
                    .strip_prefix("Capture quantifiée : ")
                    .and_then(|v| v.strip_suffix(" notes"))
                {
                    self.text("Capture quantifiée : %1% notes")
                        .replace("%1%", value)
                } else if let Some((n, rest)) = chunk
                    .split_once(' ')
                    .filter(|(n, _)| n.parse::<usize>().is_ok())
                {
                    self.text(&format!("%1% {rest}")).replace("%1%", n)
                } else {
                    self.text(chunk).to_owned()
                };
                out.push(translated);
            }
            return out.join(" · ");
        }
        message.to_owned()
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_catalogs_cover_the_core_interface_and_shortcuts() {
        let mut locale = Locale::default();
        for _ in 0..15 {
            let catalog = Catalog::load(locale);
            for key in [
                "playSong",
                "freePlay",
                "settings",
                "exit",
                "modeMelody2",
                "modeRhythm2",
                "modeRecital2",
                "songComposer",
            ] {
                assert!(!catalog.key(key, "").is_empty(), "{key}");
            }
            for command in crate::shortcuts::COMMANDS {
                assert!(
                    catalog.literals.contains_key(command.title()),
                    "{}",
                    command.title()
                );
            }
            assert!(
                catalog
                    .keys
                    .values()
                    .chain(catalog.literals.values())
                    .all(|s| !s.contains('\u{2014}'))
            );
            locale = locale.next(false);
        }
        let en = Catalog::load(Locale::default().next(false));
        assert_eq!(en.key("playSong", ""), "Play a song");
        assert_eq!(en.text("Plein écran"), "Fullscreen");
    }

    #[test]
    fn score_feedback_preserves_paths_and_counts_in_all_locales() {
        let mut l = Locale::default();
        for _ in 0..15 {
            let c = Catalog::load(l);
            let path = "/tmp/Ma partition 42, finale.mid";
            assert!(
                c.score_message(&format!("Partition exportée : {path}"))
                    .contains(path)
            );
            let m=c.score_message("Partition importée : 27 notes, rythme quantifié, 3 notes raccourcies ; enregistrez au format natif pour poursuivre l’édition");
            assert!(m.contains("27") && m.contains('3'));
            assert!(!m.contains("%1%"));
            if !l.is_french() {
                assert!(!m.contains("Partition importée :"));
                assert!(!m.contains("notes raccourcies"));
            }
            let m = c.score_message("5 note(s) supprimée(s) · Ctrl+Z pour annuler");
            assert!(m.contains('5') && m.contains("Ctrl+Z"));
            l = l.next(false);
        }
    }
    #[test]
    fn codes_cycle_and_invalid_values() {
        let mut l = Locale::default();
        for _ in 0..15 {
            assert_eq!(Locale::from_code(l.code()), Some(l));
            l = l.next(false);
        }
        assert_eq!(l, Locale::default());
        assert_eq!(l.next(true).next(false), l);
        assert!(Locale::from_code("../../etc/passwd").is_none());
        assert!(Locale::decode("OSLANG1\tinvalid\n").is_none());
    }

    /// `%1%`-style parameters (original resources), plus `{…}` and printf
    /// markers in case a format string is ever stored in the catalog.
    fn markers(s: &str) -> Vec<String> {
        let mut out = Vec::new();
        let b: Vec<char> = s.chars().collect();
        let mut i = 0;
        while i < b.len() {
            let rest: String = b[i..].iter().collect();
            if b[i] == '{'
                && let Some(end) = rest.find('}')
            {
                out.push(rest[..=end].to_owned());
                i += rest[..=end].chars().count();
                continue;
            }
            if b[i] == '%' {
                let digits: String = b[i + 1..]
                    .iter()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if !digits.is_empty() && b.get(i + 1 + digits.len()) == Some(&'%') {
                    out.push(format!("%{digits}%"));
                    i += digits.len() + 2;
                    continue;
                }
                if matches!(b.get(i + 1), Some('s' | 'd' | 'u' | 'f')) {
                    out.push(format!("%{}", b[i + 1]));
                    i += 2;
                    continue;
                }
            }
            i += 1;
        }
        out.sort();
        out
    }
    /// Keys reached through Ctrl+… (the modifier names between may be
    /// localised as in the French source, the final key never is).
    fn shortcuts(s: &str) -> Vec<String> {
        let mut out: Vec<String> = s
            .match_indices("Ctrl+")
            .map(|(i, _)| {
                let token: String = s[i..]
                    .chars()
                    .take_while(|c| !c.is_whitespace() && *c != ':' && *c != '：')
                    .collect();
                token.rsplit('+').next().unwrap_or_default().to_owned()
            })
            .collect();
        out.push("↑↓".repeat(s.matches("↑↓").count()));
        out.sort();
        out
    }
    #[test]
    fn extension_catalog_is_complete_and_consistent() {
        let raw: Vec<&str> = EXTENSIONS
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect();
        let header = EXTENSIONS
            .lines()
            .find_map(|l| l.strip_prefix("#langs\t"))
            .expect("explicit #langs header");
        let codes: Vec<&str> = header.split('\t').collect();
        assert_eq!(
            codes,
            LANGUAGES.map(|l| l.0),
            "header lists every locale in order"
        );
        let rows = extension_rows(EXTENSIONS);
        assert_eq!(rows.len(), raw.len());
        let mut seen = std::collections::BTreeSet::new();
        for (line, cells) in raw.iter().zip(&rows) {
            assert_eq!(line.split('\t').count(), LANGUAGES.len(), "{line}");
            assert!(seen.insert(cells[0]), "duplicate {}", cells[0]);
            for (cell, l) in cells.iter().zip(LANGUAGES) {
                assert!(!cell.is_empty(), "{} missing: {}", l.0, cells[0]);
                assert_eq!(cell.trim(), *cell, "{} spaces: {cell}", l.0);
                assert!(!cell.contains("Synthesia"), "{}: {cell}", l.0);
                assert_eq!(markers(cell), markers(cells[0]), "{}: {cell}", l.0);
                assert_eq!(shortcuts(cell), shortcuts(cells[1]), "{}: {cell}", l.0);
            }
        }
        for (key, cells) in KEYED {
            for cell in cells {
                assert!(!cell.is_empty() && !cell.contains("Synthesia"), "{key}");
            }
        }
        assert_eq!(
            markers("%1% Note Combo! {name} %s 100 %"),
            ["%1%", "%s", "{name}"]
        );
        assert_eq!(
            shortcuts("Ctrl+Maj+M/X : export · Ctrl+F5：x"),
            ["", "F5", "M/X"]
        );
    }
    #[test]
    fn legacy_and_partial_rows_fall_back_to_english_then_french() {
        let legacy = "# French\tEnglish\tGerman\tSpanish\nOui\tYes\tJa\tSí\nSeul\n";
        let rows = extension_rows(legacy);
        assert_eq!(rows.len(), 2);
        let de = Locale::from_code("de").unwrap();
        let ja = Locale::from_code("ja").unwrap();
        assert_eq!(pick(&rows[0], de), "Ja");
        assert_eq!(pick(&rows[0], ja), "Yes");
        assert_eq!(pick(&rows[1], ja), "Seul");
        let partial = "#langs\tfr-FR\ten-US\tja\txx-XX\nNon\t\t\tignored\nBas\tLow\t低\n";
        let rows = extension_rows(partial);
        assert_eq!(pick(&rows[0], ja), "Non");
        assert_eq!(pick(&rows[1], ja), "低");
        assert_eq!(pick(&rows[1], de), "Low");
        assert_eq!(pick(&rows[1], Locale::default()), "Bas");
    }
}
