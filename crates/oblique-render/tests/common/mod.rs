//! Shared by the GPU tests: a renderer, or a printed reason to skip.

pub mod dump;

use oblique_render::Renderer;

/// A headless renderer, or `None` with the reason printed when this machine has no adapter
/// (CI on Ubuntu). `OBLIQUE_REQUIRE_GPU=1` turns that into a failure, so the local `just check`
/// never skips silently on the Mac.
pub fn renderer() -> Option<Renderer> {
    match Renderer::new() {
        Ok(r) => Some(r),
        Err(e) => {
            if std::env::var("OBLIQUE_REQUIRE_GPU").is_ok_and(|v| v == "1") {
                panic!("OBLIQUE_REQUIRE_GPU=1 but there is no GPU renderer: {e}");
            }
            eprintln!("SKIPPED (no GPU adapter): {e}");
            None
        }
    }
}
