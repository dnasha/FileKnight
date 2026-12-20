//! File Hydra pages: target list, target detail, and the add/edit, restore
//! and remove dialogs.

use crate::app::App;
use crate::art;
use crate::theme::{self, *};
use egui::{vec2, Color32, RichText, Sense, Ui};
use fk_core::{disks, human_bytes};
use fk_hydra::engine::{self, VersionInfo};
use fk_hydra::state::Level;
use fk_hydra::{config, ops, RestoreDest, Target, Trigger};
use std::path::PathBuf;

pub struct Editor {
    existing: Option<String>,
    target: Target,
    source_text: String,
    excludes_text: String,
    on_change: bool,
    minutes: u32,
    quiet: u32,
    min_interval: u32,
    name_touched: bool,
    error: Option<String>,
    volumes: Vec<disks::Volume>,
}

impl Editor {
    pub fn new_target(settings: &fk_hydra::Settings) -> Editor {
        let t = Target::new("", PathBuf::new(), Vec::new(), settings);
        Self::from_target(t, None)
    }

    pub fn edit(t: &Target) -> Editor {
        Self::from_target(t.clone(), Some(t.id.clone()))
    }

    fn from_target(t: Target, existing: Option<String>) -> Editor {
        let (on_change, minutes, quiet, min_interval) = match t.trigger {
            Trigger::Interval { minutes } => (false, minutes, 60, 15),
            Trigger::OnChange { quiet_seconds, min_interval_minutes } => (true, 60, quiet_seconds, min_interval_minutes),
        };
        Editor {
            source_text: t.source.display().to_string(),
            excludes_text: t.excludes.join("\n"),
            name_touched: existing.is_some(),
            existing,
            on_change,
            minutes,
            quiet,
            min_interval,
            error: None,
            volumes: disks::list_volumes(),
            target: t,
        }
    }

    fn set_source(&mut self, p: PathBuf) {
        self.source_text = p.display().to_string();
        if !self.name_touched {
            self.target.name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        }
        self.target.source = p;
        if self.target.replicas.is_empty() {
            self.target.replicas = config::suggest_replicas(&self.target.source);
        }
    }

    fn build(&self) -> Target {
        let mut t = self.target.clone();
        t.source = PathBuf::from(self.source_text.trim());
        t.excludes = self.excludes_text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        t.trigger = if self.on_change {
            Trigger::OnChange { quiet_seconds: self.quiet, min_interval_minutes: self.min_interval }
        } else {
            Trigger::Interval { minutes: self.minutes }
        };
        t
    }

    fn volume_note(&self, p: &std::path::Path) -> String {
        let root = disks::volume_root(p);
        let v = root.as_ref().and_then(|r| {
            self.volumes.iter().find(|v| fk_core::fsutil::normalize(&v.root) == fk_core::fsutil::normalize(r))
        });
        match v {
            Some(v) => {
                let disk = v.physical_disk.map(|d| format!(" · disk {d}")).unwrap_or_default();
                format!("{} · {} free{disk}", v.display_name(), human_bytes(v.free))
            }
            None => "drive not connected".into(),
        }
    }
}

pub struct RestoreDialog {
    target: String,
    version: VersionInfo,
    to_original: bool,
    folder: Option<PathBuf>,
    remove_extras: bool,
}

impl RestoreDialog {
    pub fn new(target: String, version: VersionInfo) -> Self {
        RestoreDialog { target, version, to_original: true, folder: None, remove_extras: true }
    }
}

pub struct RemoveDialog {
    target: String,
    delete_backups: bool,
}

impl App {
    pub fn hydra_page(&mut self, ui: &mut Ui) {
        if let Some(id) = self.selected.clone() {
            if let Some(t) = self.target(&id) {
                return self.detail(ui, &t);
            }
            self.selected = None;
        }
        self.list(ui);
    }

