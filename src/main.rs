#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Arc;

use eframe::egui;
use noteon::{app::NoteonApp, config};

#[cfg(windows)]
mod sync_tray;

#[cfg(windows)]
const HANDOFF_FLAG: &str = "--handoff";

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
        let background =
            std::env::args_os().any(|argument| argument == noteon::platform::login_startup::FLAG);
        let handoff = std::env::args_os().any(|argument| argument == HANDOFF_FLAG);
        let wait = if handoff {
            std::time::Duration::from_secs(3)
        } else {
            std::time::Duration::ZERO
        };
        let instance = match sync_tray::Instance::acquire_with_wait(&workspace, wait) {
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
        if !background {
            show_window()?;
            let paired = noteon::sync::Controller::has_background_peer(&workspace).unwrap_or(false);
            if paired {
                drop(instance);
                spawn_self(&[noteon::platform::login_startup::FLAG, HANDOFF_FLAG]);
            }
            return Ok(());
        }
        let paired = noteon::sync::Controller::has_background_peer(&workspace).unwrap_or(false);
        match sync_tray::run(&workspace, paired) {
            Ok(true) => {
                drop(instance);
                spawn_self(&[HANDOFF_FLAG]);
                Ok(())
            }
            Ok(false) => Ok(()),
            Err(error) => {
                eprintln!("Noteon background sync: {error}");
                Ok(())
            }
        }
    }
    #[cfg(not(windows))]
    show_window()
}

#[cfg(windows)]
fn spawn_self(args: &[&str]) {
    let Ok(executable) = std::env::current_exe() else {
        eprintln!("Noteon handoff: could not determine executable path.");
        return;
    };
    if let Err(error) = std::process::Command::new(executable).args(args).spawn() {
        eprintln!("Noteon handoff: {error}");
    }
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
