#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
use clap::Parser;
use gpui_kit::assets::{AllAssets, IconName};
use gpui_kit::base::{Disableable, Selectable};
use gpui_kit::component::{
    button::{Button, ButtonVariants},
    dialog::DialogId,
    input::{Input, InputState},
    progress::Progress,
    sidebar::{Sidebar, SidebarGroup, SidebarMenu, SidebarMenuItem},
    spinner::Spinner,
    tag::Tag,
    ActiveTheme, StyledExt, Theme, ThemeMode, WindowExt,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use modelcache_lens::cleanup::{CleanupPlan, Quarantined};
use modelcache_lens::{
    compare_reports, create_demo_fixture, format_bytes, load_scan_report, render_json_report,
    render_text_comparison, sanitize_for_terminal, scan_roots_with_duplicates, RootKind, RootSpec,
    ScanReport,
};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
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
    Cleanup,
}
impl Page {
    const ALL: [Page; 8] = [
        Self::Overview,
        Self::Files,
        Self::Duplicates,
        Self::References,
        Self::Issues,
        Self::Sources,
        Self::Compare,
        Self::Cleanup,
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
            Self::Cleanup => "Cleanup",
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
            Self::Cleanup => IconName::HardDrive,
        }
    }
}
#[derive(Clone, Copy)]
enum Pick {
    Root(usize),
    Before,
    After,
    CleanupFile,
    CleanupDestination,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CleanupAction {
    Quarantine,
    Purge,
}
#[derive(Clone, Debug)]
enum ConfirmationPhase {
    Verifying,
    Verified { not_before: Instant },
    Working,
    Failed(String),
}
struct CleanupConfirmation {
    serial: u64,
    action: CleanupAction,
    phase: ConfirmationPhase,
    dialog: Option<DialogId>,
    cancel: Arc<AtomicBool>,
    name: String,
    path: String,
    size: String,
    destination: Option<String>,
    target_plan: Option<CleanupPlan>,
    target_receipt: Option<Quarantined>,
}
impl Drop for CleanupConfirmation {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}
impl CleanupConfirmation {
    fn ready(&self, now: Instant) -> bool {
        matches!(self.phase, ConfirmationPhase::Verified { not_before } if now >= not_before)
    }
    fn remaining(&self, now: Instant) -> u64 {
        if let ConfirmationPhase::Verified { not_before } = self.phase {
            let remaining = not_before.saturating_duration_since(now);
            remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0)
        } else {
            0
        }
    }
    fn working(&self) -> bool {
        matches!(self.phase, ConfirmationPhase::Working)
    }
}
fn deliberate_confirmation(event: &ClickEvent) -> bool {
    // Enter is never a confirmation shortcut; keyboard users can explicitly
    // focus the ready action and activate it with Space.
    !matches!(event, ClickEvent::Keyboard(event) if event.button == KeyboardButton::Enter)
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
    cleanup_root: Option<usize>,
    cleanup_file: Option<PathBuf>,
    cleanup_destination: Option<PathBuf>,
    cleanup_plan: Option<CleanupPlan>,
    quarantined: Option<Quarantined>,
    confirmation: Option<CleanupConfirmation>,
    confirmation_serial: u64,
    cleanup_details: bool,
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
        let owner = cx.weak_entity();
        window.on_window_should_close(cx, move |_, app| {
            owner
                .update(app, |this, cx| this.allow_window_close(cx))
                .unwrap_or(true)
        });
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
            cleanup_root: None,
            cleanup_file: None,
            cleanup_destination: None,
            cleanup_plan: None,
            quarantined: None,
            confirmation: None,
            confirmation_serial: 0,
            cleanup_details: false,
            demo_capture: false,
            ui_smoke: None,
        }
    }
    fn start(&mut self, work: Work, cx: &mut Context<Self>) {
        if self.pending || self.confirmation.is_some() {
            return;
        }
        self.invalidate_cleanup();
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
        if self.pending || self.confirmation.is_some() {
            return;
        }
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: !matches!(target, Pick::Root(_) | Pick::CleanupDestination),
            directories: matches!(target, Pick::Root(_) | Pick::CleanupDestination),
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
                                    this.invalidate_cleanup();
                                }
                                Pick::Before => this.compare_before = Some(path),
                                Pick::After => this.compare_after = Some(path),
                                Pick::CleanupFile => {
                                    this.cleanup_file = Some(path);
                                    this.cleanup_plan = None;
                                }
                                Pick::CleanupDestination => {
                                    this.cleanup_destination = Some(path);
                                    this.cleanup_plan = None;
                                }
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
        if self.confirmation.is_some() {
            return;
        }
        if self.page != page {
            self.page = page;
            self.offset = 0;
            self.cleanup_details = false;
        }
    }

    fn invalidate_cleanup(&mut self) {
        self.cleanup_root = None;
        self.cleanup_file = None;
        self.cleanup_destination = None;
        self.cleanup_plan = None;
        self.confirmation = None;
        self.cleanup_details = false;
    }

    fn prepare_cleanup(&mut self, cx: &mut Context<Self>) {
        if self.pending || self.quarantined.is_some() || self.confirmation.is_some() {
            return;
        }
        let (Some(root), Some(file), Some(destination)) = (
            self.cleanup_root.and_then(|i| self.inputs.get(i)),
            self.cleanup_file.clone(),
            self.cleanup_destination.clone(),
        ) else {
            return;
        };
        let root = RootSpec::new(root.kind, root.path.clone());
        let roots = root_specs(&self.inputs);
        self.cleanup_plan = None;
        self.error = None;
        self.notice = None;
        self.pending = true;
        let task = cx
            .background_executor()
            .spawn(async move { CleanupPlan::prepare(&root, &file, &destination, &roots) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                match result {
                    Ok(plan) => this.cleanup_plan = Some(plan),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn allow_window_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self
            .confirmation
            .as_ref()
            .is_some_and(CleanupConfirmation::working)
        {
            return false; // The explicit commit must finish safely.
        }
        self.confirmation = None; // Cancels verification and clears the deadline.
        cx.notify();
        true
    }
    fn cancel_confirmation(&mut self, serial: u64, cx: &mut Context<Self>) -> bool {
        if self
            .confirmation
            .as_ref()
            .is_some_and(|state| state.serial == serial && state.working())
        {
            return false;
        }
        if self
            .confirmation
            .as_ref()
            .is_some_and(|state| state.serial == serial)
        {
            self.confirmation = None; // Drop cancels a read-only worker and invalidates countdown.
            cx.notify();
        }
        true
    }

    fn open_cleanup_confirmation(
        &mut self,
        action: CleanupAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending || self.confirmation.is_some() {
            return;
        }
        let (path, original, size, destination, plan, receipt) = match action {
            CleanupAction::Quarantine => {
                let Some(plan) = self.cleanup_plan.clone() else {
                    return;
                };
                (
                    display_path(plan.source()),
                    plan.source().to_path_buf(),
                    format_bytes(plan.bytes()),
                    Some(display_path(plan.destination())),
                    Some(plan),
                    None,
                )
            }
            CleanupAction::Purge => {
                let Some(receipt) = self.quarantined.clone() else {
                    return;
                };
                (
                    display_path(receipt.path()),
                    receipt.original().to_path_buf(),
                    format_bytes(receipt.bytes()),
                    None,
                    None,
                    Some(receipt),
                )
            }
        };
        self.confirmation_serial = self.confirmation_serial.wrapping_add(1);
        let serial = self.confirmation_serial;
        let cancel = Arc::new(AtomicBool::new(false));
        self.confirmation = Some(CleanupConfirmation {
            serial,
            action,
            phase: ConfirmationPhase::Verifying,
            dialog: None,
            cancel: cancel.clone(),
            name: sanitize_for_terminal(
                &original.file_name().unwrap_or_default().to_string_lossy(),
            ),
            path,
            size,
            destination,
            target_plan: plan.clone(),
            target_receipt: receipt.clone(),
        });
        let owner = cx.weak_entity();
        let cancel_focus = cx.focus_handle();
        let first_focus = std::cell::Cell::new(true);
        let dialog_id = window.open_dialog(cx, move |dialog, window, app| {
            if first_focus.replace(false) {
                cancel_focus.focus(window, app);
            }
            let Some(entity) = owner.upgrade() else {
                return dialog;
            };
            let Some(state) = entity
                .read(app)
                .confirmation
                .as_ref()
                .filter(|s| s.serial == serial)
            else {
                return dialog;
            };
            let action = state.action;
            let phase = state.phase.clone();
            let now = app.background_executor().now();
            let ready = state.ready(now);
            let remaining = state.remaining(now);
            let working = state.working();
            let mut body = div()
                .flex()
                .flex_col()
                .gap_3()
                .child(div().font_semibold().child(state.name.clone()))
                .child(
                    div()
                        .text_sm()
                        .text_color(app.theme().muted_foreground)
                        .child(state.path.clone()),
                )
                .child(
                    div()
                        .font_semibold()
                        .child(format!("{} · logical size", state.size)),
                );
            if let Some(destination) = &state.destination {
                body = body.child(div().text_sm().child(format!("To: {destination}")));
            }
            body = body.child(
                div()
                    .text_sm()
                    .text_color(if action == CleanupAction::Purge {
                        app.theme().danger
                    } else {
                        app.theme().muted_foreground
                    })
                    .child(if action == CleanupAction::Purge {
                        "Permanent deletion cannot be undone."
                    } else {
                        "Move to quarantine. You can restore it; no disk space is freed."
                    }),
            );
            let status = match phase {
                ConfirmationPhase::Verifying => div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Spinner::new())
                    .child("Checking file and verifying content…"),
                ConfirmationPhase::Verified { .. } if remaining > 0 => div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_2xl()
                            .font_semibold()
                            .child(remaining.to_string()),
                    )
                    .child("Review this file before deleting."),
                ConfirmationPhase::Verified { .. } => div()
                    .text_color(app.theme().muted_foreground)
                    .child("File verified. Choose an action."),
                ConfirmationPhase::Working => div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Spinner::new())
                    .child(if action == CleanupAction::Purge {
                        "Revalidating and removing selected file…"
                    } else {
                        "Revalidating and moving to quarantine…"
                    }),
                ConfirmationPhase::Failed(error) => div()
                    .text_color(app.theme().danger)
                    .child(sanitize_for_terminal(&error)),
            };
            body = body.child(div().min_h(px(40.)).child(status));
            let cancel_owner = owner.clone();
            let action_owner = owner.clone();
            let close_owner = owner.clone();
            let dismiss_owner = owner.clone();
            let mut footer = div().flex().items_center().justify_end().gap_2().child(
                Button::new("cleanup-modal-cancel")
                    .outline()
                    .track_focus(&cancel_focus)
                    .disabled(working)
                    .label("Cancel")
                    .on_click(move |_, window, app| {
                        let _ = cancel_owner.update(app, |this, cx| {
                            let id = this
                                .confirmation
                                .as_ref()
                                .filter(|state| state.serial == serial)
                                .and_then(|state| state.dialog);
                            if this.cancel_confirmation(serial, cx) {
                                if let Some(id) = id {
                                    window.close_dialog_by_id(id, cx);
                                }
                            }
                        });
                    }),
            );
            // Keep the same action-slot dimensions while verifying/counting down;
            // no Delete hitbox or focus handle exists until verified AND elapsed.
            let action_slot = if ready {
                let button = Button::new(if action == CleanupAction::Purge {
                    "cleanup-purge-confirm"
                } else {
                    "cleanup-quarantine-confirm"
                })
                .w(px(190.))
                .label(if action == CleanupAction::Purge {
                    "Delete permanently"
                } else {
                    "Move to quarantine"
                })
                .on_click(move |event, window, app| {
                    if deliberate_confirmation(event) {
                        let _ = action_owner
                            .update(app, |this, cx| this.commit_confirmation(serial, window, cx));
                    }
                });
                div().child(if action == CleanupAction::Purge {
                    button.danger()
                } else {
                    button.primary()
                })
            } else {
                div().child(
                    Button::new("cleanup-confirm-wait")
                        .w(px(190.))
                        .outline()
                        .disabled(true)
                        .label(if working {
                            "Working…"
                        } else if remaining > 0 {
                            "Please wait…"
                        } else {
                            "Not ready"
                        }),
                )
            };
            footer = footer.child(action_slot);
            dialog
                .title(if action == CleanupAction::Purge {
                    "Delete selected model?"
                } else {
                    "Move selected model?"
                })
                .w(px(610.))
                .centered()
                .close_button(!working)
                .overlay_closable(!working)
                .keyboard(!working)
                .on_ok(|_, _, _| false) // Enter cannot submit a destructive dialog.
                .on_cancel(move |_, _, app| {
                    dismiss_owner
                        .update(app, |this, cx| this.cancel_confirmation(serial, cx))
                        .unwrap_or(true)
                })
                .on_close(move |_, _, app| {
                    let _ = close_owner.update(app, |this, cx| {
                        this.cancel_confirmation(serial, cx);
                    });
                })
                .child(body)
                .footer(footer)
        });
        if let Some(state) = &mut self.confirmation {
            state.dialog = Some(dialog_id);
        }
        let executor = cx.background_executor().clone();
        let task_cancel = cancel.clone();
        let task = executor.spawn(async move {
            if let Some(plan) = plan {
                plan.verify(&task_cancel)
            } else if let Some(receipt) = receipt {
                receipt.verify(&task_cancel)
            } else {
                Err("No selected file.".into())
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let active = this
                .update(cx, |this, cx| {
                    let Some(state) = this.confirmation.as_mut().filter(|state| {
                        state.serial == serial
                            && matches!(state.phase, ConfirmationPhase::Verifying)
                    }) else {
                        return false;
                    };
                    state.phase = match result {
                        Ok(()) => ConfirmationPhase::Verified {
                            not_before: executor.now()
                                + if action == CleanupAction::Purge {
                                    Duration::from_secs(5)
                                } else {
                                    Duration::ZERO
                                },
                        },
                        Err(error) => ConfirmationPhase::Failed(error),
                    };
                    let active = matches!(state.phase, ConfirmationPhase::Verified { .. });
                    cx.notify();
                    active
                })
                .unwrap_or(false);
            let _ = cx.update(|window, _| window.refresh());
            if active && action == CleanupAction::Purge {
                for _ in 0..5 {
                    executor.timer(Duration::from_secs(1)).await;
                    let alive = this
                        .update(cx, |this, cx| {
                            let active = this.confirmation.as_ref().is_some_and(|state| {
                                state.serial == serial
                                    && matches!(state.phase, ConfirmationPhase::Verified { .. })
                            });
                            if active {
                                cx.notify();
                            }
                            active
                        })
                        .unwrap_or(false);
                    if !alive {
                        return;
                    }
                    let _ = cx.update(|window, _| window.refresh());
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn commit_confirmation(&mut self, serial: u64, window: &mut Window, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        if self.pending
            || !self
                .confirmation
                .as_ref()
                .is_some_and(|state| state.serial == serial && state.ready(now))
        {
            return;
        }
        let state = self.confirmation.as_ref().unwrap();
        let action = state.action;
        // Bind the deliberate action to the exact preview/receipt verified by
        // this opening, not to whatever a later UI event might have selected.
        let plan = state.target_plan.clone().filter(|expected| {
            self.cleanup_plan.as_ref().is_some_and(|current| {
                current.source() == expected.source()
                    && current.destination() == expected.destination()
                    && current.sha256() == expected.sha256()
            })
        });
        let receipt = state.target_receipt.clone().filter(|expected| {
            self.quarantined.as_ref().is_some_and(|current| {
                current.path() == expected.path()
                    && current.original() == expected.original()
                    && current.sha256() == expected.sha256()
            })
        });
        if (action == CleanupAction::Quarantine && plan.is_none())
            || (action == CleanupAction::Purge && receipt.is_none())
        {
            self.confirmation.as_mut().unwrap().phase =
                ConfirmationPhase::Failed("Selection changed. Cancel and prepare again.".into());
            cx.notify();
            return;
        }
        if action == CleanupAction::Quarantine {
            self.cleanup_plan = None;
        }
        self.confirmation.as_mut().unwrap().phase = ConfirmationPhase::Working;
        self.error = None;
        self.notice = None;
        self.pending = true;
        let task = cx.background_executor().spawn(async move {
            if let Some(plan) = plan {
                plan.quarantine().map(Some)
            } else if let Some(receipt) = receipt {
                receipt.purge().map(|()| None)
            } else {
                Err("No selected file.".into())
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let id = this.update(cx, |this, cx| {
                this.pending = false;
                this.result = None;
                let id = this.confirmation.as_ref().filter(|state| state.serial == serial).and_then(|state| state.dialog);
                this.confirmation = None;
                match result {
                    Ok(Some(receipt)) => {
                        this.quarantined = Some(receipt);
                        this.notice = Some("Moved to quarantine.".into());
                    }
                    Ok(None) => {
                        this.quarantined = None;
                        this.notice = Some("Selected quarantined file permanently removed. Rescan to inspect disk usage.".into());
                        this.invalidate_cleanup();
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
                id
            }).ok().flatten();
            if let Some(id) = id { let _ = cx.update(|window, app| window.close_dialog_by_id(id, app)); }
        }).detach();
        window.refresh();
        cx.notify();
    }

    fn restore_cleanup(&mut self, cx: &mut Context<Self>) {
        if self.pending || self.confirmation.is_some() {
            return;
        }
        let Some(receipt) = self.quarantined.clone() else {
            return;
        };
        self.error = None;
        self.notice = None;
        self.pending = true;
        let task = cx
            .background_executor()
            .spawn(async move { receipt.restore() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                this.result = None;
                match result {
                    Ok(()) => {
                        this.quarantined = None;
                        this.notice = Some(
                            "Model restored to its original path. Rescan to refresh inventory."
                                .into(),
                        );
                        this.invalidate_cleanup();
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn cleanup(&self, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let mut panel = div().flex().flex_col().gap_3();
        let details = Button::new("cleanup-details")
            .outline()
            .label(if self.cleanup_details {
                "Hide details"
            } else {
                "Details"
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.cleanup_details = !this.cleanup_details;
                cx.notify();
            }));
        let busy = self.pending || self.confirmation.is_some();
        if let Some(receipt) = &self.quarantined {
            panel = panel.child(div().p_4().border_1().border_color(cx.theme().border).rounded_lg().flex().flex_col().gap_3()
                .child(div().flex().items_center().justify_between().child(div().font_semibold().child(sanitize_for_terminal(&receipt.original().file_name().unwrap_or_default().to_string_lossy()))).child(Tag::info().outline().child("In quarantine")))
                .child(div().text_sm().text_color(muted).child(display_path(receipt.path())))
                .child(div().font_semibold().child(format!("{} · logical size", format_bytes(receipt.bytes()))))
                .child(div().text_sm().text_color(muted).child("No disk space freed. Restore or review permanent deletion."))
                .child(div().flex().gap_2()
                    .child(Button::new("cleanup-restore").outline().label("Restore").disabled(busy).on_click(cx.listener(|this, _, _, cx| this.restore_cleanup(cx))))
                    .child(Button::new("cleanup-purge-review").danger().label("Delete…").disabled(busy).on_click(cx.listener(|this, _, window, cx| this.open_cleanup_confirmation(CleanupAction::Purge, window, cx))))
                    .child(details))
                .when(self.cleanup_details, |card| card.child(div().text_sm().text_color(muted)
                    .child(format!("Original: {}. SHA-256: {}. Recovery receipt is beside the quarantined file. After closing the app, restore manually without overwriting an existing file.", display_path(receipt.original()), receipt.sha256())))));
            return panel;
        }
        if let Some(plan) = &self.cleanup_plan {
            panel = panel.child(
                div()
                    .p_4()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_lg()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div().font_semibold().child(sanitize_for_terminal(
                                    &plan
                                        .source()
                                        .file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy(),
                                )),
                            )
                            .child(Tag::success().outline().child("Preview verified")),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(display_path(plan.source())),
                    )
                    .child(
                        div()
                            .font_semibold()
                            .child(format!("{} · logical size", format_bytes(plan.bytes()))),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("cleanup-quarantine")
                                    .primary()
                                    .label("Move to quarantine…")
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_cleanup_confirmation(
                                            CleanupAction::Quarantine,
                                            window,
                                            cx,
                                        )
                                    })),
                            )
                            .child(
                                Button::new("cleanup-preview-cancel")
                                    .outline()
                                    .label("Cancel preview")
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cleanup_plan = None;
                                        cx.notify();
                                    })),
                            )
                            .child(details),
                    )
                    .when(self.cleanup_details, |card| {
                        card.child(div().text_sm().text_color(muted).child(format!(
                            "SHA-256: {}. Destination: {}",
                            plan.sha256(),
                            display_path(plan.destination())
                        )))
                    }),
            );
            return panel;
        }
        let mut roots = div().flex().flex_col().gap_2();
        let mut any = false;
        for (i, root) in self.inputs.iter().enumerate() {
            if root.kind != RootKind::LlamaCpp || root.path.as_os_str().is_empty() {
                continue;
            }
            any = true;
            roots = roots.child(
                Button::new(("cleanup-root", i))
                    .outline()
                    .label(display_path(&root.path))
                    .selected(self.cleanup_root == Some(i))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cleanup_root = Some(i);
                        this.cleanup_file = None;
                        this.cleanup_plan = None;
                        cx.notify();
                    })),
            );
        }
        if !any {
            roots = roots.child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child("Choose a standalone llama.cpp folder in Scan sources first."),
            );
        }
        panel = panel.child(
            div()
                .p_4()
                .border_1()
                .border_color(cx.theme().border)
                .rounded_lg()
                .flex()
                .flex_col()
                .gap_3()
                .child(div().font_semibold().child("Select model"))
                .child(div().text_sm().text_color(muted).child("llama.cpp folder"))
                .child(roots)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_sm().text_color(muted).child("GGUF file"))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    Button::new("cleanup-file")
                                        .outline()
                                        .label("Choose file")
                                        .disabled(busy || self.cleanup_root.is_none())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_path(Pick::CleanupFile, cx)
                                        })),
                                )
                                .child(
                                    div().flex_1().min_w_0().text_sm().child(
                                        self.cleanup_file
                                            .as_deref()
                                            .map(display_path)
                                            .unwrap_or_else(|| "No file selected".into()),
                                    ),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_sm().text_color(muted).child("Quarantine folder"))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    Button::new("cleanup-destination")
                                        .outline()
                                        .label("Choose folder")
                                        .disabled(busy || self.cleanup_root.is_none())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_path(Pick::CleanupDestination, cx)
                                        })),
                                )
                                .child(
                                    div().flex_1().min_w_0().text_sm().child(
                                        self.cleanup_destination
                                            .as_deref()
                                            .map(display_path)
                                            .unwrap_or_else(|| {
                                                "Outside selected caches, same drive".into()
                                            }),
                                    ),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("cleanup-preview")
                                .primary()
                                .label("Preview")
                                .disabled(
                                    busy || self.cleanup_root.is_none()
                                        || self.cleanup_file.is_none()
                                        || self.cleanup_destination.is_none(),
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.prepare_cleanup(cx))),
                        )
                        .child(details),
                ),
        );
        if self.cleanup_details {
            panel = panel.child(div().p_3().border_1().border_color(cx.theme().border).rounded_lg().text_sm().text_color(muted).child("Scans remain read-only. Cleanup supports explicitly selected standalone little-endian GGUF v2/v3; stop model activity first. Provider-owned caches are excluded: use Ollama's CLI, Hugging Face cache management, or LM Studio's model manager. See README for verification limits and provider commands."));
        }
        panel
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
                            this.invalidate_cleanup();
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
                                        this.invalidate_cleanup();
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
                    .child(Tag::success().outline().child("Read-only scans"))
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
            Page::Sources | Page::Compare | Page::Cleanup => div(),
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
                            .child(if self.page == Page::Cleanup {
                                "One standalone GGUF file at a time."
                            } else {
                                "Understand storage without modifying your models."
                            }),
                    ),
            )
            .when(self.page != Page::Cleanup, |header| {
                header.child(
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
                )
            });
        if matches!(self.result, Some(ResultView::Inventory(_)))
            && !matches!(self.page, Page::Sources | Page::Compare | Page::Cleanup)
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
        if self.pending && self.confirmation.is_none() {
            main = main.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Spinner::new())
                    .child(if self.page == Page::Cleanup {
                        if self.quarantined.is_some() {
                            "Restoring selected file…"
                        } else {
                            "Validating selected file…"
                        }
                    } else {
                        "Working…"
                    }),
            );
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
            Page::Cleanup => {
                main = main.child(self.cleanup(cx));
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
fn capture(out: &std::path::Path, motion: bool, cleanup_motion: bool) -> gpui_kit::Result<()> {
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
    if cleanup_motion {
        // Headless file dialogs are unavailable: seed only the synthetic path
        // choices, then drive every visible action through actual GPUI clicks.
        let fixture = tempfile::tempdir()?;
        let base = fixture.path().canonicalize()?;
        let models = base.join("standalone");
        let recovery = base.join("recovery");
        std::fs::create_dir(&models)?;
        std::fs::create_dir(&recovery)?;
        let selected = models.join("synthetic-model.gguf");
        let untouched = models.join("unselected-model.gguf");
        let payload = modelcache_lens::cleanup::SYNTHETIC_GGUF;
        std::fs::write(&selected, payload)?;
        std::fs::write(&untouched, payload)?;
        cx.update_window(handle, |_, window, cx| {
            window.click(
                ElementId::NamedChild(
                    std::sync::Arc::new(Page::Cleanup.name().into()),
                    "0-0".into(),
                ),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            entity.update(cx, |this, cx| {
                this.inputs = vec![RootInput {
                    kind: RootKind::LlamaCpp,
                    path: models,
                }];
                this.cleanup_root = Some(0);
                this.cleanup_file = Some(selected.clone());
                this.cleanup_destination = Some(recovery);
                cx.notify();
            });
        });
        let mut manifest = std::fs::File::create(out.join("motion.csv"))?;
        let mut frame = 0usize;
        let mut cursor = point(px(110.), px(400.));
        // Use the existing 288-frame / 24 fps encoder contract. Each pointer
        // location is dispatched to GPUI and every still is a native render.
        macro_rules! shot {
            ($hold:expr, $click:expr) => {{
                cx.update_window(handle, |_, window, cx| {
                    window.simulate_mouse_move(cursor, cx);
                    window.render_frame(cx);
                })
                .unwrap();
                let name = format!("frame-{frame:03}.png");
                cx.capture_screenshot(handle)?.save(out.join(&name))?;
                writeln!(
                    manifest,
                    "{name},{},{},{},{}",
                    cursor.x.as_f32(),
                    cursor.y.as_f32(),
                    $hold,
                    $click
                )?;
                frame += 1;
            }};
        }
        macro_rules! settle {
            () => {{
                cx.run_until_parked();
                cx.advance_clock(Duration::from_millis(300));
                cx.run_until_parked();
                cx.update_window(handle, |_, window, cx| window.render_frame(cx))
                    .unwrap();
            }};
        }
        macro_rules! motion_click {
            ($id:expr, $busy:expr, $hold:expr) => {{
                let target = cx
                    .update_window(handle, |_, window, _| window.find($id).bounds().center())
                    .unwrap();
                let start = cursor;
                for step in 1..=6 {
                    let t = step as f32 / 6.;
                    let ease = t * t * (3. - 2. * t);
                    cursor = point(
                        px(start.x.as_f32() + (target.x.as_f32() - start.x.as_f32()) * ease),
                        px(start.y.as_f32() + (target.y.as_f32() - start.y.as_f32()) * ease),
                    );
                    shot!(1, 0);
                }
                cx.update_window(handle, |_, window, cx| window.click($id, cx))
                    .unwrap();
                cursor = target;
                if $busy > 0 {
                    shot!($busy, 1);
                }
                settle!();
                shot!($hold, if $busy > 0 { 0 } else { 1 });
            }};
        }
        shot!(16, 0);
        motion_click!("cleanup-preview", 8, 12);
        assert!(cx.update(|cx| entity.read(cx).cleanup_plan.is_some()));
        assert_eq!(std::fs::read(&selected)?, payload);
        motion_click!("cleanup-quarantine", 8, 10);
        assert!(selected.exists(), "opening the popup must not move data");
        motion_click!("cleanup-quarantine-confirm", 8, 16);
        assert!(!selected.exists());
        let stored = cx.update(|cx| {
            entity
                .read(cx)
                .quarantined
                .as_ref()
                .expect("synthetic receipt")
                .path()
                .to_path_buf()
        });
        assert_eq!(std::fs::read(&stored)?, payload);
        motion_click!("cleanup-purge-review", 8, 24);
        assert_eq!(
            cx.update(|cx| entity
                .read(cx)
                .confirmation
                .as_ref()
                .unwrap()
                .remaining(cx.background_executor().now())),
            5
        );
        // Headless virtual monotonic time is the GPUI test clock, not a
        // production bypass. Render each actual countdown state, one second
        // apart; the delete control must be absent until the deadline.
        for remaining in (1..=4).rev() {
            cx.advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            assert_eq!(
                cx.update(|cx| entity
                    .read(cx)
                    .confirmation
                    .as_ref()
                    .unwrap()
                    .remaining(cx.background_executor().now())),
                remaining
            );
            shot!(24, 0);
        }
        cx.advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert!(cx.update(|cx| entity
            .read(cx)
            .confirmation
            .as_ref()
            .unwrap()
            .ready(cx.background_executor().now())));
        assert_eq!(
            std::fs::read(&stored)?,
            payload,
            "countdown expiry never deletes"
        );
        shot!(8, 0);
        motion_click!("cleanup-modal-cancel", 0, 18);
        assert!(cx.update(|cx| entity.read(cx).confirmation.is_none()));
        assert_eq!(std::fs::read(&stored)?, payload);
        motion_click!("cleanup-restore", 0, 20);
        assert!(cx.update(|cx| entity.read(cx).quarantined.is_none()));
        assert_eq!(std::fs::read(&selected)?, payload);
        assert_eq!(std::fs::read(&untouched)?, payload);
        assert!(!stored.exists());
        assert_eq!(frame, 52);
        println!("Verified native popup choices, five countdown states, cancelled deletion, restore, and untouched neighbor.");
        return Ok(());
    }
    for (page, file) in [
        (Page::Files, "files"),
        (Page::Duplicates, "duplicates"),
        (Page::References, "references"),
        (Page::Issues, "issues"),
        (Page::Sources, "sources"),
        (Page::Compare, "compare"),
        (Page::Cleanup, "cleanup"),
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
    // The capture-only workflow uses exclusively synthetic files. Configure
    // paths directly because a headless UI has no native file-picker dialog,
    // then dispatch actual GPUI clicks through the cleanup controls.
    let fixture = tempfile::tempdir()?;
    let base = fixture.path().canonicalize()?;
    let models = base.join("standalone");
    let recovery = base.join("recovery");
    std::fs::create_dir(&models)?;
    std::fs::create_dir(&recovery)?;
    let selected = models.join("synthetic-model.gguf");
    let untouched = models.join("unselected-model.gguf");
    let wrong = models.join("not-a-model.txt");
    let payload = modelcache_lens::cleanup::SYNTHETIC_GGUF;
    std::fs::write(&selected, payload)?;
    std::fs::write(&untouched, payload)?;
    std::fs::write(&wrong, b"synthetic invalid selection")?;
    cx.update(|cx| {
        entity.update(cx, |this, cx| {
            this.inputs = vec![RootInput {
                kind: RootKind::LlamaCpp,
                path: models,
            }];
            this.cleanup_root = Some(0);
            this.cleanup_file = Some(wrong.clone());
            this.cleanup_destination = Some(recovery);
            cx.notify();
        });
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("cleanup-preview", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        cx.update(|cx| entity.read(cx).cleanup_plan.is_none() && entity.read(cx).error.is_some())
    );
    assert_eq!(std::fs::read(&wrong)?, b"synthetic invalid selection");
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.capture_screenshot(handle)?
        .save(out.join("gpui-cleanup-error.png"))?;
    cx.update(|cx| {
        entity.update(cx, |this, cx| {
            this.cleanup_file = Some(selected.clone());
            cx.notify();
        });
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("cleanup-preview", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        cx.update(|cx| entity.read(cx).cleanup_plan.is_some() && entity.read(cx).error.is_none())
    );
    assert_eq!(std::fs::read(&selected)?, payload);
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.capture_screenshot(handle)?
        .save(out.join("gpui-cleanup-preview.png"))?;
    macro_rules! settle {
        () => {{
            cx.run_until_parked();
            cx.advance_clock(Duration::from_millis(300));
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| window.render_frame(cx))
                .unwrap();
        }};
    }
    macro_rules! click {
        ($id:expr) => {{
            cx.update_window(handle, |_, window, cx| window.click($id, cx))
                .unwrap();
            settle!();
        }};
    }
    // A stale file between preview and popup verification fails closed.
    std::fs::write(&selected, b"changed synthetic selection")?;
    click!("cleanup-quarantine");
    assert!(cx.update(|cx| matches!(
        entity.read(cx).confirmation.as_ref().unwrap().phase,
        ConfirmationPhase::Failed(_)
    )));
    assert_eq!(std::fs::read(&selected)?, b"changed synthetic selection");
    click!("cleanup-modal-cancel");
    assert!(cx.update(|cx| entity.read(cx).confirmation.is_none()));
    std::fs::write(&selected, payload)?;
    click!("cleanup-preview-cancel");
    click!("cleanup-preview");
    click!("cleanup-quarantine");
    assert!(selected.exists());
    cx.capture_screenshot(handle)?
        .save(out.join("gpui-cleanup-quarantine-popup.png"))?;
    // Deliberately cancel an otherwise ready quarantine, then reopen and confirm.
    click!("cleanup-modal-cancel");
    assert!(selected.exists() && cx.update(|cx| entity.read(cx).confirmation.is_none()));
    click!("cleanup-quarantine");
    click!("cleanup-quarantine-confirm");
    assert!(!selected.exists());
    let stored = cx.update(|cx| {
        entity
            .read(cx)
            .quarantined
            .as_ref()
            .expect("synthetic receipt")
            .path()
            .to_path_buf()
    });
    assert_eq!(std::fs::read(&stored)?, payload);
    // Cancel/dismiss during countdown, then reopen. Old timers must not arm the new dialog.
    click!("cleanup-purge-review");
    let first_serial = cx.update(|cx| entity.read(cx).confirmation.as_ref().unwrap().serial);
    assert_eq!(
        cx.update(|cx| entity
            .read(cx)
            .confirmation
            .as_ref()
            .unwrap()
            .remaining(cx.background_executor().now())),
        5
    );
    cx.update_window(handle, |_, window, cx| {
        assert!(window.try_find("cleanup-purge-confirm").is_none());
        window.press("escape", cx);
    })
    .unwrap();
    settle!();
    assert!(cx.update(|cx| entity.read(cx).confirmation.is_none()));
    assert_eq!(std::fs::read(&stored)?, payload);
    click!("cleanup-purge-review");
    // Exercise the same callback registered for the OS window-close request.
    // Keep this synthetic window alive to test subsequent openings.
    cx.update_window(handle, |_, window, app| {
        entity.update(app, |this, cx| {
            let id = this
                .confirmation
                .as_ref()
                .and_then(|state| state.dialog)
                .unwrap();
            assert!(this.allow_window_close(cx));
            window.close_dialog_by_id(id, cx);
        });
    })
    .unwrap();
    settle!();
    assert!(cx.update(|cx| entity.read(cx).confirmation.is_none()));
    assert_eq!(std::fs::read(&stored)?, payload);
    click!("cleanup-purge-review");
    assert!(cx.update(|cx| entity.read(cx).confirmation.as_ref().unwrap().serial != first_serial));
    assert_eq!(
        cx.update(|cx| entity
            .read(cx)
            .confirmation
            .as_ref()
            .unwrap()
            .remaining(cx.background_executor().now())),
        5
    );
    // A repeated open cannot replace the current serial or bypass the clock.
    cx.update_window(handle, |_, window, app| {
        entity.update(app, |this, cx| {
            this.open_cleanup_confirmation(CleanupAction::Purge, window, cx)
        });
    })
    .unwrap();
    let current_serial = cx.update(|cx| entity.read(cx).confirmation.as_ref().unwrap().serial);
    cx.update_window(handle, |_, window, cx| {
        assert!(window.try_find("cleanup-purge-confirm").is_none());
        window.click("cleanup-confirm-wait", cx);
        window.click("cleanup-confirm-wait", cx);
    })
    .unwrap();
    assert_eq!(
        cx.update(|cx| entity.read(cx).confirmation.as_ref().unwrap().serial),
        current_serial
    );
    cx.capture_screenshot(handle)?
        .save(out.join("gpui-cleanup-countdown.png"))?;
    for remaining in (0..=4).rev() {
        cx.advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.try_find("cleanup-purge-confirm").is_some(),
                remaining == 0
            );
        })
        .unwrap();
        assert_eq!(
            cx.update(|cx| entity
                .read(cx)
                .confirmation
                .as_ref()
                .unwrap()
                .remaining(cx.background_executor().now())),
            remaining
        );
        assert_eq!(std::fs::read(&stored)?, payload);
    }
    cx.capture_screenshot(handle)?
        .save(out.join("gpui-cleanup-confirmation.png"))?;
    // Enter cannot activate Delete, even after the deadline; it may safely cancel.
    cx.update_window(handle, |_, window, cx| {
        window.press("enter", cx);
        window.press("enter", cx);
        window.press("enter", cx);
    })
    .unwrap();
    settle!();
    assert_eq!(std::fs::read(&stored)?, payload);
    if cx.update(|cx| entity.read(cx).confirmation.is_some()) {
        click!("cleanup-modal-cancel");
    }
    assert!(cx.update(|cx| entity.read(cx).confirmation.is_none()));
    click!("cleanup-restore");
    assert!(cx.update(|cx| entity.read(cx).quarantined.is_none()));
    assert_eq!(std::fs::read(&selected)?, payload);
    assert_eq!(std::fs::read(&untouched)?, payload);
    assert!(!stored.exists());
    // Separate synthetic-only test (not in the motion demo): a deliberate
    // ready click really removes exactly the selected quarantined object.
    cx.update(|cx| {
        entity.update(cx, |this, cx| {
            this.cleanup_root = Some(0);
            this.cleanup_file = Some(selected.clone());
            this.cleanup_destination = Some(base.join("recovery"));
            cx.notify();
        });
    });
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
    click!("cleanup-preview");
    click!("cleanup-quarantine");
    click!("cleanup-quarantine-confirm");
    let last_stored = cx.update(|cx| {
        entity
            .read(cx)
            .quarantined
            .as_ref()
            .unwrap()
            .path()
            .to_path_buf()
    });
    click!("cleanup-purge-review");
    for _ in 0..5 {
        cx.advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    }
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
    assert!(last_stored.exists());
    click!("cleanup-purge-confirm");
    assert!(!last_stored.exists() && !selected.exists());
    assert_eq!(std::fs::read(&untouched)?, payload);
    assert!(cx.update(
        |cx| entity.read(cx).confirmation.is_none() && entity.read(cx).quarantined.is_none()
    ));
    println!("Verified stale modal, cancelled move, Escape, repeated clicks, reset countdown, held Enter, restore, and explicit synthetic purge.");
    Ok(())
}
#[derive(Parser)]
#[command(
    name = "modelcache-lens-gui",
    version,
    about = "Read-only cache inspector with opt-in standalone GGUF cleanup"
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
    #[cfg(all(
        feature = "desktop-capture",
        any(target_os = "linux", target_os = "macos")
    ))]
    #[arg(long, hide = true)]
    capture_cleanup_motion: Option<PathBuf>,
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
        return capture(&out, false, false);
    }
    #[cfg(all(
        feature = "desktop-capture",
        any(target_os = "linux", target_os = "macos")
    ))]
    if let Some(out) = args.capture_motion {
        return capture(&out, true, false);
    }
    #[cfg(all(
        feature = "desktop-capture",
        any(target_os = "linux", target_os = "macos")
    ))]
    if let Some(out) = args.capture_cleanup_motion {
        return capture(&out, false, true);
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
    fn confirmation_requires_verified_monotonic_deadline_and_deliberate_input() {
        let now = Instant::now();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut state = CleanupConfirmation {
            serial: 1,
            action: CleanupAction::Purge,
            phase: ConfirmationPhase::Verifying,
            dialog: None,
            cancel: cancel.clone(),
            name: "synthetic".into(),
            path: "synthetic.gguf".into(),
            size: "100 B".into(),
            destination: None,
            target_plan: None,
            target_receipt: None,
        };
        assert!(!state.ready(now + Duration::from_secs(99)));
        state.phase = ConfirmationPhase::Verified {
            not_before: now + Duration::from_secs(5),
        };
        assert_eq!(state.remaining(now), 5);
        assert!(!state.ready(now + Duration::from_millis(4999)));
        assert!(state.ready(now + Duration::from_secs(5)));
        assert!(!deliberate_confirmation(&ClickEvent::default()));
        state.phase = ConfirmationPhase::Working;
        assert!(!state.ready(now + Duration::from_secs(99)));
        drop(state);
        assert!(cancel.load(Ordering::Acquire));
    }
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
