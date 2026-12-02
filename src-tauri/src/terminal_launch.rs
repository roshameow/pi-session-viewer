//! Never send a launch command to an arbitrary existing tab. The helper only
//! posts Cmd+T; its exit status is not proof that Terminal accepted the key.
use super::apple_escape;
use std::{
    collections::HashMap,
    path::Path,
    process::Command,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

static LAUNCHING: Mutex<()> = Mutex::new(());
const PREPARE: &str = r#"if application "Terminal" is not running then return "NONE"
tell application "Terminal"
  if (count of windows) is 0 then return "NONE"
  if miniaturized of front window then return "NONE"
  activate
  return "READY"
end tell"#;

// Terminal can expose each macOS window tab as a separate AppleScript window.
// Read the visible window/tab grouping from Accessibility, and get the unique
// shell identity (TTY) independently from Terminal's scripting dictionary.
const SNAPSHOT: &str = r#"set fieldSeparator to character id 9
try
tell application "System Events" to tell process "Terminal"
  if not frontmost then return "UNREADY"
  set focusRef to value of attribute "AXFocusedWindow"
  if focusRef is missing value then return "UNREADY"
  if subrole of focusRef is not "AXStandardWindow" then return "UNREADY"
  set visualWindows to count of (windows whose subrole is "AXStandardWindow")
  set visualTabs to 1
  if exists (first UI element of focusRef whose role is "AXTabGroup") then
    set groupRef to first UI element of focusRef whose role is "AXTabGroup"
    set visualTabs to count of (value of attribute "AXTabs" of groupRef)
  end if
  set {px, py} to position of focusRef
  set {pw, ph} to size of focusRef
end tell
tell application "Terminal"
  if (count of windows) is 0 then return "UNREADY"
  set selectedTTY to tty of selected tab of front window
  if selectedTTY is missing value then return "UNREADY"
  set snapshotText to (visualWindows as text) & fieldSeparator & (visualTabs as text) & fieldSeparator & ¬
    (px as text) & fieldSeparator & (py as text) & fieldSeparator & (pw as text) & fieldSeparator & (ph as text) & fieldSeparator & selectedTTY & linefeed
  repeat with w in windows
    set windowID to id of w as text
    repeat with device in (get tty of every tab of w)
      if contents of device is missing value then return "UNREADY"
      set snapshotText to snapshotText & windowID & fieldSeparator & (contents of device) & linefeed
    end repeat
  end repeat
  return snapshotText
end tell
on error messageText number errorCode
  -- System Events references windows by title. Shell startup can change it
  -- between two read-only queries; take another snapshot instead of guessing.
  if errorCode is -1728 or errorCode is -1719 then return "UNREADY"
  error "Could not inspect Terminal tabs. Check macOS Automation and Accessibility permissions." number errorCode
end try"#;

#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    visual_windows: usize,
    visual_tabs: usize,
    frame: [i32; 4],
    selected_tty: String,
    tabs: HashMap<String, u32>,
}

impl Snapshot {
    fn parse(output: &str) -> Result<Self, String> {
        let invalid = || "could not identify Terminal window and tabs".to_string();
        let mut lines = output.trim_end_matches(['\r', '\n']).lines();
        let header: Vec<_> = lines.next().ok_or_else(invalid)?.split('\t').collect();
        let [windows, size, x, y, w, h, selected] = header.as_slice() else {
            return Err(invalid());
        };
        let visual_windows = windows.parse().map_err(|_| invalid())?;
        let visual_tabs = size.parse().map_err(|_| invalid())?;
        let mut frame = [0; 4];
        for (dst, value) in frame.iter_mut().zip([x, y, w, h]) {
            *dst = value.parse().map_err(|_| invalid())?;
        }
        let mut tabs = HashMap::new();
        for line in lines {
            let (id, tty) = line.split_once('\t').ok_or_else(invalid)?;
            let id = id.parse::<u32>().map_err(|_| invalid())?;
            let valid_tty = tty.strip_prefix("/dev/ttys").is_some_and(|suffix| {
                !suffix.is_empty()
                    && suffix
                        .bytes()
                        .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
            });
            if !valid_tty || tabs.insert(tty.to_owned(), id).is_some() {
                return Err(invalid());
            }
        }
        if visual_windows == 0
            || visual_tabs == 0
            || visual_tabs > tabs.len()
            || frame[2] <= 0
            || frame[3] <= 0
            || !tabs.contains_key(*selected)
        {
            return Err(invalid());
        }
        Ok(Self {
            visual_windows,
            visual_tabs,
            frame,
            selected_tty: (*selected).to_owned(),
            tabs,
        })
    }

