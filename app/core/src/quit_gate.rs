//! The Cmd-Q question and the menu bar item's text (POS-2.1, POS-2.1a). Pure functions: `main.rs` owns the Tauri
//! calls (the exit event, the dialog, the tray) and asks these what to do and what to say.

/// What to do with an exit request.
#[derive(Debug, PartialEq, Eq)]
pub enum ExitGate {
    /// Let the app exit.
    Allow,
    /// Hold the exit and ask first: this many runs would end.
    Ask(usize),
}

/// `code` is `None` for a quit the person asked for (Cmd-Q, the Dock menu, the last window going), and `Some` for an exit
/// the app itself requested with `exit()`: the quit after "Stop runs and quit", a restart. Only the first is held, so the
/// answered question is never asked twice. With no run live there is nothing to lose and the quit goes through.
pub fn gate(code: Option<i32>, active_runs: usize) -> ExitGate {
    match code {
        Some(_) => ExitGate::Allow,
        None if active_runs == 0 => ExitGate::Allow,
        None => ExitGate::Ask(active_runs),
    }
}

/// Whether the dialog's answer stops the runs: true only for the custom button labelled `STOP_AND_QUIT`. Every other
/// answer (the other button, a plain Cancel, a dismissed dialog) keeps them.
pub fn stop_chosen(custom_label: Option<&str>) -> bool {
    custom_label == Some(STOP_AND_QUIT)
}

/// "1 run" or "3 runs".
fn runs(n: usize) -> String {
    if n == 1 { "1 run".into() } else { format!("{n} runs") }
}

pub const KEEP_RUNNING: &str = "Keep running";
pub const STOP_AND_QUIT: &str = "Stop runs and quit";
/// The last button slot. A dismissed dialog comes back as this slot's label, so it must never be the Stop label.
pub const CANCEL: &str = "Cancel";

pub fn quit_title(n: usize) -> String {
    format!("Quit and stop {}?", runs(n))
}

pub const QUIT_BODY: &str =
    "Quitting ends each run and its workers. Keep running leaves the app open. Closing the window instead keeps runs going in the menu bar.";

/// One live run in the menu bar list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunLine {
    pub run_id: String,
    /// The campaign's name, or empty.
    pub name: String,
}

/// What the menu bar item shows. Rebuilt only when it changes (`PartialEq`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayModel {
    /// Beside the icon: the run count, nothing when no run is live.
    pub title: Option<String>,
    /// The hover text.
    pub tooltip: String,
    /// The disabled lines of the runs list, in order. Empty when no run is live.
    pub lines: Vec<String>,
}

/// Most runs listed by name; the rest are counted in one line.
const MAX_LISTED: usize = 8;
/// Longest label, in characters.
const MAX_LABEL: usize = 40;

/// A menu line from text a run supplied: control characters and line breaks dropped, shortened, never empty.
fn label(line: &RunLine) -> String {
    let pick = if line.name.trim().is_empty() { &line.run_id } else { &line.name };
    let clean: String = pick.chars().filter(|c| !c.is_control() && *c != '\u{2028}' && *c != '\u{2029}').collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return "Run".into();
    }
    if clean.chars().count() > MAX_LABEL {
        let cut: String = clean.chars().take(MAX_LABEL - 1).collect();
        return format!("{}…", cut.trim_end());
    }
    clean.to_string()
}

