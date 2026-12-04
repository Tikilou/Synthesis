// SPDX-License-Identifier: AGPL-3.0-only
#[test]
fn footer_uses_the_package_version() {
    assert_eq!(
        super::home_version_label(),
        format!("Synthesis {}", env!("CARGO_PKG_VERSION"))
    );
}
