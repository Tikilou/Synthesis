#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
root=$(mktemp -d "${TMPDIR:-/tmp}/synthesis-ui-XXXXXXXX")
trap 'rm -rf -- "$root"' EXIT
for test in app::actions::tests::the_compose_dialog_writes_a_piece_into_the_library app::actions::tests::practice_keyboard_help_and_text_modal_are_independent app::actions::tests::score_confirmation_fits_content_in_every_language app::actions::tests::score_track_modal_adapts_to_viewport_and_language app::actions::tests::all_configuration_modals_share_one_window cinema::editor::tests::cinema_studio_gtk_apply_cancel_and_slots; do
    case_dir=$(mktemp -d "$root/case-XXXXXXXX")
    mkdir -p "$case_dir"/{home,data,state,config,cache,tmp,music}
    env HOME="$case_dir/home" XDG_DATA_HOME="$case_dir/data" XDG_STATE_HOME="$case_dir/state" \
        XDG_CONFIG_HOME="$case_dir/config" XDG_CACHE_HOME="$case_dir/cache" TMPDIR="$case_dir/tmp" \
        OPEN_SYNTHESIA_MUSIC_DIR="$case_dir/music" OPEN_SYNTHESIA_AUDIO_DRIVER=file \
        GSK_RENDERER=cairo GTK_A11Y=none GSETTINGS_BACKEND=memory GIO_USE_VFS=local SYNTHESIS_UI_TEST=1 \
        dbus-run-session -- xvfb-run -a -s "-screen 0 1920x1080x24" cargo test --locked -p open-synthesia --lib "$test" -- --ignored --exact --nocapture
done
