// SPDX-License-Identifier: AGPL-3.0-only
fn main() {
    // Configure GTK before the application initializes GTK or starts workers.
    // Disable OpenGL; Vulkan is preferred and Cairo remains the fallback.
    // SAFETY: this is the executable's single-threaded entry point. The
    // library's run function does not modify the process environment.
    let disabled = std::env::var("GDK_DISABLE").unwrap_or_default();
    if !disabled.split([',', ':', ' ']).any(|s| s == "gl") {
        let value = if disabled.is_empty() {
            "gl".into()
        } else {
            format!("{disabled},gl")
        };
        unsafe { std::env::set_var("GDK_DISABLE", value) };
    }
    if std::env::var_os("GSK_RENDERER").is_none() {
        unsafe { std::env::set_var("GSK_RENDERER", "vulkan") };
    }
    open_synthesia::run();
}
