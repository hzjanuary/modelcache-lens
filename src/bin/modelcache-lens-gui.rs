#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use clap::Parser;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke, Ui, Vec2};
use modelcache_lens::{
    compare_reports, create_demo_fixture, format_bytes, load_scan_report, render_json_report,
    render_text_comparison, sanitize_for_terminal, scan_roots_with_duplicates, RootKind, RootSpec,
    ScanReport,
};

// Semantic palette inspired by Zed/GPUI's understated desktop workspace shell.
#[derive(Clone, Copy)]
struct Palette {
    bg: Color32,
    sidebar: Color32,
    card: Color32,
    border: Color32,
    text: Color32,
    muted: Color32,
    accent: Color32,
    selected: Color32,
    good: Color32,
    input: Color32,
}
fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}
impl Palette {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                bg: rgb(16, 19, 25),
                sidebar: rgb(22, 26, 34),
                card: rgb(25, 30, 39),
                border: rgb(46, 54, 67),
                text: rgb(231, 235, 243),
                muted: rgb(151, 164, 182),
                accent: rgb(126, 168, 255),
                selected: rgb(41, 57, 84),
                good: rgb(93, 205, 170),
                input: rgb(13, 17, 23),
            }
        } else {
            Self {
                bg: rgb(244, 246, 249),
                sidebar: rgb(235, 239, 244),
                card: Color32::WHITE,
                border: rgb(216, 223, 232),
                text: rgb(32, 43, 61),
                muted: rgb(88, 104, 127),
                accent: rgb(40, 92, 195),
                selected: rgb(219, 232, 251),
                good: rgb(25, 131, 96),
                input: rgb(251, 252, 254),
            }
        }
    }
    fn from_ui(ui: &Ui) -> Self {
        Self::new(ui.visuals().dark_mode)
    }
}
fn theme(ctx: &egui::Context, dark: bool) {
    let p = Palette::new(dark);
    let mut style = egui::Style {
        visuals: if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        },
        ..Default::default()
    };
    let v = &mut style.visuals;
    v.panel_fill = p.bg;
    v.window_fill = p.card;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.extreme_bg_color = p.input;
    v.text_edit_bg_color = Some(p.input);
    v.override_text_color = Some(p.text);
    v.weak_text_color = Some(p.muted);
    v.selection.bg_fill = p.selected;
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.hyperlink_color = p.accent;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    for (widget, fill) in [
        (&mut v.widgets.inactive, p.card),
        (&mut v.widgets.hovered, p.selected),
        (&mut v.widgets.active, p.selected),
        (&mut v.widgets.open, p.card),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0, p.border);
        widget.fg_stroke = Stroke::new(1.0, p.text);
        widget.corner_radius = CornerRadius::same(6);
        widget.expansion = 0.0;
    }
    style.spacing.item_spacing = Vec2::new(10.0, 10.0);
    style.spacing.button_padding = Vec2::new(12.0, 7.0);
    style.spacing.interact_size = Vec2::new(42.0, 30.0);
    style.spacing.window_margin = Margin::same(12);
    style
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Small, egui::FontId::proportional(12.0));
    ctx.set_global_style(style);
}
fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = Palette::from_ui(ui);
    let w = (ui.available_width() - 30.0).max(1.0);
    Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(10)
        .inner_margin(14)
        .show(ui, |ui| {
            ui.set_min_width(w);
            add(ui)
        })
        .inner
}
fn title(ui: &mut Ui, label: &str, size: f32) {
    ui.label(RichText::new(label).size(size).strong());
}
fn subdued(ui: &mut Ui, label: impl Into<String>) {
    let p = Palette::from_ui(ui);
    ui.label(RichText::new(label.into()).color(p.muted).size(13.0));
}
fn primary(ui: &mut Ui, label: &str, enabled: bool) -> egui::Response {
    let p = Palette::from_ui(ui);
    let fg = if ui.visuals().dark_mode {
        rgb(13, 23, 45)
    } else {
        Color32::WHITE
    };
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).strong().color(fg))
            .fill(p.accent)
            .stroke(Stroke::NONE)
            .corner_radius(7),
    )
}
const PAGE_SIZE: usize = 50;
const KINDS: [RootKind; 4] = [
    RootKind::Ollama,
    RootKind::Hf,
    RootKind::LmStudio,
    RootKind::LlamaCpp,
];

#[derive(Clone)]
struct RootInput {
    kind: RootKind,
    path: PathBuf,
}

fn root_specs(inputs: &[RootInput]) -> Vec<RootSpec> {
    inputs
        .iter()
        .filter(|input| !input.path.as_os_str().is_empty())
        .map(|input| RootSpec::new(input.kind, input.path.clone()))
        .collect()
}

