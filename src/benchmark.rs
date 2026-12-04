// SPDX-License-Identifier: AGPL-3.0-only
use crate::{Color, Screen, State, WHITE, hand_history, label, parts, score_ledger};
use gtk4::cairo::Context;
use std::io;
use std::path::{Path, PathBuf};

pub fn mode_name(mode: hand_history::Mode) -> &'static str {
    match mode {
        hand_history::Mode::Melody => "Mélodie",
        hand_history::Mode::Rhythm => "Rythme",
        hand_history::Mode::Recital => "Récital",
    }
}
fn hand_name(hand: parts::Hand) -> &'static str {
    hand.name()
}
const HISTORY_PAGE_SIZE: usize = 11;
pub fn history_page_count(len: usize) -> usize {
    len.max(1).div_ceil(HISTORY_PAGE_SIZE)
}
pub fn history_range(len: usize, page: usize) -> std::ops::Range<usize> {
    let start = page.min(history_page_count(len) - 1) * HISTORY_PAGE_SIZE;
    start..(start + HISTORY_PAGE_SIZE).min(len)
}
pub struct Overview {
    pub attempts: usize,
    pub completed: usize,
    pub good: u64,
    pub errors: u64,
}
pub fn overview(rows: &[score_ledger::Attempt]) -> Overview {
    Overview {
        attempts: rows.len(),
        completed: rows.iter().filter(|e| e.completed).count(),
        good: rows.iter().map(|e| u64::from(e.correct)).sum(),
        errors: rows.iter().map(|e| u64::from(e.errors)).sum(),
    }
}
fn field(value: &str) -> String {
    // Keep formula-like user-supplied names literal when opened in a spreadsheet.
    let escaped = value.replace('"', "\"\"");
    let guarded = if value.starts_with(['\t', '\r', '\n'])
        || value
            .trim_start_matches(|c: char| c.is_whitespace() || c.is_control() || c == '\u{feff}')
            .starts_with(['=', '+', '-', '@'])
    {
        format!("'{escaped}")
    } else {
        escaped
    };
    format!("\"{guarded}\"")
}
pub fn precision_label(accuracy: Option<f64>) -> String {
    accuracy.map_or_else(
        || "non évaluée".to_owned(),
        |value| format!("{:.1}%", value * 100.),
    )
}
pub fn csv(rows: &[score_ledger::Attempt]) -> String {
    let mut out =
        "profil,morceau,piste,main,mode,justes,erreurs,total,termine,precision_pct,epoch,source,unite_total,evenements_comptabilises,tenues_correctes,tenues_erreurs\n"
            .to_owned();
    for e in rows {
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}\n",
            field(&e.profile),
            field(&e.song),
            e.track,
            field(hand_name(e.hand)),
            field(mode_name(e.mode)),
            e.correct,
            e.errors,
            e.expected,
            e.completed,
            e.accuracy()
                .map_or_else(String::new, |v| format!("{:.2}", v * 100.)),
            e.timestamp,
            field(e.source.label()),
            field(e.source.expected_unit()),
            e.observed(),
            e.holds.map_or_else(String::new, |h| h.correct.to_string()),
            e.holds.map_or_else(String::new, |h| h.errors.to_string())
        ));
    }
    out
}
/// Parse the XDG user-dirs declaration without shell evaluation.
fn desktop_from_config(home: &Path, config: &str) -> Option<PathBuf> {
    for line in config.lines() {
        let Some(value) = line.trim().strip_prefix("XDG_DESKTOP_DIR=") else {
            continue;
        };
        let Some(value) = value.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
            continue;
        };
        let path = if value == "$HOME" {
            home.to_owned()
        } else if let Some(relative) = value.strip_prefix("$HOME/") {
            home.join(relative)
        } else {
            PathBuf::from(value)
        };
        if path.is_absolute()
            && !path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Some(path);
        }
    }
    None
}
fn user_dirs_config(home: &Path, config_home: Option<&Path>) -> PathBuf {
    config_home
        .filter(|path| path.is_absolute())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| home.join(".config"))
        .join("user-dirs.dirs")
}
fn export_directory() -> PathBuf {
    if let Some(p) = std::env::var_os("OPEN_SYNTHESIA_EXPORT_DIR") {
        return PathBuf::from(p);
    }
    if let Some(p) = std::env::var_os("XDG_DESKTOP_DIR") {
        let path = PathBuf::from(p);
        if path.is_dir() {
            return path;
        }
    }
    if let Some(home) = crate::app_paths::home() {
        let config_home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        let config_path = user_dirs_config(&home, config_home.as_deref());
        if let Ok(config) = crate::persistence::read_regular_text(&config_path, 64 * 1024)
            && let Some(desktop) = desktop_from_config(&home, &config)
            && desktop.is_dir()
        {
            return desktop;
        }
        for name in ["Desktop", "Bureau"] {
            let desktop = home.join(name);
            if desktop.is_dir() {
                return desktop;
            }
        }
    }
    crate::app_paths::state_file("exports")
}
pub fn save_export(rows: &[score_ledger::Attempt], song: &str) -> io::Result<PathBuf> {
    let dir = export_directory();
    let stem = Path::new(song)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("morceau");
    let stem: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(46)
        .collect();
    let stem = if stem.is_empty() { "morceau" } else { &stem };
    let data = csv(rows);
    crate::persistence::publish_unique(&dir, data.as_bytes(), |attempt| {
        format!("opensynthesia-{stem}-{attempt:03}.csv")
    })
}
impl State {
    pub(crate) fn draw_benchmark(&self, ctx: &Context) {
        self.header(ctx, "Résultats");
        let rows = score_ledger::for_song(
            self.profile(),
            &self.song_source,
            &self.hand_history,
            &self.profile_data.history,
            &self.practice_session.rhythm_history,
        );
        let summary = overview(&rows);
        let base = self.visual_layout.theme.get("textAgainstBackground");
        let song_name = crate::history::short_song(Path::new(&self.song_source));
        label(
            ctx,
            &crate::settings_ui::ellipsize(
                ctx,
                &format!("{} : {song_name}", self.visual_layout.theme.text("Morceau")),
                23.,
                self.visual_layout.stage_width - 275.,
                false,
                true,
            ),
            30.,
            90.,
            23.,
            base,
            false,
            false,
        );
        label(
            ctx,
            &crate::settings_ui::ellipsize(
                ctx,
                &format!(
                    "{} : {}",
                    self.visual_layout.theme.text("Profil"),
                    self.profile()
                ),
                18.,
                self.visual_layout.stage_width - 60.,
                false,
                true,
            ),
            30.,
            124.,
            18.,
            base,
            false,
            false,
        );
        label(
            ctx,
            &format!(
                "{} essais - {} terminés - {} réussites - {} erreurs",
                summary.attempts, summary.completed, summary.good, summary.errors
            ),
            30.,
            172.,
            18.,
            base,
            false,
            false,
        );
        self.button(
            ctx,
            self.visual_layout.stage_width - 222.,
            55.,
            211.,
            44.,
            "Exporter CSV",
            true,
        );
        // Three-column page inspired by benchmarkScreen's text1/2/3.
        for (x, heading) in [
            (40., "Mode / Main"),
            (362., "Piste / Précision"),
            (706., "Résultat"),
        ] {
            label(
                ctx,
                heading,
                x,
                217.,
                18.,
                self.visual_layout.theme.get("textAgainstBackground"),
                false,
                true,
            );
        }
        if rows.is_empty() {
            label(
                ctx,
                "Aucun résultat enregistré pour ce morceau.",
                40.,
                285.,
                21.,
                base,
                false,
                false,
            );
        } else {
            for (i, e) in rows
                .iter()
                .enumerate()
                .skip(history_range(rows.len(), self.benchmark_page).start)
                .take(HISTORY_PAGE_SIZE)
            {
                let y = 262. + (i % HISTORY_PAGE_SIZE) as f64 * 37.;
                let shade = if i % 2 == 0 {
                    Color::rgba(0.14, 0.18, 0.23, 0.48)
                } else {
                    Color::rgba(0.21, 0.25, 0.30, 0.48)
                };
                crate::rect(
                    ctx,
                    25.,
                    y - 19.,
                    self.visual_layout.stage_width - 50.,
                    35.,
                    shade,
                );
                label(
                    ctx,
                    &format!("{} / {}", mode_name(e.mode), hand_name(e.hand)),
                    40.,
                    y,
                    16.,
                    WHITE,
                    false,
                    false,
                );
                label(
                    ctx,
                    &format!(
                        "{} / {}",
                        crate::midi::track_label(e.track),
                        precision_label(e.accuracy())
                    ),
                    362.,
                    y,
                    16.,
                    WHITE,
                    false,
                    false,
                );
                label(
                    ctx,
                    &format!(
                        "{} / {} justes{}",
                        e.correct,
                        e.observed(),
                        if e.completed {
                            " - terminé"
                        } else {
                            " - incomplet"
                        }
                    ),
                    706.,
                    y,
                    16.,
                    WHITE,
                    false,
                    false,
                );
            }
        }
        if rows.len() > HISTORY_PAGE_SIZE {
            let y = self.visual_layout.stage_height - 94.;
            self.button(ctx, 32., y, 160., 44., "Précédents", false);
            self.button(ctx, 214., y, 160., 44., "Suivants", false);
            label(
                ctx,
                &format!(
                    "Page {} / {} - {} essais enregistrés",
                    self.benchmark_page.min(history_page_count(rows.len()) - 1) + 1,
                    history_page_count(rows.len()),
                    rows.len()
                ),
                395.,
                y + 29.,
                17.,
                base,
                false,
                false,
            );
        }
        if !self.message.is_empty() {
            label(
                ctx,
                &self.message.chars().take(115).collect::<String>(),
                26.,
                self.visual_layout.stage_height - 28.,
                14.,
                base,
                false,
                false,
            );
        }
    }
    pub(crate) fn benchmark_click(&mut self, x: f64, y: f64) {
        if (self.visual_layout.stage_height - 94. ..self.visual_layout.stage_height - 50.)
            .contains(&y)
            && (32. ..374.).contains(&x)
        {
            let n = score_ledger::for_song(
                self.profile(),
                &self.song_source,
                &self.hand_history,
                &self.profile_data.history,
                &self.practice_session.rhythm_history,
            )
            .len();
            if n > HISTORY_PAGE_SIZE {
                if (32. ..192.).contains(&x) {
                    self.benchmark_page = self.benchmark_page.saturating_sub(1);
                } else if (214. ..374.).contains(&x) {
                    self.benchmark_page = (self.benchmark_page + 1).min(history_page_count(n) - 1);
                }
            }
            return;
        }
        if y < 44. && x < 125. {
            self.screen = Screen::SongSetup;
            return;
        }
        if (55. ..99.).contains(&y) && x >= self.visual_layout.stage_width - 222. {
            let rows = score_ledger::for_song(
                self.profile(),
                &self.song_source,
                &self.hand_history,
                &self.profile_data.history,
                &self.practice_session.rhythm_history,
            );
            self.message = match save_export(&rows, &self.song_source) {
                Ok(path) => format!("Résultats enregistrés : {}", path.display()),
                Err(e) => format!("Impossible d'exporter : {e}"),
            };
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn xdg_desktop_dir_is_parsed_without_expanding_commands() {
        let home = Path::new("/home/example");
        assert_eq!(
            desktop_from_config(home, "XDG_DESKTOP_DIR=\"$HOME/Bureau\""),
            Some(PathBuf::from("/home/example/Bureau"))
        );
        assert!(desktop_from_config(home, "XDG_DESKTOP_DIR=\"$HOME/../secrets\"").is_none());
        assert!(desktop_from_config(home, "XDG_DESKTOP_DIR=\"$(touch bad)\"").is_none());
        assert_eq!(
            desktop_from_config(home, "XDG_DESKTOP_DIR=\"$HOME\""),
            Some(home.to_owned())
        );
        assert_eq!(
            user_dirs_config(home, Some(Path::new("/custom/config"))),
            PathBuf::from("/custom/config/user-dirs.dirs")
        );
        assert_eq!(
            user_dirs_config(home, Some(Path::new("relative"))),
            home.join(".config/user-dirs.dirs")
        );
    }
    #[test]
    fn csv_formula_prefix_is_guarded_even_after_whitespace() {
        for input in [" =1", "\n+1", "\tplain", "  @x", "\u{feff}-1"] {
            assert!(field(input).starts_with("\"'"), "{input:?}");
        }
        assert_eq!(field("普通"), "\"普通\"");
    }
    #[test]
    fn exported_scores_are_factual_and_safely_escaped() {
        let sample = score_ledger::Attempt {
            profile: "=danger".into(),
            song: "Morceau,\"test\"".into(),
            track: 1,
            hand: parts::Hand::Right,
            mode: hand_history::Mode::Recital,
            source: score_ledger::Source::PerHand,
            correct: 5,
            errors: 2,
            expected: 7,
            completed: true,
            timestamp: 123,
            holds: None,
        };
        let rows = vec![sample];
        assert_eq!(overview(&rows).completed, 1);
        let exported = csv(&rows);
        assert!(exported.contains("\"'=danger\""));
        assert!(exported.contains("\"Morceau,\"\"test\"\"\""));
        assert!(exported.contains("Récital"));
        assert!(exported.contains(",5,2,7,true,71.43,123"));
        assert!(exported.contains("\"OHAND1\""));
        let mut durations = rows[0].clone();
        durations.source = score_ledger::Source::LegacyMelody;
        durations.holds = Some(score_ledger::HoldSummary {
            correct: 2,
            errors: 1,
        });
        let export = csv(&[durations]);
        assert!(export.contains("tenues_correctes,tenues_erreurs"));
        assert!(export.ends_with(",2,1\n"));
        assert!(
            csv(&rows).ends_with(",,\n"),
            "No duration grades must export as empty cells"
        );
    }
    #[test]
    fn undefined_accuracy_is_never_published_as_zero_percent() {
        let mut row = score_ledger::Attempt {
            profile: "Joueur".into(),
            song: "Song".into(),
            track: 0,
            hand: parts::Hand::Both,
            mode: hand_history::Mode::Melody,
            source: score_ledger::Source::PerHand,
            correct: 0,
            errors: 0,
            expected: 12,
            completed: false,
            timestamp: 456,
            holds: None,
        };
        assert_eq!(row.accuracy(), None);
        assert_eq!(precision_label(row.accuracy()), "non évaluée");
        let text = csv(&[row.clone()]);
        assert!(text.contains(",0,0,12,false,,456,"));
        assert!(!text.contains("0.00,456"));
        row.errors = 4;
        assert_eq!(precision_label(row.accuracy()), "0.0%");
        assert!(csv(&[row]).contains(",0,4,12,false,0.00,456,"));
    }
    #[test]
    fn local_history_pages_cover_all_attempts_without_overlap_or_overflow() {
        assert_eq!(history_page_count(0), 1);
        assert_eq!(history_page_count(11), 1);
        assert_eq!(history_page_count(12), 2);
        assert_eq!(history_page_count(37), 4);
        assert_eq!(history_range(0, 0), 0..0);
        assert_eq!(history_range(11, 7), 0..11);
        assert_eq!(history_range(12, 0), 0..11);
        assert_eq!(history_range(12, 1), 11..12);
        assert_eq!(history_range(37, 3), 33..37);
        assert_eq!(history_range(37, usize::MAX), 33..37);
        let flattened = (0..history_page_count(37))
            .flat_map(|page| history_range(37, page))
            .collect::<Vec<_>>();
        assert_eq!(flattened, (0..37).collect::<Vec<_>>());
    }
}
