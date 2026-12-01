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
// Terminal's scripting dictionary shadows AppleScript's built-in `tab`
// constant, so construct the field separator explicitly.
const SNAPSHOT: &str = r#"set fieldSeparator to character id 9
tell application "Terminal"
  if (count of windows) is 0 then return "NONE"
  set snapshotText to (id of front window as text) & linefeed
  repeat with w in windows
    set windowID to id of w as text
    repeat with device in (get tty of every tab of w)
      if contents of device is missing value then return "UNREADY"
      set snapshotText to snapshotText & windowID & fieldSeparator & (contents of device) & linefeed
    end repeat
  end repeat
  return snapshotText
end tell"#;

#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    front: u32,
    // Include background windows so moving an old tab isn't mistaken for birth.
    tabs: HashMap<String, u32>,
}

impl Snapshot {
    fn parse(output: &str) -> Result<Option<Self>, String> {
        let output = output.trim_end_matches(['\r', '\n']);
        if output == "NONE" {
            return Ok(None);
        }
        let invalid = || "could not identify Terminal tabs".to_string();
        let mut lines = output.lines();
        let front = lines
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .ok_or_else(invalid)?;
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
        if !tabs.values().any(|id| *id == front) {
            return Err(invalid());
        }
        Ok(Some(Self { front, tabs }))
    }