    fn new_tab<'a>(&self, after: &'a Self) -> Option<(u32, &'a str)> {
        // One tab added to the same visible window, and the selected shell is
        // the unique new TTY. A different logical window ID is normal here.
        if self.visual_windows != after.visual_windows
            || self.visual_tabs + 1 != after.visual_tabs
            // On the first tab, Terminal may resize the bottom edge to fit
            // the tab bar. Keep the origin and width anchored to the window.
            || self.frame[..3] != after.frame[..3]
            || self.frame[3].abs_diff(after.frame[3]) > if self.visual_tabs == 1 { 48 } else { 0 }
            || self.tabs.len() + 1 != after.tabs.len()
            || self.tabs.contains_key(&after.selected_tty)
            || self
                .tabs
                .iter()
                .any(|(tty, id)| after.tabs.get(tty) != Some(id))
        {
            return None;
        }
        after
            .tabs
            .get(&after.selected_tty)
            .map(|id| (*id, after.selected_tty.as_str()))
    }
}

fn osascript(script: &str) -> Result<String, String> {
    let out = Command::new("/usr/bin/osascript")
        .args(["-e", script])
        .output()
        .map_err(|e| format!("Failed to open terminal: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .trim_end_matches(['\r', '\n'])
        .to_string())
}

fn helper() -> Result<(), String> {
    // Keep this binary, its path, and its signature unchanged for macOS TCC.
    let path = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("../Resources/resources/tab-open-helper")))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/tab-open-helper"));
    let output = Command::new(path)
        .output()
        .map_err(|e| format!("tab helper failed: {e}"))?;
    if !output.status.success() {
        let reason = format!(
            "{} {}",
            String::from_utf8_lossy(&output.stdout).trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
        return Err(format!("tab helper failed: {}", reason.trim()));
    }
    Ok(())
}

fn new_tab_script(window: u32, tty: &str, escaped_command: &str) -> String {
    let tty = apple_escape(tty);
    // Keep the TTY predicate in the actual Apple event target; neither tab
    // position nor whatever is frontmost can redirect delivery to an old shell.
    format!(
        r#"tell application "Terminal"
  if (count of windows) is 0 then return "NOT_READY"
  if (id of front window) is not {window} then return "NOT_READY"
  if tty of selected tab of front window is not "{tty}" then return "NOT_READY"
  set launchTab to a reference to (first tab of window id {window} whose tty is "{tty}")
  if not (exists launchTab) then return "NOT_READY"
  if busy of launchTab then return "NOT_READY"
  do script "{escaped_command}" in launchTab
  return "OPENED"
end tell"#
    )
}

fn iterm_script(escaped_command: &str) -> String {
    format!(
        r#"if application "iTerm2" is not running then return "NONE"
tell application "iTerm2"
  if (count of windows) is 0 then return "NONE"
  tell current window to set launchTab to (create tab with default profile)
  tell current session of launchTab to write text "{escaped_command}"
  activate
  return "OPENED"
end tell"#
    )
}

pub(super) fn open(cmd: &str) -> Result<String, String> {
    let _lock = LAUNCHING
        .lock()
        .map_err(|_| "Terminal launch is unavailable")?;
    let esc = apple_escape(cmd);
    if Path::new("/Applications/iTerm.app/Contents/MacOS/iTerm2").is_file() {
        return match osascript(&iterm_script(&esc))?.as_str() {
            "OPENED" => Ok("opened in a new iTerm tab".into()),
            _ => Err("Open an iTerm window first, then try again".into()),
        };
    }
    open_terminal(&esc, osascript, helper, Instant::now, thread::sleep)
}

