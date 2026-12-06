//! What keeps an unexpected error from costing the user anything: a small error log, and the one way the app reads
//! and writes its own files. An error that reaches the top of the app is written to error.log and the app carries
//! on. A file is written next to itself as <name>.tmp first and only then swapped in, so a crash, a full disk or a
//! power cut mid-write leaves the old file whole instead of an empty one; a file that can't be written (read-only,
//! locked, no permission) is left as it is and the reason goes to the log.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use crate::clock;

/// Above this size the log keeps only its newest half.
pub const MAX_LOG: u64 = 256 * 1024;

/// The error log, and the saving that reports to it.
pub struct Guard {
    file: PathBuf,
    // The entry written last, and when: the same error over and over (a paint that fails every frame) is written
    // once a minute, not sixty times a second. The lock also keeps two threads' entries apart.
    last: Mutex<Option<(String, Instant)>>,
}

impl Guard {
    pub fn new(file: PathBuf) -> Guard {
        Guard {
            file,
            last: Mutex::new(None),
        }
    }

    /// Writes an error to the log: when, where it happened, and its details. Never panics.
    pub fn error(&self, place: &str, details: &str) {
        self.write(place, Some(details));
    }

    /// Writes a line of text to the log. Never panics.
    pub fn log(&self, what: &str) {
        self.write(what, None);
    }

    fn write(&self, place: &str, details: Option<&str>) {
        // A lock poisoned by a panic elsewhere must not cost the entry that reports the panic.
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let key = format!("{place}\n{}", details.unwrap_or(""));
        if last.as_ref().is_some_and(|(k, at)| *k == key && at.elapsed().as_secs() < 60) {
            return;
        }
        *last = Some((key, Instant::now()));
        let entry = format!(
            "{}  {place}\r\n{}\r\n",
            clock::now().to_seconds(),
            details.map(|d| format!("{d}\r\n")).unwrap_or_default()
        );
        let _ = append(&self.file, MAX_LOG, &entry); // nowhere left to report it
    }

    /// Saves lines as the C# app has always written its lists. False if it couldn't: the old file is untouched.
    // Why: .NET's File.WriteAllLines with Encoding.UTF8 starts with a byte order mark and ends every line with CR LF.
    pub fn save_lines(&self, path: &Path, lines: &[String]) -> bool {
        let mut text = String::from("\u{feff}");
        for line in lines {
            text.push_str(line);
            text.push_str("\r\n");
        }
        self.save(path, |tmp| fs::write(tmp, text))
    }

    /// Saves a short text (a .state file) as it is. False if it couldn't: the old file is untouched.
    #[allow(dead_code)] // until the engine saves its .state files
    pub fn save_text(&self, path: &Path, text: &str) -> bool {
        self.save(path, |tmp| fs::write(tmp, text))
    }

    fn save(&self, path: &Path, write: impl FnOnce(&Path) -> io::Result<()>) -> bool {
        // A file made read-only was made so on purpose: it is left alone, the same on every version of Windows.
        if fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().readonly()) {
            self.log(&format!("Not saved, the file is read-only: {}", path.display()));
            return false;
        }
        match swap(path, write) {
            Ok(()) => true,
            Err(e) => {
                self.error(&format!("Couldn't save {}", path.display()), &e.to_string());
                false
            }
        }
    }

    /// Deletes one of the app's files. True if it is gone (or never was); false, and logged, if it couldn't be.
    #[allow(dead_code)] // until the engine deletes its .state files
    pub fn delete(&self, path: &Path) -> bool {
        match fs::remove_file(path) {
            Ok(()) => true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => true,
            Err(e) => {
                self.error(&format!("Couldn't delete {}", path.display()), &e.to_string());
                false
            }
        }
    }
}

/// Adds text to the end of a log that is capped at max bytes, making its folder first.
pub fn append(file: &Path, max: u64, text: &str) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    cap(file, max)?;
    fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(file)?
        .write_all(text.as_bytes())
}

