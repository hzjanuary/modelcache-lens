use std::io::{self, IsTerminal, Stdout};
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table, TableState, Tabs, Wrap};
use ratatui::{Frame, Terminal};

use crate::model::{FileIdentity, ScanReport, ScannedFile};
use crate::report::{largest_files, render_text_report};
use crate::sanitize::{format_bytes, sanitize_for_terminal};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Duplicates,
    Roots,
    References,
    Errors,
    Files,
}

impl ActiveTab {
    const ALL: [Self; 5] = [
        Self::Duplicates,
        Self::Roots,
        Self::References,
        Self::Errors,
        Self::Files,
    ];

    fn index(self) -> usize {
        match self {
            Self::Duplicates => 0,
            Self::Roots => 1,
            Self::References => 2,
            Self::Errors => 3,
            Self::Files => 4,
        }
    }

    fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    fn prev(self) -> Self {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

struct ReferenceRow {
    source: &'static str,
    root_index: usize,
    origin: String,
    target: String,
    detail: String,
}

pub struct DashboardApp<'a> {
    report: &'a ScanReport,
    tab: ActiveTab,
    table_state: TableState,
    ref_rows: Vec<ReferenceRow>,
    files_by_size: Vec<&'a ScannedFile>,
}

impl<'a> DashboardApp<'a> {
    pub fn new(report: &'a ScanReport) -> Self {
        let mut ref_rows = Vec::new();
        for r in &report.hf_snapshot_refs {
            let via = if r.via_symlink { "symlink" } else { "regular" };
            ref_rows.push(ReferenceRow {
                source: "hf",
                root_index: r.root_index,
                origin: r.snapshot_rel_path.clone(),
                target: r.target_rel_path.clone(),
                detail: format!("repo={} rev={} ({via})", r.repo_dir, r.revision),
            });
        }
        for r in &report.ollama_manifest_refs {
            let state = if r.blob_present { "present" } else { "missing" };
            ref_rows.push(ReferenceRow {
                source: "ollama",
                root_index: r.root_index,
                origin: r.manifest_rel_path.clone(),
                target: r.expected_blob_rel_path.clone(),
                detail: format!("digest={} ({state})", r.digest),
            });
        }

        let mut app = Self {
            report,
            tab: if report.summary.duplicate_detection_performed {
                ActiveTab::Duplicates
            } else {
                ActiveTab::Files
            },
            table_state: TableState::default(),
            ref_rows,
            files_by_size: largest_files(report),
        };
        app.reset_selection();
        app
    }

    pub fn active_tab(&self) -> ActiveTab {
        self.tab
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.table_state.selected()
    }

    pub fn current_len(&self) -> usize {
        match self.tab {
            ActiveTab::Duplicates => self.report.duplicate_groups.len(),
            ActiveTab::Roots => self.report.roots.len(),
            ActiveTab::References => self.ref_rows.len(),
            ActiveTab::Errors => self.report.errors.len(),
            ActiveTab::Files => self.files_by_size.len(),
        }
    }

    pub fn select_tab(&mut self, tab: ActiveTab) {
        self.tab = tab;
        self.reset_selection();
    }

    pub fn next_tab(&mut self) {
        self.tab = self.tab.next();
        self.reset_selection();
    }

    pub fn prev_tab(&mut self) {
        self.tab = self.tab.prev();
        self.reset_selection();
    }

    pub fn select_next(&mut self) {
        let len = self.current_len();
        if len == 0 {
            self.table_state.select(None);
            return;
        }
        let next = match self.table_state.selected() {
            Some(idx) => (idx + 1) % len,
            None => 0,
        };
        self.table_state.select(Some(next));
    }

    pub fn select_prev(&mut self) {
        let len = self.current_len();
        if len == 0 {
            self.table_state.select(None);
            return;
        }
        let prev = match self.table_state.selected() {
            Some(0) | None => len - 1,
            Some(idx) => idx - 1,
        };
        self.table_state.select(Some(prev));
    }

    pub fn select_first(&mut self) {
        if self.current_len() > 0 {
            self.table_state.select(Some(0));
        } else {
            self.table_state.select(None);
        }
    }

    pub fn select_last(&mut self) {
        let len = self.current_len();
        if len > 0 {
            self.table_state.select(Some(len - 1));
        } else {
            self.table_state.select(None);
        }
    }