    fn new_tab<'a>(&self, after: &'a Self) -> Option<&'a str> {
        // Don't guess if focus changed windows, a tab disappeared or moved,
        // or more than one new TTY appeared during the keystroke.
        if self.front != after.front || after.tabs.len() != self.tabs.len() + 1 {
            return None;
        }
        if self
            .tabs
            .iter()
            .any(|(tty, id)| after.tabs.get(tty) != Some(id))
        {
            return None;
        }
        after.tabs.iter().find_map(|(tty, id)| {
            (*id == self.front && !self.tabs.contains_key(tty)).then_some(tty.as_str())
        })
    }

    fn front_tab_count(&self) -> usize {
        self.tabs.values().filter(|id| **id == self.front).count()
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

fn new_window_script(escaped_command: &str) -> String {
    format!(
        r#"tell application "Terminal"
  do script "{escaped_command}"
  activate
end tell"#
    )
}

fn new_tab_script(window: u32, count: usize, tty: &str, escaped_command: &str) -> String {
    let tty = apple_escape(tty);
    // Keep the TTY predicate in the object reference passed to Terminal.
    // Validating an index and then sending to it still races tab reordering.
    format!(
        r#"tell application "Terminal"
  if (count of windows) is 0 then return "NOT_READY"
  if (id of front window) is not {window} then return "NOT_READY"
  if (count of tabs of window id {window}) is not {count} then return "NOT_READY"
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
        r#"tell application "iTerm2"
  if (count of windows) is 0 then
    set launchWindow to (create window with default profile)
    set launchSession to current session of launchWindow
  else
    tell current window to set launchTab to (create tab with default profile)
    set launchSession to current session of launchTab
  end if
  tell launchSession to write text "{escaped_command}"
  activate
end tell"#
    )
}

pub(super) fn open(
    cmd: &str,
    focus_existing: impl FnOnce() -> Option<String>,
) -> Result<String, String> {
    let _lock = LAUNCHING
        .lock()
        .map_err(|_| "Terminal launch is unavailable")?;
    let esc = apple_escape(cmd);
    if Path::new("/Applications/iTerm.app/Contents/MacOS/iTerm2").is_file() {
        osascript(&iterm_script(&esc))?;
        return Ok("opened in a new iTerm tab or window".into());
    }
    if let Some(message) = focus_existing() {
        return Ok(message);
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
    let new_window = |run: &mut dyn FnMut(&str) -> Result<String, String>, why: &str| {
        run(&new_window_script(esc))?;
        Ok(format!("opened a new window ({why})"))
    };
    let before = match run(SNAPSHOT).and_then(|output| Snapshot::parse(&output)) {
        Ok(Some(snapshot)) => snapshot,
        Ok(None) => return new_window(&mut run, "Terminal had no window to tab into"),
        Err(why) => return new_window(&mut run, &why),
    };
    if let Err(why) = request_tab() {
        return new_window(&mut run, &why);
    }

    let deadline = now() + Duration::from_millis(850);
    let mut candidate = None;
    loop {
        if let Ok(Some(after)) = run(SNAPSHOT).and_then(|output| Snapshot::parse(&output)) {
            if let Some(tty) = before.new_tab(&after) {
                // If we already saw a new TTY, never substitute a different one.
                if candidate.as_deref().is_some_and(|seen| seen != tty) {
                    break;
                }
                candidate = Some(tty.to_owned());
                // Only a deliberate NOT_READY means this call sent no command.
                // Propagate script errors without retrying an uncertain delivery.
                match run(&new_tab_script(
                    before.front,
                    after.front_tab_count(),
                    tty,
                    esc,
                ))?
                .as_str()
                {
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
    new_window(&mut run, "could not verify a new Terminal tab")
}

#[cfg(test)]
mod terminal_launch_tests {
    use super::*;
    use std::{cell::Cell, collections::VecDeque};

    const BEFORE: &str = "42\n42\t/dev/ttys001\n42\t/dev/ttys002\n51\t/dev/ttys100\n";
    const NEW_TAB: &str =
        "42\n42\t/dev/ttys099\n42\t/dev/ttys001\n42\t/dev/ttys002\n51\t/dev/ttys100\n";
    const CMD: &str = "rmux attach -t 'test target'";

    fn snapshot(s: &str) -> Snapshot {
        Snapshot::parse(s).unwrap().unwrap()
    }

    #[test]
    fn identify_new_tab_by_window_and_tty_not_position_or_selection() {
        let before = snapshot(BEFORE);
        assert_eq!(before.new_tab(&snapshot(NEW_TAB)), Some("/dev/ttys099"));
        assert_eq!(before.new_tab(&snapshot(BEFORE)), None);
        assert_eq!(
            before.new_tab(&snapshot(&NEW_TAB.replacen("42", "51", 1))),
            None
        );
        assert_eq!(
            before.new_tab(&snapshot(&format!("{NEW_TAB}42\t/dev/ttys098\n"))),
            None
        );
        assert_eq!(
            before.new_tab(&snapshot(
                &NEW_TAB.replace("42\t/dev/ttys099", "51\t/dev/ttys099")
            )),
            None
        );
        assert_eq!(
            before.new_tab(&snapshot(
                &NEW_TAB.replace("51\t/dev/ttys100", "42\t/dev/ttys100")
            )),
            None
        );
        assert_eq!(
            before.new_tab(&snapshot(&NEW_TAB.replace("42\t/dev/ttys001\n", ""))),
            None
        );
        assert!(Snapshot::parse("UNREADY").is_err());
        assert!(Snapshot::parse(&format!("{NEW_TAB}51\t/dev/ttys001")).is_err());
    }

    fn launch(
        expected: &[(&str, Result<&str, &str>)],
        helper: Result<(), &str>,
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
            || helper.map_err(str::to_owned),
            || time.get(),
            |_| time.set(time.get() + Duration::from_secs(1)),
        );
        assert!(expected.is_empty());
        reply
    }

    #[test]
    fn helper_success_without_a_new_tab_never_writes_into_an_old_tab() {
        let window = new_window_script(CMD);
        assert!(window.contains(&format!("do script \"{CMD}\"\n")));
        assert!(launch(
            &[
                (SNAPSHOT, Ok(BEFORE)),
                (SNAPSHOT, Ok(BEFORE)),
                (SNAPSHOT, Ok(BEFORE)),
                (&window, Ok(""))
            ],
            Ok(())
        )
        .unwrap()
        .contains("could not verify"));
    }

    #[test]
    fn helper_denial_or_no_windows_only_uses_targetless_new_window() {
        let window = new_window_script(CMD);
        assert!(launch(
            &[(SNAPSHOT, Ok(BEFORE)), (&window, Ok(""))],
            Err("helper denied")
        )
        .unwrap()
        .contains("helper denied"));
        assert!(launch(
            &[(SNAPSHOT, Ok("NONE")), (&window, Ok(""))],
            Err("helper should not matter")
        )
        .unwrap()
        .contains("no window"));
    }

    #[test]
    fn verified_target_uses_tty_filtered_object_and_never_retries_uncertain_delivery() {
        let tab = new_tab_script(42, 3, "/dev/ttys099", CMD);
        assert!(tab
            .contains("a reference to (first tab of window id 42 whose tty is \"/dev/ttys099\")"));
        assert!(tab.contains(&format!("do script \"{CMD}\" in launchTab")));
        assert!(launch(
            &[
                (SNAPSHOT, Ok(BEFORE)),
                (SNAPSHOT, Ok(NEW_TAB)),
                (&tab, Ok("OPENED"))
            ],
            Ok(())
        )
        .unwrap()
        .contains("new Terminal tab"));
        assert_eq!(
            launch(
                &[
                    (SNAPSHOT, Ok(BEFORE)),
                    (SNAPSHOT, Ok(NEW_TAB)),
                    (&tab, Err("lost reply"))
                ],
                Ok(())
            )
            .unwrap_err(),
            "lost reply"
        );
    }

    #[test]
    fn candidate_replaced_while_waiting_is_not_used() {
        let tab = new_tab_script(42, 3, "/dev/ttys099", CMD);
        let replaced = NEW_TAB.replace("ttys099", "ttys098");
        let window = new_window_script(CMD);
        assert!(launch(
            &[
                (SNAPSHOT, Ok(BEFORE)),
                (SNAPSHOT, Ok(NEW_TAB)),
                (&tab, Ok("NOT_READY")),
                (SNAPSHOT, Ok(&replaced)),
                (&window, Ok(""))
            ],
            Ok(())
        )
        .unwrap()
        .contains("new window"));
    }

    #[test]
    fn terminal_applescripts_compile_without_executing() {
        let tab = new_tab_script(
            42,
            3,
            "/dev/ttys099",
            &apple_escape(r#"pi '目录 "quote" \ test'"#),
        );
        let window = new_window_script(CMD);
        for (id, script) in [SNAPSHOT, &tab, &window].into_iter().enumerate() {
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
}
