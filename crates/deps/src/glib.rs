//! Compile and link rules for programs that use GLib and GTK.

use std::path::Path;

/// Whether a component's compile flags, `-isystem <dir>` pairs among them,
/// include GLib's headers.
pub fn used(cflags: &[String]) -> bool {
    cflags
        .iter()
        .any(|flag| Path::new(flag).ends_with("glib-2.0"))
}

/// Whether a program links GTK. GtkBuilder finds the signal handlers and
/// widget types of a `.ui` file by name among the program's exported symbols.
pub fn links_gtk(flags: &[String]) -> bool {
    flags
        .iter()
        .any(|flag| matches!(flag.as_str(), "-lgtk-3" | "-lgtk-4"))
}
