//! games.txt: the games HDR turns on for, one exe per line, with a note after # and a - in front of the ones
//! that must never switch. The app writes the file on its first run and reads it again whenever it is saved.

use std::collections::HashMap;
use std::io;
use std::path::Path;

use crate::guard::{self, Guard};

/// The list as it is in memory. Names are as `normalize` leaves them: lower case, no path, no ".exe".
#[derive(Default, Debug, PartialEq)]
pub struct Games {
    /// In the order the file names them: the file is written back sorted by note, and games whose notes are the
    /// same keep this order, as they do in the C# app.
    pub games: Vec<String>,
    /// "-name.exe" lines: never switch, never added again by a scan.
    pub excluded: Vec<String>,
    /// name → the note shown in the list ("Steam: Cyberpunk 2077").
    pub labels: HashMap<String, String>,
}

/// "C:\Games\Cyberpunk2077.exe" → "cyberpunk2077" (the form a running process's name has). None for no name.
// Why, each a .NET rule the C# app's Proc.Normalize relies on:
// - Trim() takes Unicode white space off both ends, as str::trim does.
// - Path.GetFileName keeps what follows the last \, / or :, and refuses (so: no name) a path with a character
//   Windows doesn't allow in one: " < > | or a control character.
// - ToLowerInvariant changes one character into one character; where Unicode's lower case is several, it stays.
pub fn normalize(s: &str) -> Option<String> {
    let s = s.trim().trim_matches('"');
    if s.contains(|c: char| matches!(c, '"' | '<' | '>' | '|') || u32::from(c) < 32) {
        return None;
    }
    let file = s.rsplit(['\\', '/', ':']).next().unwrap_or(s);
    let lower: String = file.chars().map(one_to_one(char::to_lowercase)).collect();
    let name = lower.strip_suffix(".exe").unwrap_or(&lower);
    (!name.is_empty()).then(|| name.to_string())
}

/// A case change that keeps one character one character, as .NET's invariant culture does.
fn one_to_one<I: Iterator<Item = char>>(change: fn(char) -> I) -> impl Fn(char) -> char {
    move |c| {
        let mut changed = change(c);
        match (changed.next(), changed.next()) {
            (Some(one), None) => one,
            _ => c,
        }
    }
}

/// A running program's file name as the lists hold it: "Game.exe" → "game".
pub fn lowered(exe: &str) -> String {
    let lower = lower(exe);
    lower.strip_suffix(".exe").map(str::to_string).unwrap_or(lower)
}

/// Lower case, one character for one, as .NET's ToLowerInvariant.
pub fn lower(s: &str) -> String {
    s.chars().map(one_to_one(char::to_lowercase)).collect()
}

/// The key of .NET's StringComparer.OrdinalIgnoreCase: the text in upper case, compared UTF-16 unit by unit.
pub fn ignore_case(s: &str) -> Vec<u16> {
    let upper: String = s.chars().map(one_to_one(char::to_uppercase)).collect();
    upper.encode_utf16().collect()
}

impl Games {
    /// Reads the lines of games.txt. A game that is both listed and excluded is excluded.
    pub fn parse(lines: &[String]) -> Games {
        let mut list = Games::default();
        for raw in lines {
            let (line, label) = match raw.split_once('#') {
                Some((line, label)) => (line.trim(), label.trim()),
                None => (raw.trim(), ""),
            };
            let off = line.starts_with('-');
            let Some(name) = normalize(if off { &line[1..] } else { line }) else {
                continue;
            };
            let into = if off { &mut list.excluded } else { &mut list.games };
            if !into.contains(&name) {
                into.push(name.clone());
            }
            if !label.is_empty() {
                list.labels.insert(name, label.to_string());
            }
        }
        let Games { games, excluded, .. } = &mut list;
        games.retain(|g| !excluded.contains(g));
        list
    }

