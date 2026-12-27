#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
use clap::Parser;
use gpui_kit::assets::{AllAssets, IconName};
use gpui_kit::base::{Disableable, Selectable};
use gpui_kit::component::{
    button::{Button, ButtonVariants},
    input::{Input, InputState},
    progress::Progress,
    sidebar::{Sidebar, SidebarGroup, SidebarMenu, SidebarMenuItem},
    tag::Tag,
    ActiveTheme, StyledExt, Theme, ThemeMode,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use modelcache_lens::{
    compare_reports, create_demo_fixture, format_bytes, load_scan_report, render_json_report,
    render_text_comparison, sanitize_for_terminal, scan_roots_with_duplicates, RootKind, RootSpec,
    ScanReport,
};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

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
impl Page {
    const ALL: [Page; 7] = [
        Self::Overview,
        Self::Files,
        Self::Duplicates,
        Self::References,
        Self::Issues,
        Self::Sources,
        Self::Compare,
    ];
    fn name(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Files => "Largest files",
            Self::Duplicates => "Duplicates",
            Self::References => "References",
            Self::Issues => "Issues",
            Self::Sources => "Scan sources",
            Self::Compare => "Compare reports",
        }
    }
    fn icon(self) -> IconName {
        match self {
            Self::Overview => IconName::LayoutDashboard,
            Self::Files => IconName::Files,
            Self::Duplicates => IconName::Copy,
            Self::References => IconName::Link,
            Self::Issues => IconName::TriangleAlert,
            Self::Sources => IconName::Folder,
            Self::Compare => IconName::Files,
        }
    }
}
#[derive(Clone, Copy)]
enum Pick {
    Root(usize),
    Before,
    After,
}
struct Desktop {
    page: Page,
    result: Option<ResultView>,
    error: Option<String>,
    notice: Option<String>,
    inputs: Vec<RootInput>,
    quick: bool,
    pending: bool,
    compare_before: Option<PathBuf>,
    compare_after: Option<PathBuf>,
    query: Entity<InputState>,
    offset: usize,
    demo_capture: bool,
    ui_smoke: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}