fn kind_name(kind: RootKind) -> &'static str {
    match kind {
        RootKind::Ollama => "Ollama",
        RootKind::Hf => "Hugging Face",
        RootKind::LmStudio => "LM Studio",
        RootKind::LlamaCpp => "llama.cpp",
    }
}

fn display_path(path: &Path) -> String {
    sanitize_for_terminal(&path.to_string_lossy())
}

// Explicit export only: no replacement, no cache-root writes, no symlink destination.
fn export_json(path: &Path, inventory: &Inventory, configured: &[RootInput]) -> Result<(), String> {
    let parent = path.parent().ok_or("Choose an output folder.")?;
    let name = path.file_name().ok_or("Choose an output filename.")?;
    let canonical_parent = parent.canonicalize().map_err(|e| e.to_string())?;
    let candidate = canonical_parent.join(name);
    for root in inventory.scanned_roots.iter().chain(
        configured
            .iter()
            .map(|r| &r.path)
            .filter(|p| !p.as_os_str().is_empty()),
    ) {
        // If a root cannot be resolved, fail closed rather than write to a possibly aliased cache.
        let canonical_root = root
            .canonicalize()
            .map_err(|_| "A selected root is unavailable. Copy JSON instead.")?;
        if candidate.starts_with(canonical_root) {
            return Err("Choose an output outside every selected cache root.".into());
        }
    }
    let json = render_json_report(&inventory.report).map_err(|e| e.to_string())?;
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(candidate)
        .map_err(|e| format!("Cannot create a new report: {e}"))?;
    file.write_all(json.as_bytes())
        .map_err(|e| format!("Cannot write report: {e}"))
}

fn allocated(value: Option<u64>) -> String {
    value
        .map(format_bytes)
        .unwrap_or_else(|| "Unavailable".into())
}

enum Work {
    Scan { roots: Vec<RootSpec>, quick: bool },
    Demo { quick: bool },
    Compare { before: PathBuf, after: PathBuf },
}

struct Inventory {
    report: ScanReport,
    by_size: Vec<usize>,
    demo: bool,
    scanned_roots: Vec<PathBuf>,
}

impl Inventory {
    fn new(report: ScanReport, demo: bool, scanned_roots: Vec<PathBuf>) -> Self {
        let mut by_size: Vec<usize> = (0..report.files.len()).collect();
        by_size.sort_by(|&a, &b| {
            let (a, b) = (&report.files[a], &report.files[b]);
            b.logical_bytes
                .cmp(&a.logical_bytes)
                .then_with(|| a.root_index.cmp(&b.root_index))
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });
        Self {
            report,
            by_size,
            demo,
            scanned_roots,
        }
    }
}

enum ResultView {
    Inventory(Box<Inventory>),
    Comparison(String),
}