fn open_terminal(
    esc: &str,
    mut run: impl FnMut(&str) -> Result<String, String>,
    request_tab: impl FnOnce() -> Result<(), String>,
    now: impl Fn() -> Instant,
    sleep: impl Fn(Duration),
) -> Result<String, String> {
    match run(PREPARE)?.as_str() {
        "NONE" => return Err("Open or restore a Terminal window first, then try again".into()),
        "READY" => {}
        _ => return Err("Could not activate the existing Terminal window; no command sent".into()),
    }
    let deadline = now() + Duration::from_millis(600);
    let before = loop {
        let output = run(SNAPSHOT)?;
        if output != "UNREADY" {
            break Snapshot::parse(&output)?;
        }
        if now() >= deadline {
            return Err("Could not identify the active Terminal window; no command sent".into());
        }
        sleep(Duration::from_millis(60));
    };
    request_tab()?;

    let deadline = now() + Duration::from_secs(2);
    let mut candidate = None;
    loop {
        if let Ok(after) = Snapshot::parse(&run(SNAPSHOT)?) {
            if let Some((window, tty)) = before.new_tab(&after) {
                // Don't substitute a different tab if the first one closes.
                if candidate
                    .as_ref()
                    .is_some_and(|seen| seen != &(window, tty.to_owned()))
                {
                    break;
                }
                candidate = Some((window, tty.to_owned()));
                match run(&new_tab_script(window, tty, esc))?.as_str() {
                    "OPENED" => return Ok("opened in a new Terminal tab".into()),
                    "NOT_READY" => {}
                    _ => return Err("Terminal did not confirm delivery to the new tab".into()),
                }
            }
        }
        if now() >= deadline {
            break;
        }
        sleep(Duration::from_millis(75));
    }
    Err("Could not verify a fresh tab in the existing Terminal window; no command sent".into())
}

#[cfg(test)]
mod terminal_launch_tests {
    use super::*;
    use std::{cell::Cell, collections::VecDeque};

    const BEFORE: &str = "2\t2\t10\t20\t800\t600\t/dev/ttys001\n42\t/dev/ttys001\n43\t/dev/ttys002\n51\t/dev/ttys100\n";
    const NEW_TAB: &str = "2\t3\t10\t20\t800\t600\t/dev/ttys099\n52\t/dev/ttys099\n42\t/dev/ttys001\n43\t/dev/ttys002\n51\t/dev/ttys100\n";
    const CMD: &str = "rmux attach -t 'test target'";

    fn snapshot(s: &str) -> Snapshot {
        Snapshot::parse(s).unwrap()
    }

    #[test]
    fn new_native_tab_may_have_its_own_applescript_window_id() {
        let before = snapshot(BEFORE);
        assert_eq!(
            before.new_tab(&snapshot(NEW_TAB)),
            Some((52, "/dev/ttys099"))
        );
        // Terminal can also expose tabs under the existing logical window.
        assert_eq!(
            before.new_tab(&snapshot(&NEW_TAB.replace("52\t", "42\t"))),
            Some((42, "/dev/ttys099"))
        );
        assert!(Snapshot::parse("UNREADY").is_err());
        assert!(Snapshot::parse(&format!("{NEW_TAB}51\t/dev/ttys001")).is_err());
    }

    #[test]
    fn rejects_extra_window_changed_selection_or_changed_existing_ttys() {
        let before = snapshot(BEFORE);
        let current = snapshot(BEFORE);
        assert_eq!(before.new_tab(&current), None);
        for changed in [
            NEW_TAB.replacen("2\t3\t", "3\t3\t", 1),
            NEW_TAB.replacen("2\t3\t", "2\t2\t", 1),
            NEW_TAB.replacen("2\t3\t10", "2\t3\t40", 1),
            NEW_TAB.replacen("/dev/ttys099", "/dev/ttys001", 1),
            format!("{NEW_TAB}53\t/dev/ttys098\n"),
            NEW_TAB.replace("51\t/dev/ttys100", "42\t/dev/ttys100"),
        ] {
            assert_eq!(before.new_tab(&snapshot(&changed)), None);
        }
    }

    fn launch(
        expected: &[(&str, Result<&str, &str>)],
        helper: Option<Result<(), &str>>,
    ) -> Result<String, String> {
        let mut expected = VecDeque::from(expected.to_vec());
        let time = Cell::new(Instant::now());
        let reply = open_terminal(
            CMD,
            |script| {
                let (expected, reply) =
                    expected.pop_front().expect("unexpected Terminal operation");
                assert_eq!(script, expected);
                reply.map(str::to_owned).map_err(str::to_owned)
            },
            || helper.expect("unexpected shortcut").map_err(str::to_owned),
            || time.get(),
            |_| time.set(time.get() + Duration::from_secs(3)),
        );
        assert!(expected.is_empty());
        reply
    }

    #[test]
    fn no_window_or_helper_denial_never_launches_in_a_new_window() {
        assert!(launch(&[(PREPARE, Ok("NONE"))], None)
            .unwrap_err()
            .contains("Open or restore"));
        assert_eq!(
            launch(
                &[(PREPARE, Ok("READY")), (SNAPSHOT, Ok(BEFORE))],
                Some(Err("helper denied"))
            )
            .unwrap_err(),
            "helper denied"
        );
    }

