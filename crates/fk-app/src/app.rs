//! The FileKnight window: navigation, background tasks, guardian management,
//! and the Castle / Knight / Settings pages. Hydra pages live in `hydra_ui`.

use crate::art;
use crate::hydra_ui::{Editor, RemoveDialog, RestoreDialog};
use crate::theme::{self, *};
use anyhow::Result;
use egui::{pos2, vec2, Color32, RichText, Sense, Stroke, Ui};
use fk_hydra::engine::VersionInfo;
use fk_hydra::state::{Level, State};
use fk_hydra::{guardian, Health, HydraConfig, Target};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

pub const AUTOSTART_NAME: &str = "FileKnight Hydra Guardian";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Castle,
    Hydra,
    Knight,
    Settings,
    About,
}

#[derive(Default, Clone)]
pub struct Prog {
    pub stage: String,
    pub done: u64,
    pub total: u64,
}

pub struct Task {
    pub label: String,
    pub target: Option<String>,
    pub progress: Arc<Mutex<Prog>>,
    rx: Receiver<Result<String, String>>,
    on_done: Option<fn(&mut App)>,
}

pub struct Toast {
    pub at: Instant,
    pub level: Level,
    pub text: String,
}

pub struct App {
    pub page: Page,
    pub config: HydraConfig,
    cfg_stamp: Option<SystemTime>,
    pub state: State,
    last_refresh: Instant,
    pub tasks: Vec<Task>,
    pub toasts: Vec<Toast>,
    pub selected: Option<String>,
    pub versions: HashMap<String, Vec<VersionInfo>>,
    versions_tx: Sender<(String, Vec<VersionInfo>)>,
    versions_rx: Receiver<(String, Vec<VersionInfo>)>,
    pub editor: Option<Editor>,
    pub restore: Option<RestoreDialog>,
    pub remove: Option<RemoveDialog>,
    inproc_guardian: Option<Arc<AtomicBool>>,
    last_agent_spawn: Option<Instant>,
    started: Instant,
    frames: u64,
    pub knight: crate::knight_ui::KnightUi,
    /// Targets whose version lists were requested for the Castle stats.
    versions_asked: std::collections::HashSet<String>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> App {
        let light = match std::env::var("FK_THEME").as_deref() {
            Ok("light") => true,
            Ok("dark") => false,
            _ => theme::load_light_pref(),
        };
        theme::apply(&cc.egui_ctx, light);
        let (versions_tx, versions_rx) = channel();
        let config = HydraConfig::load().unwrap_or_default();
        let mut app = App {
            page: Page::Castle,
            config,
            cfg_stamp: stamp(),
            state: State::load(),
            last_refresh: Instant::now(),
            tasks: Vec::new(),
            toasts: Vec::new(),
            selected: None,
            versions: HashMap::new(),
            versions_tx,
            versions_rx,
            editor: None,
            restore: None,
            remove: None,
            inproc_guardian: None,
            last_agent_spawn: None,
            started: Instant::now(),
            frames: 0,
            knight: crate::knight_ui::KnightUi::new(),
            versions_asked: Default::default(),
        };
        match start_page().as_deref() {
            Some("hydra") => app.page = Page::Hydra,
            Some("knight") | Some("knight-confirm") => app.page = Page::Knight,
            Some("settings") => app.page = Page::Settings,
            Some("about") => app.page = Page::About,
            Some("detail") | Some("add") | Some("restore") => {
                app.page = Page::Hydra;
                if let Some(t) = app.config.targets.first().cloned() {
                    app.selected = Some(t.id.clone());
                    app.load_versions(&t);
                }
            }
            _ => {}
        }
        if start_page().as_deref() == Some("add") {
            app.editor = Some(Editor::new_target(&app.config.settings));
        }
        app.sync_guardian();
        app
    }

    pub fn time(&self) -> f32 {
        self.started.elapsed().as_secs_f32()
    }

    // ------------------------------------------------------------ config

    pub fn save_config(&mut self) {
        match self.config.save() {
            Ok(()) => self.cfg_stamp = stamp(),
            Err(e) => self.toast(Level::Error, format!("Couldn't save settings: {e:#}")),
        }
        self.sync_guardian();
    }

    pub fn target(&self, id: &str) -> Option<Target> {
        self.config.target(id).cloned()
    }

    // ------------------------------------------------------------- tasks

    /// Run `f` on a worker thread; its message becomes a toast.
    pub fn spawn(
        &mut self,
        ctx: &egui::Context,
        label: impl Into<String>,
        target: Option<String>,
        f: impl FnOnce(fk_hydra::engine::Progress) -> Result<String> + Send + 'static,
    ) {
        self.spawn_inner(ctx, label.into(), target, f, None);
    }

    /// Like [`Self::spawn`], then run `then` on the UI thread when finished.
    pub fn spawn_then(
        &mut self,
        ctx: &egui::Context,
        label: impl Into<String>,
        target: Option<String>,
        f: impl FnOnce(fk_hydra::engine::Progress) -> Result<String> + Send + 'static,
        then: fn(&mut App),
    ) {
        self.spawn_inner(ctx, label.into(), target, f, Some(then));
    }

