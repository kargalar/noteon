#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Arc;

use eframe::egui;
use noteon::{app::NoteonApp, config};

#[cfg(windows)]
mod sync_tray;

fn load_app_icon() -> Option<Arc<egui::IconData>> {
    let icon_bytes = include_bytes!("../assets/icon.png");
    let image = image::load_from_memory(icon_bytes).ok()?.to_rgba8();
    let (width, height) = image.dimensions();
    Some(Arc::new(egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    }))
}

fn main() -> eframe::Result {
    if std::env::args().any(|argument| argument == noteon::sync::ASSISTANT_RELAY_FLAG) {
        if let Err(error) = noteon::sync::serve_assistant_relay() {
            eprintln!("noteon assistant relay failed: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if std::env::args().any(|argument| argument == noteon::assistant::MCP_FLAG) {
        if let Err(error) = noteon::assistant::mcp::serve() {
            eprintln!("noteon mcp server failed: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(windows)]
    {
        let Ok(directory) = config::data_directory() else {
            return show_window();
        };
        let workspace = directory.join(config::DATABASE_FILE);
        let mut background =
            std::env::args_os().any(|argument| argument == noteon::platform::login_startup::FLAG);
        let _instance = match sync_tray::Instance::acquire(&workspace) {
            Ok(Some(instance)) => instance,
            Ok(None) => {
                if !background {
                    sync_tray::reopen(&workspace);
                }
                return Ok(());
            }
            Err(error) => {
                eprintln!("Noteon startup: {error}");
                return Ok(());
            }
        };
        loop {
            if !background {
                show_window()?;
            }
            let paired = noteon::sync::Controller::has_background_peer(&workspace).unwrap_or(false);
            if !paired && !background {
                return Ok(());
            }
            match sync_tray::run(&workspace, paired) {
                Ok(true) => background = false,
                Ok(false) => return Ok(()),
                Err(error) => {
                    eprintln!("Noteon background sync: {error}");
                    return Ok(());
                }
            }
        }
    }
    #[cfg(not(windows))]
    show_window()
}

fn show_window() -> eframe::Result {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 860.0])
        .with_min_inner_size([820.0, 580.0])
        .with_title(config::WINDOW_TITLE)
        .with_decorations(false);

    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        config::APP_NAME,
        options,
        Box::new(|creation| Ok(Box::new(NoteonApp::new(creation)))),
    )
}