    fn list(&mut self, ui: &mut Ui) {
        let t = self.time();
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(200.0, 150.0), Sense::hover());
            let heads = self.hydra_heads(5);
            art::hydra(ui.painter(), art::fit(r, 1.3), &heads, t);
            ui.vertical(|ui| {
                ui.add_space(10.0);
                ui.add_space(40.0);
                ui.label(theme::title("File Hydra"));
                ui.add_space(6.0);
                if theme::primary_button(ui, "＋  Track a file or folder").clicked() {
                    self.editor = Some(Editor::new_target(&self.config.settings));
                }
            });
        });
        ui.add_space(12.0);

        if self.config.targets.is_empty() {
            theme::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(10.0);
                    ui.label(RichText::new("Nothing guarded yet").size(18.0).strong());
                    ui.add_space(10.0);
                });
            });
            return;
        }

        let targets = self.config.targets.clone();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for tg in &targets {
                self.target_card(ui, &ctx, tg);
                ui.add_space(8.0);
            }
        });
    }

    fn target_card(&mut self, ui: &mut Ui, ctx: &egui::Context, tg: &Target) {
        let (color, label, detail) = self.target_status(tg);
        let ts = self.state.target(&tg.id);
        self.ensure_versions(tg);
        // Click area registered before the contents so the buttons stay on top.
        let resp = ui.scope_builder(egui::UiBuilder::new().sense(Sense::click()), |ui| theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(56.0, 46.0), Sense::hover());
                let heads: Vec<Color32> = match &ts.report {
                    Some(rep) => rep.heads.iter().map(|h| theme::head_color(h.status)).collect(),
                    None => vec![color; tg.replicas.len().max(1)],
                };
                art::hydra(ui.painter(), art::fit(r, 1.25), &heads, self.time());
                let text_w = (ui.available_width() - 420.0).max(200.0);
                ui.vertical(|ui| {
                    ui.set_max_width(text_w);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&tg.name).size(17.0).strong());
                        theme::badge(ui, &label, color);
                        let n = tg.replicas.len();
                        theme::badge(ui, &format!("{n} cop{}", if n == 1 { "y" } else { "ies" }), slate());
                    });
                    ui.add(egui::Label::new(dim(tg.source.display().to_string()).size(12.5)).truncate());
                    let last = ts.last_backup.map(theme::ago).unwrap_or_else(|| "never".into());
                    ui.label(
                        dim(format!(
                            "Backed up {last}  ·  {}",
                            tg.trigger.describe(),
                        ))
                        .size(12.5),
                    );
                    if label != "Healthy" {
                        ui.label(RichText::new(&detail).size(12.5).color(color));
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Details ›").clicked() {
                        self.open_detail(tg);
                    }
                    self.action_buttons(ui, ctx, tg, false);
                    self.restore_source_button(ui, tg);
                });
            });
            self.progress_row(ui, tg);
        }));
        if resp.response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.open_detail(tg);
        }
    }

    /// Opens the restore dialog for the latest version, aimed at the original location.
    fn restore_source_button(&mut self, ui: &mut Ui, tg: &Target) {
        let latest = self.versions.get(&tg.id).and_then(|v| v.first().cloned());
        let busy = self.task_for(&tg.id).is_some();
        let btn = ui
            .add_enabled(latest.is_some() && !busy, egui::Button::new("Restore source…"))
            .on_hover_text("Put the latest version back in place")
            .on_disabled_hover_text("No version to restore yet");
        if btn.clicked()
            && let Some(v) = latest {
                let mut d = RestoreDialog::new(tg.id.clone(), v);
                d.to_original = true;
                self.restore = Some(d);
            }
    }

    fn open_detail(&mut self, tg: &Target) {
        self.selected = Some(tg.id.clone());
        self.load_versions(tg);
    }

    fn progress_row(&self, ui: &mut Ui, tg: &Target) {
        if let Some(task) = self.task_for(&tg.id) {
            let p = task.progress.lock().unwrap().clone();
            let frac = if p.total > 0 { p.done as f32 / p.total as f32 } else { 0.0 };
            let text = if p.stage.is_empty() { task.label.clone() } else { p.stage.clone() };
            let mut bar = egui::ProgressBar::new(frac).text(text).desired_height(18.0);
            if p.total == 0 {
                bar = bar.animate(true);
            }
            ui.add(bar.fill(gold_dark()));
        } else if ops::is_busy(tg) {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(dim("Guardian working…"));
            });
        }
    }

    /// Back up / check buttons (right-to-left layout).
    fn action_buttons(&mut self, ui: &mut Ui, ctx: &egui::Context, tg: &Target, detail: bool) {
        let busy = self.task_for(&tg.id).is_some();
        ui.add_enabled_ui(!busy, |ui| {
            if detail
                && ui.button("Deep check").on_hover_text("Re-read every stored copy to catch silent corruption").clicked() {
                    let t = tg.clone();
                    self.spawn(ctx, "Deep check", Some(tg.id.clone()), move |p| Ok(ops::check(&t, true, p)?.summary));
                }
            if ui.button("Check").on_hover_text("Is anything out of date or missing?").clicked() {
                let t = tg.clone();
                self.spawn(ctx, "Check", Some(tg.id.clone()), move |p| Ok(ops::check(&t, false, p)?.summary));
            }
            if theme::primary_button(ui, "Back up now").clicked() {
                let t = tg.clone();
                self.spawn(ctx, "Backup", Some(tg.id.clone()), move |p| Ok(ops::backup(&t, None, p)?.summary()));
            }
        });
    }

    fn detail(&mut self, ui: &mut Ui, tg: &Target) {
        let ctx = ui.ctx().clone();
        let (color, label, detail) = self.target_status(tg);
        let ts = self.state.target(&tg.id);
        if ui.link("‹ All targets").clicked() {
            self.selected = None;
            return;
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(140.0, 110.0), Sense::hover());
            let heads: Vec<Color32> = match &ts.report {
                Some(rep) => rep.heads.iter().map(|h| theme::head_color(h.status)).collect(),
                None => vec![color; tg.replicas.len().max(1)],
            };
            art::hydra(ui.painter(), art::fit(r, 1.3), &heads, self.time());
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(theme::title(&tg.name));
                    theme::badge(ui, &label, color);
                });
                ui.label(dim(tg.source.display().to_string()));
                if label != "Healthy" {
                    ui.label(RichText::new(&detail).color(color));
                }
                ui.label(
                    dim(format!(
                        "{}  ·  keeps {} version(s){}",
                        tg.trigger.describe(),
                        tg.history_depth,
                        if tg.excludes.is_empty() { String::new() } else { format!("  ·  skips {}", tg.excludes.join(", ")) }
                    ))
                    .size(12.5),
                );
            });
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
                        let busy = self.task_for(&tg.id).is_some();
                        ui.add_enabled_ui(!busy, |ui| {
                            if theme::primary_button(ui, "Back up now").clicked() {
                                let t = tg.clone();
                                self.spawn(&ctx, "Backup", Some(tg.id.clone()), move |p| Ok(ops::backup(&t, None, p)?.summary()));
                            }
                            if ui.button("Check").on_hover_text("Is anything out of date or missing?").clicked() {
                                let t = tg.clone();
                                self.spawn(&ctx, "Check", Some(tg.id.clone()), move |p| Ok(ops::check(&t, false, p)?.summary));
                            }
                            if ui.button("Deep check").on_hover_text("Re-read every stored copy to catch silent corruption").clicked() {
                                let t = tg.clone();
                                self.spawn(&ctx, "Deep check", Some(tg.id.clone()), move |p| Ok(ops::check(&t, true, p)?.summary));
                            }
                            let wounded = ts.report.as_ref().is_some_and(|r| r.heads.iter().any(|h| h.status == fk_hydra::HeadStatus::Wounded));
                            let heal = egui::Button::new(RichText::new("Heal copies").color(if wounded { orange() } else { ink() }));
                            if ui.add(heal).on_hover_text("Regrow missing or damaged copies from the healthy ones").clicked() {
                                let t = tg.clone();
                                self.spawn(&ctx, "Healing", Some(tg.id.clone()), move |p| Ok(ops::repair(&t, p)?.summary()));
                            }
                            ui.separator();
                            self.restore_source_button(ui, tg);
                            if ui.button("Edit").clicked() {
                                self.editor = Some(Editor::edit(tg));
                            }
                            let pause = if tg.enabled { "Pause" } else { "Resume" };
                            if ui.button(pause).clicked() {
                                if let Some(t) = self.config.targets.iter_mut().find(|t| t.id == tg.id) {
                                    t.enabled = !t.enabled;
                                }
                                self.save_config();
                            }
                            if theme::danger_button(ui, "Stop tracking").clicked() {
                                self.remove = Some(RemoveDialog { target: tg.id.clone(), delete_backups: false });
                            }
                        });
        });
        self.progress_row(ui, tg);
        ui.add_space(10.0);

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            // Heads.
            ui.label(theme::section(&format!("Copies ({})", tg.replicas.len())));
            ui.add_space(4.0);
            for (i, root) in tg.replicas.iter().enumerate() {
                let hr = ts.report.as_ref().and_then(|r| r.heads.iter().find(|h| &h.root == root));
                theme::card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (c, status) = match hr {
                            Some(h) => (theme::head_color(h.status), format!("{:?}", h.status)),
                            None => (slate(), "Not checked yet".into()),
                        };
                        let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 6.0, c);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("Copy {}", i + 1)).strong());
                                theme::badge(ui, &status, c);
                            });
                            ui.label(root.display().to_string());
                            let mut info = Vec::new();
                            if let Some(h) = hr {
                                if !h.detail.is_empty() {
                                    info.push(h.detail.clone());
                                }
                                if h.stored_bytes > 0 {
                                    info.push(format!("{} stored", human_bytes(h.stored_bytes)));
                                }
                                if let Some(f) = h.free_bytes {
                                    info.push(format!("{} free", human_bytes(f)));
                                }
                            }
                            if let Some(d) = disks::physical_disk_of(root) {
                                info.push(format!("disk {d}"));
                            }
                            ui.label(dim(info.join("  ·  ")).size(12.5));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let dir = tg.repo_dir(root);
                            if ui.add_enabled(dir.exists(), egui::Button::new("Open folder")).clicked() {
                                let _ = std::process::Command::new("explorer").arg(&dir).spawn();
                            }
                        });
                    });
                });
                ui.add_space(4.0);
            }
            if let Some(rep) = &ts.report {
                ui.label(dim(format!(
                    "{} check {}",
                    if rep.deep { "Deep" } else { "Quick" },
                    theme::ago(rep.checked_at)
                ))
                .size(12.0));
            }

            // Versions.
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.label(theme::section("Version history"));
                if ui.small_button("↻").on_hover_text("Reload").clicked() {
                    self.load_versions(tg);
                }
            });
            ui.add_space(4.0);
            let versions = self.versions.get(&tg.id).cloned();
            theme::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                let Some(versions) = versions else {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(dim("Loading…"));
                    });
                    return;
                };
                if versions.is_empty() {
                    ui.label(dim("No versions yet."));
                    return;
                }
                let heads_total = tg.replicas.len();
                egui::Grid::new("versions").num_columns(7).striped(true).spacing([18.0, 8.0]).show(ui, |ui| {
                    for h in ["When", "", "Files", "Size", "Copies", "Note", ""] {
                        ui.label(RichText::new(h).color(ink_dim()).size(12.5).strong());
                    }
                    ui.end_row();
                    for (i, v) in versions.iter().enumerate() {
                        ui.horizontal(|ui| {
                            let star = if v.pinned { RichText::new("★").color(gold()) } else { RichText::new("☆").color(ink_dim()) };
                            if ui
                                .add(egui::Button::new(star).frame(false))
                                .on_hover_text(if v.pinned { "Pinned: never pruned. Click to unpin." } else { "Pin: keep this version forever" })
                                .clicked()
                            {
                                let (t, id, pin) = (tg.clone(), v.id.clone(), !v.pinned);
                                self.spawn(&ctx, "Pin", Some(tg.id.clone()), move |_| {
                                    engine::set_pinned(&t, &id, pin)?;
                                    Ok(if pin { "Version pinned".into() } else { "Version unpinned".into() })
                                });
                            }
                            ui.label(theme::local_time(v.created));
                        });
                        ui.label(dim(if i == 0 { format!("{} · latest", theme::ago(v.created)) } else { theme::ago(v.created) }).size(12.5));
                        ui.label(v.files.to_string());
                        ui.label(human_bytes(v.size));
                        let hc = if v.heads >= heads_total { green() } else { orange() };
                        ui.label(RichText::new(format!("{}/{}", v.heads, heads_total)).color(hc));
                        ui.label(dim(v.note.clone().unwrap_or_default()).size(12.5));
                        if ui.button("Restore…").clicked() {
                            self.restore = Some(RestoreDialog {
                                target: tg.id.clone(),
                                version: v.clone(),
                                to_original: false,
                                folder: None,
                                remove_extras: true,
                            });
                        }
                        ui.end_row();
                    }
                });
            });
        });
    }

    // --------------------------------------------------------- dialogs

    pub fn dialogs(&mut self, ctx: &egui::Context) {
        self.editor_dialog(ctx);
        self.restore_dialog(ctx);
        self.remove_dialog(ctx);
    }

    fn editor_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut ed) = self.editor.take() else { return };
        let mut close = false;
        let mut save = false;
        let resp = egui::Modal::new(egui::Id::unique("editor")).frame(theme::card().inner_margin(22)).show(ctx, |ui| {
            ui.set_width(640.0);
            ui.label(theme::title(if ed.existing.is_some() { "Edit target" } else { "Track a file or folder" }));
            ui.add_space(8.0);

            ui.label(theme::section("What to protect"));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut ed.source_text).desired_width(380.0).hint_text("Pick a file or folder"));
                if ui.button("File…").clicked()
                    && let Some(p) = rfd::FileDialog::new().pick_file() {
                        ed.set_source(p);
                    }
                if ui.button("Folder…").clicked()
                    && let Some(p) = rfd::FileDialog::new().pick_folder() {
                        ed.set_source(p);
                    }
            });
            ui.horizontal(|ui| {
                ui.label("Name");
                if ui.add(egui::TextEdit::singleline(&mut ed.target.name).desired_width(300.0)).changed() {
                    ed.name_touched = true;
                }
            });

            ui.add_space(10.0);
            ui.label(theme::section("Backup locations"));
            ui.label(dim("Each keeps a full copy with history. Different disks are safest.").size(12.5));
            let mut remove = None;
            for (i, r) in ed.target.replicas.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{}.", i + 1)).color(gold()));
                    ui.vertical(|ui| {
                        ui.label(r.display().to_string());
                        ui.label(dim(ed.volume_note(r)).size(12.0));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("✕").on_hover_text("Remove this head").clicked() {
                            remove = Some(i);
                        }
                    });
                });
            }
            if let Some(i) = remove {
                ed.target.replicas.remove(i);
            }
            ui.horizontal(|ui| {
                if ui.button("＋ Add location…").clicked()
                    && let Some(p) = rfd::FileDialog::new().pick_folder() {
                        ed.target.replicas.push(p);
                    }
                if ui.button("Suggest").on_hover_text("Pick two locations on different disks automatically").clicked() {
                    let src = PathBuf::from(ed.source_text.trim());
                    ed.target.replicas = config::suggest_replicas(&src);
                }
            });

            ui.add_space(10.0);
            ui.label(theme::section("When to back up"));
            ui.horizontal(|ui| {
                ui.radio_value(&mut ed.on_change, false, "On a timer");
                ui.radio_value(&mut ed.on_change, true, "When it changes");
            });
            if ed.on_change {
                egui::Grid::new("oc").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                    ui.label("Wait until quiet for");
                    ui.add(egui::DragValue::new(&mut ed.quiet).range(1..=86_400).suffix(" s"));
                    ui.end_row();
                    ui.label("But at most every");
                    ui.add(egui::DragValue::new(&mut ed.min_interval).range(0..=10_080).suffix(" min"));
                    ui.end_row();
                });
                ui.label(
                    RichText::new("Apps that save constantly (like games) can be caught mid-save. A timer is safer for those.")
                        .color(amber())
                        .size(12.5),
                );
            } else {
                ui.horizontal(|ui| {
                    ui.label("Every");
                    ui.add(egui::DragValue::new(&mut ed.minutes).range(1..=43_200).suffix(" min"));
                    for (label, m) in [("15m", 15), ("1h", 60), ("6h", 360), ("1d", 1440)] {
                        if ui.small_button(label).clicked() {
                            ed.minutes = m;
                        }
                    }
                });
            }

            ui.add_space(10.0);
            ui.label(theme::section("History"));
            ui.horizontal(|ui| {
                ui.label("Keep");
                ui.add(egui::DragValue::new(&mut ed.target.history_depth).range(1..=1000));
                ui.label("versions");
            });
            ui.collapsing("Skip files (optional)", |ui| {
                ui.label(dim("One per line, e.g. *.tmp").size(12.5));
                ui.add(egui::TextEdit::multiline(&mut ed.excludes_text).desired_rows(3).desired_width(f32::INFINITY));
            });

            let candidate = ed.build();
            ui.add_space(6.0);
            if !ed.source_text.trim().is_empty() {
                for w in candidate.warnings() {
                    ui.label(RichText::new(format!("⚠ {w}")).color(amber()).size(12.5));
                }
            }
            if let Some(e) = &ed.error {
                ui.label(RichText::new(e).color(red()));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if theme::primary_button(ui, if ed.existing.is_some() { "Save" } else { "Start guarding" }).clicked() {
                    save = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if resp.should_close() {
            close = true;
        }
        if save {
            let t = ed.build();
            let err = if ed.source_text.trim().is_empty() {
                Some("Pick a file or folder to protect.".to_string())
            } else if !t.source.exists() {
                Some("That file or folder doesn't exist.".to_string())
            } else {
                t.validate().err()
            };
            if let Some(e) = err {
                ed.error = Some(e);
            } else {
                let is_new = ed.existing.is_none();
                let replicas_changed = self.config.target(&t.id).map(|o| o.replicas != t.replicas).unwrap_or(true);
                match self.config.targets.iter_mut().find(|x| x.id == t.id) {
                    Some(slot) => *slot = t.clone(),
                    None => self.config.targets.push(t.clone()),
                }
                self.save_config();
                if is_new || replicas_changed {
                    let tc = t.clone();
                    self.spawn(ctx, "First backup", Some(t.id.clone()), move |p| Ok(ops::backup(&tc, None, p)?.summary()));
                }
                self.toast(Level::Good, if is_new { format!("The Hydra now guards '{}'", t.name) } else { "Target updated".into() });
                if is_new {
                    self.page = crate::app::Page::Hydra;
                }
                return;
            }
        }
        if !close {
            self.editor = Some(ed);
        }
    }

    fn restore_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.restore.take() else { return };
        let Some(tg) = self.target(&d.target) else { return };
        let mut close = false;
        let mut go = false;
        let resp = egui::Modal::new(egui::Id::unique("restore")).frame(theme::card().inner_margin(22)).show(ctx, |ui| {
            ui.set_width(560.0);
            ui.label(theme::title("Restore a version"));
            ui.label(format!(
                "{} — {} ({} files, {})",
                tg.name,
                theme::local_time(d.version.created),
                d.version.files,
                human_bytes(d.version.size)
            ));
            ui.add_space(10.0);
            ui.radio_value(&mut d.to_original, false, "Copy to a folder");
            if !d.to_original {
                ui.horizontal(|ui| {
                    ui.add_space(24.0);
                    let label = d.folder.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "No folder chosen".into());
                    ui.label(dim(label));
                    if ui.button("Choose…").clicked()
                        && let Some(p) = rfd::FileDialog::new().pick_folder() {
                            d.folder = Some(p);
                        }
                });
            }
            ui.radio_value(&mut d.to_original, true, "Put back in place");
            if d.to_original {
                ui.horizontal(|ui| {
                    ui.add_space(24.0);
                    ui.vertical(|ui| {
                        ui.label(dim(format!("Into {}", tg.source.display())).size(12.5));
                        ui.label(RichText::new("The current state is saved first, so this can be undone.").color(green()).size(12.5));
                        if tg.source.is_dir() || !tg.source.exists() {
                            ui.checkbox(&mut d.remove_extras, "Remove files that weren't in this version");
                        }
                        ui.label(RichText::new("Close apps using these files first.").color(amber()).size(12.5));
                    });
                });
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let ready = d.to_original || d.folder.is_some();
                if ui.add_enabled(ready, egui::Button::new(RichText::new("Restore").strong()).fill(gold_dark())).clicked() {
                    go = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if go {
            let dest = if d.to_original { RestoreDest::Original } else { RestoreDest::Folder(d.folder.clone().unwrap()) };
            let (t, id, extras) = (tg.clone(), d.version.id.clone(), d.remove_extras);
            self.spawn(ctx, "Restore", Some(tg.id.clone()), move |p| {
                let r = ops::restore(&t, &id, &dest, extras, p)?;
                if !r.errors.is_empty() {
                    anyhow::bail!(
                        "{} file(s) couldn't be restored, e.g. {}: {}",
                        r.errors.len(),
                        r.errors[0].0,
                        r.errors[0].1
                    );
                }
                Ok(format!("Restored {} file(s) to {}", r.files_written + r.files_unchanged, r.restored_to.display()))
            });
            return;
        }
        if !(close || resp.should_close()) {
            self.restore = Some(d);
        }
    }

    fn remove_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.remove.take() else { return };
        let Some(tg) = self.target(&d.target) else { return };
        let mut close = false;
        let mut go = false;
        let resp = egui::Modal::new(egui::Id::unique("remove")).frame(theme::card().inner_margin(22)).show(ctx, |ui| {
            ui.set_width(480.0);
            ui.label(theme::title("Stop tracking?"));
            ui.label(format!("'{}' itself is not touched.", tg.name));
            ui.add_space(8.0);
            ui.checkbox(&mut d.delete_backups, "Also move its backups to the Recycle Bin");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if theme::danger_button(ui, "Stop tracking").clicked() {
                    go = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if go {
            self.config.targets.retain(|t| t.id != tg.id);
            self.save_config();
            self.selected = None;
            if d.delete_backups {
                let t = tg.clone();
                self.spawn(ctx, "Remove backups", None, move |_| {
                    let n = engine::delete_vaults(&t, true)?;
                    Ok(format!("Moved {n} vault(s) of '{}' to the Recycle Bin", t.name))
                });
            } else {
                self.toast(Level::Info, format!("No longer tracking '{}'", tg.name));
            }
            return;
        }
        if !(close || resp.should_close()) {
            self.remove = Some(d);
        }
    }
}