    fn spawn_inner(
        &mut self,
        ctx: &egui::Context,
        label: String,
        target: Option<String>,
        f: impl FnOnce(fk_hydra::engine::Progress) -> Result<String> + Send + 'static,
        on_done: Option<fn(&mut App)>,
    ) {
        let (tx, rx) = channel();
        let progress = Arc::new(Mutex::new(Prog::default()));
        let (p2, c2) = (progress.clone(), ctx.clone());
        std::thread::spawn(move || {
            let cb = move |stage: &str, done: u64, total: u64| {
                *p2.lock().unwrap() = Prog { stage: stage.to_string(), done, total };
                c2.request_repaint_after(Duration::from_millis(100));
            };
            let r = f(&cb).map_err(|e| format!("{e:#}"));
            let _ = tx.send(r);
        });
        self.tasks.push(Task { label, target, progress, rx, on_done });
        ctx.request_repaint();
    }

    pub fn task_for(&self, target: &str) -> Option<&Task> {
        self.tasks.iter().find(|t| t.target.as_deref() == Some(target))
    }

    pub fn load_versions(&self, t: &Target) {
        let (t, tx) = (t.clone(), self.versions_tx.clone());
        std::thread::spawn(move || {
            let v = fk_hydra::engine::versions(&t);
            let _ = tx.send((t.id.clone(), v));
        });
    }

    pub fn toast(&mut self, level: Level, text: impl Into<String>) {
        self.toasts.push(Toast { at: Instant::now(), level, text: text.into() });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let mut finished = Vec::new();
        self.tasks.retain(|t| match t.rx.try_recv() {
            Ok(r) => {
                finished.push((t.label.clone(), t.target.clone(), r, t.on_done));
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(_) => false,
        });
        self.knight.poll();
        for (label, target, r, on_done) in finished {
            if let Some(f) = on_done {
                f(self);
            }
            match r {
                Ok(msg) => self.toast(Level::Good, msg),
                Err(e) => self.toast(Level::Error, format!("{label}: {e}")),
            }
            if let Some(t) = target.and_then(|id| self.target(&id)) {
                self.load_versions(&t);
            }
            self.state = State::load();
        }
        while let Ok((id, v)) = self.versions_rx.try_recv() {
            self.versions.insert(id, v);
        }
        if self.last_refresh.elapsed() > Duration::from_millis(1500) {
            self.last_refresh = Instant::now();
            self.state = State::load();
            let s = stamp();
            if s != self.cfg_stamp {
                self.cfg_stamp = s;
                if let Ok(c) = HydraConfig::load() {
                    self.config = c;
                }
            }
            self.keep_guardian_alive();
        }
        self.toasts.retain(|t| t.at.elapsed() < Duration::from_secs(7));
        if !self.tasks.is_empty() || !self.toasts.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    // ---------------------------------------------------------- guardian

    /// Make the guardian setup match the settings: background agent with
    /// autostart, or an in-process guardian while the window is open.
    pub fn sync_guardian(&mut self) {
        let background = self.config.settings.background;
        let wanted = self.config.has_enabled_targets();
        if background {
            if let Some(stop) = self.inproc_guardian.take() {
                stop.store(true, Ordering::Relaxed);
            }
            let cmd = std::env::current_exe().map(|e| format!("\"{}\" --agent", e.display())).unwrap_or_default();
            let _ = if fk_core::paths::data_dir_override().is_some() {
                Ok(()) // test/dev data folder: never touch the real sign-in entry
            } else if wanted {
                fk_core::autostart::enable(AUTOSTART_NAME, &cmd)
            } else {
                fk_core::autostart::disable(AUTOSTART_NAME)
            };
        } else {
            if fk_core::paths::data_dir_override().is_none() {
                let _ = fk_core::autostart::disable(AUTOSTART_NAME);
            }
            if self.inproc_guardian.is_none() && guardian::is_running() {
                guardian::request_stop(); // hand over from the background agent
            }
        }
        self.keep_guardian_alive();
    }

    fn keep_guardian_alive(&mut self) {
        let wanted = self.config.has_enabled_targets();
        if self.config.settings.background {
            let recently = self.last_agent_spawn.is_some_and(|t| t.elapsed() < Duration::from_secs(20));
            // An elevated window (opened for the Knight) mustn't start an elevated guardian.
            if wanted && !guardian::is_running() && !recently && !self.knight.elevated && !guardian::is_paused()
                && let Ok(exe) = std::env::current_exe() {
                    let dir = fk_core::paths::data_dir_override().map(|d| d.display().to_string());
                    let mut args = vec!["--agent"];
                    if let Some(d) = &dir {
                        args.extend(["--data-dir", d.as_str()]);
                    }
                    if fk_core::process::spawn_detached(&exe, &args).is_ok() {
                        self.last_agent_spawn = Some(Instant::now());
                    }
                }
        } else if self.inproc_guardian.is_none() && !guardian::is_running() && !self.knight.elevated {
            let stop = Arc::new(AtomicBool::new(false));
            let g = guardian::Guardian::new(stop.clone(), false);
            std::thread::spawn(move || g.run());
            self.inproc_guardian = Some(stop);
        }
    }

    pub fn guardian_status(&self) -> (bool, &'static str) {
        let running = guardian::is_running();
        match (running, self.inproc_guardian.is_some()) {
            (true, true) => (true, "Guardian on watch (in app)"),
            (true, false) => (true, "Guardian on watch"),
            (false, _) if !self.config.has_enabled_targets() => (false, "Guardian resting"),
            (false, _) if self.config.settings.background && guardian::is_paused() => (false, "Guardian stopped"),
            (false, _) => (false, "Guardian is starting…"),
        }
    }

    pub fn stop_background_guardian(&mut self) {
        guardian::pause();
        guardian::request_stop();
        self.last_agent_spawn = Some(Instant::now() + Duration::from_secs(3600)); // don't respawn this session
    }

    pub fn start_background_guardian(&mut self) {
        guardian::resume();
        self.last_agent_spawn = None;
        self.keep_guardian_alive();
    }

    // ----------------------------------------------------------- status

    /// Colour, label and explanation for a target's current standing.
    pub fn target_status(&self, t: &Target) -> (Color32, String, String) {
        if !t.enabled {
            return (grey(), "Paused".into(), "Hydra is not watching this target".into());
        }
        let ts = self.state.target(&t.id);
        if let Some(r) = &ts.last_backup_result {
            let newer = ts.report.as_ref().map(|rep| r.at > rep.checked_at).unwrap_or(true);
            if !r.ok && newer {
                return (orange(), "Backup trouble".into(), r.summary.clone());
            }
        }
        match &ts.report {
            Some(rep) => (theme::health_color(Some(rep.health)), rep.health.label().into(), rep.summary.clone()),
            None if ts.last_backup.is_some() => (green(), Health::Healthy.label().into(), "Backed up; copies verified when written".into()),
            None => (slate(), Health::NeverBackedUp.label().into(), "Waiting for the first backup".into()),
        }
    }
}

/// `--page <name>` on the command line, or `FK_PAGE` (used for screenshots).
fn start_page() -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|a| a == "--page")
        .and_then(|i| args.get(i + 1).cloned())
        .or_else(|| std::env::var("FK_PAGE").ok())
}

