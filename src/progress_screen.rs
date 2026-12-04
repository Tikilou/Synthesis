// SPDX-License-Identifier: AGPL-3.0-only
//! Song settings and progress details computed from local exercise ledgers.
use crate::{
    Color, State, WHITE, label,
    progress_breakdown::{self, Tab},
    rect,
};
use gtk4::{cairo::Context, glib};
impl State {
    fn progress_track(&self) -> Option<u16> {
        self.song.as_ref().and_then(|song| {
            if self
                .explicit_native_selection(crate::midi::ALL_TRACKS)
                .is_some()
                && !self.loop_state.loop_playback
                && song
                    .notes
                    .iter()
                    .filter(|n| {
                        n.channel != 9
                            && self.parts.as_ref().is_some_and(|p| {
                                p.note_role(n)
                                    .is_some_and(|r| r.playable(self.practice_hand))
                            })
                    })
                    .map(|n| n.track)
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    > 1
            {
                return Some(crate::midi::ALL_TRACKS);
            }
            song.notes
                .iter()
                .filter(|n| {
                    n.channel != 9
                        && self
                            .parts
                            .as_ref()
                            .and_then(|parts| parts.note_role(n))
                            .is_none_or(|r| r.playable(self.practice_hand))
                })
                .map(|n| n.track)
                .min()
        })
    }
    fn recent_song_results(&self) -> Option<progress_breakdown::Breakdown> {
        let track = self.progress_track()?;
        let mode = self.song_setup_mode.history_mode()?;
        Some(progress_breakdown::collect(
            self.profile(),
            &self.song_source,
            track,
            self.practice_hand,
            mode,
            &self.hand_history,
            &self.profile_data.history,
            &self.practice_session.rhythm_history,
        ))
    }
    pub(crate) fn song_setup_option_labels(&self) -> [(f64, &str, bool); 3] {
        let top = self.song_setup_layout.details_top;
        let percussion = self.parts.as_ref().is_none_or(|p| p.percussion_enabled());
        [
            (
                top + 178.,
                self.visual_layout.theme.text("Percussions"),
                percussion,
            ),
            (
                top + 236.,
                self.visual_layout.theme.text("Timbres MIDI"),
                self.audio_state.audio_preferences.allow_program_change,
            ),
            (
                top + 294.,
                self.visual_layout.theme.text("Modulations"),
                !self.clean_expression_enabled(),
            ),
        ]
    }
    pub(crate) fn draw_song_setup_details(&self, ctx: &Context) {
        let top = self.song_setup_layout.details_top;
        // sidebarFrame at (0,44+290), sidebar content at (0,382).
        rect(
            ctx,
            0.,
            top,
            181.,
            self.visual_layout.stage_height - top,
            self.visual_layout.theme.get("menuBackground"),
        );
        for (i, tab) in Tab::ALL.into_iter().enumerate() {
            let y = top + 4. + i as f64 * 58.;
            self.styled_window(
                ctx,
                "settingsWindow",
                7.,
                y,
                167.,
                50.,
                self.visual_layout
                    .theme
                    .get(if self.song_setup_details == tab {
                        "buttonAccept"
                    } else {
                        "buttonFace"
                    }),
            );
            crate::song_setup::draw_caption(
                ctx,
                self.visual_layout.theme.text(tab.title()),
                crate::layout::Rect {
                    x: 7.,
                    y,
                    w: 167.,
                    h: 50.,
                },
                17.,
                WHITE,
                true,
                true,
            );
        }
        for (y, caption, enabled) in self.song_setup_option_labels() {
            self.styled_window(
                ctx,
                "settingsWindow",
                7.,
                y,
                167.,
                50.,
                self.visual_layout.theme.get(if enabled {
                    "buttonAccept"
                } else {
                    "buttonFace"
                }),
            );
            crate::song_setup::draw_caption(
                ctx,
                caption,
                crate::layout::Rect {
                    x: 7.,
                    y,
                    w: 167.,
                    h: 50.,
                },
                17.,
                WHITE,
                true,
                true,
            );
        }
        if self.song_setup_details == Tab::Instructions {
            return;
        }
        rect(
            ctx,
            181.,
            top,
            self.visual_layout.stage_width - 181.,
            self.visual_layout.stage_height - top,
            self.visual_layout.theme.get("menuBackgroundAccent"),
        );
        let base = self.visual_layout.theme.get("textAgainstBackground");
        let Some(results) = self.recent_song_results() else {
            let explanation = if self.song_setup_mode == crate::song_setup::Mode::Watch {
                self.visual_layout
                    .theme
                    .text("Le mode Regarder et écouter n'enregistre pas de score.")
            } else {
                "Aucune partie jouable dans la main sélectionnée."
            };
            label(ctx, explanation, 207., top + 64., 18., base, false, false);
            return;
        };
        if results.records.is_empty() {
            label(
                ctx,
                "Aucun essai enregistré pour ce mode, cette main et cette piste.",
                207.,
                top + 65.,
                18.,
                base,
                false,
                false,
            );
            return;
        }
        if self.song_setup_details == Tab::Scores {
            label(
                ctx,
                &format!(
                    "{} essais enregistrés pour cette sélection",
                    results.records.len()
                ),
                207.,
                top + 42.,
                21.,
                base,
                false,
                true,
            );
            if let Some(last) = results.records.first() {
                label(
                    ctx,
                    &format!(
                        "Dernier essai : {} justes, {} erreurs, {} éléments attendus",
                        last.correct, last.errors, last.total
                    ),
                    207.,
                    top + 106.,
                    19.,
                    base,
                    false,
                    false,
                );
                label(
                    ctx,
                    &format!(
                        "Précision : {} - {}",
                        crate::benchmark::precision_label(last.accuracy()),
                        if last.completed {
                            "Terminé"
                        } else {
                            "Interrompu"
                        }
                    ),
                    207.,
                    top + 148.,
                    19.,
                    base,
                    false,
                    false,
                );
                label(
                    ctx,
                    &format!(
                        "Origine : {} - Total : {} {}",
                        last.source.label(),
                        last.total,
                        last.source.expected_unit()
                    ),
                    207.,
                    top + 181.,
                    16.,
                    base,
                    false,
                    false,
                );
            }
            if let Some(holds) = results.records.first().and_then(|e| e.holds) {
                label(
                    ctx,
                    &format!(
                        "Tenues évaluées : {} correctes, {} erreurs",
                        holds.correct, holds.errors
                    ),
                    207.,
                    top + 319.,
                    17.,
                    base,
                    false,
                    false,
                );
            }
            if let Some(best) = results.best_complete() {
                label(
                    ctx,
                    &format!(
                        "Meilleur essai terminé : {} justes, {} erreurs",
                        best.correct, best.errors
                    ),
                    207.,
                    top + 226.,
                    19.,
                    base,
                    false,
                    false,
                );
                label(
                    ctx,
                    &format!(
                        "Précision : {} (historique local)",
                        crate::benchmark::precision_label(best.accuracy())
                    ),
                    207.,
                    top + 271.,
                    19.,
                    base,
                    false,
                    false,
                );
            } else {
                label(
                    ctx,
                    "Aucun essai terminé.",
                    207.,
                    top + 226.,
                    19.,
                    base,
                    false,
                    false,
                );
            }
        } else {
            // songSettingsSimpleProgressBreakdown: x=181+10,y=338+15,
            // settingsWindow 823x159, 3 columns #1-#3 and 4 rows including date.
            let x = 191.;
            let y = top + 29.;
            label(
                ctx,
                "Trois derniers essais enregistrés",
                x + 10.,
                y,
                19.,
                base,
                false,
                false,
            );
            self.styled_window(
                ctx,
                "settingsWindow",
                x,
                y + 21.,
                823.,
                205.,
                self.visual_layout.theme.get("menuBackground"),
            );
            for (i, heading) in ["#1", "#2", "#3"].iter().enumerate() {
                label(
                    ctx,
                    heading,
                    x + [459., 635., 770.][i],
                    y + 47.,
                    21.,
                    base,
                    true,
                    true,
                );
            }
            let records = results.recent_three().collect::<Vec<_>>();
            let rows = ["Notes justes", "Erreurs", "Précision", "Date"];
            for (row, name) in rows.iter().enumerate() {
                let yy = y + 86. + row as f64 * 36.;
                if row % 2 == 0 {
                    rect(
                        ctx,
                        x + 4.,
                        yy - 15.,
                        815.,
                        32.,
                        Color::rgba(0.25, 0.28, 0.32, 0.38),
                    );
                }
                label(ctx, name, x + 15., yy, 16., base, false, false);
                for (column, record) in records.iter().enumerate() {
                    let text = match row {
                        0 => record.correct.to_string(),
                        1 => record.errors.to_string(),
                        2 => record
                            .accuracy()
                            .map_or("N/A".into(), |n| format!("{:.1}%", n * 100.)),
                        _ => date_local(record.timestamp),
                    };
                    label(
                        ctx,
                        &text,
                        x + [459., 635., 770.][column],
                        yy,
                        16.,
                        base,
                        true,
                        false,
                    );
                }
            }
            label(
                ctx,
                &format!(
                    "Piste {} - Mode {} - {}",
                    self.progress_track().unwrap_or(0) + 1,
                    self.song_setup_mode.name(),
                    self.practice_hand.name()
                ),
                x + 12.,
                y + 261.,
                17.,
                base,
                false,
                false,
            );
            if let Some(mean) = results.mean_accuracy_of_three() {
                label(
                    ctx,
                    &format!(
                        "Précision moyenne des {} essais évalués : {:.1}%",
                        results.graded_count_of_three(),
                        mean * 100.
                    ),
                    x + 12.,
                    y + 304.,
                    18.,
                    base,
                    false,
                    true,
                );
            }
            label(
                ctx,
                "Ces mesures représentent les résultats calculés par Synthesis.",
                x + 12.,
                y + 345.,
                15.,
                base,
                false,
                false,
            );
        }
    }
}
fn date_local(epoch: u64) -> String {
    // Old result ledgers can contain a zero (unknown) timestamp.
    // Avoid inventing a 1970 performance date for legacy records.
    if epoch == 0 {
        return "Date inconnue".into();
    }
    i64::try_from(epoch)
        .ok()
        .and_then(|v| glib::DateTime::from_unix_local(v).ok())
        .and_then(|v| v.format("%d/%m/%Y").ok())
        .map_or_else(|| "Date inconnue".into(), |s| s.to_string())
}
#[cfg(test)]
mod tests {
    #[test]
    fn unrecorded_legacy_timestamp_does_not_claim_a_1970_performance() {
        assert_eq!(super::date_local(0), "Date inconnue");
    }
}