    /// Reads the file again, writing it first if it isn't there. A file that can't be read just now (it is being
    /// saved) leaves the list as it was: the next change to the file reads it again.
    pub fn load(&mut self, file: &Path, guard: &Guard) {
        if !file.is_file() {
            self.save(file, guard);
        }
        if let Some(lines) = read_list(file, guard) {
            *self = Games::parse(&lines);
        }
    }

    /// Writes the file. False if it couldn't be (read-only, locked): the file is untouched and the reason logged.
    pub fn save(&self, file: &Path, guard: &Guard) -> bool {
        guard.save_lines(file, &self.lines())
    }

    /// The file's lines: the explanation, the games by note, then the ones that never switch.
    pub fn lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = [
            "# Display Switch - HDR turns on while one of these runs. One exe per line; text after # is just a note.",
            "# Games are found automatically (Steam, Epic, GOG, Ubisoft, EA, Battle.net, Riot, Rockstar, Xbox, and game folders on your drives).",
            "# Missing one? Add its exe on a new line. Changes apply as soon as you save.",
            "# To stop a game switching HDR, put a - in front of it (deleting the line lets the next scan add it again).",
            "",
        ]
        .map(str::to_string)
        .into();
        lines.extend(self.sorted(&self.games).map(|g| self.line(g, false)));
        if !self.excluded.is_empty() {
            lines.push(String::new());
            lines.push("# Never switch HDR for these:".to_string());
            lines.extend(self.sorted(&self.excluded).map(|g| self.line(g, true)));
        }
        lines
    }

    /// By note, or by name without one. Why: .NET's OrderBy is a stable sort, and so is sort_by_cached_key.
    fn sorted<'a>(&self, names: &'a [String]) -> impl Iterator<Item = &'a String> {
        let mut sorted: Vec<&String> = names.iter().collect();
        sorted.sort_by_cached_key(|name| ignore_case(self.label(name).unwrap_or(name)));
        sorted.into_iter()
    }

    fn label(&self, name: &str) -> Option<&str> {
        self.labels.get(name).map(String::as_str).filter(|l| !l.is_empty())
    }

    /// "cs2.exe" or "-cs2.exe", and its note from column 36 on. Why: .NET's PadRight counts UTF-16 units.
    fn line(&self, name: &str, off: bool) -> String {
        let line = format!("{}{name}.exe", if off { "-" } else { "" });
        match self.label(name) {
            Some(label) => format!(
                "{line}{} # {label}",
                " ".repeat(35usize.saturating_sub(line.encode_utf16().count()))
            ),
            None => line,
        }
    }
}

/// One of the app's lists, as the C# app reads them. None if it can't be read just now (it is being saved): the
/// next change to the file reads it again.
pub fn read_list(file: &Path, guard: &Guard) -> Option<Vec<String>> {
    match guard::read_lines(file) {
        Ok(lines) => Some(lines),
        // Why: the C# app logs "access denied" and stays quiet about a file that is busy. Rust files a sharing
        // violation (Windows error 32) under neither or under PermissionDenied, depending on its version.
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied && e.raw_os_error() != Some(32) => {
            guard.error(&format!("Couldn't read {}", file.display()), &e.to_string());
            None
        }
        Err(_) => None,
    }
}

/// Whether a batch of changes Windows reports for the data folder (FILE_NOTIFY_INFORMATION records, `bytes` long)
/// means the lists are to be read again: a .txt file was written, made or renamed.
// Why: the C# app's FileSystemWatcher watches "*.txt" for Changed, Created and Renamed, so the logs and the .state
// files the app writes itself wake nothing. A batch that overflowed (no bytes) names no file: read again, to be sure.
pub fn lists_changed(batch: &[u32], bytes: usize) -> bool {
    const REMOVED: u32 = 2;
    if bytes == 0 {
        return true;
    }
    let mut at = 0;
    loop {
        // A record: the offset of the next one, what happened, the name's length in bytes, the name in UTF-16.
        let (Some(&next), Some(&action), Some(&len)) = (batch.get(at), batch.get(at + 1), batch.get(at + 2)) else {
            return false;
        };
        let units: Vec<u16> = (0..len as usize / 2)
            .filter_map(|k| batch.get(at + 3 + k / 2).map(|word| (word >> (k % 2 * 16)) as u16))
            .collect();
        if action != REMOVED && String::from_utf16_lossy(&units).to_ascii_lowercase().ends_with(".txt") {
            return true;
        }
        if next == 0 || next % 4 != 0 {
            return false;
        }
        at += next as usize / 4;
    }
}

