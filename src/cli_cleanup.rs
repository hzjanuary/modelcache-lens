//! Explicit, interactive cleanup using the same checked one-file engine as the desktop.
//! No receipt import, automatic selection, or unattended confirmation.
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    terminal,
};
use modelcache_lens::{
    cleanup::{CleanupPlan, Quarantined},
    format_bytes, sanitize_for_terminal,
};
use std::{
    io::{self, IsTerminal, Write},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Action {
    Keep,
    Restore,
    Delete,
}

trait CleanupUi {
    fn notice(&mut self, text: &str) -> Result<()>;
    fn confirm(&mut self, keyword: &str, prompt: &str) -> Result<bool>;
    fn choose(&mut self) -> Result<Action>;
    fn countdown(&mut self) -> Result<bool>;
}

fn path_text(path: &std::path::Path) -> String {
    sanitize_for_terminal(&path.display().to_string())
}

pub fn preview(plan: &CleanupPlan) -> String {
    format!(
        "Standalone GGUF cleanup preview\nFile: {}\nLogical size: {} ({} bytes)\nSHA-256: {}\nQuarantine parent: {}\nQuarantine does not free disk space. Stop model activity before any move.\n",
        path_text(plan.source()),
        format_bytes(plan.bytes()),
        plan.bytes(),
        plan.sha256(),
        path_text(plan.destination()),
    )
}

fn receipt_message(receipt: &Quarantined) -> String {
    format!(
        "Quarantined: {}\nOriginal: {}\nRecovery receipt: {}\nLogical size: {}\nSHA-256: {}\nQuarantine does not free disk space. Keep the receipt if you exit.\n",
        path_text(receipt.path()),
        path_text(receipt.original()),
        path_text(&receipt.path().with_file_name("receipt.txt")),
        format_bytes(receipt.bytes()),
        receipt.sha256(),
    )
}

// The engine itself revalidates the plan/receipt again before every mutation.
// The CLI deliberately keeps the typed confirmation, recovery and purge actions
// in one live session; imported JSON/text receipts never authorize operations.
fn apply(plan: CleanupPlan, ui: &mut impl CleanupUi) -> Result<()> {
    ui.notice(&preview(&plan))?;
    ui.notice("Verifying source before confirmation…\n")?;
    plan.verify(&AtomicBool::new(false))?;
    if !ui.confirm("QUARANTINE", "Move exactly this file into quarantine?")? {
        ui.notice("Cancelled. No file was moved.\n")?;
        return Ok(());
    }
    ui.notice("Revalidating and moving the selected file…\n")?;
    let receipt = plan.quarantine()?;
    ui.notice(&receipt_message(&receipt))?;

    match ui.choose()? {
        Action::Keep => {}
        Action::Restore => {
            ui.notice("Verifying quarantined file…\n")?;
            receipt.verify(&AtomicBool::new(false))?;
            if ui.confirm(
                "RESTORE",
                "Restore to the original path without overwriting?",
            )? {
                ui.notice("Restoring the verified file…\n")?;
                receipt.restore()?;
                ui.notice("Restored. No replacement was overwritten.\n")?;
                return Ok(());
            }
        }
        Action::Delete => {
            ui.notice("Verifying the quarantined file for irreversible deletion…\n")?;
            receipt.verify(&AtomicBool::new(false))?;
            ui.notice("This removes only the exact quarantined file. Actual space freed is filesystem-dependent.\n")?;
            if ui.countdown()?
                && ui.confirm("DELETE", "Permanently delete the exact quarantined file?")?
            {
                ui.notice("Revalidating and permanently removing the selected file…\n")?;
                receipt.purge()?;
                ui.notice("Selected file removed. Recovery receipt remains; rescan to inspect disk usage.\n")?;
                return Ok(());
            }
        }
    }
    ui.notice("File kept in quarantine. Nothing was permanently deleted.\n")?;
    Ok(())
}

pub fn require_terminal() -> Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err("Interactive cleanup requires a terminal for both input and output. Use preview without --interactive.".into());
    }
    Ok(())
}

pub fn run(plan: CleanupPlan) -> Result<()> {
    require_terminal()?;
    let mut ui = TerminalUi;
    apply(plan, &mut ui)
}

struct TerminalUi;
struct RawMode;
impl RawMode {
    fn enter() -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        Ok(Self)
    }
}
impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
    }
}

