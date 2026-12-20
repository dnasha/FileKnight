#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! FileKnight desktop app.
//!
//! `fileknight`          opens the window.
//! `fileknight --agent`  runs the background Hydra guardian (no window).

mod app;
mod art;
mod hydra_ui;
mod knight_ui;
mod shot;
mod theme;
mod tray;
mod treemap;

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--data-dir")
        && let Some(d) = args.get(i + 1) {
            fk_core::paths::set_data_dir_override(d.into());
        }
    if args.iter().any(|a| a == "--agent") {
        return run_agent();
    }
    init_logging("app.log");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("FileKnight")
            .with_inner_size([1180.0, 800.0])
            .with_min_inner_size([900.0, 600.0])
            .with_icon(std::sync::Arc::new(egui::IconData {
                rgba: include_bytes!("../assets/icon-64.rgba").to_vec(),
                width: 64,
                height: 64,
            })),
        ..Default::default()
    };
    eframe::run_native("FileKnight", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
        .map_err(|e| anyhow::anyhow!("{e}"))
}

/// Headless guardian: runs until asked to stop or nothing is left to guard.
fn run_agent() -> anyhow::Result<()> {
    init_logging("guardian.log");
    if fk_hydra::guardian::is_running() {
        return Ok(()); // one guardian (and one tray icon) at a time
    }
    tracing::info!("guardian process starting");
    // Starting the agent (sign-in, or the app's "Start") lifts a tray "Exit".
    fk_hydra::guardian::resume();
    let stop = Arc::new(AtomicBool::new(false));
    let g = fk_hydra::guardian::Guardian::new(stop.clone(), true);
    let worker = std::thread::spawn(move || {
        g.run();
        tray::close(); // guardian finished on its own: take the icon down
    });
    tray::run(stop.clone());
    // Tray gone (Exit): make sure the guardian finishes its in-flight work.
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = worker.join();
    Ok(())
}

fn init_logging(file: &str) {
    let path = fk_core::paths::logs_dir().join(file);
    // Keep logs small: start over once past 2 MB.
    if std::fs::metadata(&path).map(|m| m.len() > 2 * 1024 * 1024).unwrap_or(false) {
        let _ = std::fs::rename(&path, path.with_extension("old.log"));
    }
    if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = tracing_subscriber::fmt()
            .with_writer(std::sync::Mutex::new(f))
            .with_ansi(false)
            .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
            .try_init();
    }
}
