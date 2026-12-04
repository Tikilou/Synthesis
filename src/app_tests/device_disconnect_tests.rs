// SPDX-License-Identifier: AGPL-3.0-only
use super::*;

#[test]
fn a_source_loss_during_play_requires_the_disconnect_prompt() {
    assert!(should_show_device_disconnect(Screen::Play, true));
    assert!(!should_show_device_disconnect(Screen::Play, false));
    assert!(!should_show_device_disconnect(Screen::Settings, true));
    assert!(!should_show_device_disconnect(Screen::Library, true));
}