// Flush type-ahead before showing a new prompt; reject excessively buffered
// events rather than interpreting them as confirmation. In particular, typing
// DELETE during the countdown does not authorize the later, explicit prompt.
fn clear_input() -> io::Result<bool> {
    for _ in 0..256 {
        if !event::poll(Duration::ZERO)? {
            return Ok(true);
        }
        let ev = event::read()?;
        if cancelled(&ev) {
            return Ok(false);
        }
    }
    Ok(false)
}

fn cancelled(ev: &Event) -> bool {
    matches!(ev, Event::Key(k) if k.kind != KeyEventKind::Release &&
        (k.code == KeyCode::Esc
          || (matches!(k.code, KeyCode::Char('c' | 'C')) && k.modifiers.contains(KeyModifiers::CONTROL))))
}

fn output(s: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(s.as_bytes())?;
    out.flush()
}

// Read terminal key events, not line-buffered stdin. This is an interactive
// confirmation barrier, not an authentication or physical-keystroke guarantee.
fn prompt_line(prompt: &str) -> Result<Option<String>> {
    let _raw = RawMode::enter()?;
    if !clear_input()? {
        return Ok(None);
    }
    output(prompt)?;
    let mut value = String::new();
    loop {
        let ev = event::read()?;
        if cancelled(&ev) {
            output("\r\nCancelled.\r\n")?;
            return Ok(None);
        }
        let Event::Key(key) = ev else { continue };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        match key.code {
            KeyCode::Enter => {
                output("\r\n")?;
                return Ok(Some(value));
            }
            KeyCode::Backspace if !value.is_empty() => {
                value.pop();
                output("\x08 \x08")?;
            }
            KeyCode::Char(c)
                if c.is_ascii_alphabetic()
                    && !key.modifiers.intersects(
                        KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER,
                    )
                    && value.len() < 16 =>
            {
                value.push(c);
                output(&c.to_string())?;
            }
            // An unsupported key or an overlong answer must not be truncated
            // into a valid confirmation. Fail closed instead.
            _ => {
                output("\r\nCancelled.\r\n")?;
                return Ok(None);
            }
        }
    }
}

impl CleanupUi for TerminalUi {
    fn notice(&mut self, text: &str) -> Result<()> {
        output(text)?;
        Ok(())
    }

    fn confirm(&mut self, keyword: &str, prompt: &str) -> Result<bool> {
        let text = format!("{prompt}\r\nType {keyword} and press Enter (Esc cancels): ");
        Ok(prompt_line(&text)?.as_deref() == Some(keyword))
    }

    fn choose(&mut self) -> Result<Action> {
        let answer = prompt_line(
            "Choose R (restore), D (review permanent delete), K (keep) and press Enter: ",
        )?;
        Ok(match answer.as_deref() {
            Some("R" | "r") => Action::Restore,
            Some("D" | "d") => Action::Delete,
            _ => Action::Keep,
        })
    }