    fn reset_selection(&mut self) {
        if self.current_len() > 0 {
            self.table_state.select(Some(0));
        } else {
            self.table_state.select(None);
        }
    }

    pub fn draw(&mut self, frame: &mut Frame<'_>) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(5),
                Constraint::Length(3),
                Constraint::Min(8),
                Constraint::Length(7),
                Constraint::Length(1),
            ])
            .split(frame.area());

        self.render_header(frame, chunks[0]);
        self.render_tabs(frame, chunks[1]);
        self.render_table(frame, chunks[2]);
        self.render_details(frame, chunks[3]);
        render_footer(frame, chunks[4]);
    }

    fn render_header(&self, frame: &mut Frame<'_>, area: Rect) {
        let s = &self.report.summary;
        let alloc = s
            .measured_allocated_bytes
            .map(format_bytes)
            .unwrap_or_else(|| "null (unavailable)".to_string());
        let lines = vec![
            Line::from(vec![
                Span::styled(
                    "ModelCache Lens ",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(format!(
                    "| Roots: {}/{} ok | Files: {} | Logical: {} | Alloc: {}",
                    s.ok_root_count,
                    s.root_count,
                    s.regular_file_count,
                    format_bytes(s.total_entry_logical_bytes),
                    alloc
                )),
            ]),
            Line::from(if s.duplicate_detection_performed {
                format!(
                    "Duplicate groups: {} | Known-object upper bound: {} (NOT reclaimable; unknown IDs excluded)",
                    s.duplicate_group_count,
                    format_bytes(s.duplicated_known_logical_bytes_upper_bound),
                )
            } else {
                "Quick mode: duplicate detection not performed".to_string()
            }),
            Line::from(format!(
                "HF refs: {} ({} unref blobs) | Ollama refs: {} ({} unref blobs) | Errors: {} (unref != safe to delete)",
                self.report.references.hf_snapshot_ref_count,
                self.report.references.hf_unreferenced_blob_count,
                self.report.references.ollama_manifest_ref_count,
                self.report.references.ollama_unreferenced_blob_count,
                s.error_count,
            )),
        ];
        let header = Paragraph::new(lines).block(
            Block::default()
                .borders(Borders::ALL)
                .title("Summary (Read-Only)"),
        );
        frame.render_widget(header, area);
    }

    fn render_tabs(&self, frame: &mut Frame<'_>, area: Rect) {
        let titles = [
            if self.report.summary.duplicate_detection_performed {
                format!("1:Duplicates ({})", self.report.duplicate_groups.len())
            } else {
                "1:Duplicates (not checked)".to_string()
            },
            format!("2:Roots ({})", self.report.roots.len()),
            format!("3:References ({})", self.ref_rows.len()),
            format!("4:Errors ({})", self.report.errors.len()),
            format!("5:Files ({})", self.files_by_size.len()),
        ];
        let tabs = Tabs::new(titles)
            .select(self.tab.index())
            .block(Block::default().borders(Borders::ALL).title("Views"))
            .highlight_style(
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            );
        frame.render_widget(tabs, area);
    }

    fn render_table(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let header_style = Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD);
        let highlight_style = Style::default()
            .bg(Color::DarkGray)
            .add_modifier(Modifier::BOLD);

        match self.tab {
            ActiveTab::Duplicates => {
                let header = Row::new([
                    "SHA-256 (prefix)",
                    "Size",
                    "Entries",
                    "Known Obj",
                    "Unknown IDs",
                    "Known Upper Bound",
                ])
                .style(header_style);
                let rows: Vec<Row<'_>> = self
                    .report
                    .duplicate_groups
                    .iter()
                    .map(|g| {
                        let short = &g.sha256[..g.sha256.len().min(16)];
                        Row::new([
                            Cell::from(short.to_string()),
                            Cell::from(format_bytes(g.logical_bytes)),
                            Cell::from(g.entry_count.to_string()),
                            Cell::from(g.distinct_known_objects.to_string()),
                            Cell::from(g.unknown_identity_entries.to_string()),
                            Cell::from(format_bytes(g.duplicated_known_logical_bytes_upper_bound)),
                        ])
                    })
                    .collect();
                let widths = [
                    Constraint::Length(18),
                    Constraint::Length(12),
                    Constraint::Length(9),
                    Constraint::Length(11),
                    Constraint::Length(13),
                    Constraint::Min(18),
                ];
                let table = Table::new(rows, widths)
                    .header(header)
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .title("Exact Duplicates"),
                    )
                    .row_highlight_style(highlight_style)
                    .highlight_symbol("> ");
                frame.render_stateful_widget(table, area, &mut self.table_state);
            }
            ActiveTab::Roots => {
                let header = Row::new(["#", "Kind", "Status", "Files", "Logical", "Alloc", "Path"])
                    .style(header_style);
                let rows: Vec<Row<'_>> = self
                    .report
                    .roots
                    .iter()
                    .map(|r| {
                        let path = sanitize_for_terminal(
                            r.canonical_path.as_deref().unwrap_or(&r.input_path),
                        );
                        let alloc = r
                            .measured_allocated_bytes
                            .map(format_bytes)
                            .unwrap_or_else(|| "null".to_string());
                        Row::new([
                            Cell::from(r.root_index.to_string()),
                            Cell::from(r.kind.as_str()),
                            Cell::from(r.status.as_str()),
                            Cell::from(r.regular_file_count.to_string()),
                            Cell::from(format_bytes(r.total_entry_logical_bytes)),
                            Cell::from(alloc),
                            Cell::from(path),
                        ])
                    })
                    .collect();
                let widths = [
                    Constraint::Length(4),
                    Constraint::Length(10),
                    Constraint::Length(15),
                    Constraint::Length(7),
                    Constraint::Length(12),
                    Constraint::Length(12),
                    Constraint::Min(20),
                ];
                let table = Table::new(rows, widths)
                    .header(header)
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .title("Scanned Roots"),
                    )
                    .row_highlight_style(highlight_style)
                    .highlight_symbol("> ");
                frame.render_stateful_widget(table, area, &mut self.table_state);
            }
            ActiveTab::References => {
                let header = Row::new(["Type", "Root", "Reference", "Target"]).style(header_style);
                let rows: Vec<Row<'_>> = self
                    .ref_rows
                    .iter()
                    .map(|r| {
                        Row::new([
                            Cell::from(r.source),
                            Cell::from(r.root_index.to_string()),
                            Cell::from(sanitize_for_terminal(&r.origin)),
                            Cell::from(sanitize_for_terminal(&r.target)),
                        ])
                    })
                    .collect();
                let widths = [
                    Constraint::Length(8),
                    Constraint::Length(6),
                    Constraint::Percentage(45),
                    Constraint::Percentage(45),
                ];
                let table = Table::new(rows, widths)
                    .header(header)
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .title("HF & Ollama References"),
                    )
                    .row_highlight_style(highlight_style)
                    .highlight_symbol("> ");
                frame.render_stateful_widget(table, area, &mut self.table_state);
            }
            ActiveTab::Files => {
                let header = Row::new(["Root", "Kind", "Logical", "Allocated", "Refs", "Path"])
                    .style(header_style);
                let rows = self.files_by_size.iter().map(|f| {
                    Row::new([
                        Cell::from(f.root_index.to_string()),
                        Cell::from(f.root_kind.as_str()),
                        Cell::from(format_bytes(f.logical_bytes)),
                        Cell::from(
                            f.allocated_bytes
                                .map(format_bytes)
                                .unwrap_or_else(|| "unknown".to_string()),
                        ),
                        Cell::from(f.referenced_by_count.to_string()),
                        Cell::from(sanitize_for_terminal(&f.rel_path)),
                    ])
                });
                let table = Table::new(
                    rows,
                    [
                        Constraint::Length(6),
                        Constraint::Length(10),
                        Constraint::Length(12),
                        Constraint::Length(12),
                        Constraint::Length(6),
                        Constraint::Min(20),
                    ],
                )
                .header(header)
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title("Largest File Entries (logical size)"),
                )
                .row_highlight_style(highlight_style)
                .highlight_symbol("> ");
                frame.render_stateful_widget(table, area, &mut self.table_state);
            }
            ActiveTab::Errors => {
                let header = Row::new(["Root", "Kind", "Path", "Message"]).style(header_style);
                let rows: Vec<Row<'_>> = self
                    .report
                    .errors
                    .iter()
                    .map(|e| {
                        Row::new([
                            Cell::from(e.root_index.to_string()),
                            Cell::from(e.kind.as_str()),
                            Cell::from(sanitize_for_terminal(&e.path)),
                            Cell::from(sanitize_for_terminal(&e.message)),
                        ])
                    })
                    .collect();
                let widths = [
                    Constraint::Length(6),
                    Constraint::Length(22),
                    Constraint::Percentage(35),
                    Constraint::Percentage(40),
                ];
                let table = Table::new(rows, widths)
                    .header(header)
                    .block(Block::default().borders(Borders::ALL).title("Errors"))
                    .row_highlight_style(highlight_style)
                    .highlight_symbol("> ");
                frame.render_stateful_widget(table, area, &mut self.table_state);
            }
        }
    }

    fn render_details(&self, frame: &mut Frame<'_>, area: Rect) {
        let text = match (self.tab, self.table_state.selected()) {
            (ActiveTab::Duplicates, Some(idx)) => match self.report.duplicate_groups.get(idx) {
                Some(group) => {
                    let mut lines = vec![
                        Line::from(format!("SHA-256: {}", group.sha256)),
                        Line::from(format!(
                            "Size: {} | Known objects: {} | Unknown IDs: {} | Known upper bound: {} (not reclaimable)",
                            format_bytes(group.logical_bytes),
                            group.distinct_known_objects,
                            group.unknown_identity_entries,
                            format_bytes(group.duplicated_known_logical_bytes_upper_bound),
                        )),
                    ];
                    for entry in &group.entries {
                        let id = match entry.identity {
                            FileIdentity::Known { dev, ino } => format!("dev={dev},ino={ino}"),
                            FileIdentity::Unknown => "unknown".to_string(),
                        };
                        lines.push(Line::from(format!(
                            "  [{}] {}:{} ({id})",
                            entry.root_index,
                            entry.root_kind,
                            sanitize_for_terminal(&entry.rel_path)
                        )));
                    }
                    lines
                }
                None => vec![Line::from("No duplicate group selected.")],
            },
            (ActiveTab::Roots, Some(idx)) => match self.report.roots.get(idx) {
                Some(r) => vec![
                    Line::from(format!(
                        "Root [{}] ({}) status={}",
                        r.root_index,
                        r.kind,
                        r.status.as_str()
                    )),
                    Line::from(format!("Input: {}", sanitize_for_terminal(&r.input_path))),
                    Line::from(format!(
                        "Canonical: {}",
                        r.canonical_path
                            .as_deref()
                            .map(sanitize_for_terminal)
                            .unwrap_or_else(|| "none".to_string())
                    )),
                    Line::from(format!(
                        "Known objects: {} | Unknown IDs: {} | Skipped symlinks: {} | Skipped special: {}",
                        r.distinct_known_object_count,
                        r.unknown_identity_file_count,
                        r.skipped_symlinks,
                        r.skipped_special_files
                    )),
                ],
                None => vec![Line::from("No root selected.")],
            },
            (ActiveTab::References, Some(idx)) => match self.ref_rows.get(idx) {
                Some(r) => vec![
                    Line::from(format!("Source: {} (root {})", r.source, r.root_index)),
                    Line::from(format!("Origin: {}", sanitize_for_terminal(&r.origin))),
                    Line::from(format!("Target: {}", sanitize_for_terminal(&r.target))),
                    Line::from(format!("Detail: {}", sanitize_for_terminal(&r.detail))),
                ],
                None => vec![Line::from("No reference selected.")],
            },
            (ActiveTab::Files, Some(idx)) => match self.files_by_size.get(idx) {
                Some(f) => vec![
                    Line::from(format!("[{}] {}:{}", f.root_index, f.root_kind, sanitize_for_terminal(&f.rel_path))),
                    Line::from(format!("Logical: {} | Allocated: {}", format_bytes(f.logical_bytes),
                        f.allocated_bytes.map(format_bytes).unwrap_or_else(|| "unknown".to_string()))),
                    Line::from(format!("References: {} | HF blob: {} | Ollama blob: {}", f.referenced_by_count, f.is_hf_blob, f.is_ollama_blob)),
                    Line::from(format!("SHA-256: {}", f.sha256.as_deref().unwrap_or("not hashed"))),
                    Line::from("File entry only; hardlinks may repeat. Not reclaimable space."),
                ],
                None => vec![Line::from("No file selected.")],
            },
            (ActiveTab::Errors, Some(idx)) => match self.report.errors.get(idx) {
                Some(e) => vec![
                    Line::from(format!("Root [{}] kind={}", e.root_index, e.kind.as_str())),
                    Line::from(format!("Path: {}", sanitize_for_terminal(&e.path))),
                    Line::from(format!("Message: {}", sanitize_for_terminal(&e.message))),
                ],
                None => vec![Line::from("No error selected.")],
            },
            _ => vec![Line::from("No items in this view.")],
        };

        let details = Paragraph::new(text)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title("Selected Row Details"),
            )
            .wrap(Wrap { trim: false });
        frame.render_widget(details, area);
    }
}