/// The menu bar model for `count` live runs, `lines` of which are known by name.
pub fn tray_model(count: usize, lines: &[RunLine]) -> TrayModel {
    if count == 0 {
        return TrayModel { title: None, tooltip: "Vajra: no runs".into(), lines: Vec::new() };
    }
    let mut out: Vec<String> = lines.iter().take(MAX_LISTED).map(label).collect();
    let rest = count.saturating_sub(out.len());
    if rest > 0 {
        out.push(format!("and {rest} more"));
    }
    TrayModel { title: Some(count.to_string()), tooltip: format!("Vajra: {} running", runs(count)), lines: out }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(id: &str, name: &str) -> RunLine {
        RunLine { run_id: id.into(), name: name.into() }
    }

    #[test]
    fn a_quit_with_live_runs_is_held_and_asks() {
        assert_eq!(gate(None, 2), ExitGate::Ask(2));
        assert_eq!(gate(None, 1), ExitGate::Ask(1));
    }

    #[test]
    fn a_quit_with_no_run_goes_through() {
        assert_eq!(gate(None, 0), ExitGate::Allow);
    }

    #[test]
    fn an_exit_the_app_asked_for_is_never_held_so_the_answer_is_not_asked_twice() {
        assert_eq!(gate(Some(0), 3), ExitGate::Allow);
        assert_eq!(gate(Some(1), 3), ExitGate::Allow);
    }

    #[test]
    fn only_the_stop_button_stops_runs_and_any_other_answer_keeps_them() {
        assert!(stop_chosen(Some(STOP_AND_QUIT)));
        assert!(!stop_chosen(Some(KEEP_RUNNING)));
        assert!(!stop_chosen(Some("")));
        assert!(!stop_chosen(None), "a plain Cancel, an Escape or a closed dialog");
        // The plugin reports a dismissal as the last slot's label (Custom(CANCEL)): it must not read as Stop.
        assert!(!stop_chosen(Some(CANCEL)));
        assert_ne!(CANCEL, STOP_AND_QUIT);
        assert_ne!(CANCEL, KEEP_RUNNING);
    }

    #[test]
    fn the_question_names_the_count_in_plain_words() {
        assert_eq!(quit_title(1), "Quit and stop 1 run?");
        assert_eq!(quit_title(3), "Quit and stop 3 runs?");
        assert_ne!(KEEP_RUNNING, STOP_AND_QUIT);
    }

    #[test]
    fn no_run_shows_no_count_and_no_list() {
        let m = tray_model(0, &[]);
        assert_eq!(m.title, None);
        assert!(m.lines.is_empty());
    }

    #[test]
    fn the_title_is_the_live_count_and_lines_use_the_name_then_the_id() {
        let m = tray_model(2, &[line("20261201-0900", "Fix login"), line("20261201-0915", "")]);
        assert_eq!(m.title.as_deref(), Some("2"));
        assert_eq!(m.tooltip, "Vajra: 2 runs running");
        assert_eq!(m.lines, vec!["Fix login", "20261201-0915"]);
        assert_eq!(tray_model(1, &[line("r", "x")]).tooltip, "Vajra: 1 run running");
    }

    #[test]
    fn a_run_the_list_cannot_name_is_still_counted() {
        // A Director-General or Run lead run has no session line: the count says 3, the list names one.
        let m = tray_model(3, &[line("a", "One")]);
        assert_eq!(m.title.as_deref(), Some("3"));
        assert_eq!(m.lines, vec!["One", "and 2 more"]);
    }

    #[test]
    fn a_long_list_is_cut_and_the_rest_counted() {
        let many: Vec<RunLine> = (0..12).map(|i| line(&format!("r{i}"), "")).collect();
        let m = tray_model(12, &many);
        assert_eq!(m.lines.len(), MAX_LISTED + 1);
        assert_eq!(m.lines.last().unwrap(), "and 4 more");
    }

    #[test]
    fn a_name_a_run_supplied_cannot_break_the_menu() {
        let m = tray_model(1, &[line("r", "bad\nname\u{2028}\u{7}here")]);
        assert_eq!(m.lines, vec!["badnamehere"]);
        let long = "x".repeat(200);
        let m = tray_model(1, &[line("r", &long)]);
        assert_eq!(m.lines[0].chars().count(), MAX_LABEL);
        assert!(m.lines[0].ends_with('…'));
        assert_eq!(tray_model(1, &[line("r", "\n\u{7}")]).lines, vec!["Run"]);
    }
}