    fn countdown(&mut self) -> Result<bool> {
        let _raw = RawMode::enter()?;
        if !clear_input()? {
            return Ok(false);
        }
        for remaining in (1..=5).rev() {
            output(&format!(
                "Delete confirmation unlocks in {remaining} second(s). Esc cancels.\r\n"
            ))?;
            let deadline = Instant::now() + Duration::from_secs(1);
            while let Some(wait) = deadline.checked_duration_since(Instant::now()) {
                if wait.is_zero() {
                    break;
                }
                if event::poll(wait)? && cancelled(&event::read()?) {
                    output("Cancelled.\r\n")?;
                    return Ok(false);
                }
            }
        }
        Ok(clear_input()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use modelcache_lens::{RootKind, RootSpec};
    use std::{collections::VecDeque, fs, path::PathBuf};
    use tempfile::TempDir;

    struct MockUi {
        confirmations: VecDeque<bool>,
        action: Action,
        countdown: bool,
        prompts: Vec<String>,
    }
    impl CleanupUi for MockUi {
        fn notice(&mut self, text: &str) -> Result<()> {
            self.prompts.push(text.into());
            Ok(())
        }
        fn confirm(&mut self, keyword: &str, _: &str) -> Result<bool> {
            self.prompts.push(keyword.into());
            Ok(self
                .confirmations
                .pop_front()
                .expect("unexpected confirmation"))
        }
        fn choose(&mut self) -> Result<Action> {
            Ok(self.action)
        }
        fn countdown(&mut self) -> Result<bool> {
            self.prompts.push("countdown".into());
            Ok(self.countdown)
        }
    }

    // Minimal valid non-trained GGUF v3: one F32 tensor.
    fn fixture_bytes() -> Vec<u8> {
        let mut data = b"GGUF".to_vec();
        data.extend(3u32.to_le_bytes());
        data.extend(1u64.to_le_bytes());
        data.extend(0u64.to_le_bytes());
        let name = b"fixture.tensor";
        data.extend((name.len() as u64).to_le_bytes());
        data.extend(name);
        data.extend(1u32.to_le_bytes());
        data.extend(1u64.to_le_bytes());
        data.extend(0u32.to_le_bytes());
        data.extend(0u64.to_le_bytes());
        data.resize(data.len().div_ceil(32) * 32, 0);
        data.extend(0f32.to_le_bytes());
        data
    }
    fn fixture() -> (TempDir, PathBuf, PathBuf, CleanupPlan) {
        let temp = tempfile::tempdir().unwrap();
        // macOS may expose its temporary directory through a system symlink.
        // Match the cleanup engine fixtures: resolve only this newly created
        // test directory, then keep the production path validation unchanged.
        let base = temp.path().canonicalize().unwrap();
        let root = base.join("standalone");
        let quarantine = base.join("recovery");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&quarantine).unwrap();
        let file = root.join("example.gguf");
        fs::write(&file, fixture_bytes()).unwrap();
        fs::write(root.join("neighbor.gguf"), fixture_bytes()).unwrap();
        let spec = RootSpec::new(RootKind::LlamaCpp, &root);
        let plan =
            CleanupPlan::prepare(&spec, &file, &quarantine, std::slice::from_ref(&spec)).unwrap();
        (temp, file, quarantine, plan)
    }
    fn mock(confirmations: Vec<bool>, action: Action, countdown: bool) -> MockUi {
        MockUi {
            confirmations: confirmations.into(),
            action,
            countdown,
            prompts: vec![],
        }
    }

    #[test]
    fn cancel_quarantine_leaves_both_models_untouched() {
        let (_t, file, destination, plan) = fixture();
        let mut ui = mock(vec![false], Action::Delete, true);
        apply(plan, &mut ui).unwrap();
        assert_eq!(fs::read(&file).unwrap(), fixture_bytes());
        assert_eq!(
            fs::read(file.with_file_name("neighbor.gguf")).unwrap(),
            fixture_bytes()
        );
        assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
        assert!(!ui.prompts.contains(&"DELETE".into()));
    }
    #[test]
    fn restore_requires_separate_confirmation_and_preserves_bytes() {
        let (_t, file, _, plan) = fixture();
        let mut ui = mock(vec![true, true], Action::Restore, true);
        apply(plan, &mut ui).unwrap();
        assert_eq!(fs::read(&file).unwrap(), fixture_bytes());
        assert!(ui.prompts.contains(&"RESTORE".into()));
    }
    #[test]
    fn cancelled_countdown_never_offers_delete() {
        let (_t, file, destination, plan) = fixture();
        let mut ui = mock(vec![true], Action::Delete, false);
        apply(plan, &mut ui).unwrap();
        assert!(!file.exists());
        let recovery = fs::read_dir(destination)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(
            fs::read(recovery.join("model.gguf")).unwrap(),
            fixture_bytes()
        );
        assert!(!ui.prompts.contains(&"DELETE".into()));
    }
    #[test]
    fn countdown_expiry_does_not_authorize_delete() {
        let (_t, _, destination, plan) = fixture();
        let mut ui = mock(vec![true, false], Action::Delete, true);
        apply(plan, &mut ui).unwrap();
        let recovery = fs::read_dir(destination)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(
            fs::read(recovery.join("model.gguf")).unwrap(),
            fixture_bytes()
        );
        assert!(
            ui.prompts.iter().position(|s| s == "countdown")
                < ui.prompts.iter().position(|s| s == "DELETE")
        );
    }
    #[test]
    fn separate_confirmed_purge_removes_only_selected_object() {
        let (_t, file, destination, plan) = fixture();
        let mut ui = mock(vec![true, true], Action::Delete, true);
        apply(plan, &mut ui).unwrap();
        let recovery = fs::read_dir(destination)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert!(!file.exists());
        assert!(!recovery.join("model.gguf").exists());
        assert!(recovery.join("receipt.txt").exists());
        assert_eq!(
            fs::read(file.with_file_name("neighbor.gguf")).unwrap(),
            fixture_bytes()
        );
    }
}
