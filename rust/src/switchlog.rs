//! The switch log: what Display Switch did to the displays and why, one plain line per decision, in display.log.
//! When a game starts at the wrong size, the line that says why is in here. It only writes when something happens
//! (a game starts or closes, the display changes, HDR or a mode is switched), never on a timer, so an idle app
//! costs nothing. Like the error log (guard.rs) it is capped and never panics.
//!
//! A line reads: time, what happened, key=value pairs, and after "->" what was done about it.
//!   2026-11-27 12:03:04.512 apply game=cs2 display=\\.\DISPLAY1 want=2368x1332@240 current=2560x1440@240 -> applied
//!
//! A line is put together from pieces: `kv("game", "cs2")` for a pair, `then("applied")` for the outcome, and
//! `pairs(..)` for several pairs made elsewhere.
//!   log.write("apply", &[kv("game", "cs2"), kv("pid", 4120), then("applied")]);

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use crate::clock::{self, Stamp};
use crate::guard;

/// Above this size the log keeps only its newest half.
pub const MAX_LOG: u64 = 512 * 1024;

/// A value as one token: "-" for nothing, yes/no, numbers as they are, and text in quotes when it has a space in
/// it. A type of the app's own that the log should print (a display mode) gets a `From` of its own.
pub struct Val(String);

impl From<&str> for Val {
    fn from(text: &str) -> Val {
        let s = one_line(text);
        if s.is_empty() {
            Val("\"\"".to_string())
        } else if s.contains([' ', '"']) {
            Val(format!("\"{}\"", s.replace('"', "'")))
        } else {
            Val(s)
        }
    }
}

impl From<&String> for Val {
    fn from(text: &String) -> Val {
        text.as_str().into()
    }
}

impl From<bool> for Val {
    fn from(yes: bool) -> Val {
        Val(if yes { "yes" } else { "no" }.to_string())
    }
}

impl From<i32> for Val {
    fn from(n: i32) -> Val {
        Val(n.to_string())
    }
}

impl From<i64> for Val {
    fn from(n: i64) -> Val {
        Val(n.to_string())
    }
}

impl From<u32> for Val {
    fn from(n: u32) -> Val {
        Val(n.to_string())
    }
}

impl From<usize> for Val {
    fn from(n: usize) -> Val {
        Val(n.to_string())
    }
}

// Why: a decimal point whatever the PC's language, as .NET's invariant culture prints it. Rust prints the shortest
// digits that read back as the same number, .NET Framework at most 15 of them: 0.925 is "0.925" in both.
impl From<f64> for Val {
    fn from(n: f64) -> Val {
        Val(n.to_string())
    }
}

impl<T: Into<Val>> From<Option<T>> for Val {
    fn from(value: Option<T>) -> Val {
        value.map_or(Val("-".to_string()), Into::into)
    }
}

/// A display mode as the log prints it: "2368x1332@240".
#[allow(dead_code)] // until the engine has display modes
pub fn mode(width: i32, height: i32, hz: i32) -> Val {
    Val(format!("{width}x{height}@{hz}"))
}

/// A display path as the log prints it, desktop, signal and scaling: "2368x1332>2560x1440/centred(2)".
#[allow(dead_code)] // until the engine reads display paths
pub fn picture(source: (i32, i32), target: (i32, i32), scaling: i32) -> Val {
    Val(format!(
        "{}x{}>{}x{}/{}",
        source.0,
        source.1,
        target.0,
        target.1,
        scaling_name(scaling)
    ))
}

/// One pair of a line: `key=value`.
pub fn kv(key: &str, value: impl Into<Val>) -> String {
    format!("{}={}", one_line(key), value.into().0)
}

/// The outcome of a line, which goes last: words for a person, so it stays unquoted.
pub fn then(outcome: &str) -> String {
    format!("-> {}", one_line(outcome))
}

/// Several pieces as one, to hand to `write` among others ("current=… saved=…").
pub fn pairs(pieces: &[String]) -> String {
    pieces
        .iter()
        .filter(|p| !p.is_empty())
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" ")
}

/// The whole line, without its line end: "2026-11-27 12:03:04.512 apply game=cs2 -> applied".
pub fn line(at: Stamp, what: &str, pieces: &[String]) -> String {
    format!("{} {}", at.to_millis(), body(what, pieces))
}