/// A file over max bytes keeps its newest half, from the start of a line.
pub fn cap(path: &Path, max: u64) -> io::Result<()> {
    if !fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > max) {
        return Ok(());
    }
    let all = fs::read(path)?;
    let half = all.len().saturating_sub((max / 2) as usize);
    let from = all[half..].iter().position(|&b| b == b'\n').map_or(all.len(), |i| half + i + 1);
    swap(path, |tmp| fs::write(tmp, &all[from..])) // not through save: that would log, from inside the log
}

/// Writes <path>.tmp, then puts it in the file's place in one step. If writing the .tmp fails, the file itself was
/// never opened. A .tmp left by a failure is removed when it can be (a folder of that name is not ours: it stays).
fn swap(path: &Path, write: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    let mut tmp = OsString::from(path);
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let result = write(&tmp).and_then(|()| fs::rename(&tmp, path));
    if result.is_err() && tmp.is_file() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// A text file's lines, as .NET's File.ReadAllLines reads them.
// Why: the C# app reads its lists with File.ReadAllLines, which drops a byte order mark (and reads UTF-16 when the
// mark says so, as old Notepad saved "Unicode"), turns bytes that aren't UTF-8 into U+FFFD, and ends a line at CR,
// LF or CR LF, with no empty line after the last line end.
pub fn read_lines(path: &Path) -> io::Result<Vec<String>> {
    let bytes = fs::read(path)?;
    let utf16 = |unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..].chunks_exact(2).map(|pair| unit([pair[0], pair[1]])).collect();
        String::from_utf16_lossy(&units)
    };
    let text = match bytes.as_slice() {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, ..] => utf16(u16::from_le_bytes),
        [0xFE, 0xFF, ..] => utf16(u16::from_be_bytes),
        all => String::from_utf8_lossy(all).into_owned(),
    };
    let mut lines: Vec<String> = text.replace("\r\n", "\n").split(['\r', '\n']).map(str::to_string).collect();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prop::{self, Gen};
    use crate::testkit::{starts_like, text_of, TempDir, SECONDS};

    /// A folder for the check, and an error log inside it.
    fn temp() -> (TempDir, Guard) {
        let dir = TempDir::new();
        let guard = Guard::new(dir.join("error.log"));
        (dir, guard)
    }

    fn lines(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// As .NET's File.WriteAllLines writes without an encoding: no byte order mark, CR LF after every line.
    fn write_lines(path: &Path, lines: &[String]) {
        fs::write(path, lines.iter().map(|l| format!("{l}\r\n")).collect::<String>()).unwrap();
    }

    fn set_read_only(path: &Path) -> fs::Permissions {
        let before = fs::metadata(path).unwrap().permissions();
        let mut read_only = before.clone();
        read_only.set_readonly(true);
        fs::set_permissions(path, read_only).unwrap();
        before
    }

    #[test]
    fn log_writes_an_error() {
        let (_dir, guard) = temp();
        guard.error("Flyout click", "InvalidOperation: first error\r\n   at Thrown");
        let log = text_of(&guard.file);
        assert!(log.contains("Flyout click"), "where it happened");
        assert!(log.contains("InvalidOperation: first error"), "the type and message");
        assert!(log.contains("Thrown"), "the stack");
        assert!(
            log.starts_with(&clock::now().year.to_string()) && starts_like(&log, SECONDS),
            "starts with the time"
        );
        assert!(
            log.ends_with("  Flyout click\r\nInvalidOperation: first error\r\n   at Thrown\r\n\r\n"),
            "the entry, then a blank line"
        );

        guard.error("Flyout click", "InvalidOperation: first error\r\n   at Thrown");
        assert_eq!(log, text_of(&guard.file), "the same error again at once is not written twice");
        guard.error("Timer", "second error");
        let both = text_of(&guard.file);
        assert!(
            both.contains("second error") && both.starts_with(&log),
            "another one is added after it"
        );
    }

    #[test]
    fn log_keeps_its_newest_half() {
        let (_dir, guard) = temp();
        let filler: Vec<String> = (0..20000).map(|i| format!("old line {i}")).collect(); // about 270 KB
        write_lines(&guard.file, &filler);
        assert!(fs::metadata(&guard.file).unwrap().len() > MAX_LOG, "the log starts over its limit");
        guard.error("Timer", "after the cut");
        let log = text_of(&guard.file);
        assert!(log.len() as u64 <= MAX_LOG / 2 + 2000, "cut to about half: {} bytes", log.len());
        assert!(log.contains("after the cut"), "the new entry is there");
        assert!(
            !log.contains("old line 0\r") && !log.contains("old line 0\n"),
            "the oldest lines went"
        );
        assert!(log.contains("old line 19999"), "the newest old lines stayed");
        assert!(log.starts_with("old line "), "it starts at the start of a line");
        assert!(!dir_has_tmp(&guard.file), "nothing is left beside it");
    }

    fn dir_has_tmp(file: &Path) -> bool {
        let mut tmp = OsString::from(file);
        tmp.push(".tmp");
        Path::new(&tmp).exists()
    }

    #[test]
    fn log_never_throws() {
        let (dir, _) = temp();
        fs::write(dir.join("file"), "").unwrap();
        let guard = Guard::new(dir.join("file").join("error.log")); // its folder is a file: it can't be written
        guard.error("Somewhere", "lost");
        guard.error("Somewhere", "(no details)");
        guard.log("Somewhere");
        assert!(dir.join("file").is_file(), "no panic, and the file in the way is left alone");
    }

    #[test]
    fn save_writes_and_replaces() {
        let (dir, guard) = temp();
        let path = dir.join("games.txt");
        assert!(guard.save_lines(&path, &lines(&["first"])), "a new file");
        assert_eq!(read_lines(&path).unwrap(), ["first"], "its content");
        assert!(guard.save_lines(&path, &lines(&["second", "third"])), "over an existing file");
        assert_eq!(read_lines(&path).unwrap().join("|"), "second|third", "the new content");
        assert_eq!(
            fs::read(&path).unwrap(),
            b"\xEF\xBB\xBFsecond\r\nthird\r\n",
            "byte for byte what .NET writes"
        );
        let state = dir.join("resolution.state");
        assert!(guard.save_text(&state, "a|1|2|3"), "a short text");
        assert_eq!(fs::read(&state).unwrap(), b"a|1|2|3", "its content");
        assert!(!dir_has_tmp(&path) && !dir_has_tmp(&state), "no .tmp left");
        assert!(!guard.file.exists(), "nothing logged");
    }

    #[test]
    fn save_leaves_a_read_only_file() {
        let (dir, guard) = temp();
        let path = dir.join("games.txt");
        write_lines(&path, &lines(&["-cs2.exe", "my own line"]));
        let before = set_read_only(&path);
        let saved = guard.save_lines(&path, &lines(&["something else"]));
        fs::set_permissions(&path, before).unwrap();
        assert!(!saved, "returns false");
        assert_eq!(
            read_lines(&path).unwrap().join("|"),
            "-cs2.exe|my own line",
            "the file is unchanged"
        );
        let log = text_of(&guard.file);
        assert!(
            log.contains("read-only") && log.contains(&path.display().to_string()),
            "the reason is logged"
        );
        assert!(!dir_has_tmp(&path), "no .tmp left");
    }

    #[test]
    fn save_keeps_the_old_file_if_the_temp_cant_be_written() {
        let (dir, guard) = temp();
        // The .tmp is a folder: nothing can be written there.
        let path = dir.join("resolutions.txt");
        write_lines(&path, &lines(&["cs2.exe 2368x1332", "# mine"]));
        fs::create_dir(dir.join("resolutions.txt.tmp")).unwrap();
        assert!(
            !guard.save_lines(&path, &lines(&["valorant.exe 1920x1080"])),
            "returns false when the .tmp is a folder"
        );
        assert_eq!(
            read_lines(&path).unwrap().join("|"),
            "cs2.exe 2368x1332|# mine",
            "the old content is intact"
        );
        assert!(dir.join("resolutions.txt.tmp").is_dir(), "the folder in its way is left alone");
        assert!(
            text_of(&guard.file).contains(&format!("Couldn't save {}", path.display())),
            "the failure is logged"
        );

        // The .tmp is held open by someone else. Only Windows refuses a second writer.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let path = dir.join("brightness.txt");
            write_lines(&path, &lines(&["cs2.exe 40"]));
            let held = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .share_mode(0)
                .open(dir.join("brightness.txt.tmp"));
            assert!(
                !guard.save_lines(&path, &lines(&["cs2.exe 80"])),
                "returns false when the .tmp is locked"
            );
            drop(held);
            assert_eq!(read_lines(&path).unwrap().join("|"), "cs2.exe 40", "the old content is intact");
        }
    }

    #[test]
    fn delete_files() {
        let (dir, guard) = temp();
        let path = dir.join("brightness.state");
        assert!(guard.delete(&path), "a file that isn't there");
        fs::write(&path, "x").unwrap();
        assert!(guard.delete(&path) && !path.exists(), "a file that is");
        assert!(!guard.file.exists(), "nothing logged");
    }

    // ---- .NET's way of reading lines (a check of this port's own) ----

    #[test]
    fn lines_read_as_dotnet_reads_them() {
        let (dir, _) = temp();
        let path = dir.join("list.txt");
        let read = |bytes: &[u8]| {
            fs::write(&path, bytes).unwrap();
            read_lines(&path).unwrap().join("|")
        };
        assert_eq!(
            read(b"\xEF\xBB\xBFa\r\nb\r\n"),
            "a|b",
            "the byte order mark is not part of the first line"
        );
        assert_eq!(
            read(b"a\nb\rc\r\n\r\nd"),
            "a|b|c||d",
            "CR, LF and CR LF each end a line; a last line needs no end"
        );
        assert_eq!(read(b""), "", "an empty file has no lines");
        assert_eq!(read_lines(&path).unwrap().len(), 0, "none at all");
        assert_eq!(read(b"\r\n"), "", "one empty line");
        assert_eq!(read_lines(&path).unwrap().len(), 1, "exactly one");
        assert_eq!(
            read(b"\xFF\xFEa\x00\r\x00\n\x00\xD7\x00"),
            "a|\u{d7}",
            "UTF-16 with its mark, as old Notepad saved Unicode"
        );
        assert_eq!(read(b"\xFE\xFF\x00a\x00\n\x00b"), "a|b", "big-endian too");
        assert_eq!(
            read(b"caf\xE9.exe"),
            "caf\u{fffd}.exe",
            "a byte that isn't UTF-8 becomes U+FFFD, the rest stays"
        );
    }

    // ---- saving the app's own files (tests\PropSafetyTests.cs) ----

    const LINE_CHARS: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789    ##x\u{d7}-.%@:\"'";

    fn prop_lines(g: &mut Gen) -> Vec<String> {
        g.list(0, 12, |x| x.text(LINE_CHARS, 0, 30))
    }

    #[derive(Debug)]
    struct Save {
        old: Option<Vec<String>>, // None: there is no file yet
        new: Vec<String>,
        kind: i64,
        fail_after: usize,
    }

    // A save used to write over the file itself, so a save that stopped half-way left a short or empty file. A save
    // now holds exactly what was to be saved, with nothing left beside it. (6140340)
    #[test]
    fn prop_safe_save_holds_exactly_what_was_saved() {
        let (dir, guard) = temp();
        let mut n = 0;
        prop::for_all(
            "a saved file reads back as what was saved, over any older content",
            60,
            |g| Save {
                old: if g.one_in(4) { None } else { Some(prop_lines(g)) },
                new: prop_lines(g),
                kind: g.int(0, 1),
                fail_after: 0,
            },
            |s| {
                n += 1;
                let path = dir.join(&format!("list{n}.txt"));
                if let Some(old) = &s.old {
                    write_lines(&path, old);
                }
                let text = s.new.join("\r\n");
                let saved = if s.kind == 0 {
                    guard.save_lines(&path, &s.new)
                } else {
                    guard.save_text(&path, &text)
                };
                if !saved {
                    return Some("the save reported failure".to_string());
                }
                if dir_has_tmp(&path) {
                    return Some("a .tmp was left beside it".to_string());
                }
                let same = if s.kind == 0 {
                    read_lines(&path).unwrap() == s.new
                } else {
                    fs::read(&path).unwrap() == text.as_bytes()
                };
                fs::remove_file(&path).unwrap();
                (!same).then(|| "it reads back differently".to_string())
            },
        );
    }

    // A save that fails – the disk fills up half-way, the file is read-only, something is in the way – leaves the
    // old file as it was, byte for byte, says so by returning false, and doesn't panic. (6140340)
    #[test]
    fn prop_safe_failed_save_leaves_the_old_file_whole() {
        let (dir, guard) = temp();
        let mut n = 0;
        prop::for_all(
            "a save that fails leaves the old file untouched and returns false",
            80,
            |g| {
                let mut s = Save {
                    old: if g.one_in(5) { None } else { Some(prop_lines(g)) },
                    new: prop_lines(g),
                    kind: g.pick(&[0, 0, 1, 2]),
                    fail_after: 0,
                };
                s.fail_after = g.int(0, s.new.len() as i64) as usize;
                if s.old.is_none() && s.kind == 2 {
                    s.kind = 0; // only a file that exists can be read-only
                }
                s
            },
            |s| {
                n += 1;
                let path = dir.join(&format!("list{n}.txt"));
                let tmp = dir.join(&format!("list{n}.txt.tmp"));
                if let Some(old) = &s.old {
                    write_lines(&path, old);
                }
                let before = s.old.as_ref().map(|_| fs::read(&path).unwrap());
                let saved = match s.kind {
                    // The disk fills up after some of the lines.
                    0 => guard.save(&path, |tmp| {
                        fs::write(tmp, s.new[..s.fail_after].join("\r\n"))?;
                        Err(io::Error::other("There is not enough space on the disk."))
                    }),
                    1 => {
                        fs::create_dir(&tmp).unwrap(); // the name the save writes to first is taken
                        guard.save_lines(&path, &s.new)
                    }
                    _ => {
                        let normal = set_read_only(&path);
                        let saved = guard.save_lines(&path, &s.new);
                        fs::set_permissions(&path, normal).unwrap();
                        saved
                    }
                };
                if saved {
                    return Some("the save reported success".to_string());
                }
                if s.kind == 1 && !tmp.is_dir() {
                    return Some("what was in the way was removed".to_string());
                }
                if s.kind != 1 && tmp.exists() {
                    return Some("a .tmp was left beside it".to_string());
                }
                let Some(before) = before else {
                    return path.exists().then(|| "a file appeared".to_string());
                };
                if !path.exists() {
                    return Some("the old file is gone".to_string());
                }
                let after = fs::read(&path).unwrap();
                fs::remove_file(&path).unwrap();
                (after != before).then(|| format!("the old file changed: {} bytes before, {} after", before.len(), after.len()))
            },
        );
    }

    // ---- the error log (tests\PropSafetyTests.cs) ----

    /// Lines of no regular length, at least `bytes` of them.
    fn filler(word: &str, bytes: usize) -> String {
        let mut text = String::with_capacity(bytes + 64);
        let mut i = 0;
        while text.len() < bytes {
            text.push_str(&format!("{word} {i}{}\r\n", ".".repeat(i % 7)));
            i += 1;
        }
        text
    }

    /// A whole line of the filler or the head of an entry: nothing that starts in the middle of one.
    fn whole_line(line: &str, case: usize) -> bool {
        let numbered =
            |rest: &str| rest.trim_end_matches('.').chars().all(|c| c.is_ascii_digit()) && rest.starts_with(|c: char| c.is_ascii_digit());
        line.is_empty()
            || line.strip_prefix("old line ").is_some_and(numbered)
            || line.strip_prefix("detail ").is_some_and(numbered)
            || (starts_like(line, &format!("{SECONDS}  PropSafe case {case} entry d"))
                && line.len() == format!("{SECONDS}  PropSafe case {case} entry d").len())
    }

    // error.log could grow without end. It is capped: over 256 KB it keeps its newest half, from the start of a
    // line, and the entry just written is always its last. The same error again at once is not written twice. (6140340)
    #[test]
    fn prop_safe_error_log_stays_capped() {
        let dir = TempDir::new();
        let max = MAX_LOG as i64;
        let mut n = 0;
        prop::for_all(
            "the error log never passes its cap by more than the entry just written, which is its last",
            16,
            |g| {
                let already = if g.bool() { g.int(max + 1, max * 2) } else { g.sized(0, max) }; // what is in the log already
                [already, g.int(0, 40000), g.int(0, 40000), g.int(0, 40000), g.int(1, 3)]
                // the entries' sizes, and how many
            },
            |x| {
                let id = n;
                n += 1;
                let guard = Guard::new(dir.join(&format!("error{id}.log")));
                let old = filler("old line", x[0] as usize);
                fs::write(&guard.file, &old).unwrap();
                let newest_old = &old[old[..old.len().saturating_sub(2)].rfind('\n').map_or(0, |i| i + 1)..];
                for j in 0..x[4] as usize {
                    let before = fs::metadata(&guard.file).unwrap().len();
                    let place = format!("PropSafe case {id} entry {j}");
                    let details = filler("detail", x[1 + j] as usize);
                    let details = details.trim_end();
                    let entry = (19 + 2 + place.len() + 2 + details.len() + 4) as u64;

                    guard.error(&place, details);
                    let size = fs::metadata(&guard.file).unwrap().len();
                    let log = text_of(&guard.file);
                    if !log.ends_with(&format!("  {place}\r\n{details}\r\n\r\n")) {
                        return Some(format!("entry {j} is not the last thing in the log"));
                    }
                    if size > MAX_LOG + entry {
                        return Some(format!("after entry {j} the log is {size} bytes"));
                    }
                    if before > MAX_LOG && size > MAX_LOG / 2 + entry {
                        return Some(format!("over its cap at {before} bytes, cut only to {size}"));
                    }
                    if before <= MAX_LOG && size != before + entry {
                        return Some(format!("under its cap at {before} bytes, yet {} bytes went", before + entry - size));
                    }
                    if j == 0 && !log.contains(newest_old) {
                        return Some("the newest of the older lines went".to_string());
                    }
                    let first = &log[..log.find("\r\n").unwrap()];
                    if !whole_line(first, id) {
                        return Some(format!(
                            "the log starts in the middle of a line: {:?}",
                            first.chars().take(40).collect::<String>()
                        ));
                    }

                    guard.error(&place, details);
                    if fs::metadata(&guard.file).unwrap().len() != size {
                        return Some("the same error again at once was written twice".to_string());
                    }
                }
                fs::remove_file(&guard.file).unwrap();
                None
            },
        );
    }

    // Writing to the error log must never be the next error: whatever is logged, and wherever the log can't be
    // written, nothing panics. (6140340)
    #[test]
    fn prop_safe_error_log_never_throws() {
        let dir = TempDir::new();
        let (blocker, folder) = (dir.join("blocker"), dir.join("folder"));
        fs::write(&blocker, "not a folder").unwrap();
        fs::create_dir(&folder).unwrap();
        let mut n = 0;
        prop::for_all_holds(
            "logging an error never throws",
            0,
            |g| {
                let text = g.text("abc \r\n\t\0\"\\/:*?<>|\u{e9}\u{d7}", 0, 40);
                (
                    text,
                    g.pick(&["here", "under a file", "a folder", "empty", "no path"]),
                    g.pick(&["error", "nothing", "text"]),
                )
            },
            |(text, place, kind)| {
                let guard = Guard::new(match *place {
                    "here" => dir.join("error.log"),
                    "under a file" => blocker.join("error.log"),
                    "a folder" => folder.clone(),
                    "empty" => PathBuf::new(),
                    _ => PathBuf::from("bad\0name"),
                });
                n += 1;
                let what = format!("{text}{n}");
                match *kind {
                    "error" => guard.error(&what, text),
                    "nothing" => guard.error(&what, "(no details)"),
                    _ => guard.log(&what),
                }
                true
            },
        );
        assert!(blocker.is_file() && folder.is_dir(), "what was in the way is left alone");
    }
}
