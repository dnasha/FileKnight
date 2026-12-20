//! File Knight page: survey, size map, selection, cleaning, custom locations.

use crate::app::App;
use crate::art;
use crate::theme::{self, *};
use crate::treemap::squarify;
use egui::{vec2, Color32, Rect, RichText, Sense, Stroke, Ui};
use fk_core::human_bytes;
use fk_hydra::state::{Level, State};
use fk_knight::{CustomLocation, Finding, Group, Kind, KnightConfig, KnightStats, Mode, Risk, Status, Tool};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct AddLocation {
    path: PathBuf,
    name: String,
    older_than: u32,
    patterns: String,
    recursive: bool,
    error: Option<String>,
}

pub struct KnightUi {
    pub cfg: KnightConfig,
    pub stats: KnightStats,
    pub findings: Vec<Finding>,
    pub scanned_at: Option<Instant>,
    scan_rx: Option<Receiver<Vec<Finding>>>,
    scan_prog: Arc<Mutex<(usize, usize, String)>>,
    focus: Option<String>,
    show_empty: bool,
    pub confirm: bool,
    add: Option<AddLocation>,
    pub elevated: bool,
    pub volumes: Vec<fk_core::disks::Volume>,
    pub ctx: Option<egui::Context>,
}

impl KnightUi {
    pub fn new() -> KnightUi {
        KnightUi {
            cfg: KnightConfig::load().unwrap_or_default(),
            stats: KnightStats::load(),
            findings: Vec::new(),
            scanned_at: None,
            scan_rx: None,
            scan_prog: Arc::default(),
            focus: None,
            show_empty: false,
            confirm: false,
            add: None,
            elevated: fk_core::elevation::is_elevated(),
            volumes: Vec::new(),
            ctx: None,
        }
    }

    pub fn scanning(&self) -> bool {
        self.scan_rx.is_some()
    }

    /// Selected areas the Knight can clean now.
    pub fn selected(&self) -> Vec<&Finding> {
        self.findings.iter().filter(|f| self.cfg.is_selected(&f.rule) && f.cleanable()).collect()
    }

    pub fn reclaimable(&self) -> u64 {
        self.selected().iter().map(|f| f.bytes).sum()
    }

    pub fn poll(&mut self) {
        if let Some(rx) = &self.scan_rx
            && let Ok(mut f) = rx.try_recv() {
                // Biggest first within each group; groups in a fixed order.
                f.sort_by(|a, b| a.rule.group.cmp(&b.rule.group).then(b.bytes.cmp(&a.bytes)));
                self.findings = f;
                self.scanned_at = Some(Instant::now());
                self.scan_rx = None;
            }
    }

    fn save(&self) {
        let _ = self.cfg.save();
    }
}

fn group_color(g: Group) -> Color32 {
    match g {
        Group::System => Color32::from_rgb(0x5b, 0x7f, 0xa8),
        Group::Graphics => Color32::from_rgb(0x8a, 0x62, 0xa8),
        Group::Browsers => Color32::from_rgb(0x3f, 0x9a, 0x8c),
        Group::Apps => Color32::from_rgb(0xc0, 0x8a, 0x3e),
        Group::Developer => Color32::from_rgb(0x6a, 0x9a, 0x4a),
        Group::Custom => Color32::from_rgb(0xb0, 0x55, 0x60),
    }
}

fn shade(c: Color32, f: f32) -> Color32 {
    let m = |x: u8| ((x as f32 * f).min(255.0)) as u8;
    Color32::from_rgb(m(c.r()), m(c.g()), m(c.b()))
}

/// Unselected areas: a muted grey that keeps a hint of the group colour.
fn grey_out(c: Color32) -> Color32 {
    let l = (c.r() as u16 + c.g() as u16 + c.b() as u16) / 3;
    let target: u16 = if theme::is_light() { 200 } else { 60 };
    let mix = |x: u8| ((x as u16 + (l + target * 3) / 2) / 3) as u8;
    Color32::from_rgb(mix(c.r()), mix(c.g()), mix(c.b()))
}