/// Tells `changed` (on a thread of its own) whenever a list in the folder is saved. The thread sleeps inside
/// Windows until something in the folder changes.
#[cfg(windows)]
pub fn watch(dir: &Path, changed: fn()) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_FILE_NAME,
        FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    // A folder is opened like a file, for listing, and shared with everyone who reads, writes and renames in it.
    let folder = std::fs::OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY.0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(dir)?;
    std::thread::Builder::new().spawn(move || {
        let mut batch = [0u32; 2048]; // 8 KB, as FileSystemWatcher's own buffer
        loop {
            let mut bytes = 0u32;
            // SAFETY: the buffer is whole 32-bit words, as the records need, and outlives the call, which only
            // returns once Windows has filled it; `folder` stays open for the life of this thread.
            let read = unsafe {
                ReadDirectoryChangesW(
                    HANDLE(folder.as_raw_handle()),
                    batch.as_mut_ptr().cast(),
                    size_of_val(&batch) as u32,
                    false,
                    FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_SIZE,
                    Some(&mut bytes),
                    None,
                    None,
                )
            };
            if read.is_err() {
                return; // the folder is gone: nothing left to watch
            }
            if lists_changed(&batch, bytes as usize) {
                changed();
            }
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod watch_tests {
    use super::*;

    /// One change as Windows reports it; `last` ends the batch.
    fn record(action: u32, name: &str, last: bool) -> Vec<u32> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut words = vec![0, action, units.len() as u32 * 2];
        words.extend(
            units
                .chunks(2)
                .map(|pair| u32::from(pair[0]) | u32::from(*pair.get(1).unwrap_or(&0)) << 16),
        );
        words[0] = if last { 0 } else { words.len() as u32 * 4 };
        words
    }

    #[test]
    fn only_a_saved_list_reads_the_lists_again() {
        const ADDED: u32 = 1;
        const REMOVED: u32 = 2;
        const MODIFIED: u32 = 3;
        const RENAMED_TO: u32 = 5;
        let changed = |records: &[Vec<u32>]| lists_changed(&records.concat(), records.concat().len() * 4);
        assert!(changed(&[record(MODIFIED, "games.txt", true)]), "games.txt was saved in place");
        assert!(
            changed(&[record(RENAMED_TO, "games.txt", true)]),
            "or swapped in from games.txt.tmp"
        );
        assert!(changed(&[record(ADDED, "Recorders.TXT", true)]), "any list, whatever its case");
        assert!(
            changed(&[record(MODIFIED, "display.log", false), record(MODIFIED, "games.txt", true)]),
            "a list among other files"
        );
        assert!(
            !changed(&[record(MODIFIED, "display.log", true)]),
            "the app's own log wakes nothing"
        );
        assert!(
            !changed(&[record(MODIFIED, "games.txt.tmp", false), record(ADDED, "hdr.state", true)]),
            "nor do a save's .tmp and the .state files"
        );
        assert!(!changed(&[record(REMOVED, "games.txt", true)]), "a deleted list is not read");
        assert!(lists_changed(&[0; 8], 0), "an overflowed batch names nothing: read again");
        assert!(
            !lists_changed(&[400, MODIFIED, 9000], 12),
            "a batch that doesn't read as one is no change"
        );
    }

    #[test]
    fn a_running_programs_name_is_the_lists_name() {
        assert_eq!("game", lowered("Game.exe"));
        assert_eq!("game", lowered("GAME.EXE"));
        assert_eq!("[system process]", lowered("[System Process]"));
        assert_eq!("no.extension", lowered("No.Extension"));
        assert_eq!("", lowered(""));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::prop::{self, Gen, DIGITS, LOWER};
    use crate::testkit::{text_of, TempDir};
    use std::fs;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn normalize_exe_names() {
        assert_eq!(
            Some("cyberpunk2077"),
            normalize(r"C:\Games\Cyberpunk2077.exe").as_deref(),
            "full path"
        );
        assert_eq!(Some("cs2"), normalize("  \"CS2.EXE\" ").as_deref(), "quotes, spaces and case");
        assert_eq!(Some("game"), normalize("game").as_deref(), "no extension");
        assert_eq!(None, normalize("   "), "empty");
    }

    /// An exe's name as the app keeps it: lower case, no .exe, nothing a path or a note is made of.
    pub(crate) fn exe_name(g: &mut Gen) -> String {
        let ends = format!("{LOWER}{DIGITS}");
        let s = g.text(&ends, 1, 1) + &g.text(&format!("{ends}_-. "), 0, 10) + &g.text(&ends, 1, 1);
        if s.ends_with(".exe") {
            s + "1"
        } else {
            s
        }
    }

    /// A game's exe as someone might type it: any case, with or without .exe, perhaps in quotes.
    pub(crate) fn spelled(g: &mut Gen, name: &str) -> String {
        let cased: String = name.chars().map(|c| if g.one_in(3) { c.to_ascii_uppercase() } else { c }).collect();
        let s = cased + g.pick(&[".exe", ".exe", ".EXE", ".Exe", ""]);
        if g.one_in(5) {
            format!("\"{s}\"")
        } else {
            s
        }
    }

    // Every list names a game by its exe, and a running game is found by that name. However an exe is typed – any
    // case, with or without .exe, in quotes, with spaces round it – it is the same game; and the name the app
    // writes back into a list reads as itself. (2b94ffb)
    #[test]
    fn prop_safe_exe_names_read_the_same_however_typed() {
        prop::for_all(
            "an exe typed in any case, with or without .exe, quotes or spaces, is the same game",
            0,
            |g| {
                let name = exe_name(g);
                let pad = g.pick(&["", " ", "\t", "  "]);
                let typed = format!("{pad}{}{}", spelled(g, &name), g.pick(&["", " ", "\t", " \t "]));
                [
                    name,
                    typed,
                    g.pick(&["", " ", "\t", "\"\"", " \"\" ", ".exe", "\".EXE\""]).to_string(),
                ]
            },
            |x| {
                let got = normalize(&x[1]);
                if got.as_deref() != Some(x[0].as_str()) {
                    return Some(format!("read as {got:?}"));
                }
                if normalize(&format!("{}.exe", x[0])) != got || normalize(&x[0]) != got {
                    return Some("written back and read again it is another name".to_string());
                }
                normalize(&x[2]).map(|name| format!("nothing at all read as a game: {name:?}"))
            },
        );
    }

    // ---- checks of this port's own: the C# list has none, it is read and written inside TrayApp ----

    #[test]
    fn exe_names_follow_dotnets_rules() {
        assert_eq!(
            Some("game"),
            normalize("D:game.EXE").as_deref(),
            "a drive's colon ends the folder part too"
        );
        assert_eq!(Some("game"), normalize("C:/Games/game.exe").as_deref(), "either slash");
        assert_eq!(None, normalize("ga\"me.exe"), "a quote inside is no file name");
        assert_eq!(None, normalize("a|b.exe"), "nor is a pipe");
        assert_eq!(None, normalize("a\tb.exe"), "nor a control character");
        assert_eq!(None, normalize(r"C:\Games\"), "a folder has no file name");
        assert_eq!(
            Some("\u{e9}clair"),
            normalize("\u{c9}CLAIR.exe").as_deref(),
            "lower case beyond ASCII"
        );
        assert_eq!(
            Some("\u{130}x"),
            normalize("\u{130}X.exe").as_deref(),
            "a letter whose lower case is two characters stays"
        );
        assert_eq!(Some("game.exe"), normalize("game.exe.exe").as_deref(), "only one .exe goes");
        assert_eq!(
            Some(" game.exe "),
            normalize("\" game.exe \"").as_deref(),
            "spaces inside quotes are part of the name"
        );
    }

    const FIRST_RUN: &[u8] =
        b"\xEF\xBB\xBF# Display Switch - HDR turns on while one of these runs. One exe per line; text after # is just a note.\r\n\
# Games are found automatically (Steam, Epic, GOG, Ubisoft, EA, Battle.net, Riot, Rockstar, Xbox, and game folders on your drives).\r\n\
# Missing one? Add its exe on a new line. Changes apply as soon as you save.\r\n\
# To stop a game switching HDR, put a - in front of it (deleting the line lets the next scan add it again).\r\n\
\r\n";

    #[test]
    fn first_run_writes_the_file_the_csharp_app_writes() {
        let dir = TempDir::new();
        let (file, guard) = (dir.join("games.txt"), Guard::new(dir.join("error.log")));
        let mut list = Games::default();
        list.load(&file, &guard);
        assert_eq!(
            FIRST_RUN,
            fs::read(&file).unwrap(),
            "UTF-8 with its mark, CR LF, the four lines and a blank one"
        );
        assert_eq!(Games::default(), list, "and no games yet");
        assert!(
            !dir.join("games.txt.tmp").exists() && !dir.join("error.log").exists(),
            "nothing beside it, nothing logged"
        );
    }

    const BY_HAND: &[&str] = &[
        "# my games",
        "",
        "Cyberpunk2077.exe                   # Steam: Cyberpunk 2077",
        "  \"C:\\Games\\Hades\\Hades.EXE\"  ",
        "eldenring",
        "-CS2.exe   # Steam: Counter-Strike 2",
        "cs2.exe",
        "   # just a note",
        "- valorant.exe",
        "HADES.exe #  added by hand ",
        "-",
        "bad|name.exe",
        "D:/Games/Witcher3/witcher3.exe#GOG: The Witcher 3",
    ];

    #[test]
    fn list_reads_labels_exclusions_and_every_spelling() {
        let list = Games::parse(&strings(BY_HAND));
        assert_eq!(
            strings(&["cyberpunk2077", "hades", "eldenring", "witcher3"]),
            list.games,
            "the games, each once, in the file's order"
        );
        assert_eq!(strings(&["cs2", "valorant"]), list.excluded, "excluded wins over listed");
        assert_eq!(4, list.labels.len(), "a note belongs to its game");
        assert_eq!("added by hand", list.labels["hades"], "trimmed; the last note for a game is kept");
        assert_eq!("Steam: Counter-Strike 2", list.labels["cs2"], "an excluded game keeps its note");
    }

    #[test]
    fn list_is_written_by_note_then_the_excluded() {
        let list = Games::parse(&strings(BY_HAND));
        let lines = list.lines();
        assert_eq!(
            strings(&[
                "",
                "hades.exe                           # added by hand",
                "eldenring.exe",
                "witcher3.exe                        # GOG: The Witcher 3",
                "cyberpunk2077.exe                   # Steam: Cyberpunk 2077",
                "",
                "# Never switch HDR for these:",
                "-cs2.exe                            # Steam: Counter-Strike 2",
                "-valorant.exe",
            ]),
            lines[4..],
            "sorted by note (or name), whatever the case; the note from column 36"
        );
        assert_eq!(in_order(list), in_order(Games::parse(&lines)), "and it reads back as the same list");

        let mut ties = Games::parse(&strings(&["b.exe # Same", "a.exe # same", "Zed.exe", "apple.exe", "_x.exe"]));
        assert_eq!(
            strings(&["apple.exe", "b.exe", "a.exe", "zed.exe", "_x.exe"]),
            names(&ties.lines()[5..]),
            "equal notes keep the file's order; _ sorts after letters, as in upper case"
        );
        ties.labels
            .insert("apple".to_string(), "a very long note for a very long name".to_string());
        ties.games.push("a-name-longer-than-the-note-column-allows".to_string());
        ties.labels
            .insert("a-name-longer-than-the-note-column-allows".to_string(), "x".to_string());
        assert!(
            ties.lines()
                .contains(&"a-name-longer-than-the-note-column-allows.exe # x".to_string()),
            "a long name pushes its note along"
        );
    }

    /// The list with its games in one fixed order: saving sorts them by note.
    fn in_order(mut list: Games) -> Games {
        list.games.sort();
        list.excluded.sort();
        list
    }

    fn names(lines: &[String]) -> Vec<String> {
        lines.iter().map(|l| l.split(' ').next().unwrap().to_string()).collect()
    }

    #[test]
    fn list_loads_from_a_file_saved_any_way() {
        let dir = TempDir::new();
        let (file, guard) = (dir.join("games.txt"), Guard::new(dir.join("error.log")));
        fs::write(&file, BY_HAND.join("\n")).unwrap(); // no mark, Unix line ends, no end after the last line
        let mut list = Games::default();
        list.load(&file, &guard);
        assert_eq!(4, list.games.len(), "the count the start line reports");
        assert_eq!(BY_HAND.join("\n"), text_of(&file), "loading never rewrites the file");

        assert!(list.save(&file, &guard), "saved");
        let mut again = Games::default();
        again.load(&file, &guard);
        assert_eq!(in_order(list), in_order(again), "what was saved loads as the same list");
        assert!(fs::read(&file).unwrap().starts_with(FIRST_RUN), "under the same explanation");
    }

    #[test]
    fn a_read_only_list_is_left_alone() {
        let dir = TempDir::new();
        let (file, guard) = (dir.join("games.txt"), Guard::new(dir.join("error.log")));
        fs::write(&file, "cs2.exe\r\nmy own line\r\n").unwrap();
        let before = fs::metadata(&file).unwrap().permissions();
        let mut read_only = before.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&file, read_only).unwrap();

        let mut list = Games::default();
        list.load(&file, &guard);
        list.games.push("hades".to_string());
        let saved = list.save(&file, &guard);
        fs::set_permissions(&file, before).unwrap();

        assert!(!saved, "the save says it didn't");
        assert_eq!("cs2.exe\r\nmy own line\r\n", text_of(&file), "the file is as it was");
        assert!(
            text_of(&dir.join("error.log")).contains("Not saved, the file is read-only: "),
            "the reason is in error.log"
        );
        assert_eq!(
            strings(&["cs2", "my own line", "hades"]),
            list.games,
            "and the app carries on with the list it has"
        );
    }

    #[test]
    fn a_list_that_cant_be_read_keeps_the_previous_one() {
        let dir = TempDir::new();
        let (file, guard) = (dir.join("games.txt"), Guard::new(dir.join("error.log")));
        fs::write(&file, "cs2.exe\r\nhades.exe\r\n").unwrap();
        let mut list = Games::default();
        list.load(&file, &guard);
        assert_eq!(2, list.games.len(), "loaded");

        // Busy: another program holds it open and shares nothing, as an editor does while it saves.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let held = fs::OpenOptions::new().read(true).write(true).share_mode(0).open(&file).unwrap();
            list.load(&file, &guard);
            drop(held);
            assert_eq!(strings(&["cs2", "hades"]), list.games, "a busy file keeps the previous list");
            assert!(
                !dir.join("error.log").exists(),
                "and is nothing to report: the next change reads it again"
            );
        }

        // Gone, with something that isn't a file in its place: it can be neither written nor read.
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        list.load(&file, &guard);
        assert_eq!(strings(&["cs2", "hades"]), list.games, "an unreadable file keeps the previous list");
        assert!(
            file.is_dir() && !dir.join("games.txt.tmp").exists(),
            "what is in its place is left alone"
        );
    }
}
