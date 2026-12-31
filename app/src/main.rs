// no console window behind the app on Windows
#![cfg_attr(windows, windows_subsystem = "windows")]

mod audio;
mod editor;
mod export;
mod mcp;
mod remote;
mod style;

use eframe::egui;
use std::path::PathBuf;

fn main() -> anyhow::Result<()> {
    // `skorch mcp` is the AI's end of the bridge: no window, only stdin and stdout
    if std::env::args_os().nth(1).is_some_and(|a| a == "mcp") {
        mcp::serve_stdio();
        return Ok(());
    }
    // a file named on the command line is opened, for "open with" and for testing
    let open = std::env::args_os()
        .nth(1)
        .filter(|a| !a.to_string_lossy().starts_with('-'))
        .map(PathBuf::from);
    let viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 820.0])
        .with_min_inner_size([960.0, 600.0])
        .with_app_id("skorch")
        .with_decorations(false)
        .with_transparent(true);
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        // On Wayland a minimised window is never given its next buffer, so waiting for it would
        // stop the whole UI thread, and the AI's calls with it. The compositor prevents tearing
        // anyway, and `remote::serve` bounds the frame rate
        vsync: std::env::var_os("WAYLAND_DISPLAY").is_none(),
        ..Default::default()
    };
    eframe::run_native(
        "Skorch",
        options,
        Box::new(move |cc| Ok(Box::new(editor::Editor::new(cc, open)))),
    )
    .map_err(|e| anyhow::anyhow!("the window could not open: {e}"))?;
    editor::update::relaunch();
    Ok(())
}