impl App {
    /// Paths File Hydra guards; the Knight never touches them.
    pub fn hydra_protected(&self) -> Vec<PathBuf> {
        self.config
            .targets
            .iter()
            .flat_map(|t| std::iter::once(t.source.clone()).chain(t.replicas.iter().cloned()))
            .collect()
    }

    pub fn start_knight_scan(&mut self) {
        if self.knight.scanning() {
            return;
        }
        let rules = self.knight.cfg.rules();
        let protected = self.hydra_protected();
        let prog = self.knight.scan_prog.clone();
        let rctx = self.knight.ctx.clone();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let ctx = fk_knight::Context::current(protected);
            let found = fk_knight::scan_all(&rules, &ctx, &|d, t, name| {
                *prog.lock().unwrap() = (d, t, name.to_string());
                if let Some(c) = &rctx {
                    c.request_repaint();
                }
            });
            let _ = tx.send(found);
            if let Some(c) = &rctx {
                c.request_repaint();
            }
        });
        *self.knight.scan_prog.lock().unwrap() = (0, self.knight.cfg.rules().len(), String::new());
        self.knight.scan_rx = Some(rx);
        self.knight.volumes = fk_core::disks::list_volumes()
            .into_iter()
            .filter(|v| v.kind == fk_core::disks::VolumeKind::Fixed)
            .collect();
    }

    pub fn knight_page(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.knight.ctx = Some(ctx.clone());
        let stale = self.knight.scanned_at.is_none_or(|t| t.elapsed() > Duration::from_secs(600));
        if stale && !self.knight.scanning() && self.task_for("knight").is_none() {
            self.start_knight_scan();
        }

        self.knight_header(ui);
        ui.add_space(8.0);

        // Action bar pinned at the bottom.
        egui::Panel::bottom("knight_bar")
            .frame(egui::Frame::new().fill(panel()).inner_margin(egui::Margin::symmetric(0, 10)))
            .show(ui, |ui| self.knight_action_bar(ui));

        if self.knight.findings.is_empty() {
            if self.knight.scanning() {
                let (d, t, name) = self.knight.scan_prog.lock().unwrap().clone();
                ui.add_space(30.0);
                ui.vertical_centered(|ui| {
                    ui.spinner();
                    ui.label(format!("Surveying the realm… {d}/{t}"));
                    ui.label(dim(name));
                });
            }
            return;
        }

        let left_w = (ui.available_width() * 0.46).clamp(360.0, 560.0);
        egui::Panel::left("knight_list_panel")
            .default_size(left_w)
            .size_range(320.0..=720.0)
            .resizable(true)
            .frame(egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 12, top: 0, bottom: 0 }))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("knight_list").auto_shrink(false).show(ui, |ui| {
                    // Keep clear of the scrollbar.
                    egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 16, top: 0, bottom: 0 }).show(ui, |ui| {
                        self.knight_list(ui, &ctx);
                    });
                });
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 0, top: 0, bottom: 0 }))
            .show(ui, |ui| self.knight_map(ui));
    }

    fn knight_header(&mut self, ui: &mut Ui) {
        let t = self.time();
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(96.0, 110.0), Sense::hover());
            art::knight(ui.painter(), art::fit(r, 0.85), t);
            ui.vertical(|ui| {
                ui.add_space(6.0);
                ui.label(theme::title("File Knight"));
                let s = &self.knight.stats;
                if s.cleanings > 0 {
                    ui.label(
                        RichText::new(format!(
                            "⚔ {} slain in {} cleanings",
                            human_bytes(s.lifetime_bytes),
                            s.cleanings
                        ))
                        .color(gold()),
                    );
                }
                ui.horizontal(|ui| {
                    let label = if self.knight.scanning() { "Surveying…" } else { "Survey again" };
                    if ui.add_enabled(!self.knight.scanning(), egui::Button::new(label)).clicked() {
                        self.start_knight_scan();
                    }
                    if let Some(at) = self.knight.scanned_at {
                        ui.label(dim(format!("surveyed {} s ago", at.elapsed().as_secs())).size(12.0));
                    }
                });
            });
            // Admin prompt and drives, right-aligned.
            let locked: u64 = if self.knight.elevated {
                0
            } else {
                self.knight.findings.iter().filter(|f| f.status == Status::NeedsAdmin).map(|f| f.bytes).sum()
            };
            ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                if locked > 0 {
                    let btn = egui::Button::new(RichText::new(format!("🛡  Restart as admin  (+{})", human_bytes(locked))).color(slate()))
                        .stroke(Stroke::new(1.0, slate().gamma_multiply(0.7)));
                    if ui.add(btn).on_hover_text("Some Windows folders can only be cleaned with administrator rights").clicked() {
                        let ctx = ui.ctx().clone();
                        self.restart_elevated(&ctx);
                    }
                    ui.add_space(4.0);
                }
                {
                    for v in self.knight.volumes.iter().take(4) {
                        let used = v.total.saturating_sub(v.free);
                        let frac = if v.total > 0 { used as f32 / v.total as f32 } else { 0.0 };
                        ui.label(RichText::new(format!("{}  ·  {} free of {}", v.display_name(), human_bytes(v.free), human_bytes(v.total))).size(12.0));
                        let col = if frac > 0.9 { red() } else if frac > 0.75 { amber() } else { gold_dark() };
                        ui.add(egui::ProgressBar::new(frac).desired_width(260.0).desired_height(8.0).fill(col));
                    }
                }
            });
        });
    }

    fn knight_list(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let mut toggles: Vec<(String, bool)> = Vec::new();
        let mut remove_custom: Option<String> = None;
        let mut run_tool: Option<Tool> = None;
        let groups = [Group::System, Group::Graphics, Group::Browsers, Group::Apps, Group::Developer, Group::Custom];
        ui.horizontal(|ui| {
            ui.label(dim("Select"));
            for (label, on) in [("All", true), ("None", false)] {
                if ui.small_button(label).clicked() {
                    for f in &self.knight.findings {
                        if matches!(f.rule.kind, Kind::Files | Kind::RecycleBin) {
                            toggles.push((f.rule.id.clone(), on));
                        }
                    }
                }
            }
        });
        for g in groups {
            let items: Vec<&Finding> = self
                .knight
                .findings
                .iter()
                .filter(|f| f.rule.group == g)
                .filter(|f| self.knight.show_empty || f.bytes > 0 || g == Group::Custom || f.status == Status::NeedsAdmin && f.denied > 0)
                .collect();
            if items.is_empty() && g != Group::Custom {
                continue;
            }
            let total: u64 = items.iter().map(|f| f.bytes).sum();
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                ui.painter().rect_filled(r, 2.0, group_color(g));
                ui.label(theme::section(g.label()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(dim(human_bytes(total)).size(12.5));
                });
            });
            for f in items {
                let selected = self.knight.cfg.is_selected(&f.rule);
                let focused = self.knight.focus.as_deref() == Some(f.rule.id.as_str());
                let frame = egui::Frame::new()
                    .fill(if focused { card_hi() } else { card_fill() })
                    .stroke(Stroke::new(1.0, if focused { gold_dark() } else { border() }))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::symmetric(10, 6));
                // The card's click area is registered before its contents, so the
                // checkbox and buttons inside stay clickable on top of it.
                let checkable = matches!(f.rule.kind, Kind::Files | Kind::RecycleBin);
                let resp = ui.scope_builder(egui::UiBuilder::new().sense(Sense::click()), |ui| frame.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let mut on = selected;
                        if ui.add_enabled(checkable, egui::Checkbox::without_text(&mut on)).changed() {
                            toggles.push((f.rule.id.clone(), on));
                        }
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&f.rule.name).strong());
                                if f.rule.risk == Risk::Caution {
                                    theme::badge(ui, "Caution", amber());
                                }
                            });
                            let note = match &f.status {
                                Status::Blocked(apps) => Some((format!("Close {} to clean", apps.join(", ")), amber())),
                                Status::NeedsAdmin => Some(("Restart as administrator to clean".to_string(), slate())),
                                Status::Delegated => Some(("Use Disk Cleanup".to_string(), slate())),
                                Status::Empty => Some(("Nothing to clear".to_string(), ink_dim())),
                                Status::Ready if f.kept_recent > 0 => Some((format!("{} files · {} recent kept", f.files, f.kept_recent), ink_dim())),
                                Status::Ready => Some((format!("{} files", f.files), ink_dim())),
                            };
                            if let Some((n, c)) = note {
                                ui.label(RichText::new(n).color(c).size(12.0));
                            }
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if f.rule.group == Group::Custom
                                && ui.small_button("✕").on_hover_text("Forget this location (no files are touched)").clicked()
                            {
                                remove_custom = Some(f.rule.id.clone());
                            }
                            if let Kind::Delegated(tool) = f.rule.kind
                                && f.bytes > 0 && ui.small_button("Open").clicked() {
                                    run_tool = Some(tool);
                                }
                            ui.label(RichText::new(human_bytes(f.bytes)).strong());
                        });
                    });
                }));
                let r = resp.response.on_hover_text(&f.rule.description);
                let r = if checkable { r.on_hover_cursor(egui::CursorIcon::PointingHand) } else { r };
                if r.clicked() {
                    self.knight.focus = Some(f.rule.id.clone());
                    if checkable {
                        toggles.push((f.rule.id.clone(), !selected));
                    }
                }
                ui.add_space(3.0);
            }
            if g == Group::Custom
                && ui.button("＋ Add folder…").clicked()
                    && let Some(p) = rfd::FileDialog::new().pick_folder() {
                        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        self.knight.add = Some(AddLocation { path: p, name, older_than: 0, patterns: String::new(), recursive: true, error: None });
                    }
        }
        ui.add_space(6.0);
        ui.checkbox(&mut self.knight.show_empty, "Show empty areas");

        ui.add_space(12.0);
        ui.label(theme::section("Windows tools"));
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                for tool in Tool::all() {
                    if ui.button(tool.label()).on_hover_text(tool.description()).clicked() {
                        run_tool = Some(tool);
                    }
                }
            });
        });

        for (id, on) in toggles {
            self.knight.cfg.selected.insert(id, on);
            self.knight.save();
        }
        if let Some(id) = remove_custom {
            self.knight.cfg.custom.retain(|c| c.id != id);
            self.knight.cfg.selected.remove(&id);
            self.knight.findings.retain(|f| f.rule.id != id);
            self.knight.save();
        }
        if let Some(tool) = run_tool
            && let Err(e) = tool.run() {
                self.toast(Level::Warn, format!("{}: {e:#}", tool.label()));
            }
        let _ = ctx;
    }

    fn knight_map(&mut self, ui: &mut Ui) {
        let w = ui.available_width();
        let h = (ui.available_height() - 150.0).max(220.0);
        let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
        let p = ui.painter().with_clip_rect(rect);
        p.rect_filled(rect, 8.0, bg());

        let shown: Vec<&Finding> = self.knight.findings.iter().filter(|f| f.bytes > 0).collect();
        let values: Vec<f64> = shown.iter().map(|f| f.bytes as f64).collect();
        let outer = squarify(&values, rect.shrink(3.0));
        let hover = resp.hover_pos();
        let mut hovered: Option<(usize, Option<usize>)> = None;
        for (i, (f, r)) in shown.iter().zip(&outer).enumerate() {
            if r.area() <= 1.0 {
                continue;
            }
            let selected = self.knight.cfg.is_selected(&f.rule) && f.cleanable();
            let base = group_color(f.rule.group);
            let base = if selected { base } else { grey_out(base) };
            let inner_r = r.shrink(1.5);
            let bvals: Vec<f64> = f.blocks.iter().map(|b| b.bytes as f64).collect();
            let blocks = squarify(&bvals, inner_r);
            for (j, br) in blocks.iter().enumerate() {
                if br.area() <= 0.5 {
                    continue;
                }
                let tone = 0.78 + 0.22 * (((j * 7) % 5) as f32 / 4.0);
                let c = shade(base, tone);
                p.rect_filled(br.shrink(0.5), 2.0, c);
                // Cushion hint: light top-left edge.
                p.line_segment([br.left_top() + vec2(1.0, 1.0), br.right_top() + vec2(-1.0, 1.0)], Stroke::new(1.0, shade(c, 1.25)));
                if hover.is_some_and(|h| br.contains(h)) {
                    hovered = Some((i, Some(j)));
                }
            }
            if blocks.iter().all(|b| b.area() <= 0.5) {
                p.rect_filled(inner_r, 2.0, base);
            }
            if hovered.is_none() && hover.is_some_and(|h| r.contains(h)) {
                hovered = Some((i, None));
            }
            let focused = self.knight.focus.as_deref() == Some(f.rule.id.as_str());
            p.rect_stroke(*r, 3.0, Stroke::new(if focused { 2.5 } else { 1.0 }, if focused { gold() } else { bg() }), egui::StrokeKind::Inside);
            if r.width() > 90.0 && r.height() > 34.0 {
                let text = format!("{}\n{}", f.rule.name, human_bytes(f.bytes));
                let galley = p.layout(text, egui::FontId::proportional(12.5), Color32::WHITE, r.width() - 10.0);
                let bg = Rect::from_min_size(r.min + vec2(4.0, 4.0), galley.size() + vec2(8.0, 4.0));
                p.rect_filled(bg, 4.0, Color32::from_black_alpha(140));
                p.galley(r.min + vec2(8.0, 6.0), galley, Color32::WHITE);
            }
        }

        if let Some((i, j)) = hovered {
            let f = shown[i];
            if let Some(r) = outer.get(i) {
                p.rect_stroke(*r, 3.0, Stroke::new(2.0, ink()), egui::StrokeKind::Inside);
            }
            resp.clone().on_hover_ui_at_pointer(|ui| {
                ui.label(RichText::new(&f.rule.name).strong());
                if let Some(b) = j.and_then(|j| f.blocks.get(j)) {
                    ui.label(format!("{}  ·  {} files", human_bytes(b.bytes), b.files));
                    if !b.path.as_os_str().is_empty() {
                        ui.label(dim(b.path.display().to_string()).size(12.0));
                    }
                }
                ui.label(dim(format!("Area total: {}", human_bytes(f.bytes))).size(12.0));
            });
            if resp.clicked() {
                let on = !self.knight.cfg.is_selected(&f.rule);
                let id = f.rule.id.clone();
                if matches!(f.rule.kind, Kind::Files | Kind::RecycleBin) {
                    self.knight.cfg.selected.insert(id.clone(), on);
                    self.knight.save();
                }
                self.knight.focus = Some(id);
            }
        }
        if shown.is_empty() {
            p.text(rect.center(), egui::Align2::CENTER_CENTER, "The realm is spotless.", egui::FontId::proportional(18.0), ink_dim());
        }

        // Focused area details.
        ui.add_space(8.0);
        let focus = self.knight.focus.clone().and_then(|id| self.knight.findings.iter().find(|f| f.rule.id == id).cloned());
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            match focus {
                None => {
                    ui.label(dim("Coloured = selected, grey = not. Click a block to toggle."));
                }
                Some(f) => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&f.rule.name).strong());
                        ui.label(dim(human_bytes(f.bytes)));
                    });
                    ui.label(dim(&f.rule.description).size(12.5));
                    ui.horizontal_wrapped(|ui| {
                        for root in f.roots.iter().take(3) {
                            if ui.small_button(format!("📂 {}", root.display())).on_hover_text("Open in Explorer").clicked() {
                                let target = if root.is_file() { root.parent().map(|p| p.to_path_buf()).unwrap_or_default() } else { root.clone() };
                                let _ = std::process::Command::new("explorer").arg(target).spawn();
                            }
                        }
                    });
                }
            }
        });
    }

    fn knight_action_bar(&mut self, ui: &mut Ui) {
        let sel = self.knight.selected();
        let bytes: u64 = sel.iter().map(|f| f.bytes).sum();
        let files: u64 = sel.iter().map(|f| f.files).sum();
        let areas = sel.len();
        let busy = self.task_for("knight").is_some();
        ui.horizontal(|ui| {
            theme::bold_label(ui, &human_bytes(bytes), 30.0, highlight());
            ui.label(dim(format!("in {areas} areas  ·  {files} files")));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let btn = ui.add_enabled(bytes > 0 && !busy && !self.knight.scanning(), egui::Button::new(RichText::new("⚔  Clean selected").color(on_gold()).strong()).fill(gold()));
                if btn.clicked() {
                    self.knight.confirm = true;
                }
                let mut permanent = !self.knight.cfg.use_recycle_bin;
                if ui.checkbox(&mut permanent, "Delete permanently").changed() {
                    self.knight.cfg.use_recycle_bin = !permanent;
                    self.knight.save();
                }
            });
        });
        if let Some(task) = self.task_for("knight") {
            let p = task.progress.lock().unwrap().clone();
            let frac = if p.total > 0 { p.done as f32 / p.total as f32 } else { 0.0 };
            ui.add(egui::ProgressBar::new(frac).text(format!("Cleaning {}", p.stage)).fill(gold_dark()));
        }
    }

    fn restart_elevated(&mut self, ctx: &egui::Context) {
        let Ok(exe) = std::env::current_exe() else { return };
        let mut params = "--page knight".to_string();
        if let Some(d) = fk_core::paths::data_dir_override() {
            params += &format!(" --data-dir \"{}\"", d.display());
        }
        match fk_core::elevation::run_elevated(&exe, &params) {
            Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Err(e) => self.toast(Level::Warn, format!("{e:#}")),
        }
    }

    pub fn knight_dialogs(&mut self, ctx: &egui::Context) {
        self.knight_confirm_dialog(ctx);
        self.knight_add_dialog(ctx);
    }

    fn knight_confirm_dialog(&mut self, ctx: &egui::Context) {
        if !self.knight.confirm {
            return;
        }
        let sel: Vec<Finding> = self.knight.selected().into_iter().cloned().collect();
        let recycle = self.knight.cfg.use_recycle_bin;
        let mut go = false;
        let mut close = false;
        let resp = egui::Modal::new(egui::Id::unique("knight_confirm")).frame(theme::card().inner_margin(22)).show(ctx, |ui| {
            ui.set_width(560.0);
            ui.label(theme::title("Ready to clean"));
            ui.add_space(6.0);
            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                egui::Grid::new("kc").num_columns(3).spacing([16.0, 4.0]).show(ui, |ui| {
                    for f in &sel {
                        ui.label(&f.rule.name);
                        ui.label(human_bytes(f.bytes));
                        let note = match (&f.rule.kind, &f.status) {
                            (Kind::RecycleBin, _) => RichText::new("emptied permanently").color(amber()),
                            _ => RichText::new(""),
                        };
                        ui.label(note.size(12.0));
                        ui.end_row();
                    }
                });
            });
            ui.add_space(8.0);
            let total: u64 = sel.iter().map(|f| f.bytes).sum();
            ui.label(RichText::new(format!("{} in total", human_bytes(total))).strong());
            if recycle {
                ui.label(RichText::new("Moved to the Recycle Bin. The space returns when the bin is emptied.").color(green()).size(12.5));
                ui.label(dim("Items too large for the bin are deleted outright.").size(12.0));
            } else {
                ui.label(RichText::new("Files are deleted permanently.").color(amber()).size(12.5));
            }
            ui.label(dim("Files in use or changed since the survey are skipped.").size(12.0));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if theme::primary_button(ui, "⚔  Clean").clicked() {
                    go = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if go {
            self.knight.confirm = false;
            let mode = if recycle { Mode::RecycleBin } else { Mode::Permanent };
            let protected = self.hydra_protected();
            self.spawn_then(
                ctx,
                "Cleaning",
                Some("knight".into()),
                move |p| {
                    let kctx = fk_knight::Context::current(protected);
                    let refs: Vec<&Finding> = sel.iter().collect();
                    let r = fk_knight::clean(&refs, mode, &kctx, &|d, t, area| p(area, d, t));
                    let _ = KnightStats::record(r.bytes + r.bin_bytes, r.files);
                    State::log(Level::Good, Some("Knight"), r.summary());
                    Ok(r.summary())
                },
                |app| {
                    app.knight.stats = KnightStats::load();
                    app.knight.findings.clear();
                    app.knight.scanned_at = None;
                    app.start_knight_scan();
                },
            );
            return;
        }
        if close || resp.should_close() {
            self.knight.confirm = false;
        }
    }

    fn knight_add_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut a) = self.knight.add.take() else { return };
        let mut save = false;
        let mut close = false;
        let resp = egui::Modal::new(egui::Id::unique("knight_add")).frame(theme::card().inner_margin(22)).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.label(theme::title("Keep a folder clear"));
            ui.label(dim(a.path.display().to_string()));
            ui.add_space(8.0);
            egui::Grid::new("ka").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut a.name);
                ui.end_row();
                ui.label("Only files older than");
                ui.add(egui::DragValue::new(&mut a.older_than).range(0..=3650).suffix(" days"));
                ui.end_row();
                ui.label("Only these files");
                ui.add(egui::TextEdit::singleline(&mut a.patterns).hint_text("e.g. *.log, *.tmp (blank = all)"));
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut a.recursive, "Include sub-folders");
                ui.end_row();
            });
            ui.label(dim("The folder itself stays.").size(12.0));
            if let Some(e) = &a.error {
                ui.label(RichText::new(e).color(red()));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if theme::primary_button(ui, "Add").clicked() {
                    save = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if save {
            match fk_knight::safety::validate_custom(&a.path, &self.hydra_protected()) {
                Err(e) => a.error = Some(e),
                Ok(()) => {
                    let mut loc = CustomLocation::new(if a.name.trim().is_empty() { "Folder" } else { a.name.trim() }, a.path.clone());
                    loc.min_age_days = a.older_than;
                    loc.recursive = a.recursive;
                    loc.patterns = a.patterns.split([',', ';', ' ']).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
                    self.knight.cfg.selected.insert(loc.id.clone(), true);
                    let rule = loc.to_rule();
                    self.knight.cfg.custom.push(loc);
                    self.knight.save();
                    let kctx = fk_knight::Context::current(self.hydra_protected());
                    self.knight.findings.push(fk_knight::scan_rule(&rule, &kctx));
                    return;
                }
            }
        }
        if !(close || resp.should_close()) {
            self.knight.add = Some(a);
        }
    }
}