fn stamp() -> Option<SystemTime> {
    std::fs::metadata(HydraConfig::path()).and_then(|m| m.modified()).ok()
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        self.frames += 1;
        if let Ok(path) = std::env::var("FK_SCREENSHOT") {
            if std::env::var("FK_PAGE").as_deref() == Ok("restore") && self.restore.is_none() && self.frames == 40
                && let Some((id, v)) = self.selected.clone().and_then(|id| self.versions.get(&id).and_then(|v| v.last().cloned()).map(|v| (id, v))) {
                    self.restore = Some(RestoreDialog::new(id, v));
                }
            if std::env::var("FK_PAGE").as_deref() == Ok("knight-confirm") && !self.knight.findings.is_empty() && self.frames.is_multiple_of(30) {
                self.knight.confirm = true;
            }
            // FK_SHOT_SECS waits for slow pages (e.g. a Knight survey) to settle.
            static SHOT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            let due = match std::env::var("FK_SHOT_SECS").ok().and_then(|v| v.parse::<f32>().ok()) {
                Some(secs) => self.time() >= secs,
                None => self.frames >= 60,
            };
            if due && !SHOT.swap(true, std::sync::atomic::Ordering::Relaxed) {
                let c2 = ctx.clone();
                ctx.request_screenshot(move |img| {
                    let _ = crate::shot::save_png(&img, std::path::Path::new(&path));
                    c2.send_viewport_cmd(egui::ViewportCommand::Close);
                });
            }
        }
        // `FK_PAGE=icon` draws only the app icon (used to make assets/fileknight.ico).
        if start_page().as_deref() == Some("icon") {
            egui::CentralPanel::default().frame(egui::Frame::new().fill(Color32::BLACK)).show(ui, |ui| {
                art::icon(ui.painter(), egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(512.0, 512.0)));
            });
            ctx.request_repaint();
            return;
        }
        // Gentle animation without burning CPU.
        ctx.request_repaint_after(Duration::from_millis(50));

        egui::Panel::left("nav")
            .exact_size(210.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(bg()).inner_margin(egui::Margin::symmetric(12, 14)))
            .show(ui, |ui| self.nav(ui));

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(panel()).inner_margin(egui::Margin::symmetric(26, 20)))
            .show(ui, |ui| match self.page {
                Page::Castle => self.castle_page(ui),
                Page::Hydra => self.hydra_page(ui),
                Page::Knight => self.knight_page(ui),
                Page::Settings => self.settings_page(ui),
                Page::About => self.about_page(ui),
            });

        self.dialogs(&ctx);
        self.knight_dialogs(&ctx);
        self.draw_toasts(&ctx);
    }

    fn on_exit(&mut self) {
        if let Some(stop) = self.inproc_guardian.take() {
            stop.store(true, Ordering::Relaxed);
        }
    }

    fn clear_color(&self, _v: &egui::Visuals) -> [f32; 4] {
        egui::Rgba::from(bg()).to_array()
    }
}