fn execute(work: Work) -> Result<ResultView, String> {
    let inventory = match work {
        Work::Scan { roots, quick } => {
            if roots.is_empty() {
                return Err("Choose at least one explicit cache folder.".into());
            }
            {
                let canonical = roots
                    .iter()
                    .map(|root| {
                        root.path
                            .canonicalize()
                            .unwrap_or_else(|_| root.path.clone())
                    })
                    .collect();
                Inventory::new(scan_roots_with_duplicates(&roots, !quick), false, canonical)
            }
        }
        Work::Demo { quick } => {
            let (_temporary, roots) = create_demo_fixture().map_err(|e| e.to_string())?;
            Inventory::new(scan_roots_with_duplicates(&roots, !quick), true, vec![])
        }
        Work::Compare { before, after } => {
            let (before, after) = (load_scan_report(&before)?, load_scan_report(&after)?);
            let comparison = compare_reports(&before, &after)?;
            return Ok(ResultView::Comparison(render_text_comparison(&comparison)));
        }
    };
    Ok(ResultView::Inventory(Box::new(inventory)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    Files,
    Duplicates,
    References,
    Issues,
    Sources,
    Compare,
}

struct Desktop {
    inputs: Vec<RootInput>,
    quick: bool,
    job: Option<Receiver<Result<ResultView, String>>>,
    result: Option<ResultView>,
    error: Option<String>,
    notice: Option<String>,
    page: Page,
    query: String,
    offset: usize,
    compare_before: Option<PathBuf>,
    compare_after: Option<PathBuf>,
    smoke: Option<Arc<AtomicBool>>,
    demo_capture: bool,
}

impl Default for Desktop {
    fn default() -> Self {
        Self {
            inputs: vec![RootInput {
                kind: RootKind::Ollama,
                path: PathBuf::new(),
            }],
            quick: true,
            job: None,
            result: None,
            error: None,
            notice: None,
            page: Page::Overview,
            query: String::new(),
            offset: 0,
            compare_before: None,
            compare_after: None,
            smoke: None,
            demo_capture: false,
        }
    }
}

impl Desktop {
    fn start(&mut self, work: Work) {
        if self.job.is_some() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        self.job = Some(receiver);
        self.error = None;
        self.notice = None;
        self.result = None;
        self.page = Page::Overview;
        self.offset = 0;
        self.query.clear();
        std::thread::spawn(move || {
            let _ = sender.send(execute(work));
        });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(receiver) = &self.job {
            match receiver.try_recv() {
                Ok(Ok(result)) => {
                    self.result = Some(result);
                    self.job = None;
                }
                Ok(Err(error)) => {
                    self.error = Some(error);
                    self.job = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.error = Some("The background operation stopped unexpectedly.".into());
                    self.job = None;
                }
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
            }
        }
    }

    fn setup(&mut self, ui: &mut Ui) {
        title(ui, "Cache locations", 18.0);
        subdued(
            ui,
            "Choose only the folders you want to inspect. Nothing is scanned automatically.",
        );
        ui.add_space(6.0);
        let busy = self.job.is_some();
        ui.add_enabled_ui(!busy, |ui| {
            let mut remove = None;
            for (index, input) in self.inputs.iter_mut().enumerate() {
                card(ui, |ui| {
                    ui.push_id(index, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            egui::ComboBox::from_id_salt("provider")
                                .selected_text(kind_name(input.kind))
                                .width(125.0)
                                .show_ui(ui, |ui| {
                                    for kind in KINDS {
                                        ui.selectable_value(&mut input.kind, kind, kind_name(kind));
                                    }
                                });
                            if ui.button("Choose folder").clicked() {
                                if let Some(path) = rfd::FileDialog::new()
                                    .set_title("Choose explicit cache root")
                                    .pick_folder()
                                {
                                    input.path = path;
                                }
                            }
                            if ui.button("Remove").clicked() {
                                remove = Some(index);
                            }
                            ui.label(if input.path.as_os_str().is_empty() {
                                "No folder selected".to_owned()
                            } else {
                                display_path(&input.path)
                            });
                        });
                    });
                });
            }
            if let Some(index) = remove {
                self.inputs.remove(index);
            }
            if ui.button("+ Add cache folder").clicked() {
                self.inputs.push(RootInput {
                    kind: RootKind::Hf,
                    path: PathBuf::new(),
                });
            }
            ui.add_space(8.0);
            title(ui, "Scan method", 18.0);
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.quick, true, "Quick inventory");
                ui.selectable_value(&mut self.quick, false, "Exact duplicates (SHA-256)");
            });
            ui.small(if self.quick {
                "Fast metadata and references only; duplicate detection is not performed."
            } else {
                "Hashes same-size files. Large models may take time; the window remains responsive."
            });
            let ready = !self.inputs.is_empty()
                && self.inputs.iter().all(|i| !i.path.as_os_str().is_empty());
            ui.horizontal(|ui| {
                if primary(ui, "Start scan", ready).clicked() {
                    self.start(Work::Scan {
                        roots: root_specs(&self.inputs),
                        quick: self.quick,
                    });
                }
                if ui.button("Try synthetic demo").clicked() {
                    self.start(Work::Demo { quick: false });
                }
            });
        });
    }

    fn compare_setup(&mut self, ui: &mut Ui) {
        let busy = self.job.is_some();
        ui.add_enabled_ui(!busy, |ui| {
            card(ui, |ui| {
                title(ui, "Saved scan reports", 18.0);
                subdued(ui, "Select two JSON reports exported by ModelCache Lens.");
                for (label, target) in [
                    ("Before", &mut self.compare_before),
                    ("After", &mut self.compare_after),
                ] {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(format!("Choose {label}")).clicked() {
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter("JSON", &["json"])
                                .pick_file()
                            {
                                *target = Some(path);
                            }
                        }
                        ui.label(
                            target
                                .as_deref()
                                .map(display_path)
                                .unwrap_or_else(|| "Not selected".into()),
                        );
                    });
                }
                if let (Some(before), Some(after)) = (&self.compare_before, &self.compare_after) {
                    if ui.button("Compare recorded measurements").clicked() {
                        self.start(Work::Compare {
                            before: before.clone(),
                            after: after.clone(),
                        });
                        self.page = Page::Compare;
                    }
                }
            });
        });
    }

    fn results(&mut self, ui: &mut Ui) {
        let Some(result) = self.result.as_ref() else {
            return;
        };
        let inv = match result {
            ResultView::Comparison(text) => {
                ui.heading("Offline comparison");
                ui.label("Only explicitly selected JSON files were read.");
                if ui.button("Copy comparison").clicked() {
                    ui.ctx().copy_text(text.clone());
                }
                egui::ScrollArea::vertical()
                    .max_height(600.0)
                    .show(ui, |ui| {
                        ui.monospace(text);
                    });
                return;
            }
            ResultView::Inventory(inv) => inv,
        };
        let r = &inv.report;
        let s = &r.summary;
        let p = Palette::from_ui(ui);
        ui.horizontal_wrapped(|ui| {
            if inv.demo {
                ui.label(
                    RichText::new("SYNTHETIC DEMO")
                        .color(p.accent)
                        .size(12.0)
                        .strong(),
                );
            }
            let mode = if s.duplicate_detection_performed {
                "Exact duplicate scan"
            } else {
                "Quick inventory"
            };
            subdued(ui, mode);
            subdued(
                ui,
                format!("{} / {} sources readable", s.ok_root_count, s.root_count),
            );
            ui.label(RichText::new(format!("{} issues", s.error_count)).color(
                if s.error_count == 0 {
                    p.good
                } else {
                    ui.visuals().warn_fg_color
                },
            ));
        });
        if inv.demo {
            subdued(ui, "Temporary fixtures, not your cache.");
        }
        ui.add_space(4.0);
        if self.demo_capture && inv.demo {
            println!("DEMO_ACTIVE {:?}", self.page);
        }
        match self.page {
            Page::Overview => {
                let stats = [
                    (
                        "Logical storage",
                        format_bytes(s.total_entry_logical_bytes),
                        "All indexed file entries",
                    ),
                    (
                        "Allocated space",
                        allocated(s.measured_allocated_bytes),
                        "Measured on disk; not reclaimable",
                    ),
                    (
                        "Files",
                        s.regular_file_count.to_string(),
                        "Regular file entries",
                    ),
                    (
                        "Duplicate groups",
                        if s.duplicate_detection_performed {
                            s.duplicate_group_count.to_string()
                        } else {
                            "Not checked".into()
                        },
                        "Exact SHA-256 matches",
                    ),
                ];
                let columns = if ui.available_width() >= 780.0 { 4 } else { 2 };
                for row in stats.chunks(columns) {
                    ui.columns(columns, |cols| {
                        for (i, (name, value, hint)) in row.iter().enumerate() {
                            metric(&mut cols[i], name, value, hint);
                        }
                    });
                }
                ui.add_space(12.0);
                title(ui, "Storage by source", 20.0);
                subdued(
                    ui,
                    format!(
                        "{} cache roots · {} unknown file identities",
                        s.root_count, s.unknown_identity_file_count
                    ),
                );
                let total = s.total_entry_logical_bytes.max(1) as f64;
                card(ui, |ui| {
                    for (index, root) in r.roots.iter().enumerate() {
                        if index > 0 {
                            ui.separator();
                        }
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(kind_name(root.kind)).strong().size(15.0));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(format_bytes(root.total_entry_logical_bytes))
                                            .strong(),
                                    );
                                    subdued(ui, format!("{} files", root.regular_file_count));
                                },
                            );
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(root.status.as_str()).size(12.0).color(
                                if root.status.as_str() == "ok" {
                                    p.good
                                } else {
                                    ui.visuals().warn_fg_color
                                },
                            ));
                            subdued(
                                ui,
                                sanitize_for_terminal(
                                    root.canonical_path.as_deref().unwrap_or(&root.input_path),
                                ),
                            );
                        });
                        let fraction =
                            (root.total_entry_logical_bytes as f64 / total).min(1.0) as f32;
                        ui.add(
                            egui::ProgressBar::new(fraction)
                                .fill(p.accent)
                                .desired_width(ui.available_width())
                                .desired_height(9.0),
                        );
                    }
                });
            }
            Page::Files => {
                ui.small("Sorted by logical size. Hardlinks and overlapping roots may repeat.");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.query)
                            .hint_text("Search file or provider"),
                    )
                    .changed()
                {
                    self.offset = 0;
                }
                let query = self.query.to_lowercase();
                let ids: Vec<_> = inv
                    .by_size
                    .iter()
                    .copied()
                    .filter(|&index| {
                        let f = &r.files[index];
                        query.is_empty()
                            || f.rel_path.to_lowercase().contains(&query)
                            || kind_name(f.root_kind).to_lowercase().contains(&query)
                    })
                    .collect();
                page_controls(ui, &mut self.offset, ids.len());
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        subdued(ui, "MODEL FILE / PROVIDER");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            subdued(ui, "LOGICAL SIZE");
                        });
                    });
                    for (row, &index) in ids.iter().skip(self.offset).take(PAGE_SIZE).enumerate() {
                        if row > 0 {
                            ui.separator();
                        }
                        let f = &r.files[index];
                        ui.vertical(|ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "[{}] {}",
                                        f.root_index,
                                        kind_name(f.root_kind)
                                    ))
                                    .strong(),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(format_bytes(f.logical_bytes))
                                                .strong()
                                                .color(p.accent),
                                        );
                                    },
                                );
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.small(format!(
                                    "Allocation: {} | references: {}",
                                    allocated(f.allocated_bytes),
                                    f.referenced_by_count
                                ));
                            });
                            ui.label(sanitize_for_terminal(&f.rel_path));
                        });
                    }
                });
            }
            Page::Duplicates => {
                ui.label(&s.upper_bound_note);
                if !s.duplicate_detection_performed {
                    ui.strong("Not checked. Select Exact duplicates and rescan.");
                } else if r.duplicate_groups.is_empty() {
                    ui.label("No exact duplicate groups reported.");
                } else {
                    ui.label(format!(
                        "Known-object logical upper bound: {}",
                        format_bytes(s.duplicated_known_logical_bytes_upper_bound)
                    ));
                    page_controls(ui, &mut self.offset, r.duplicate_groups.len());
                    for group in r.duplicate_groups.iter().skip(self.offset).take(PAGE_SIZE) {
                        card(ui, |ui| {
                            ui.collapsing(
                                format!(
                                    "{} | {} entries | {} known objects",
                                    format_bytes(group.logical_bytes),
                                    group.entry_count,
                                    group.distinct_known_objects
                                ),
                                |ui| {
                                    ui.monospace(sanitize_for_terminal(&group.sha256));
                                    ui.label(format!(
                                        "Unknown identities: {}",
                                        group.unknown_identity_entries
                                    ));
                                    for entry in &group.entries {
                                        ui.label(format!(
                                            "[{}] {}: {}",
                                            entry.root_index,
                                            kind_name(entry.root_kind),
                                            sanitize_for_terminal(&entry.rel_path)
                                        ));
                                    }
                                },
                            );
                        });
                    }
                }
            }
            Page::References => {
                let refs = &r.references;
                ui.label(&refs.note);
                card(ui, |ui| {
                    title(ui, "Hugging Face", 17.0);
                    ui.label(format!(
                        "{} snapshot refs · {} blobs · {} unreferenced",
                        refs.hf_snapshot_ref_count,
                        refs.hf_blob_count,
                        refs.hf_unreferenced_blob_count
                    ));
                });
                card(ui, |ui| {
                    title(ui, "Ollama", 17.0);
                    ui.label(format!(
                        "{} manifest refs · {} missing · {} unreferenced blobs",
                        refs.ollama_manifest_ref_count,
                        refs.ollama_missing_blob_ref_count,
                        refs.ollama_unreferenced_blob_count
                    ));
                });
                let total = r
                    .hf_snapshot_refs
                    .len()
                    .saturating_add(r.ollama_manifest_refs.len());
                page_controls(ui, &mut self.offset, total);
                for index in self.offset..self.offset.saturating_add(PAGE_SIZE).min(total) {
                    if let Some(reference) = r.hf_snapshot_refs.get(index) {
                        ui.label(format!(
                            "[{}] {} → {}",
                            reference.root_index,
                            sanitize_for_terminal(&reference.snapshot_rel_path),
                            sanitize_for_terminal(&reference.target_rel_path)
                        ));
                    } else if let Some(reference) =
                        r.ollama_manifest_refs.get(index - r.hf_snapshot_refs.len())
                    {
                        ui.label(format!(
                            "[{}] {} → {} ({})",
                            reference.root_index,
                            sanitize_for_terminal(&reference.manifest_rel_path),
                            sanitize_for_terminal(&reference.expected_blob_rel_path),
                            if reference.blob_present {
                                "present"
                            } else {
                                "missing"
                            }
                        ));
                    }
                }
            }
            Page::Issues => {
                if r.errors.is_empty() {
                    ui.label("No scan errors reported.");
                } else {
                    ui.label("Results may be partial; review these issues before comparing.");
                }
                page_controls(ui, &mut self.offset, r.errors.len());
                for error in r.errors.iter().skip(self.offset).take(PAGE_SIZE) {
                    ui.group(|ui| {
                        ui.strong(format!("[{}] {}", error.root_index, error.kind.as_str()));
                        ui.label(sanitize_for_terminal(&error.path));
                        ui.small(sanitize_for_terminal(&error.message));
                    });
                }
            }
            Page::Sources | Page::Compare => {}
        }
    }

    fn navigate(&mut self, page: Page) {
        if self.page != page {
            self.page = page;
            self.offset = 0;
        }
    }
    fn sidebar(&mut self, ui: &mut Ui) {
        let p = Palette::from_ui(ui);
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(33.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 8.0, p.accent);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "M",
                egui::FontId::proportional(21.0),
                if ui.visuals().dark_mode {
                    rgb(13, 23, 45)
                } else {
                    Color32::WHITE
                },
            );
            ui.vertical(|ui| {
                title(ui, "ModelCache", 17.0);
                subdued(ui, "LENS  /  DESKTOP");
            });
        });
        ui.add_space(18.0);
        subdued(ui, "WORKSPACE");
        for (page, label) in [
            (Page::Overview, "Overview"),
            (Page::Files, "Largest files"),
            (Page::Duplicates, "Duplicates"),
            (Page::References, "References"),
            (Page::Issues, "Issues"),
        ] {
            self.nav_row(ui, page, label);
        }
        ui.add_space(12.0);
        subdued(ui, "TOOLS");
        self.nav_row(ui, Page::Sources, "Scan sources");
        self.nav_row(ui, Page::Compare, "Compare reports");
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            subdued(ui, "Local only · no telemetry");
            ui.label(
                RichText::new("●  Read-only workspace")
                    .color(p.good)
                    .size(13.0)
                    .strong(),
            );
            if ui
                .button(if ui.visuals().dark_mode {
                    "Switch to light mode"
                } else {
                    "Switch to dark mode"
                })
                .clicked()
            {
                theme(ui.ctx(), !ui.visuals().dark_mode);
            }
            ui.separator();
        });
    }
    fn nav_row(&mut self, ui: &mut Ui, page: Page, label: &str) {
        let p = Palette::from_ui(ui);
        let selected = self.page == page;
        let fill = if selected {
            p.selected
        } else {
            Color32::TRANSPARENT
        };
        let color = if selected { p.accent } else { p.text };
        let width = ui.available_width();
        let response = ui.add_sized(
            [width, 34.0],
            egui::Button::new(RichText::new(label).size(14.0).color(color))
                .fill(fill)
                .stroke(if selected {
                    Stroke::new(1.0, p.accent.gamma_multiply(0.45))
                } else {
                    Stroke::NONE
                })
                .corner_radius(7),
        );
        if response.clicked() {
            self.navigate(page);
        }
        if self.demo_capture
            && matches!(self.result,Some(ResultView::Inventory(ref inv)) if inv.demo)
            && !matches!(page, Page::Sources | Page::Compare)
        {
            let center = response.rect.center() * ui.ctx().pixels_per_point();
            println!(
                "DEMO_TAB {page:?} {} {}",
                center.x.round() as i32,
                center.y.round() as i32
            );
        }
    }
    fn toolbar(&mut self, ui: &mut Ui) {
        let (name, description) = match self.page {
            Page::Overview => (
                "Storage overview",
                "Understand what your local models are taking up.",
            ),
            Page::Files => ("Largest files", "Inspect file entries by logical size."),
            Page::Duplicates => (
                "Duplicate groups",
                "Exact content matches across selected roots.",
            ),
            Page::References => (
                "Cache references",
                "Understand model and manifest relationships.",
            ),
            Page::Issues => (
                "Scan issues",
                "Review incomplete or unavailable measurements.",
            ),
            Page::Sources => ("Scan sources", "Configure your local cache inventory."),
            Page::Compare => ("Compare reports", "Compare recorded scans offline."),
        };
        ui.horizontal_wrapped(|ui|{
            ui.vertical(|ui|{ title(ui,name,28.0); subdued(ui,description); });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                if self.page!=Page::Sources && primary(ui,"New scan",self.job.is_none()).clicked(){self.navigate(Page::Sources);}
                if let Some(ResultView::Inventory(inv))=self.result.as_ref() {
                    if !matches!(self.page,Page::Sources|Page::Compare) {
                        if ui.button("Save JSON…").clicked(){
                            if let Some(path)=rfd::FileDialog::new().set_file_name("modelcache-report.json").add_filter("JSON",&["json"]).save_file(){
                                match export_json(&path,inv,&self.inputs){
                                    Ok(())=>self.notice=Some(format!("Saved {} (contains local paths).",display_path(&path))),
                                    Err(error)=>self.error=Some(error),
                                }
                            }
                        }
                        if ui.button("Copy JSON").clicked(){
                            match render_json_report(&inv.report) {
                                Ok(json)=>{ui.ctx().copy_text(json);self.notice=Some("JSON copied. Save outside cache folders; paths may be private.".into());},
                                Err(error)=>self.error=Some(error.to_string()),
                            }
                        }
                    }
                }
            });
        });
        ui.add_space(8.0);
        ui.separator();
    }

    fn empty(&mut self, ui: &mut Ui) {
        ui.add_space(20.0);
        card(ui, |ui| {
            ui.add_space(20.0);
            title(ui, "Explore your local model storage", 24.0);
            subdued(ui,"Add cache folders to see disk usage, exact duplicates, references and issues. ModelCache Lens never deletes or changes your models.");
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if primary(ui, "Choose cache folders", self.job.is_none()).clicked() {
                    self.navigate(Page::Sources);
                }
                if ui
                    .add_enabled(self.job.is_none(), egui::Button::new("Try synthetic demo"))
                    .clicked()
                {
                    self.start(Work::Demo { quick: false });
                }
            });
            ui.add_space(20.0);
        });
    }
}