#[cfg(test)]
mod tests {
    use egui::{pos2, vec2, Event, PointerButton, RawInput, Rect, Sense};

    /// Draw one card the way `knight_list` does; report (checkbox changed, card clicked, checkbox rect).
    fn frame(ctx: &egui::Context, events: Vec<Event>, on: &mut bool) -> (bool, bool, Rect) {
        let input = RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 200.0))), events, ..Default::default() };
        let (mut changed, mut clicked, mut cb) = (false, false, Rect::NOTHING);
        let mut out = ctx.run_ui(input, |ui| {
            let resp = ui.scope_builder(egui::UiBuilder::new().sense(Sense::click()), |ui| {
                egui::Frame::new().inner_margin(10).show(ui, |ui| {
                    ui.set_width(300.0);
                    ui.horizontal(|ui| {
                        let r = ui.add(egui::Checkbox::without_text(on));
                        changed = r.changed();
                        cb = r.rect;
                        ui.label("Your temporary files");
                    });
                });
            });
            clicked = resp.response.clicked();
        });
        out.textures_delta.clear();
        (changed, clicked, cb)
    }

    fn click(p: egui::Pos2) -> Vec<Vec<Event>> {
        let press = |pressed| Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        vec![vec![Event::PointerMoved(p)], vec![press(true)], vec![press(false)], vec![]]
    }

    fn run(ctx: &egui::Context, at: egui::Pos2, on: &mut bool) -> (bool, bool) {
        let (mut changed, mut clicked) = (false, false);
        for ev in click(at) {
            let (c, k, _) = frame(ctx, ev, on);
            changed |= c;
            clicked |= k;
        }
        (changed, clicked)
    }

    #[test]
    fn checkbox_and_card_both_take_clicks() {
        let ctx = egui::Context::default();
        let mut on = false;
        let (_, _, cb) = frame(&ctx, vec![], &mut on);
        // Clicking the checkbox toggles it, and doesn't count as a card click.
        let (changed, card) = run(&ctx, cb.center(), &mut on);
        assert!(changed && on, "checkbox should toggle");
        assert!(!card, "checkbox click must not also hit the card");
        // Clicking elsewhere on the card registers on the card.
        let (changed, card) = run(&ctx, pos2(250.0, cb.center().y), &mut on);
        assert!(!changed && card, "card body should be clickable");
    }
}
