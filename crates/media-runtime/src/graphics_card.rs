//! Whether a graphics card draws for this computer's programs. Without one the
//! processor draws, and the players take the paths that cost it least.

/// The renderer big-compositor's session was started with.
const COMPOSITOR_RENDERER: &str = "BIG_COMPOSITOR_RENDERER";

/// big-compositor composing with Pixman, its session without graphics
/// acceleration.
const SOFTWARE_COMPOSITOR: &str = "2d";

/// `false` where the processor draws: the session or Mesa was told so, or the
/// kernel offers no card that draws, as in a virtual machine without 3D.
#[must_use]
pub fn draws() -> bool {
    let composes_in_software =
        std::env::var_os(COMPOSITOR_RENDERER).is_some_and(|name| name == SOFTWARE_COMPOSITOR);
    !composes_in_software
        && !big_os_kit::subprocess::software_rendering_requested()
        && has_render_node(std::path::Path::new("/dev/dri"))
}

/// Whether `directory` holds a render node, which the kernel makes for every
/// card a program can draw on.
fn has_render_node(directory: &std::path::Path) -> bool {
    std::fs::read_dir(directory).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|entry| entry.file_name().as_encoded_bytes().starts_with(b"renderD"))
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn screen_alone_draws_nothing() {
        let directory = tempfile::tempdir().unwrap();
        assert!(!super::has_render_node(&directory.path().join("dri")));
        std::fs::write(directory.path().join("card0"), "").unwrap();
        assert!(!super::has_render_node(directory.path()));
        std::fs::write(directory.path().join("renderD128"), "").unwrap();
        assert!(super::has_render_node(directory.path()));
    }
}