fn body(what: &str, pieces: &[String]) -> String {
    let pairs = pairs(pieces);
    one_line(what) + if pairs.is_empty() { "" } else { " " } + &pairs
}

/// Line breaks and other control characters become spaces: one event, one line.
// Why: char::is_control is the Unicode category Cc, the same characters as .NET's char.IsControl.
fn one_line(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// DISPLAYCONFIG_SCALING in words: what Windows says the display path does with the desktop.
#[allow(dead_code)] // until the engine reads display paths
pub fn scaling_name(scaling: i32) -> String {
    match scaling {
        1 => "identity(1)".to_string(),
        2 => "centred(2)".to_string(),
        3 => "stretched(3)".to_string(),
        4 => "aspect(4)".to_string(),
        5 => "custom(5)".to_string(),
        128 => "preferred(128)".to_string(),
        _ => format!("scaling({scaling})"),
    }
}

/// The NVIDIA driver's scaling setting in words; -1 is "couldn't be read".
#[allow(dead_code)] // until the engine reads NVIDIA's scaling
pub fn nvidia_name(scaling: i32) -> String {
    match scaling {
        i32::MIN..=-1 => format!("unreadable({scaling})"),
        2 => "full-screen(2)".to_string(),
        3 => "no-scaling(3)".to_string(),
        7 => "balanced-no-scaling(7)".to_string(),
        _ => format!("nvidia({scaling})"),
    }
}

/// What ChangeDisplaySettingsEx answered, in words.
#[allow(dead_code)] // until the engine sets display modes
pub fn cds_name(code: i32) -> String {
    match code {
        0 => "ok(0)".to_string(),
        1 => "restart-needed(1)".to_string(),
        -1 => "failed(-1)".to_string(),
        -2 => "bad-mode(-2)".to_string(),
        -3 => "not-updated(-3)".to_string(),
        -4 => "bad-flags(-4)".to_string(),
        -5 => "bad-param(-5)".to_string(),
        -6 => "bad-dualview(-6)".to_string(),
        _ => format!("code({code})"),
    }
}

/// display.log.
pub struct SwitchLog {
    file: PathBuf,
    // What `periodic` wrote last under each key, and when. The lock also keeps lines from several threads whole.
    last_of: Mutex<HashMap<String, (String, Instant)>>,
}

impl SwitchLog {
    pub fn new(file: PathBuf) -> SwitchLog {
        SwitchLog {
            file,
            last_of: Mutex::new(HashMap::new()),
        }
    }

    /// Writes one line: the time, what happened, then the pieces. Never panics, from any thread.
    pub fn write(&self, what: &str, pieces: &[String]) {
        let _lock = self.last_of.lock().unwrap_or_else(PoisonError::into_inner);
        self.append(&line(clock::now(), what, pieces));
    }

    /// For something that can come round again and again (a switch retried by the once-a-second scan): the same
    /// line under the same key is written once a minute, a different one at once. Never panics.
    #[allow(dead_code)] // until the engine retries a switch
    pub fn periodic(&self, key: &str, what: &str, pieces: &[String]) {
        let body = body(what, pieces);
        let mut last_of = self.last_of.lock().unwrap_or_else(PoisonError::into_inner);
        if last_of
            .get(key)
            .is_some_and(|(last, at)| *last == body && at.elapsed().as_secs() < 60)
        {
            return;
        }
        if last_of.len() > 64 {
            last_of.clear();
        }
        last_of.insert(key.to_string(), (body.clone(), Instant::now()));
        self.append(&format!("{} {body}", clock::now().to_millis()));
    }

    fn append(&self, line: &str) {
        // A log that can't be written must never cost a switch.
        let _ = guard::append(&self.file, MAX_LOG, &format!("{line}\r\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prop::{self, WORD};
    use crate::testkit::{starts_like, text_of, TempDir, MILLIS};
    use std::fs;
    use std::path::Path;

    const AT: Stamp = Stamp {
        year: 2026,
        month: 11,
        day: 27,
        hour: 12,
        minute: 3,
        second: 4,
        millis: 512,
    };
    const NOTHING: Option<&str> = None;

    fn lines_of(file: &Path) -> Vec<String> {
        text_of(file).split("\r\n").filter(|l| !l.is_empty()).map(str::to_string).collect()
    }

    /// The line after its time, if it starts with one.
    fn after_time(line: &str) -> Option<&str> {
        (starts_like(line, MILLIS) && line[MILLIS.len()..].starts_with(' ')).then(|| &line[MILLIS.len() + 1..])
    }

    #[test]
    fn switch_log_line_format() {
        assert_eq!(
            r"2026-11-27 12:03:04.512 apply game=cs2 display=\\.\DISPLAY1 want=2368x1332@240 area=- current=2560x1440@240 -> applied (1:1, centred)",
            line(
                AT,
                "apply",
                &[
                    kv("game", "cs2"),
                    kv("display", r"\\.\DISPLAY1"),
                    kv("want", mode(2368, 1332, 240)),
                    kv("area", NOTHING),
                    kv("current", mode(2560, 1440, 240)),
                    then("applied (1:1, centred)")
                ]
            ),
            "time to the millisecond, what, pairs, then the outcome in words"
        );
        assert_eq!(
            "2026-11-27 12:03:04.512 grace-fire",
            line(AT, "grace-fire", &[]),
            "no pairs: just what happened"
        );
        let early = Stamp {
            year: 2026,
            month: 1,
            day: 2,
            hour: 3,
            minute: 4,
            second: 5,
            millis: 6,
        };
        assert_eq!("2026-01-02 03:04:05.006 x", line(early, "x", &[]), "the time is padded");
        assert_eq!(
            "2026-11-27 12:03:04.512 scan-detected pid=4120 exe=cs2 ageMs=812 profiled=yes hdrListed=no",
            line(
                AT,
                "scan-detected",
                &[
                    kv("pid", 4120),
                    kv("exe", "cs2"),
                    kv("ageMs", 812i64),
                    kv("profiled", true),
                    kv("hdrListed", false)
                ]
            ),
            "numbers as they are, yes and no"
        );
        assert_eq!(
            "2026-11-27 12:03:04.512 hint text=\"No 2368 \u{d7} 1332 at 240 Hz for 'CS 2'.\"",
            line(AT, "hint", &[kv("text", "No 2368 \u{d7} 1332 at 240 Hz for \"CS 2\".")]),
            "text with spaces is quoted, its quotes made single"
        );
        assert_eq!(
            "2026-11-27 12:03:04.512 a b=\"two lines\" c=\"\"",
            line(AT, "a", &[kv("b", "two\nlines"), kv("c", "")]),
            "a line break becomes a space: one event, one line"
        );
        assert_eq!(
            "2026-11-27 12:03:04.512 a b=-",
            line(AT, "a", &[kv("b", NOTHING)]),
            "a key without a value"
        );
        assert_eq!(
            "2026-11-27 12:03:04.512 a ratio=0.925",
            line(AT, "a", &[kv("ratio", 0.925)]),
            "a decimal point whatever the PC's language"
        );
        assert_eq!(
            "2026-11-27 12:03:04.512 display-changed current=2560x1440@240 saved=- inOurMode=no -> nothing to do",
            line(
                AT,
                "display-changed",
                &[
                    pairs(&[kv("current", mode(2560, 1440, 240)), kv("saved", NOTHING)]),
                    kv("inOurMode", false),
                    then("nothing to do")
                ]
            ),
            "pairs put together elsewhere go in as they are"
        );
        // The C# check's "an outcome with nothing in it" (a null outcome) can't be written here: an outcome is a &str.
        assert_eq!("2026-11-27 12:03:04.512 a -> ", line(AT, "a", &[then("")]), "an empty outcome");
        assert_eq!("2026-11-27 12:03:04.512 a", line(AT, "a", &[pairs(&[])]), "no list at all");
    }

    #[test]
    fn switch_log_values() {
        assert_eq!("-", Val::from(NOTHING).0, "nothing");
        assert_eq!("1776x1332@144", mode(1776, 1332, 144).0, "a mode");
        assert_eq!(
            "2368x1332>2560x1440/centred(2)",
            picture((2368, 1332), (2560, 1440), 2).0,
            "a display path: desktop, signal, scaling"
        );
        assert_eq!(
            "2368x1332>2368x1332/identity(1)",
            picture((2368, 1332), (2368, 1332), 1).0,
            "the monitor scales: the signal shrank"
        );
        assert_eq!("stretched(3)", scaling_name(3), "Windows' scaling in words");
        assert_eq!("scaling(64)", scaling_name(64), "one it has no word for");
        assert_eq!("no-scaling(3)", nvidia_name(3), "NVIDIA's No scaling");
        assert_eq!("full-screen(2)", nvidia_name(2), "NVIDIA's Full screen");
        assert_eq!("unreadable(-1)", nvidia_name(-1), "no NVIDIA driver, or an error");
        assert_eq!("nvidia(5)", nvidia_name(5), "another NVIDIA setting");
        assert_eq!("bad-mode(-2)", cds_name(-2), "Windows refused the mode");
        assert_eq!("ok(0)", cds_name(0), "Windows took the mode");
        assert_eq!("code(-9)", cds_name(-9), "an answer it has no word for");
    }

    #[test]
    fn switch_log_writes_whole_lines() {
        let dir = TempDir::new();
        let log = SwitchLog::new(dir.join("display.log"));
        assert_eq!(0, lines_of(&log.file).len(), "nothing yet");
        log.write("apply", &[kv("game", "cs2"), then("skipped (paused)")]);
        log.write("apply", &[kv("game", "cs2"), then("skipped (paused)")]);
        let lines = lines_of(&log.file);
        assert_eq!(2, lines.len(), "every event is written, the same one twice too");
        assert_eq!(
            after_time(&lines[0]),
            Some("apply game=cs2 -> skipped (paused)"),
            "a line as it is in the file: {}",
            lines[0]
        );
        assert!(text_of(&log.file).ends_with("\r\n"), "each line ends, so Notepad shows them apart");

        log.periodic("k", "hdr-on", &[kv("display", "D1"), then("failed")]);
        log.periodic("k", "hdr-on", &[kv("display", "D1"), then("failed")]);
        assert_eq!(
            3,
            lines_of(&log.file).len(),
            "something retried every second is written once a minute"
        );
        log.periodic("k", "hdr-on", &[kv("display", "D1"), then("on")]);
        log.periodic("other", "hdr-on", &[kv("display", "D1"), then("on")]);
        assert_eq!(5, lines_of(&log.file).len(), "… a different outcome, or another key, at once");
    }

    #[test]
    fn switch_log_keeps_its_newest_half() {
        let dir = TempDir::new();
        let log = SwitchLog::new(dir.join("display.log"));
        let filler: String = (0..40000).map(|i| format!("old line {i}\r\n")).collect(); // about 570 KB
        fs::write(&log.file, filler).unwrap();
        assert!(fs::metadata(&log.file).unwrap().len() > MAX_LOG, "the log is over its limit");
        log.write("revert", &[then("put back to the saved mode")]);
        let size = fs::metadata(&log.file).unwrap().len();
        assert!(size <= MAX_LOG / 2 + 200, "cut to its newest half: {size} bytes");
        let lines = lines_of(&log.file);
        assert!(lines[0].starts_with("old line "), "it starts at the start of a line: {}", lines[0]);
        assert_eq!("old line 39999", lines[lines.len() - 2], "the newest old line is kept");
        assert!(
            lines[lines.len() - 1].ends_with("revert -> put back to the saved mode"),
            "the new line is the last"
        );
        assert!(!dir.join("display.log.tmp").exists(), "nothing is left beside it");

        // Many more lines than fit: it never grows past its limit by more than a line.
        let pad = "x".repeat(1000);
        for i in 0..1200 {
            log.write("fill", &[kv("n", i), kv("pad", &pad)]);
        }
        assert!(
            fs::metadata(&log.file).unwrap().len() <= MAX_LOG + 1100,
            "still capped after 1.2 MB of lines"
        );
        let lines = lines_of(&log.file);
        assert!(
            lines[lines.len() - 1].contains(" fill n=1199 "),
            "the last line written is the last in the file"
        );
        assert!(
            lines.iter().all(|l| l.contains(" fill n=") && l.ends_with(&pad)),
            "only whole lines are left"
        );
    }

    #[test]
    fn switch_log_never_throws() {
        let dir = TempDir::new();
        // A file where the folder should be: the log can't be created.
        let blocker = dir.join("blocker");
        fs::write(&blocker, "not a folder").unwrap();
        let log = SwitchLog::new(blocker.join("display.log"));
        log.write("apply", &[kv("game", "cs2")]);
        log.periodic("k", "apply", &[kv("game", "cs2")]);
        assert!(!log.file.exists(), "an unwritable path: nothing written, nothing thrown");

        // The log's own name taken by a folder.
        let log = SwitchLog::new(dir.join("taken"));
        fs::create_dir(&log.file).unwrap();
        log.write("apply", &[kv("game", "cs2")]);
        assert!(log.file.is_dir(), "a folder in its place: left alone, nothing thrown");

        // A path that is no path, and none at all.
        let log = SwitchLog::new(PathBuf::from("bad\0name"));
        log.write("apply", &[kv("game", "cs2")]);
        let log = SwitchLog::new(PathBuf::new());
        log.write("apply", &[kv("game", "cs2")]);
        log.periodic("k2", "apply", &[kv("game", "cs2")]);

        // Odd things to write. (The C# check's nulls and its value whose ToString throws have no like here.)
        let log = SwitchLog::new(dir.join("display.log"));
        log.write("", &[]);
        log.write("", &[String::new()]);
        log.write("odd", &[kv("", NOTHING), kv("key", NOTHING)]);
        log.periodic("", "odd\r\nthing", &[kv("a\nb", "c\u{85}d")]);
        assert_eq!(
            "",
            pairs(&[String::new(), String::new()]),
            "pairs with nothing in them are left out"
        );
        assert_eq!(4, lines_of(&log.file).len(), "the lines that could be written were");
        assert!(
            lines_of(&log.file).iter().all(|l| !l.contains('\n') && !l.contains('\r')),
            "… one line each"
        );
    }

    /// Writes from several threads at once, then checks every line is whole, there once, and in its thread's order.
    fn from_threads(log: &SwitchLog, threads: usize, each: usize, pad: &str) -> Option<String> {
        let go = std::sync::Barrier::new(threads);
        std::thread::scope(|s| {
            for t in 0..threads {
                let go = &go;
                s.spawn(move || {
                    go.wait();
                    for i in 0..each {
                        log.write(
                            "smoke",
                            &[kv("thread", t), kv("n", i), kv("pad", pad), then(&format!("done {t}/{i}"))],
                        );
                    }
                });
            }
        });
        let mut next = vec![0; threads];
        for l in lines_of(&log.file) {
            let whole = (|| {
                let (t, rest) = after_time(&l)?.strip_prefix("smoke thread=")?.split_once(" n=")?;
                let (i, rest) = rest.split_once(' ')?;
                let (t, i): (usize, usize) = (t.parse().ok()?, i.parse().ok()?);
                let pad = if pad.is_empty() { "\"\"" } else { pad };
                (rest == format!("pad={pad} -> done {t}/{i}")).then_some((t, i))
            })();
            let Some((t, i)) = whole else {
                return Some(format!("not a whole line: {:?}", l.chars().take(80).collect::<String>()));
            };
            if t >= threads || next[t] != i {
                return Some(format!("thread {t}'s line {i} is out of place"));
            }
            next[t] += 1;
        }
        (!next.iter().all(|&c| c == each)).then(|| format!("lines are missing: {next:?} of {each} each"))
    }

    #[test]
    fn switch_log_from_many_threads() {
        let dir = TempDir::new();
        let log = SwitchLog::new(dir.join("display.log"));
        assert_eq!(None, from_threads(&log, 8, 150, &"p".repeat(300)));
        assert_eq!(8 * 150, lines_of(&log.file).len(), "every line is there");
    }

    // ---- tests\PropSafetyTests.cs ----

    const NASTY: &str = "abcXYZ019  \"\"'=\r\n\t\0\u{85}\u{1b}-_/\\:>\u{d7}\u{e9}";

    #[derive(Debug)]
    enum Value {
        Nothing,
        Bool(bool),
        Int(i32),
        Double(f64),
        Mode(i32, i32, i32),
        Text(String),
    }

    #[derive(Debug)]
    struct LogLine {
        what: String,
        outcome: Option<String>,
        pairs: Vec<(String, Value)>,
    }

    /// A line's words: split at spaces, except inside quotes.
    fn tokens(s: &str) -> Vec<String> {
        let (mut tokens, mut word, mut quoted) = (Vec::new(), String::new(), false);
        for c in s.chars() {
            if c == '"' {
                quoted = !quoted;
            }
            if c == ' ' && !quoted {
                tokens.push(std::mem::take(&mut word));
            } else {
                word.push(c);
            }
        }
        tokens.push(word);
        tokens
    }

    // One event is one line of name=value pairs. A value with a line break, a quote or a space in it (a game's
    // name, a hint, an error text) can't break that: no line break gets into a line, and each pair stays one word. (eb6b956)
    #[test]
    fn prop_safe_switch_log_line_stays_one_line() {
        prop::for_all(
            "whatever is logged, a switch log line is one line with one word per pair",
            0,
            |g| {
                let what = g.text(&format!("{WORD}-"), 1, 12);
                let has_outcome = g.bool();
                // The C# check also tries a null outcome, which prints as "-"; here an outcome is always text.
                let outcome = if g.one_in(6) { "-".to_string() } else { g.text(NASTY, 0, 30) };
                let pairs = (0..g.sized(0, 6))
                    .map(|_| {
                        let key = g.text(WORD, 1, 8);
                        let value = match g.int(0, 7) {
                            0 => Value::Nothing,
                            1 => Value::Bool(g.bool()),
                            2 => Value::Int(g.int(-5000, 5000) as i32),
                            3 => Value::Double(g.double(-10.0, 10.0)),
                            4 => Value::Mode(g.int(320, 7680) as i32, g.int(200, 4320) as i32, g.int(24, 500) as i32),
                            5 => Value::Text(g.text(&format!("{WORD}\\.-"), 1, 12)),
                            _ => Value::Text(g.text(NASTY, 0, 30)),
                        };
                        (key, value)
                    })
                    .collect();
                LogLine {
                    what,
                    outcome: has_outcome.then_some(outcome),
                    pairs,
                }
            },
            |l| {
                let mut pieces: Vec<String> = l
                    .pairs
                    .iter()
                    .map(|(key, value)| match value {
                        Value::Nothing => kv(key, NOTHING),
                        Value::Bool(b) => kv(key, *b),
                        Value::Int(n) => kv(key, *n),
                        Value::Double(n) => kv(key, *n),
                        Value::Mode(w, h, hz) => kv(key, mode(*w, *h, *hz)),
                        Value::Text(s) => kv(key, s),
                    })
                    .collect();
                pieces.extend(l.outcome.as_deref().map(then));
                let line = line(AT, &l.what, &pieces);

                if line.chars().any(char::is_control) {
                    return Some(format!("a control character got into the line: {line:?}"));
                }
                let Some(mut rest) = line.strip_prefix(&format!("2026-11-27 12:03:04.512 {}", l.what)) else {
                    return Some(format!("it doesn't start with the time and what happened: {line:?}"));
                };
                if let Some(outcome) = &l.outcome {
                    let Some(before) = rest.strip_suffix(&format!(" -> {}", one_line(outcome))) else {
                        return Some(format!("the outcome is not at the end as written: {line:?}"));
                    };
                    rest = before;
                }
                if !rest.is_empty() && !rest.starts_with(' ') {
                    return Some(format!("no space after what happened: {line:?}"));
                }
                let words = if rest.is_empty() { Vec::new() } else { tokens(&rest[1..]) };
                if words.len() != l.pairs.len() {
                    return Some(format!("{} pairs came out as {} words: {line:?}", l.pairs.len(), words.len()));
                }
                for (i, (word, (key, value))) in words.iter().zip(&l.pairs).enumerate() {
                    let Some(written) = word.strip_prefix(&format!("{key}=")).filter(|v| !v.is_empty()) else {
                        return Some(format!("pair {i} reads {word:?}"));
                    };
                    let plain = match value {
                        Value::Nothing => Some("-".to_string()),
                        Value::Bool(b) => Some(if *b { "yes" } else { "no" }.to_string()),
                        Value::Int(n) => Some(n.to_string()),
                        Value::Text(s) if !s.is_empty() && !s.chars().any(|c| c == ' ' || c == '"' || c.is_control()) => Some(s.clone()),
                        _ => None,
                    };
                    if plain.as_deref().is_some_and(|p| p != written) {
                        return Some(format!("pair {i} should read {plain:?} but reads {written:?}"));
                    }
                }
                None
            },
        );
    }

    /// Which line of the property below this is: an old one and its number, or a new one and its number.
    fn logged(l: &str) -> Option<(bool, usize)> {
        let rest = after_time(l)?;
        if let Some(n) = rest.strip_prefix("old n=") {
            return Some((true, n.parse().ok()?));
        }
        let (n, rest) = rest.strip_prefix("propsafe case=")?.split_once(" n=")?.1.split_once(" pad=")?;
        let done = rest.rsplit_once(" -> done ")?.1;
        (n == done).then_some((false, n.parse().ok()?))
    }

    // display.log is capped like the error log: over 512 KB it keeps its newest half. Whatever is written and
    // however full it is, the file holds only whole lines, in the order written, the last one written last. (eb6b956)
    #[test]
    fn prop_safe_switch_log_file_holds_whole_lines() {
        let dir = TempDir::new();
        let max = MAX_LOG as i64;
        let mut n = 0;
        prop::for_all(
            "the switch log holds only whole lines, the newest last, and stays under its cap",
            30,
            |g| {
                let already = if g.one_in(3) {
                    g.int(max + 1, max + 200_000)
                } else {
                    g.sized(0, 60000)
                }; // what is in the log already
                (
                    already as usize,
                    g.list(1, 12, |x| {
                        let longest = if x.one_in(8) { 3000 } else { 200 };
                        x.text(NASTY, 0, longest)
                    }),
                )
            },
            |(already, new)| {
                let id = n;
                n += 1;
                let log = SwitchLog::new(dir.join(&format!("display{id}.log")));
                let (mut old, mut old_lines) = (String::new(), 0);
                while old.len() < *already {
                    old.push_str(&format!("2026-01-01 00:00:00.000 old n={old_lines}\r\n"));
                    old_lines += 1;
                }
                fs::write(&log.file, &old).unwrap();

                for (j, pad) in new.iter().enumerate() {
                    let before = fs::metadata(&log.file).unwrap().len();
                    log.write(
                        "propsafe",
                        &[kv("case", id), kv("n", j), kv("pad", pad), then(&format!("done {j}"))],
                    );
                    let size = fs::metadata(&log.file).unwrap().len();
                    let line = 80 + 3 * pad.chars().count() as u64;
                    if size > MAX_LOG + line {
                        return Some(format!("after line {j} the log is {size} bytes"));
                    }
                    if before > MAX_LOG && size > MAX_LOG / 2 + line {
                        return Some(format!("over its cap at {before} bytes, cut only to {size}"));
                    }
                    if before <= MAX_LOG && size <= before {
                        return Some(format!("under its cap, yet line {j} added nothing"));
                    }
                }

                let text = text_of(&log.file);
                let Some(text) = text.strip_suffix("\r\n") else {
                    return Some("the last line has no end".to_string());
                };
                let lines: Vec<&str> = text.split("\r\n").collect();
                let (mut want_old, mut want_new) = (None, 0);
                for l in &lines {
                    match logged(l).filter(|_| !l.contains(['\r', '\n'])) {
                        None => return Some(format!("not a whole line: {:?}", l.chars().take(80).collect::<String>())),
                        Some((true, i)) => {
                            if want_new > 0 || want_old.is_some_and(|w| w != i) {
                                return Some(format!("old line {i} is out of place"));
                            }
                            want_old = Some(i + 1);
                        }
                        Some((false, i)) => {
                            if i != want_new {
                                return Some(format!("line {want_new} is missing or out of place"));
                            }
                            want_new += 1;
                        }
                    }
                }
                if want_new != new.len() {
                    return Some(format!("only {want_new} of the {} lines written are there", new.len()));
                }
                if *already as u64 <= MAX_LOG && want_old.is_some_and(|w| w != old_lines) {
                    return Some("the newest of the older lines went".to_string());
                }
                if *already as u64 <= MAX_LOG && (old.len() + 14000 * new.len()) as u64 <= MAX_LOG && lines.len() != old_lines + new.len() {
                    return Some(format!("nothing had to go, yet {} lines went", old_lines + new.len() - lines.len()));
                }
                fs::remove_file(&log.file).unwrap();
                None
            },
        );
    }

    // The log is written from the UI thread, the scan and the watchers at once: every line still comes out whole,
    // once, and each thread's lines in the order it wrote them. (eb6b956)
    #[test]
    fn prop_safe_switch_log_from_any_threads() {
        let dir = TempDir::new();
        let mut n = 0;
        prop::for_all(
            "lines written from several threads at once all arrive whole",
            8,
            |g| [g.int(2, 6) as usize, g.int(5, 30) as usize, g.int(0, 400) as usize],
            |x| {
                n += 1;
                from_threads(&SwitchLog::new(dir.join(&format!("display{n}.log"))), x[0], x[1], &"p".repeat(x[2]))
            },
        );
    }
}