fn metric(ui: &mut Ui, name: &str, value: &str, hint: &str) {
    let p = Palette::from_ui(ui);
    card(ui, |ui| {
        ui.set_min_height(110.0);
        ui.label(RichText::new(name).color(p.muted).size(13.0));
        ui.add_space(4.0);
        ui.label(RichText::new(value).size(27.0).strong());
        ui.label(RichText::new(hint).size(11.5).color(p.muted));
    });
}

fn page_controls(ui: &mut Ui, offset: &mut usize, count: usize) {
    if *offset >= count {
        *offset = 0;
    }
    ui.horizontal(|ui| {
        if ui
            .add_enabled(*offset > 0, egui::Button::new("Previous"))
            .clicked()
        {
            *offset = offset.saturating_sub(PAGE_SIZE);
        }
        ui.label(if count == 0 {
            "No entries".into()
        } else {
            format!(
                "{}–{} of {}",
                *offset + 1,
                offset.saturating_add(PAGE_SIZE).min(count),
                count
            )
        });
        if ui
            .add_enabled(
                offset.saturating_add(PAGE_SIZE) < count,
                egui::Button::new("Next"),
            )
            .clicked()
        {
            *offset += PAGE_SIZE;
        }
    });
}

impl eframe::App for Desktop {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.poll(ui.ctx());
        let p = Palette::from_ui(ui);
        egui::Panel::left("workspace_sidebar")
            .exact_size(224.0)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(p.sidebar)
                    .inner_margin(16)
                    .stroke(Stroke::new(1.0, p.border)),
            )
            .show(ui, |ui| {
                self.sidebar(ui);
            });
        egui::CentralPanel::default().frame(Frame::new().fill(p.bg).inner_margin(22)).show(ui,|ui|{
            self.toolbar(ui);
            egui::ScrollArea::vertical().id_salt(format!("workspace_{:?}",self.page)).auto_shrink([false,false]).show(ui,|ui|{
                if self.job.is_some() {
                    card(ui,|ui|{ui.horizontal(|ui|{ui.spinner(); title(ui,"Scan in progress",17.0);});subdued(ui,"Working in the background. Your model files will not be modified.");});
                }
                if let Some(error)=&self.error {ui.colored_label(ui.visuals().error_fg_color,sanitize_for_terminal(error));}
                if let Some(notice)=&self.notice {ui.label(notice);}
                match self.page {
                    Page::Sources=>self.setup(ui),
                    Page::Compare=>{ self.compare_setup(ui); if matches!(self.result,Some(ResultView::Comparison(_))){self.results(ui);} },
                    _=>{if matches!(self.result,Some(ResultView::Inventory(_))){self.results(ui);} else if self.job.is_none(){self.empty(ui);}}
                }
            });
        });
        if let Some(smoke) = &self.smoke {
            if let Some(ResultView::Inventory(inv)) = &self.result {
                if inv.demo
                    && inv.report.summary.root_count == 4
                    && inv.report.summary.duplicate_group_count > 0
                {
                    smoke.store(true, Ordering::Release);
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            if self.error.is_some() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}

#[derive(Parser)]
#[command(
    name = "modelcache-lens-gui",
    version,
    about = "Read-only desktop cache inspector"
)]
struct Args {
    /// Open a synthetic demonstration without inspecting real cache paths.
    #[arg(long)]
    demo: bool,
    /// Verify the shared scanner without opening a window.
    #[arg(long, hide = true)]
    smoke_test: bool,
    /// Launch a real GUI and close after successfully rendering synthetic results.
    #[arg(long, hide = true)]
    ui_smoke_test: bool,
    /// Print widget positions for recording the actual synthetic GUI on a test display.
    #[arg(long, hide = true, conflicts_with_all = ["smoke_test", "ui_smoke_test"])]
    demo_capture: bool,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    if args.smoke_test {
        match execute(Work::Demo { quick: false }) {
            Ok(ResultView::Inventory(inv))
                if inv.report.summary.root_count == 4
                    && inv.report.summary.duplicate_group_count > 0 =>
            {
                return Ok(())
            }
            _ => return Err("Desktop synthetic smoke test failed".into()),
        }
    }
    let smoke = Arc::new(AtomicBool::new(false));
    let app_smoke = smoke.clone();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 800.0])
            .with_min_inner_size([740.0, 540.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "ModelCache Lens",
        options,
        Box::new(move |cc| {
            theme(&cc.egui_ctx, true);
            let mut app = Desktop::default();
            if args.ui_smoke_test {
                app.smoke = Some(app_smoke);
            }
            app.demo_capture = args.demo_capture;
            if args.demo || args.ui_smoke_test || args.demo_capture {
                app.start(Work::Demo { quick: false });
            }
            Ok(Box::new(app))
        }),
    )?;
    if args.ui_smoke_test && !smoke.load(Ordering::Acquire) {
        return Err("Did not render expected demo results".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_automatic_roots_or_scan() {
        let app = Desktop::default();
        assert!(root_specs(&app.inputs).is_empty());
        assert!(app.job.is_none());
        assert!(execute(Work::Scan {
            roots: vec![],
            quick: false
        })
        .is_err());
    }

    #[test]
    fn desktop_demo_uses_shared_scanner_and_exact_mode() {
        let ResultView::Inventory(inv) = execute(Work::Demo { quick: false }).unwrap() else {
            panic!("Expected inventory");
        };
        assert!(inv.demo);
        assert_eq!(inv.report.summary.root_count, 4);
        assert!(inv.report.summary.duplicate_detection_performed);
        assert!(inv.report.summary.duplicate_group_count > 0);
        assert!(inv
            .by_size
            .windows(2)
            .all(|p| inv.report.files[p[0]].logical_bytes >= inv.report.files[p[1]].logical_bytes));
    }

    #[test]
    fn quick_scan_does_not_hash_or_write_cache() {
        let fixture = tempfile::tempdir().unwrap();
        let file = fixture.path().join("model.gguf");
        std::fs::write(&file, b"model").unwrap();
        let roots = vec![RootSpec::new(RootKind::LlamaCpp, fixture.path())];
        let ResultView::Inventory(inv) = execute(Work::Scan { roots, quick: true }).unwrap() else {
            panic!("Expected inventory")
        };
        assert!(!inv.report.summary.duplicate_detection_performed);
        assert_eq!(inv.report.summary.regular_file_count, 1);
        assert_eq!(std::fs::read(file).unwrap(), b"model");
        assert_eq!(std::fs::read_dir(fixture.path()).unwrap().count(), 1);
    }

    #[test]
    fn export_refuses_cache_and_overwrite() {
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path().join("cache");
        std::fs::create_dir(&cache).unwrap();
        let roots = vec![RootSpec::new(RootKind::LlamaCpp, &cache)];
        let ResultView::Inventory(inv) = execute(Work::Scan { roots, quick: true }).unwrap() else {
            panic!("Expected inventory")
        };
        let forbidden = cache.join("report.json");
        assert!(export_json(&forbidden, &inv, &[]).is_err());
        assert!(!forbidden.exists());
        let allowed = temp.path().join("report.json");
        export_json(&allowed, &inv, &[]).unwrap();
        let before = std::fs::read(&allowed).unwrap();
        assert!(export_json(&allowed, &inv, &[]).is_err());
        assert_eq!(std::fs::read(&allowed).unwrap(), before);
        assert_eq!(load_scan_report(&allowed).unwrap(), inv.report);
    }

    #[test]
    fn switching_workspace_pages_resets_pagination_without_changing_scan_settings() {
        let mut app = Desktop::default();
        let root = tempfile::tempdir().unwrap();
        app.inputs[0].path = root.path().to_path_buf();
        app.quick = false;
        app.offset = 50;
        app.navigate(Page::Files);
        assert_eq!(app.offset, 0);
        assert_eq!(app.page, Page::Files);
        assert_eq!(root_specs(&app.inputs)[0].path, root.path());
        assert!(!app.quick);
        app.navigate(Page::Compare);
        assert_eq!(app.page, Page::Compare);
        assert!(app.job.is_none());
    }
}