impl Desktop {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search file or provider"));
        cx.observe(&query, |this, _, cx| {
            this.offset = 0;
            cx.notify();
        })
        .detach();
        Self {
            page: Page::Overview,
            result: None,
            error: None,
            notice: None,
            inputs: vec![RootInput {
                kind: RootKind::Ollama,
                path: PathBuf::new(),
            }],
            quick: true,
            pending: false,
            compare_before: None,
            compare_after: None,
            query,
            offset: 0,
            demo_capture: false,
            ui_smoke: None,
        }
    }
    fn start(&mut self, work: Work, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let comparison = matches!(work, Work::Compare { .. });
        self.pending = true;
        self.error = None;
        self.notice = None;
        self.result = None;
        self.page = if comparison {
            Page::Compare
        } else {
            Page::Overview
        };
        self.offset = 0;
        let task = cx.background_executor().spawn(async move { execute(work) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                match result {
                    Ok(result) => this.result = Some(result),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn pick_path(&mut self, target: Pick, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: !matches!(target, Pick::Root(_)),
            directories: matches!(target, Pick::Root(_)),
            multiple: false,
            prompt: Some("Select explicit local path".into()),
        });
        self.pending = true;
        cx.spawn(async move |this, cx| {
            let response = receiver.await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                match response {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            match target {
                                Pick::Root(i) => {
                                    if let Some(root) = this.inputs.get_mut(i) {
                                        root.path = path;
                                    }
                                }
                                Pick::Before => this.compare_before = Some(path),
                                Pick::After => this.compare_after = Some(path),
                            }
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => this.error = Some("Could not open file picker.".into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn copy_json(&mut self, cx: &mut Context<Self>) {
        if let Some(ResultView::Inventory(inv)) = &self.result {
            match render_json_report(&inv.report) {
                Ok(json) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(json));
                    self.notice =
                        Some("Copied JSON. Report may contain private local paths.".into());
                }
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        cx.notify();
    }
    fn save_json(&mut self, cx: &mut Context<Self>) {
        if self.pending || !matches!(self.result, Some(ResultView::Inventory(_))) {
            return;
        }
        // Use a neutral existing directory, never an automatically selected cache.
        let dir = std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir());
        let receiver = cx.prompt_for_new_path(&dir, Some("modelcache-report.json"));
        self.pending = true;
        cx.spawn(async move |this, cx| {
            let response = receiver.await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                match response {
                    Ok(Ok(Some(path))) => {
                        if let Some(ResultView::Inventory(inv)) = &this.result {
                            match export_json(&path, inv, &this.inputs) {
                                Ok(()) => {
                                    this.notice = Some(format!(
                                        "Saved {} (contains local paths).",
                                        display_path(&path)
                                    ))
                                }
                                Err(e) => this.error = Some(e),
                            }
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => this.error = Some("Could not open save dialog.".into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn navigate(&mut self, page: Page) {
        if self.page != page {
            self.page = page;
            self.offset = 0;
        }
    }
    fn pagination(&self, count: usize, cx: &mut Context<Self>) -> Div {
        let start = self.offset.min(count);
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                Button::new("previous")
                    .outline()
                    .label("Previous")
                    .disabled(start == 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.offset = this.offset.saturating_sub(PAGE_SIZE);
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "{}–{} of {}",
                        if count == 0 { 0 } else { start + 1 },
                        (start + PAGE_SIZE).min(count),
                        count
                    )),
            )
            .child(
                Button::new("next")
                    .outline()
                    .label("Next")
                    .disabled(start + PAGE_SIZE >= count)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.offset += PAGE_SIZE;
                        cx.notify();
                    })),
            )
    }
    fn sources(&self, cx: &mut Context<Self>) -> Div {
        let mut rows = div().flex().flex_col().gap_3().child(
            "Choose only the folders you want to inspect. Nothing is scanned automatically.",
        );
        for (index, input) in self.inputs.iter().enumerate() {
            let mut buttons = div().flex().flex_wrap().gap_2();
            for (k, kind) in KINDS.into_iter().enumerate() {
                buttons = buttons.child(
                    Button::new(("provider", index * 4 + k))
                        .outline()
                        .selected(input.kind == kind)
                        .label(kind_name(kind))
                        .disabled(self.pending)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.inputs[index].kind = kind;
                            cx.notify();
                        })),
                );
            }
            rows = rows.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_lg()
                    .child(buttons)
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(if input.path.as_os_str().is_empty() {
                                "No folder selected".into()
                            } else {
                                display_path(&input.path)
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new(("folder", index))
                                    .outline()
                                    .icon(IconName::Folder)
                                    .label("Choose folder")
                                    .disabled(self.pending)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.pick_path(Pick::Root(index), cx)
                                    })),
                            )
                            .child(
                                Button::new(("remove", index))
                                    .outline()
                                    .label("Remove")
                                    .disabled(self.pending)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.inputs.remove(index);
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }
        let ready =
            !self.inputs.is_empty() && self.inputs.iter().all(|r| !r.path.as_os_str().is_empty());
        rows.child(
            Button::new("add-root")
                .outline()
                .label("+ Add cache folder")
                .disabled(self.pending)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.inputs.push(RootInput {
                        kind: RootKind::Hf,
                        path: PathBuf::new(),
                    });
                    cx.notify();
                })),
        )
        .child(div().text_lg().font_semibold().child("Scan method"))
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    Button::new("quick")
                        .outline()
                        .selected(self.quick)
                        .label("Quick inventory")
                        .disabled(self.pending)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.quick = true;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("exact")
                        .outline()
                        .selected(!self.quick)
                        .label("Exact duplicates (SHA-256)")
                        .disabled(self.pending)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.quick = false;
                            cx.notify();
                        })),
                ),
        )
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(if self.quick {
                    "Fast metadata and references only; duplicates are not checked."
                } else {
                    "Hashes same-size files in the background. Large models may take time."
                }),
        )
        .child(
            Button::new("start-scan")
                .primary()
                .label("Start scan")
                .disabled(!ready || self.pending)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.start(
                        Work::Scan {
                            roots: root_specs(&this.inputs),
                            quick: this.quick,
                        },
                        cx,
                    )
                })),
        )
    }
    fn comparison(&self, cx: &mut Context<Self>) -> Div {
        let mut content=div().flex().flex_col().gap_3().child("Select two reports exported by ModelCache Lens. Only selected JSON files will be read.");
        for (label, target, path) in [
            ("Before", Pick::Before, &self.compare_before),
            ("After", Pick::After, &self.compare_after),
        ] {
            content = content.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_4()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_lg()
                    .child(
                        Button::new(label)
                            .outline()
                            .label(format!("Choose {label}"))
                            .disabled(self.pending)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.pick_path(target, cx)),
                            ),
                    )
                    .child(
                        path.as_deref()
                            .map(display_path)
                            .unwrap_or_else(|| "Not selected".into()),
                    ),
            );
        }
        content = content.child(
            Button::new("compare")
                .primary()
                .label("Compare recorded measurements")
                .disabled(
                    self.pending || self.compare_before.is_none() || self.compare_after.is_none(),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if let (Some(before), Some(after)) = (&this.compare_before, &this.compare_after)
                    {
                        this.start(
                            Work::Compare {
                                before: before.clone(),
                                after: after.clone(),
                            },
                            cx,
                        );
                    }
                })),
        );
        if let Some(ResultView::Comparison(text)) = &self.result {
            content = content
                .child(
                    Button::new("copy-comparison")
                        .outline()
                        .label("Copy comparison")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(ResultView::Comparison(t)) = &this.result {
                                cx.write_to_clipboard(ClipboardItem::new_string(t.clone()));
                            }
                        })),
                )
                .child(
                    div()
                        .font_family("monospace")
                        .text_sm()
                        .child(sanitize_for_terminal(text)),
                );
        }
        content
    }
    fn provider(kind: RootKind) -> &'static str {
        match kind {
            RootKind::Hf => "Hugging Face",
            RootKind::Ollama => "Ollama",
            RootKind::LmStudio => "LM Studio",
            RootKind::LlamaCpp => "llama.cpp",
        }
    }
    fn metric(name: &str, value: String, detail: &str, cx: &App) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .flex_1()
            .min_w(px(150.))
            .border_1()
            .border_color(cx.theme().border)
            .rounded_lg()
            .bg(cx.theme().sidebar)
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(name.to_owned()),
            )
            .child(div().text_2xl().font_semibold().child(value))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(detail.to_owned()),
            )
    }
    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut menu = SidebarMenu::new();
        for page in Page::ALL {
            menu = menu.child(
                SidebarMenuItem::new(page.name())
                    .id(page.name())
                    .icon(page.icon())
                    .active(self.page == page)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.navigate(page);
                        cx.notify();
                    })),
            );
        }
        Sidebar::new("modelcache-sidebar")
            .w(px(240.))
            .header(
                div()
                    .p_4()
                    .flex()
                    .gap_3()
                    .items_center()
                    .child(
                        div()
                            .size(px(36.))
                            .rounded_lg()
                            .bg(cx.theme().primary)
                            .text_color(cx.theme().primary_foreground)
                            .flex()
                            .justify_center()
                            .items_center()
                            .font_semibold()
                            .child("M"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().font_semibold().child("ModelCache Lens"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Desktop"),
                            ),
                    ),
            )
            .child(SidebarGroup::new("Workspace").child(menu))
            .footer(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_3()
                    .child(Tag::success().outline().child("Read-only"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("Local only · no telemetry"),
                    )
                    .child(
                        Button::new("theme")
                            .outline()
                            .icon(IconName::Sun)
                            .label("Change theme")
                            .on_click(cx.listener(|_, _, window, cx| {
                                let mode = if cx.theme().is_dark() {
                                    ThemeMode::Light
                                } else {
                                    ThemeMode::Dark
                                };
                                Theme::change(mode, Some(window), cx);
                                cx.notify();
                            })),
                    ),
            )
    }
    fn overview(&self, inv: &Inventory, cx: &App) -> Div {
        let r = &inv.report;
        let s = &r.summary;
        let mut rows = div().flex().flex_col().gap_3();
        let total = s.total_entry_logical_bytes.max(1) as f64;
        for root in &r.roots {
            rows = rows.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_md()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(IconName::HardDrive)
                                    .child(div().font_medium().child(Self::provider(root.kind))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(if root.status.as_str() == "ok" {
                                        Tag::success().outline().child("ok")
                                    } else {
                                        Tag::secondary().outline().child(root.status.as_str())
                                    })
                                    .child(
                                        div()
                                            .font_medium()
                                            .child(format_bytes(root.total_entry_logical_bytes)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(if inv.demo {
                                format!("Synthetic {} fixture", Self::provider(root.kind))
                            } else {
                                sanitize_for_terminal(
                                    root.canonical_path.as_deref().unwrap_or(&root.input_path),
                                )
                            })
                            .child(format!(
                                "{} {}",
                                root.regular_file_count,
                                if root.regular_file_count == 1 {
                                    "file"
                                } else {
                                    "files"
                                }
                            )),
                    )
                    .child(
                        Progress::new(("root", root.root_index))
                            .value((100.0 * root.total_entry_logical_bytes as f64 / total) as f32)
                            .color(cx.theme().primary)
                            .accessibility_label(Self::provider(root.kind)),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(Self::metric(
                        "Logical storage",
                        format_bytes(s.total_entry_logical_bytes),
                        "All file entries",
                        cx,
                    ))
                    .child(Self::metric(
                        "Allocated space",
                        s.measured_allocated_bytes
                            .map(format_bytes)
                            .unwrap_or("Unavailable".into()),
                        "Not an estimate of space you can free",
                        cx,
                    ))
                    .child(Self::metric(
                        "Files",
                        s.regular_file_count.to_string(),
                        "Regular file entries",
                        cx,
                    ))
                    .child(Self::metric(
                        "Duplicate groups",
                        if s.duplicate_detection_performed {
                            s.duplicate_group_count.to_string()
                        } else {
                            "Not checked".into()
                        },
                        "Exact SHA-256 matches",
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_lg().font_semibold().child("Storage by source"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                            "{} of {} sources readable · {} unknown file identities · {} issues",
                            s.ok_root_count,
                            s.root_count,
                            s.unknown_identity_file_count,
                            s.error_count
                        )),
                    ),
            )
            .child(rows)
    }
    fn content(&self, inv: &Inventory, cx: &mut Context<Self>) -> Div {
        let r = &inv.report;
        match self.page {
            Page::Overview => self.overview(inv, cx),
            Page::Files => {
                let query = self.query.read(cx).value().to_lowercase();
                let files = inv
                    .by_size
                    .iter()
                    .map(|&i| &r.files[i])
                    .filter(|f| {
                        f.rel_path.to_lowercase().contains(&query)
                            || kind_name(f.root_kind).to_lowercase().contains(&query)
                    })
                    .collect::<Vec<_>>();
                let mut rows = div()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_lg()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .px_4()
                            .py_3()
                            .bg(cx.theme().sidebar)
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("FILE / PROVIDER")
                            .child("LOGICAL SIZE"),
                    );
                for f in files.iter().skip(self.offset).take(PAGE_SIZE) {
                    rows = rows.child(
                        div()
                            .flex()
                            .justify_between()
                            .gap_3()
                            .p_3()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .font_medium()
                                            .child(sanitize_for_terminal(&f.rel_path)),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!(
                                                "[{}] {} · Allocation: {} · References: {}",
                                                f.root_index,
                                                Self::provider(f.root_kind),
                                                allocated(f.allocated_bytes),
                                                f.referenced_by_count
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_medium()
                                    .child(format_bytes(f.logical_bytes)),
                            ),
                    );
                }
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(Input::new(&self.query))
                    .child(self.pagination(files.len(), cx))
                    .child(rows)
            }
            Page::Duplicates => {
                let mut rows = div().flex().flex_col().gap_3().child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(sanitize_for_terminal(&r.summary.upper_bound_note)),
                );
                if !r.summary.duplicate_detection_performed {
                    return rows.child("Duplicates not checked. Run exact duplicate scan.");
                }
                rows = rows
                    .child(div().font_medium().child(format!(
                        "Known-object logical upper bound: {}",
                        format_bytes(r.summary.duplicated_known_logical_bytes_upper_bound)
                    )))
                    .child(self.pagination(r.duplicate_groups.len(), cx));
                for group in r.duplicate_groups.iter().skip(self.offset).take(PAGE_SIZE) {
                    rows = rows.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_4()
                            .border_1()
                            .border_color(cx.theme().border)
                            .rounded_lg()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Tag::secondary()
                                            .child(format!("{} entries", group.entry_count)),
                                    )
                                    .child(
                                        div()
                                            .font_medium()
                                            .child(format_bytes(group.logical_bytes)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "Known distinct objects: {} · Unknown identities: {} · SHA-256: {}",
                                        group.distinct_known_objects, group.unknown_identity_entries, sanitize_for_terminal(&group.sha256)
                                    )),
                            )
                            .children(group.entries.iter().map(|e| {
                                div().text_sm().font_family("monospace").child(format!(
                                    "[{}] {} / {}",
                                    e.root_index, Self::provider(e.root_kind),
                                    sanitize_for_terminal(&e.rel_path)
                                ))
                            })),
                    );
                }
                rows
            }
            Page::References => {
                let total = r.hf_snapshot_refs.len() + r.ollama_manifest_refs.len();
                let mut rows = div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(sanitize_for_terminal(&r.references.note))
                    .child(Self::metric(
                        "Hugging Face",
                        format!(
                            "{} snapshot refs · {} blobs · {} unreferenced",
                            r.references.hf_snapshot_ref_count,
                            r.references.hf_blob_count,
                            r.references.hf_unreferenced_blob_count
                        ),
                        "Recorded references",
                        cx,
                    ))
                    .child(Self::metric(
                        "Ollama",
                        format!(
                            "{} manifest refs · {} missing · {} unreferenced",
                            r.references.ollama_manifest_ref_count,
                            r.references.ollama_missing_blob_ref_count,
                            r.references.ollama_unreferenced_blob_count
                        ),
                        "Recorded references",
                        cx,
                    ))
                    .child(self.pagination(total, cx));
                for i in self.offset..(self.offset + PAGE_SIZE).min(total) {
                    let line = if let Some(x) = r.hf_snapshot_refs.get(i) {
                        format!(
                            "[{}] {} → {}",
                            x.root_index,
                            sanitize_for_terminal(&x.snapshot_rel_path),
                            sanitize_for_terminal(&x.target_rel_path)
                        )
                    } else {
                        let x = &r.ollama_manifest_refs[i - r.hf_snapshot_refs.len()];
                        format!(
                            "[{}] {} → {} ({})",
                            x.root_index,
                            sanitize_for_terminal(&x.manifest_rel_path),
                            sanitize_for_terminal(&x.expected_blob_rel_path),
                            if x.blob_present { "present" } else { "missing" }
                        )
                    };
                    rows = rows.child(div().text_sm().child(line));
                }
                rows
            }
            Page::Issues => {
                let mut rows = div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(format!("{} scan issues", r.errors.len()))
                    .child(self.pagination(r.errors.len(), cx));
                for e in r.errors.iter().skip(self.offset).take(PAGE_SIZE) {
                    rows = rows.child(
                        div()
                            .p_3()
                            .border_1()
                            .border_color(cx.theme().border)
                            .rounded_lg()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(format!("[{}] {}", e.root_index, e.kind.as_str()))
                            .child(sanitize_for_terminal(&e.path))
                            .child(sanitize_for_terminal(&e.message)),
                    );
                }
                rows
            }
            Page::Sources | Page::Compare => div(),
        }
    }
}
impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.demo_capture && matches!(&self.result,Some(ResultView::Inventory(inv)) if inv.demo)
        {
            println!("DEMO_ACTIVE {:?} {}", self.page, window.scale_factor());
        }
        if let Some(smoke) = &self.ui_smoke {
            if matches!(&self.result,Some(ResultView::Inventory(inv)) if inv.demo && inv.report.summary.root_count==4 && inv.report.summary.duplicate_group_count>0)
            {
                let smoke = smoke.clone();
                window.on_next_frame(move |_, cx| {
                    smoke.store(true, std::sync::atomic::Ordering::Release);
                    cx.quit();
                });
            }
        }
        let mut header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_2xl().font_semibold().child(self.page.name()))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("Understand storage without modifying your models."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("new-scan")
                            .primary()
                            .label("New scan")
                            .disabled(self.pending)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.navigate(Page::Sources);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("load-demo")
                            .outline()
                            .icon(IconName::Database)
                            .label("Try synthetic demo")
                            .disabled(self.pending)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start(Work::Demo { quick: false }, cx)
                            })),
                    ),
            );
        if matches!(self.result, Some(ResultView::Inventory(_)))
            && !matches!(self.page, Page::Sources | Page::Compare)
        {
            header = header.child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("save-json")
                            .outline()
                            .label("Save JSON")
                            .disabled(self.pending)
                            .on_click(cx.listener(|this, _, _, cx| this.save_json(cx))),
                    )
                    .child(
                        Button::new("copy-json")
                            .outline()
                            .label("Copy JSON")
                            .disabled(self.pending)
                            .on_click(cx.listener(|this, _, _, cx| this.copy_json(cx))),
                    ),
            );
        }
        let mut main = div()
            .id("main")
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_5()
            .p_6()
            .overflow_y_scroll()
            .child(header);
        if self.pending {
            main = main.child(Tag::info().outline().child("Working…"));
        }
        if let Some(e) = &self.error {
            main = main.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(sanitize_for_terminal(e)),
            );
        }
        if let Some(n) = &self.notice {
            main = main.child(div().text_sm().child(sanitize_for_terminal(n)));
        }
        match self.page {
            Page::Sources => {
                main = main.child(self.sources(cx));
            }
            Page::Compare => {
                main = main.child(self.comparison(cx));
            }
            _ => {
                if let Some(ResultView::Inventory(inv)) = &self.result {
                    main = main
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(Tag::info().outline().child(if inv.demo {
                                    "Synthetic demo"
                                } else {
                                    "Local scan"
                                }))
                                .child(Tag::secondary().child(
                                    if inv.report.summary.duplicate_detection_performed {
                                        "Exact duplicate scan"
                                    } else {
                                        "Quick inventory"
                                    },
                                )),
                        )
                        .child(self.content(inv, cx));
                } else if !self.pending {
                    main=main.child(div().p_8().border_1().border_color(cx.theme().border).rounded_lg().flex().flex_col().gap_3().child(IconName::HardDrive).child(div().text_xl().font_semibold().child("Explore your model storage")).child(div().text_sm().text_color(cx.theme().muted_foreground).child("Choose explicit local cache folders, or try a synthetic demo without touching your models.")));
                }
            }
        }
        div()
            .size_full()
            .flex()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.sidebar(cx))
            .child(main)
    }
}
#[cfg(all(
    feature = "desktop-capture",
    any(target_os = "linux", target_os = "macos")
))]
fn capture(out: &std::path::Path, motion: bool) -> gpui_kit::Result<()> {
    use gpui_kit::test::TestWindowExt;
    use std::future::Future as _;
    let mut cx = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        std::sync::Arc::new(AllAssets),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.update(|cx| {
        gpui_kit::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
    });
    let opening = cx.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    size: size(px(1200.), px(820.)),
                })),
                focus: false,
                show: false,
                ..Default::default()
            },
            cx,
            |window, cx| cx.new(|cx| Desktop::new(window, cx)),
        )
    });
    cx.run_until_parked();
    let mut opening = std::pin::pin!(opening);
    let (handle, entity) = match opening
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
    {
        std::task::Poll::Ready(r) => r?,
        _ => return Err(std::io::Error::other("window open pending").into()),
    };
    std::fs::create_dir_all(out)?;
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
    })
    .unwrap();
    cx.capture_screenshot(handle)?
        .save(out.join("gpui-first-launch.png"))?;
    cx.update_window(handle, |_, window, cx| {
        window.click("load-demo", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
    })
    .unwrap();
    assert!(cx.update(|cx| {
        matches!(&entity.read(cx).result, Some(ResultView::Inventory(inv)) if inv.report.summary.root_count==4)
    }));
    cx.capture_screenshot(handle)?
        .save(out.join("gpui-overview.png"))?;
    if motion {
        // Capture actual GPUI-rendered frames and the exact positions dispatched to the
        // window. A video encoder can annotate the offscreen pointer without faking UI.
        let mut manifest = std::fs::File::create(out.join("motion.csv"))?;
        let mut frame = 0usize;
        let mut cursor = point(px(110.), px(147.));
        cx.update_window(handle, |_, window, cx| {
            window.simulate_mouse_move(cursor, cx);
            window.render_frame(cx);
        })
        .unwrap();
        let name = format!("frame-{frame:03}.png");
        cx.capture_screenshot(handle)?.save(out.join(&name))?;
        writeln!(
            manifest,
            "{name},{},{},48,0",
            cursor.x.as_f32(),
            cursor.y.as_f32()
        )?;
        frame += 1;
        for page in [
            Page::Files,
            Page::Duplicates,
            Page::References,
            Page::Overview,
        ] {
            let id = ElementId::NamedChild(std::sync::Arc::new(page.name().into()), "0-0".into());
            let target = cx
                .update_window(handle, |_, window, _| {
                    window.find(id.clone()).bounds().center()
                })
                .unwrap();
            let start = cursor;
            for step in 1..=12 {
                let t = step as f32 / 12.;
                let ease = t * t * (3. - 2. * t);
                cursor = point(
                    px(start.x.as_f32() + (target.x.as_f32() - start.x.as_f32()) * ease),
                    px(start.y.as_f32() + (target.y.as_f32() - start.y.as_f32()) * ease),
                );
                cx.update_window(handle, |_, window, cx| {
                    window.simulate_mouse_move(cursor, cx);
                    window.render_frame(cx);
                })
                .unwrap();
                let name = format!("frame-{frame:03}.png");
                cx.capture_screenshot(handle)?.save(out.join(&name))?;
                writeln!(
                    manifest,
                    "{name},{},{},1,0",
                    cursor.x.as_f32(),
                    cursor.y.as_f32()
                )?;
                frame += 1;
            }
            cx.update_window(handle, |_, window, cx| window.click(id, cx))
                .unwrap();
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
            })
            .unwrap();
            assert_eq!(cx.update(|cx| entity.read(cx).page), page);
            let name = format!("frame-{frame:03}.png");
            cx.capture_screenshot(handle)?.save(out.join(&name))?;
            writeln!(
                manifest,
                "{name},{},{},48,1",
                target.x.as_f32(),
                target.y.as_f32()
            )?;
            frame += 1;
        }
        return Ok(());
    }
    for (page, file) in [
        (Page::Files, "files"),
        (Page::Duplicates, "duplicates"),
        (Page::References, "references"),
        (Page::Issues, "issues"),
        (Page::Sources, "sources"),
        (Page::Compare, "compare"),
    ] {
        cx.update_window(handle, |_, window, cx| {
            window.click(
                ElementId::NamedChild(std::sync::Arc::new(page.name().into()), "0-0".into()),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
        })
        .unwrap();
        assert_eq!(cx.update(|cx| entity.read(cx).page), page);
        cx.capture_screenshot(handle)?
            .save(out.join(format!("gpui-{file}.png")))?;
    }
    Ok(())
}
#[derive(Parser)]
#[command(
    name = "modelcache-lens-gui",
    version,
    about = "Read-only desktop cache inspector"
)]
struct Args {
    #[arg(long)]
    demo: bool,
    #[arg(long, hide = true)]
    smoke_test: bool,
    #[arg(long, hide = true)]
    ui_smoke_test: bool,
    #[arg(long,hide=true,conflicts_with_all=["smoke_test","ui_smoke_test"])]
    demo_capture: bool,
    #[cfg(all(
        feature = "desktop-capture",
        any(target_os = "linux", target_os = "macos")
    ))]
    #[arg(long, hide = true)]
    capture: Option<PathBuf>,
    #[cfg(all(
        feature = "desktop-capture",
        any(target_os = "linux", target_os = "macos")
    ))]
    #[arg(long, hide = true)]
    capture_motion: Option<PathBuf>,
}
fn main() -> gpui_kit::Result<()> {
    let args = Args::parse();
    if args.smoke_test {
        return match execute(Work::Demo { quick: false }) {
            Ok(ResultView::Inventory(inv))
                if inv.report.summary.root_count == 4
                    && inv.report.summary.duplicate_group_count > 0 =>
            {
                Ok(())
            }
            _ => Err(std::io::Error::other("Desktop synthetic smoke test failed").into()),
        };
    }
    #[cfg(all(
        feature = "desktop-capture",
        any(target_os = "linux", target_os = "macos")
    ))]
    if let Some(out) = args.capture {
        return capture(&out, false);
    }
    #[cfg(all(
        feature = "desktop-capture",
        any(target_os = "linux", target_os = "macos")
    ))]
    if let Some(out) = args.capture_motion {
        return capture(&out, true);
    }
    let completed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let result = completed.clone();
    let should_smoke = args.ui_smoke_test;
    gpui_kit::application()
        .with_assets(AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: Default::default(),
                        size: size(px(1200.), px(820.)),
                    })),
                    window_min_size: Some(size(px(960.), px(640.))),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    window.set_window_title("ModelCache Lens");
                    cx.new(|cx| {
                        let mut desktop = Desktop::new(window, cx);
                        desktop.demo_capture = args.demo_capture;
                        if args.demo || should_smoke || args.demo_capture {
                            desktop.start(Work::Demo { quick: false }, cx);
                        }
                        if should_smoke {
                            desktop.ui_smoke = Some(result);
                        }
                        desktop
                    })
                },
            )
            .detach_and_log_err(cx);
        });
    if should_smoke && !completed.load(std::sync::atomic::Ordering::Acquire) {
        return Err(std::io::Error::other("GUI smoke test did not load demo").into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn no_automatic_roots_or_scan() {
        assert!(root_specs(&[RootInput {
            kind: RootKind::Ollama,
            path: PathBuf::new()
        }])
        .is_empty());
        assert!(execute(Work::Scan {
            roots: vec![],
            quick: false
        })
        .is_err());
    }

    #[::core::prelude::v1::test]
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

    #[::core::prelude::v1::test]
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

    #[::core::prelude::v1::test]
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
