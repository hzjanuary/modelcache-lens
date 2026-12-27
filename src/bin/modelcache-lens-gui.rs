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

use eframe::egui::{self, Color32, RichText, Ui};
use modelcache_lens::{
    compare_reports, create_demo_fixture, format_bytes, load_scan_report, render_json_report,
    render_text_comparison, sanitize_for_terminal, scan_roots_with_duplicates, RootKind, RootSpec,
    ScanReport,
};

const ACCENT: Color32 = Color32::from_rgb(91, 211, 193);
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
        ui.heading("Scan sources");
        ui.label("Choose the actual cache directories. No default path is scanned automatically.");
        ui.add_space(6.0);
        let busy = self.job.is_some();
        ui.add_enabled_ui(!busy, |ui| {
            let mut remove = None;
            for (index, input) in self.inputs.iter_mut().enumerate() {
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
                if ui
                    .add_enabled(
                        ready,
                        egui::Button::new(
                            RichText::new("Scan selected folders")
                                .strong()
                                .color(Color32::BLACK),
                        )
                        .fill(ACCENT),
                    )
                    .clicked()
                {
                    self.start(Work::Scan {
                        roots: root_specs(&self.inputs),
                        quick: self.quick,
                    });
                }
                if ui.button("Try synthetic demo").clicked() {
                    self.start(Work::Demo { quick: false });
                }
            });
            ui.collapsing("Compare saved JSON reports", |ui| {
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
        ui.horizontal_wrapped(|ui| {
            ui.heading(if inv.demo { "Synthetic demo results" } else { "Scan results" });
            if ui.button("Save JSON…").clicked() {
                if let Some(path) = rfd::FileDialog::new().set_file_name("modelcache-report.json").add_filter("JSON", &["json"]).save_file() {
                    match export_json(&path, inv, &self.inputs) {
                        Ok(()) => self.notice = Some(format!("Saved {} (contains local paths).", display_path(&path))),
                        Err(error) => self.error = Some(error),
                    }
                }
            }
            if ui.button("Copy JSON report").clicked() {
                match render_json_report(r) {
                    Ok(json) => {
                        ui.ctx().copy_text(json);
                        self.notice = Some("JSON copied. Paste into a file outside cache folders; paths may be private.".into());
                    }
                    Err(error) => self.error = Some(error.to_string()),
                }
            }
        });
        if inv.demo {
            ui.small("Temporary synthetic files, not your cache.");
        }
        ui.horizontal_wrapped(|ui| {
            metric(
                ui,
                "Logical entry bytes",
                &format_bytes(s.total_entry_logical_bytes),
            );
            metric(
                ui,
                "Measured allocation",
                &allocated(s.measured_allocated_bytes),
            );
            metric(ui, "File entries", &s.regular_file_count.to_string());
            metric(
                ui,
                "Duplicate groups",
                &if s.duplicate_detection_performed {
                    s.duplicate_group_count.to_string()
                } else {
                    "Not checked".into()
                },
            );
            metric(ui, "Issues", &s.error_count.to_string());
        });
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            for (page, name) in [
                (Page::Overview, "Overview"),
                (Page::Files, "Largest files"),
                (Page::Duplicates, "Duplicates"),
                (Page::References, "References"),
                (Page::Issues, "Issues"),
            ] {
                let response = ui.selectable_value(&mut self.page, page, name);
                if response.clicked() {
                    self.offset = 0;
                }
                // Disclose UI coordinates only in the explicit synthetic capture mode.
                if self.demo_capture && inv.demo {
                    let center = response.rect.center() * ui.ctx().pixels_per_point();
                    println!(
                        "DEMO_TAB {page:?} {} {}",
                        center.x.round() as i32,
                        center.y.round() as i32
                    );
                }
            }
        });
        if self.demo_capture && inv.demo {
            println!("DEMO_ACTIVE {:?}", self.page);
        }
        ui.separator();
        match self.page {
            Page::Overview => {
                ui.label(format!(
                    "{} of {} roots readable | {} unknown file identities",
                    s.ok_root_count, s.root_count, s.unknown_identity_file_count
                ));
                let total = s.total_entry_logical_bytes.max(1) as f64;
                for root in &r.roots {
                    ui.group(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.strong(kind_name(root.kind));
                            ui.label(root.status.as_str());
                            ui.label(format_bytes(root.total_entry_logical_bytes));
                            ui.label(format!("{} files", root.regular_file_count));
                        });
                        ui.small(sanitize_for_terminal(
                            root.canonical_path.as_deref().unwrap_or(&root.input_path),
                        ));
                        ui.add(
                            egui::ProgressBar::new(
                                (root.total_entry_logical_bytes as f64 / total).min(1.0) as f32,
                            )
                            .show_percentage(),
                        );
                    });
                }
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
                for &index in ids.iter().skip(self.offset).take(PAGE_SIZE) {
                    let f = &r.files[index];
                    ui.group(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.strong(format_bytes(f.logical_bytes));
                            ui.label(format!("[{}] {}", f.root_index, kind_name(f.root_kind)));
                            ui.small(format!(
                                "Allocation: {} | references: {}",
                                allocated(f.allocated_bytes),
                                f.referenced_by_count
                            ));
                        });
                        ui.label(sanitize_for_terminal(&f.rel_path));
                    });
                }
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
                    }
                }
            }
            Page::References => {
                let refs = &r.references;
                ui.label(&refs.note);
                ui.group(|ui| {
                    ui.strong("Hugging Face");
                    ui.label(format!(
                        "{} snapshot refs · {} blobs · {} unreferenced",
                        refs.hf_snapshot_ref_count,
                        refs.hf_blob_count,
                        refs.hf_unreferenced_blob_count
                    ));
                });
                ui.group(|ui| {
                    ui.strong("Ollama");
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
        }
    }
}

fn metric(ui: &mut Ui, name: &str, value: &str) {
    ui.group(|ui| {
        ui.set_min_width(145.0);
        ui.small(name);
        ui.label(RichText::new(value).size(22.0).strong());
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
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("ModelCache Lens")
                        .size(30.0)
                        .strong()
                        .color(ACCENT),
                );
                ui.label("DESKTOP · READ-ONLY");
                if ui.button("Toggle theme").clicked() {
                    let visuals = if ui.visuals().dark_mode {
                        egui::Visuals::light()
                    } else {
                        egui::Visuals::dark()
                    };
                    ui.ctx().set_visuals(visuals);
                }
            });
            ui.label("Local model cache inventory • No telemetry • No deletion");
            ui.separator();
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.setup(ui);
                    if self.job.is_some() {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Working in the background…");
                        });
                    }
                    if let Some(error) = &self.error {
                        ui.colored_label(Color32::LIGHT_RED, sanitize_for_terminal(error));
                    }
                    if let Some(notice) = &self.notice {
                        ui.label(notice);
                    }
                    ui.add_space(12.0);
                    self.results(ui);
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
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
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
}