fn render_footer(frame: &mut Frame<'_>, area: Rect) {
    let help = Paragraph::new(
        "Keys: Up/Down or j/k select | g/G first/last | Tab/Left/Right or 1-5 switch view | q/Esc/Ctrl+C quit",
    )
    .style(Style::default().fg(Color::Gray));
    frame.render_widget(help, area);
}

struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(err) = execute!(stdout, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(err);
        }
        let backend = CrosstermBackend::new(stdout);
        match Terminal::new(backend) {
            Ok(terminal) => Ok(Self { terminal }),
            Err(err) => {
                let _ = disable_raw_mode();
                let _ = execute!(io::stdout(), LeaveAlternateScreen);
                Err(err)
            }
        }
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let _ = self.terminal.show_cursor();
    }
}

/// Launches the interactive Ratatui dashboard when both stdin and stdout are TTYs.
/// Falls back to printing the plain-text report when running without a TTY.
pub fn run_tui(report: &ScanReport) -> io::Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        print!("{}", render_text_report(report));
        return Ok(());
    }

    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
        prev_hook(panic_info);
    }));

    let mut guard = TerminalGuard::enter()?;
    let mut app = DashboardApp::new(report);

    loop {
        guard.terminal.draw(|frame| app.draw(frame))?;
        if event::poll(Duration::from_millis(200))? {
            if let Event::Key(key) = event::read()? {
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => break,
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                    KeyCode::Down | KeyCode::Char('j') => app.select_next(),
                    KeyCode::Up | KeyCode::Char('k') => app.select_prev(),
                    KeyCode::Home | KeyCode::Char('g') => app.select_first(),
                    KeyCode::End | KeyCode::Char('G') => app.select_last(),
                    KeyCode::Tab | KeyCode::Right => app.next_tab(),
                    KeyCode::BackTab | KeyCode::Left => app.prev_tab(),
                    KeyCode::Char('1') => app.select_tab(ActiveTab::Duplicates),
                    KeyCode::Char('2') => app.select_tab(ActiveTab::Roots),
                    KeyCode::Char('3') => app.select_tab(ActiveTab::References),
                    KeyCode::Char('4') => app.select_tab(ActiveTab::Errors),
                    KeyCode::Char('5') => app.select_tab(ActiveTab::Files),
                    _ => {}
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::demo::create_demo_fixture;
    use crate::model::{RootKind, RootSpec};
    use crate::scanner::scan_roots;

    #[test]
    fn dashboard_navigation_and_rendering_all_tabs() {
        let (_tmp, mut roots) = create_demo_fixture().expect("demo fixture");
        roots.push(RootSpec::new(
            RootKind::LlamaCpp,
            "/nonexistent/\x1b[31mmalicious",
        ));
        let report = scan_roots(&roots);
        let mut app = DashboardApp::new(&report);
        let mut terminal = Terminal::new(TestBackend::new(110, 32)).expect("test terminal");

        for tab in ActiveTab::ALL {
            app.select_tab(tab);
            app.select_next();
            app.select_prev();
            terminal.draw(|frame| app.draw(frame)).expect("draw");
            let rendered: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            assert!(!rendered.contains('\x1b'));
        }
        assert_eq!(app.active_tab(), ActiveTab::Files);
        assert!(app.selected_index().is_some());
    }

    #[test]
    fn dashboard_allocation_label_matches_known_or_unavailable_value() {
        let (_tmp, roots) = create_demo_fixture().expect("demo fixture");
        let mut report = scan_roots(&roots);
        let mut terminal = Terminal::new(TestBackend::new(110, 32)).expect("test terminal");
        for (value, expected) in [
            (Some(4096), format_bytes(4096)),
            (None, "null (unavailable)".to_string()),
        ] {
            report.summary.measured_allocated_bytes = value;
            let mut app = DashboardApp::new(&report);
            terminal.draw(|frame| app.draw(frame)).expect("draw");
            let rendered: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            assert!(rendered.contains(&format!("Alloc: {expected}")));
            assert!(!rendered.contains("non-Unix"));
        }
    }
}