    #[test]
    fn missed_shortcut_or_separate_window_never_receives_a_command() {
        let separate = NEW_TAB.replacen("2\t3\t", "3\t1\t", 1);
        for after in [BEFORE, &separate] {
            assert!(launch(
                &[
                    (PREPARE, Ok("READY")),
                    (SNAPSHOT, Ok(BEFORE)),
                    (SNAPSHOT, Ok(after)),
                    (SNAPSHOT, Ok(after))
                ],
                Some(Ok(()))
            )
            .unwrap_err()
            .contains("no command sent"));
        }
    }

    #[test]
    fn command_is_targeted_to_new_tab_and_unknown_delivery_is_not_retried() {
        let tab = new_tab_script(52, "/dev/ttys099", CMD);
        assert!(tab
            .contains("a reference to (first tab of window id 52 whose tty is \"/dev/ttys099\")"));
        assert!(tab.contains(&format!("do script \"{CMD}\" in launchTab")));
        let seq = [
            (PREPARE, Ok("READY")),
            (SNAPSHOT, Ok(BEFORE)),
            (SNAPSHOT, Ok(NEW_TAB)),
        ];
        let mut success = seq.to_vec();
        success.push((&tab, Ok("OPENED")));
        assert!(launch(&success, Some(Ok(())))
            .unwrap()
            .contains("new Terminal tab"));
        let mut failure = seq.to_vec();
        failure.push((&tab, Err("lost reply")));
        assert_eq!(launch(&failure, Some(Ok(()))).unwrap_err(), "lost reply");
    }

    #[test]
    fn waits_for_the_same_tab_to_be_ready_but_refuses_a_replacement() {
        let tab = new_tab_script(52, "/dev/ttys099", CMD);
        let replaced = NEW_TAB.replace("ttys099", "ttys098");
        for (snapshot, success) in [(NEW_TAB, true), (&replaced, false)] {
            let mut seq = vec![
                (PREPARE, Ok("READY")),
                (SNAPSHOT, Ok(BEFORE)),
                (SNAPSHOT, Ok(NEW_TAB)),
                (&tab, Ok("NOT_READY")),
                (SNAPSHOT, Ok(snapshot)),
            ];
            if success {
                seq.push((&tab, Ok("OPENED")));
            }
            assert_eq!(launch(&seq, Some(Ok(()))).is_ok(), success);
        }
    }

    #[test]
    fn terminal_applescripts_compile_without_executing() {
        let tab = new_tab_script(
            52,
            "/dev/ttys099",
            &apple_escape(r#"pi '目录 "quote" \ test'"#),
        );
        for (id, script) in [PREPARE, SNAPSHOT, &tab].into_iter().enumerate() {
            let path = std::env::temp_dir().join(format!(
                "viewer-terminal-launch-{}-{id}.scpt",
                std::process::id()
            ));
            let output = Command::new("/usr/bin/osacompile")
                .arg("-o")
                .arg(&path)
                .args(["-e", script])
                .output()
                .unwrap();
            let _ = std::fs::remove_file(path);
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    #[test]
    #[ignore = "requires an active Terminal window and macOS permissions; opens one real tab"]
    fn live_open_creates_one_native_tab_and_only_runs_in_its_shell() {
        let path =
            std::env::temp_dir().join(format!("viewer-native-tab-{}.tty", std::process::id()));
        let path = path.to_str().unwrap();
        assert!(!Path::new(path).exists());
        let result = (|| {
            assert_eq!(osascript(PREPARE)?, "READY");
            let before = Snapshot::parse(&osascript(SNAPSHOT)?)
                .map_err(|e| format!("before launch: {e}"))?;
            open(&format!("/usr/bin/tty > {}", crate::shell_quote(path)))
                .map_err(|e| format!("during launch: {e}"))?;
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if let (Ok(after), Ok(value)) = (
                    Snapshot::parse(&osascript(SNAPSHOT)?),
                    std::fs::read_to_string(path),
                ) {
                    if before
                        .new_tab(&after)
                        .is_some_and(|(_, tty)| value.trim() == tty)
                    {
                        return Ok::<(), String>(());
                    }
                }
                thread::sleep(Duration::from_millis(75));
            }
            Err("Expected one new visual tab, no new window, and only the new tab's TTY in the fixture".into())
        })();
        let _ = std::fs::remove_file(path);
        result.unwrap();
    }
}