// ---------------------------------------------------------------- chrome

impl App {
    fn nav(&mut self, ui: &mut Ui) {
        let t = self.time();
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 96.0), Sense::hover());
        let art_r = egui::Rect::from_min_max(r.min + vec2(0.0, 14.0), r.max - vec2(0.0, 22.0));
        art::castle(ui.painter(), art::fit(art_r, 1.6), t, CRIMSON);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("FileKnight").size(22.0).color(gold()).strong());
        });
        let y = ui.cursor().top() + 6.0;
        art::divider(ui.painter(), y, ui.max_rect().left(), ui.max_rect().right());
        ui.add_space(18.0);

        let pages = [
            (Page::Castle, "Castle"),
            (Page::Hydra, "File Hydra"),
            (Page::Knight, "File Knight"),
            (Page::Settings, "Settings"),
            (Page::About, "About"),
        ];
        for (page, label) in pages {
            let selected = self.page == page;
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
            let p = ui.painter();
            if selected || resp.hovered() {
                p.rect_filled(rect, 8.0, if selected { card_hi() } else { card_fill() });
            }
            if selected {
                p.rect_filled(egui::Rect::from_min_size(rect.min, vec2(4.0, rect.height())), 2.0, gold());
            }
            let icon = egui::Rect::from_center_size(pos2(rect.left() + 28.0, rect.center().y), vec2(34.0, 32.0));
            let icon_col = if selected { gold() } else { ink_dim() };
            match page {
                Page::Castle => art::castle(p, art::fit(icon, 1.3), t, CRIMSON),
                Page::Hydra => {
                    let heads = self.hydra_heads(3);
                    art::hydra(p, art::fit(icon, 1.2), &heads, t)
                }
                Page::Knight => art::knight(p, art::fit(icon, 0.85), t),
                Page::Settings => art::gear(p, art::fit(icon, 1.0).shrink(4.0), icon_col),
                Page::About => art::scroll(p, icon, icon_col),
            }
            p.text(
                pos2(rect.left() + 54.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                label,
                egui::FontId::proportional(15.5),
                if selected { gold() } else { ink() },
            );
            if resp.clicked() {
                self.go(page);
            }
            ui.add_space(4.0);
        }

        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            let (on, label) = self.guardian_status();
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                let pulse = if on { 0.6 + 0.4 * (t * 2.0).sin().abs() } else { 1.0 };
                ui.painter().circle_filled(r.center(), 5.0, if on { green().gamma_multiply(pulse) } else { grey() });
                ui.label(RichText::new(label).size(12.5).color(ink_dim()));
                if !on && self.config.settings.background && guardian::is_paused() && self.config.has_enabled_targets() && ui.small_button("Start").clicked() {
                    self.start_background_guardian();
                }
            });
            if !self.tasks.is_empty() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(format!("{} task(s) running", self.tasks.len())).size(12.5).color(ink_dim()));
                });
            }
        });
    }

    pub fn go(&mut self, page: Page) {
        self.page = page;
        if page == Page::Hydra {
            self.selected = None;
        }
    }

    /// Head colours for the big hydra: always `n` heads, coloured by the
    /// targets' health in turn (problems first), grey when nothing is tracked.
    pub fn hydra_heads(&self, n: usize) -> Vec<Color32> {
        let mut cols: Vec<(u8, Color32)> = self
            .config
            .targets
            .iter()
            .map(|t| {
                let c = self.target_status(t).0;
                (if c == green() { 1 } else { 0 }, c)
            })
            .collect();
        cols.sort_by_key(|x| x.0);
        if cols.is_empty() {
            return vec![slate(); n];
        }
        (0..n).map(|i| cols[i % cols.len()].1).collect()
    }

    /// Load a target's version list once (for stats and Restore source).
    pub fn ensure_versions(&mut self, tg: &Target) {
        if !self.versions.contains_key(&tg.id) && self.versions_asked.insert(tg.id.clone()) {
            self.load_versions(tg);
        }
    }

    fn draw_toasts(&mut self, ctx: &egui::Context) {
        if self.toasts.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(egui::Align2::RIGHT_BOTTOM, vec2(-18.0, -18.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                let mut dismiss = None;
                for (i, t) in self.toasts.iter().enumerate() {
                    let c = level_color(t.level);
                    let resp = egui::Frame::new()
                        .fill(card_hi())
                        .stroke(Stroke::new(1.0, c))
                        .corner_radius(8)
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("◆").color(c));
                                ui.label(&t.text);
                            });
                        })
                        .response
                        .interact(Sense::click());
                    if resp.clicked() {
                        dismiss = Some(i);
                    }
                    ui.add_space(6.0);
                }
                if let Some(i) = dismiss {
                    self.toasts.remove(i);
                }
            });
    }
}

fn level_color(l: Level) -> Color32 {
    match l {
        Level::Good => green(),
        Level::Info => slate(),
        Level::Warn => amber(),
        Level::Error => red(),
    }
}

/// One line of a front-page tile: optional coloured dot, then text.
struct TileLine {
    text: String,
    size: f32,
    color: Color32,
    dot: Option<Color32>,
    bold: bool,
}

impl Default for TileLine {
    fn default() -> Self {
        TileLine { text: String::new(), size: 14.0, color: Color32::WHITE, dot: None, bold: false }
    }
}

// ----------------------------------------------------------------- pages

impl App {
    fn castle_page(&mut self, ui: &mut Ui) {
        let t = self.time();
        // Survey (read-only) in the background so the Knight tile has a figure.
        if self.knight.scanned_at.is_none() && !self.knight.scanning() && self.task_for("knight").is_none() {
            self.knight.ctx = Some(ui.ctx().clone());
            self.start_knight_scan();
        }
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 230.0), Sense::hover());
            let clip = ui.painter().with_clip_rect(r);
            art::scene(&clip, r, t, theme::is_light());
            clip.rect_stroke(r, 12.0, Stroke::new(1.0, border()), egui::StrokeKind::Inside);
            ui.add_space(16.0);

            // Two large tiles: the whole tile is the button.
            let gap = 16.0;
            let w = (ui.available_width() - gap) / 2.0;
            let h = 210.0;
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
            let hydra_r = egui::Rect::from_min_size(row.min, vec2(w, h));
            let knight_r = egui::Rect::from_min_size(row.min + vec2(w + gap, 0.0), vec2(w, h));

            let n = self.config.targets.len();
            let mut hydra_lines = Vec::new();
            if n == 0 {
                hydra_lines.push(TileLine { text: "Nothing guarded yet".into(), size: 20.0, color: ink(), dot: None, bold: false });
                hydra_lines.push(TileLine { text: "Versioned copies of files and folders".into(), size: 13.5, color: ink_dim(), dot: None, bold: false });
            } else {
                hydra_lines.push(TileLine { text: format!("Guarding {n} target{}", if n == 1 { "" } else { "s" }), size: 20.0, color: ink(), dot: None, bold: false });
                let mut counts: Vec<(String, Color32, usize)> = Vec::new();
                for tg in &self.config.targets {
                    let (c, l, _) = self.target_status(tg);
                    match counts.iter_mut().find(|x| x.0 == l) {
                        Some(x) => x.2 += 1,
                        None => counts.push((l, c, 1)),
                    }
                }
                for (l, c, k) in counts {
                    hydra_lines.push(TileLine { text: format!("{k} {l}"), size: 14.0, color: ink(), dot: Some(c), bold: false });
                }
                let stored: u64 = self.state.targets.values().filter_map(|s| s.report.as_ref()).flat_map(|r| r.heads.iter().map(|h| h.stored_bytes)).sum();
                if stored > 0 {
                    hydra_lines.push(TileLine { text: format!("{} stored", fk_core::human_bytes(stored)), size: 13.5, color: ink_dim(), dot: None, bold: false });
                }
            }
            let mut knight_lines = Vec::new();
            if !self.knight.findings.is_empty() {
                knight_lines.push(TileLine { text: fk_core::human_bytes(self.knight.reclaimable()), size: 34.0, color: highlight(), bold: true, ..Default::default() });
                knight_lines.push(TileLine { text: "ready to reclaim".into(), size: 15.0, color: ink(), ..Default::default() });
            } else if self.knight.scanning() {
                knight_lines.push(TileLine { text: "Surveying…".into(), size: 20.0, color: ink(), dot: None, bold: false });
            } else {
                knight_lines.push(TileLine { text: "Find space to reclaim".into(), size: 20.0, color: ink(), dot: None, bold: false });
                knight_lines.push(TileLine { text: "Temp files, caches, dumps, old logs".into(), size: 13.5, color: ink_dim(), dot: None, bold: false });
            }
            if self.knight.stats.cleanings > 0 {
                knight_lines.push(TileLine { text: format!("⚔ {} slain so far", fk_core::human_bytes(self.knight.stats.lifetime_bytes)), size: 14.0, color: gold(), dot: None, bold: false });
            }

            let heads = self.hydra_heads(5);
            if self.tile(ui, hydra_r, "File Hydra", &hydra_lines, |p, r| art::hydra(p, art::fit(r, 1.3), &heads, t)) {
                self.go(Page::Hydra);
            }
            if self.tile(ui, knight_r, "File Knight", &knight_lines, |p, r| art::knight(p, art::fit(r, 0.85), t)) {
                self.go(Page::Knight);
            }

            ui.add_space(20.0);
            ui.label(theme::section("At a glance"));
            ui.add_space(4.0);
            self.glance(ui);

            ui.add_space(20.0);
            ui.label(theme::section("Chronicle"));
            ui.add_space(4.0);
            theme::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                if self.state.log.is_empty() {
                    ui.label(dim("Nothing yet."));
                }
                for line in self.state.log.iter().rev().take(12) {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("◆").color(level_color(line.level)));
                        ui.label(dim(theme::ago(line.at)).size(12.0));
                        if let Some(tg) = &line.target {
                            ui.label(RichText::new(tg).strong());
                        }
                        ui.label(&line.message);
                    });
                }
            });
        });
    }

    /// Summary figures for both tools, in a grid of small cards.
    fn glance(&mut self, ui: &mut Ui) {
        use fk_core::human_bytes;
        // Version lists feed the file counts; ask once per target.
        for tg in self.config.targets.clone() {
            self.ensure_versions(&tg);
        }
        let targets = &self.config.targets;
        let latest: Vec<&VersionInfo> = targets.iter().filter_map(|t| self.versions.get(&t.id).and_then(|v| v.first())).collect();
        let files: usize = latest.iter().map(|v| v.files).sum();
        let size: u64 = latest.iter().map(|v| v.size).sum();
        let all_versions: Vec<&VersionInfo> = targets.iter().filter_map(|t| self.versions.get(&t.id)).flatten().collect();
        let pinned = all_versions.iter().filter(|v| v.pinned).count();

        let heads_total: usize = targets.iter().map(|t| t.replicas.len()).sum();
        let mut heads_ok = 0;
        let mut checked = false;
        for t in targets {
            match self.state.targets.get(&t.id).and_then(|s| s.report.as_ref()) {
                Some(r) => {
                    checked = true;
                    heads_ok += r.heads.iter().filter(|h| h.status == fk_hydra::HeadStatus::Healthy).count();
                }
                None if self.state.target(&t.id).last_backup.is_some() => heads_ok += t.replicas.len(),
                None => {}
            }
        }

        let now = chrono::Utc::now();
        let last = targets.iter().filter_map(|t| self.state.target(&t.id).last_backup).max();
        let next = targets
            .iter()
            .filter(|t| t.enabled)
            .filter_map(|t| match t.trigger {
                fk_hydra::Trigger::Interval { minutes } => {
                    Some(self.state.target(&t.id).last_backup.map(|l| l + chrono::Duration::minutes(minutes as i64)).unwrap_or(now))
                }
                fk_hydra::Trigger::OnChange { .. } => None,
            })
            .min();
        let watching = targets.iter().any(|t| t.enabled && matches!(t.trigger, fk_hydra::Trigger::OnChange { .. }));
        let next_text = match next {
            Some(n) if n <= now => "next one due now".to_string(),
            Some(n) => format!("next in {}", fk_hydra::config::fmt_minutes(((n - now).num_seconds() as u32).div_ceil(60))),
            None if watching => "watching for changes".into(),
            None => String::new(),
        };

        let ks = &self.knight.stats;
        let sel = self.knight.selected();
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()).to_lowercase();
        let sys = self.knight.volumes.iter().find(|v| v.root.to_string_lossy().to_lowercase().starts_with(&system));

        let heads_col = if heads_total == 0 { ink() } else if heads_ok == heads_total { green() } else { orange() };
        let stats: [(&str, String, Color32, String); 8] = [
            ("Files protected", thousands(files as u64), ink(), if targets.is_empty() { "nothing tracked".into() } else { format!("{} in {} target{}", human_bytes(size), targets.len(), if targets.len() == 1 { "" } else { "s" }) }),
            ("Healthy copies", format!("{heads_ok} / {heads_total}"), heads_col, if checked || heads_total == 0 { "across all heads".into() } else { "not checked yet".into() }),
            ("Versions kept", thousands(all_versions.len() as u64), ink(), if pinned > 0 { format!("{pinned} pinned") } else { "none pinned".into() }),
            ("Last backup", last.map(theme::ago).unwrap_or_else(|| "never".into()), ink(), next_text),
            (
                "Reclaimable",
                if self.knight.findings.is_empty() { "…".into() } else { human_bytes(self.knight.reclaimable()) },
                highlight(),
                if self.knight.findings.is_empty() { "surveying".into() } else { format!("in {} areas", sel.len()) },
            ),
            ("Freed so far", human_bytes(ks.lifetime_bytes), ink(), match ks.cleanings {
                0 => "no cleanings yet".into(),
                n => format!("{n} cleaning{}", if n == 1 { "" } else { "s" }),
            }),
            ("Files cleared", thousands(ks.lifetime_files), ink(), ks.last_clean.map(|t| format!("last {}", theme::ago(t))).unwrap_or_default()),
            (
                "System drive",
                sys.map(|v| format!("{} free", human_bytes(v.free))).unwrap_or_else(|| "…".into()),
                sys.map(|v| {
                    let used = 1.0 - v.free as f32 / v.total.max(1) as f32;
                    if used > 0.9 { red() } else if used > 0.8 { amber() } else { ink() }
                })
                .unwrap_or(ink()),
                sys.map(|v| format!("of {}", human_bytes(v.total))).unwrap_or_default(),
            ),
        ];
        for row in stats.chunks(4) {
            ui.columns(4, |cols| {
                for (col, (label, value, color, sub)) in cols.iter_mut().zip(row) {
                    theme::card().inner_margin(egui::Margin::symmetric(14, 10)).show(col, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(label.to_uppercase()).size(11.5).color(ink_dim()));
                        theme::bold_label(ui, value, 24.0, *color);
                        ui.label(dim(if sub.is_empty() { " " } else { sub.as_str() }).size(12.5));
                    });
                }
            });
            ui.add_space(8.0);
        }
    }

    /// A large clickable card with art on the left. Returns true when clicked.
    fn tile(&self, ui: &mut Ui, r: egui::Rect, title: &str, lines: &[TileLine], draw: impl FnOnce(&egui::Painter, egui::Rect)) -> bool {
        let resp = ui.interact(r, ui.scope_id().with(title), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let hot = resp.hovered();
        let lift = ui.ctx().animate_bool(resp.id, hot);
        let r = r.translate(vec2(0.0, -3.0 * lift));
        let p = ui.painter();
        p.rect_filled(r.translate(vec2(0.0, 4.0 + 3.0 * lift)), 14.0, Color32::from_black_alpha(if theme::is_light() { 25 } else { 70 }));
        p.rect_filled(r, 14.0, if hot { card_hi() } else { card_fill() });
        p.rect_stroke(r, 14.0, Stroke::new(1.0 + lift, if hot { gold() } else { border() }), egui::StrokeKind::Inside);

        let art_r = egui::Rect::from_min_size(r.min + vec2(14.0, 14.0), vec2(r.width() * 0.4, r.height() - 28.0));
        draw(p, art_r);

        let x = art_r.right() + 18.0;
        let text_w = r.right() - x - 18.0;
        let mut y = r.top() + 26.0;
        p.text(pos2(x, y), egui::Align2::LEFT_TOP, title, egui::FontId::proportional(28.0), gold());
        y += 44.0;
        for l in lines {
            let mut tx = x;
            if let Some(c) = l.dot {
                p.circle_filled(pos2(x + 5.0, y + l.size * 0.62), 5.0, c);
                tx += 16.0;
            }
            let g = p.layout(l.text.clone(), egui::FontId::proportional(l.size), l.color, text_w - (tx - x));
            let gh = g.size().y;
            if l.bold {
                p.galley(pos2(tx + 0.9, y), g.clone(), l.color);
            }
            p.galley(pos2(tx, y), g, l.color);
            y += gh + 5.0;
        }
        p.text(r.right_bottom() - vec2(18.0, 16.0), egui::Align2::RIGHT_BOTTOM, "Open  ›", egui::FontId::proportional(15.0), if hot { gold() } else { ink_dim() });
        resp.clicked()
    }

    fn settings_page(&mut self, ui: &mut Ui) {
        ui.label(theme::title("Settings"));
        ui.add_space(8.0);
        let mut changed = false;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            theme::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(theme::section("Appearance"));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let light = theme::is_light();
                    for (label, want) in [("🌙  Dark", false), ("☀  Light", true)] {
                        if ui.add(egui::Button::selectable(light == want, label).min_size(vec2(96.0, 30.0))).clicked() && light != want {
                            theme::apply(ui.ctx(), want);
                            theme::save_light_pref(want);
                        }
                    }
                });
            });
            ui.add_space(10.0);
            theme::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(theme::section("File Hydra defaults"));
                ui.add_space(4.0);
                let s = &mut self.config.settings;
                egui::Grid::new("hs").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
                    ui.label("Versions to keep");
                    changed |= ui.add(egui::DragValue::new(&mut s.default_history_depth).range(1..=1000)).changed();
                    ui.end_row();
                    ui.label("Backup interval");
                    ui.horizontal(|ui| {
                        changed |= ui.add(egui::DragValue::new(&mut s.default_interval_minutes).range(1..=43_200).suffix(" min")).changed();
                        ui.label(dim(fk_hydra::config::fmt_minutes(s.default_interval_minutes)));
                    });
                    ui.end_row();
                    ui.label("Deep check every");
                    ui.horizontal(|ui| {
                        changed |= ui.add(egui::DragValue::new(&mut s.deep_verify_days).range(0..=365).suffix(" days")).changed();
                        if s.deep_verify_days == 0 {
                            ui.label(dim("manual only"));
                        }
                    });
                    ui.end_row();
                    ui.label("");
                    changed |= ui.checkbox(&mut s.auto_heal, "Heal damaged copies automatically").changed();
                    ui.end_row();
                });
                ui.label(dim("Interval and versions apply to new targets.").size(12.0));
            });
            ui.add_space(10.0);
            theme::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(theme::section("Guardian"));
                ui.add_space(4.0);
                let mut bg = self.config.settings.background;
                if ui.checkbox(&mut bg, "Run in the background, starting at sign-in").changed() {
                    self.config.settings.background = bg;
                    changed = true;
                }
                if !bg {
                    ui.label(dim("Backups run only while FileKnight is open.").size(12.5));
                }
                ui.horizontal(|ui| {
                    let (on, label) = self.guardian_status();
                    theme::badge(ui, label, if on { green() } else { grey() });
                    if self.config.settings.background {
                        if on && ui.button("Stop for now").clicked() {
                            self.stop_background_guardian();
                        }
                        if !on && self.config.has_enabled_targets() && ui.button("Start now").clicked() {
                            self.start_background_guardian();
                        }
                    }
                });
            });
            ui.add_space(10.0);
            theme::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(theme::section("Data folder"));
                ui.add_space(4.0);
                let dir = fk_core::paths::data_dir();
                ui.horizontal(|ui| {
                    ui.label(dir.display().to_string());
                    if ui.small_button("Open").clicked() {
                        let _ = std::process::Command::new("explorer").arg(&dir).spawn();
                    }
                });
                if fk_core::paths::is_portable() {
                    ui.label(dim("Portable mode").size(12.5));
                }
            });
        });
        if changed {
            self.save_config();
        }
    }

    fn about_page(&mut self, ui: &mut Ui) {
        let t = self.time();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(theme::title("About FileKnight"));
                ui.label(dim(format!("v{}  ·  open source, MIT", env!("CARGO_PKG_VERSION"))));
            });
            ui.label(dim("Two tools for your files: one keeps them safe, one clears out what you don't need."));
            ui.add_space(12.0);

            let heads = vec![green(), green(), amber()];
            about_section(ui, "File Hydra", |p, r| art::hydra(p, art::fit(r, 1.3), &heads, t), &[
                ("Targets", "Track any number of files or folders."),
                ("Heads", "Each target is copied to two or more places, ideally on different disks. Every head keeps its own full history."),
                ("When", "Back up on a timer, or after the files change and go quiet. Use a timer for apps that save constantly, like games."),
                ("History", "Keeps the last N versions per target. Pin a version (★) to keep it forever. Unchanged files are stored only once."),
                ("Checks", "A quick check spots stale or missing copies. A deep check re-reads every byte to catch silent corruption, on a schedule you set."),
                ("Healing", "Damaged or missing copies are regrown from a healthy head."),
                ("Restore", "Copy any version to a folder, or put it back in place. Restoring in place saves the current state first, so it can be undone."),
                ("Guardian", "A small background process runs backups while the window is closed and starts at sign-in. Its castle icon in the taskbar tray shows it is on watch; right-click › Exit stops it until you start it again or sign in. It can run in-app only instead."),
            ]);
            ui.add_space(12.0);
            about_section(ui, "File Knight", |p, r| art::knight(p, art::fit(r, 0.85), t), &[
                ("Survey", "Measures 35 places Windows and common apps refill on their own: temp files, crash dumps, logs, update leftovers, and shader, browser and developer caches."),
                ("Size map", "Each area is a block sized by what it holds. Hover for details, click to select."),
                ("Caution", "Areas that cost something to clear (re-downloads, emptying the Recycle Bin) are marked and start unselected."),
                ("Safety", "Recent files are kept, a browser's cache is skipped while it runs, and every file is re-checked just before removal. Folders the Hydra guards are never touched."),
                ("Recycle Bin", "Cleaned files go to the Recycle Bin unless you choose permanent deletion. The space returns when the bin is emptied."),
                ("Your folders", "Add folders to keep clear, optionally only files older than N days or matching patterns."),
                ("Admin", "A few Windows folders need administrator rights. Restart as administrator to include them."),
                ("Tools", "Shortcuts to Disk Cleanup, Storage Sense and Windows component cleanup."),
            ]);
            ui.add_space(12.0);
            theme::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(theme::section("Command line"));
                ui.add_space(4.0);
                ui.label(RichText::new("fkcli hydra list | add | backup | check | heal | versions | restore").monospace());
                ui.label(RichText::new("fkcli knight scan | clean | add").monospace());
                ui.label(dim("knight clean only reports what it would remove unless you add --yes.").size(12.5));
            });
        });
    }
}

fn about_section(ui: &mut Ui, title: &str, draw: impl FnOnce(&egui::Painter, egui::Rect), items: &[(&str, &str)]) {
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(140.0, 130.0), Sense::hover());
            draw(ui.painter(), r);
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.label(RichText::new(title).size(22.0).color(gold()).strong());
                ui.add_space(4.0);
                egui::Grid::new(title).num_columns(2).spacing([14.0, 7.0]).show(ui, |ui| {
                    for (term, text) in items {
                        ui.label(RichText::new(*term).strong());
                        ui.add(egui::Label::new(RichText::new(*text).color(ink_dim())).wrap());
                        ui.end_row();
                    }
                });
            });
        });
    });
}

/// 12345 -> "12,345"
fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn thousands_separators() {
        assert_eq!(super::thousands(0), "0");
        assert_eq!(super::thousands(999), "999");
        assert_eq!(super::thousands(1000), "1,000");
        assert_eq!(super::thousands(1234567), "1,234,567");
    }
}
