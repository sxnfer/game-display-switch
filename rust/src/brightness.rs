//! SDR content brightness per game: Windows' slider of that name sets how bright everything that isn't HDR looks while
//! HDR is on (the desktop, SDR games, a game's own SDR menus). A game can have its own level (brightness.txt, or the
//! flyout); while it runs with HDR on, the display gets that level, and afterwards the level from before comes back,
//! only if it is still the one this app set. The plain rules are here: the levels and Windows' raw unit, the file and
//! its lines, brightness.state, and when the user has taken the slider over. engine/bright.rs carries them out;
//! hdr.rs reads and sets the level.

use std::collections::BTreeMap;

use crate::games::{ignore_case, normalize};
use crate::resolution::net_int;

/// Slider position 0…100 → Windows' raw level: the slider runs from 80 to 480 nits, and 1000 is 80 nits.
pub fn level_of(percent: i32) -> i32 {
    1000 + 50 * percent.clamp(0, 100)
}

/// Raw level → slider position 0…100.
// Why: .NET's Math.Round rounds a half to the even number.
pub fn percent_of(level: i32) -> i32 {
    (f64::from(level - 1000) / 50.0).round_ties_even().clamp(0.0, 100.0) as i32
}

/// While a game has its level: the slider was moved by someone else. It is neither the level this app set, nor the
/// game's level (changed in the flyout just now), nor the level from before. Only once this app has set one.
pub fn user_moved(now: i32, want: i32, back: i32, set: i32) -> bool {
    back >= 0 && set >= 0 && now >= 0 && now != set && now != want && now != back
}

// ---- brightness.state ----

/// brightness.state: "display Id|level before|level set".
pub fn format_state(display: &str, back: i32, set: i32) -> String {
    format!("{display}|{back}|{set}")
}

/// brightness.state, or None if it isn't one. The display is an Id (\\?\DISPLAY#…) or, written by an older version,
/// "adapter:target" for that boot only, which still finds its display if Windows wasn't restarted since, and is
/// otherwise dropped.
// Why: .NET's Trim() takes Unicode white space off both ends, as str::trim does.
pub fn parse_state(text: &str) -> Option<(String, i32, i32)> {
    let f: Vec<&str> = text.trim().split('|').collect();
    let [display, back, set] = f[..] else { return None };
    let (back, set) = (net_int(back)?, net_int(set)?);
    let display = display.trim();
    (!display.is_empty() && back >= 0 && set >= 0).then(|| (display.to_string(), back, set))
}

// ---- brightness.txt ----

/// What a new brightness.txt starts with.
pub const HEADER: [&str; 5] = [
    "# Display Switch - SDR content brightness per game: Windows' slider of that name (0-100), set while the game",
    "# runs with HDR on and put back when it closes. It decides how bright the desktop, SDR games and a game's",
    "# SDR menus look in HDR. One game per line: exe and level. Text after # is a note. Easier: the flyout's",
    "# Games tab, then the game: SDR brightness on its page.",
    "",
];

/// One line of brightness.txt: "cyberpunk2077.exe  60  # note" → cyberpunk2077, 60. None for anything else: a note,
/// a blank line, a level above 100.
// Why: the C# reads a line with the pattern ^(.+?)\s+(\d{1,3})\s*%?$ after its note is cut off and it is trimmed;
// .NET's \s and Trim() are Unicode white space, as char::is_whitespace and str::trim are, and `.` is anything but \n.
// Only ASCII digits are taken: the C#'s int.Parse would fail on any other.
pub fn parse_line(raw: &str) -> Option<(String, i32)> {
    let line = raw.split('#').next().unwrap_or("").trim();
    let line = line.strip_suffix('%').unwrap_or(line).trim_end();
    let name_end = line.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let (rest, digits) = line.split_at(name_end);
    let name = rest.trim_end_matches(char::is_whitespace);
    if !(1..=3).contains(&digits.len()) || name.len() == rest.len() || name.is_empty() || name.contains('\n') {
        return None;
    }
    let percent: i32 = digits.parse().ok()?;
    let name = normalize(name)?;
    (percent <= 100).then_some((name, percent))
}

/// Every game's level in brightness.txt; a game named twice has its last one.
pub fn parse(lines: &[String]) -> BTreeMap<String, i32> {
    lines.iter().filter_map(|raw| parse_line(raw)).collect()
}

/// A game's line as the app writes it: the exe padded to 35, its level, and its note at column 43 when it has one.
// Why: .NET's PadRight counts UTF-16 units.
fn format_line(game: &str, percent: i32, label: &str) -> String {
    let pad = |text: String, width: usize| {
        let units = text.encode_utf16().count();
        text + &" ".repeat(width.saturating_sub(units))
    };
    let line = pad(format!("{game}.exe"), 35) + &format!(" {percent}");
    if label == game {
        line
    } else {
        pad(line, 41) + " # " + label
    }
}

/// brightness.txt as it is to be saved, kept the same way as resolutions.txt: unchanged levels as written, changed ones
/// rewritten in place, removed ones gone (with a second line for the same game), new ones at the end by their note,
/// everything else untouched. old None: a new file, which gets the header.
pub fn file_lines(old: Option<&[String]>, levels: &BTreeMap<String, i32>, label_of: &dyn Fn(&str) -> String) -> Vec<String> {
    let header: Vec<String> = HEADER.iter().map(|line| line.to_string()).collect();
    let mut lines = Vec::new();
    let mut done: Vec<&str> = Vec::new();
    for raw in old.unwrap_or(&header) {
        let Some((name, percent)) = parse_line(raw) else {
            lines.push(raw.clone());
            continue;
        };
        let Some((name, &want)) = levels.get_key_value(&name) else {
            continue;
        };
        if done.contains(&name.as_str()) {
            continue;
        }
        done.push(name);
        lines.push(if percent == want {
            raw.clone()
        } else {
            format_line(name, want, &label_of(name))
        });
    }
    // Why: .NET's OrderBy with OrdinalIgnoreCase is a stable sort on the upper-cased UTF-16 text. Games whose notes are
    // the same but for case come in name order here, in the order they were added there.
    let mut new: Vec<(&String, &i32)> = levels.iter().filter(|(name, _)| !done.contains(&name.as_str())).collect();
    new.sort_by_cached_key(|(name, _)| ignore_case(&label_of(name)));
    lines.extend(new.into_iter().map(|(name, &p)| format_line(name, p, &label_of(name))));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hdr::tests::{damaged, display_id};
    use crate::prop::{self, Gen};
    use crate::resolution::tests::{game, label, note, other_line, spelled};

    const PATH_A: &str = r"\\?\DISPLAY#DEL41B8#5&2b9f1c3&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";

    fn lines(text: &[&str]) -> Vec<String> {
        text.iter().map(|line| line.to_string()).collect()
    }

    // ---- Tests.cs ----

    #[test]
    fn brightness_lines() {
        let b = parse(&lines(&[
            "# note",
            "Cyberpunk2077.exe  60",
            "cs2.exe 35%  # Counter-Strike 2",
            "bad.exe 140",
            "nolevel.exe",
            "",
        ]));
        assert_eq!(Some(&60), b.get("cyberpunk2077"), "a level");
        assert_eq!(Some(&35), b.get("cs2"), "with % and a note");
        assert!(!b.contains_key("bad"), "above 100 is ignored");
        assert!(!b.contains_key("nolevel"), "a line without a level is ignored");
        assert_eq!(2, b.len(), "nothing else");
    }

    #[test]
    fn brightness_levels() {
        assert_eq!(1000, level_of(0), "0 is 80 nits");
        assert_eq!(6000, level_of(100), "100 is 480 nits");
        assert_eq!(3000, level_of(40), "40 is 240 nits");
        assert_eq!(40, percent_of(level_of(40)), "and back");
        assert_eq!(0, percent_of(500), "below the slider");
        assert_eq!(6000, level_of(250), "clamped at 100");
    }

    #[test]
    fn a_level_halfway_between_two_rounds_to_the_even_one() {
        assert_eq!(
            (0, 2, 2, 100),
            (percent_of(1025), percent_of(1075), percent_of(1125), percent_of(99999))
        );
    }

    #[test]
    fn the_regular_expressions_corners() {
        let one = |line: &str| parse_line(line);
        assert_eq!(Some(("a".to_string(), 7)), one("a 7"), "a one-letter name");
        assert_eq!(
            Some(("game".to_string(), 7)),
            one("  game.exe\t007 % # x"),
            "leading zeros, a spaced %"
        );
        assert_eq!(
            Some(("half life 2".to_string(), 50)),
            one("half life 2  50"),
            "a name with spaces and digits"
        );
        assert_eq!(
            Some(("game".to_string(), 50)),
            one("game\n 50"),
            "a line break is white space between the two"
        );
        for no in [
            "game 1234",
            "game50",
            "50",
            " 50",
            "game 50%%",
            "game %",
            "game 5 0x",
            "ga\nme 50",
            "# game 50",
            "",
        ] {
            assert_eq!(None, one(no), "{no:?}");
        }
    }

    // ---- StateTests.cs ----

    #[test]
    fn bright_state_round_trip() {
        let text = format_state(PATH_A, 2500, 4000);
        assert_eq!(format!("{PATH_A}|2500|4000"), text, "Id, level before, level set");
        assert_eq!(
            Some((PATH_A.to_string(), 2500, 4000)),
            parse_state(&format!("{text}\r\n")),
            "read back: the display's Id, the level before, the level set"
        );
    }

    #[test]
    fn bright_state_old_format_and_garbage() {
        // Written by an older version: the adapter's LUID and target id, which only hold until Windows restarts.
        assert_eq!(
            Some(("0:84123:4352".to_string(), 2000, 3500)),
            parse_state("0:84123:4352|2000|3500"),
            "an older file is read, with its boot-only key, matched against Display::key or dropped"
        );
        let x = crate::hdr::Display {
            target: 4352,
            gdi: r"\\.\DISPLAY1".to_string(),
            path: PATH_A.to_string(),
            ..Default::default()
        };
        assert!(
            !x.is("0:84123:4352"),
            "after a reboot the old key finds no display (its LUID changed), so the level is dropped"
        );
        for (text, why) in [
            ("", "empty"),
            ("garbage", "one field"),
            (&format!("{PATH_A}|x|4000"), "not a number"),
            (&format!("{PATH_A}|-1|4000"), "nothing to put back"),
            ("|2000|4000", "no display"),
            (&format!("{PATH_A}|2000|4000|9"), "too many fields"),
        ] {
            assert_eq!(None, parse_state(text), "{why}");
        }
    }

    #[test]
    fn brightness_user_takes_over() {
        // The game wants 4000; the level before was 2500; this app set 4000.
        assert!(!user_moved(4000, 4000, 2500, 4000), "still the game's level: carry on");
        assert!(user_moved(3100, 4000, 2500, 4000), "slider moved by hand: the user's from now on");
        assert!(
            !user_moved(2500, 4000, 2500, 4000),
            "back at the level from before: set the game's again"
        );
        assert!(
            !user_moved(4000, 4500, 2500, 4000),
            "the game's level changed in the flyout: not the user's slider"
        );
        assert!(!user_moved(4500, 4500, 2500, 4000), "already at the game's new level");
        assert!(
            !user_moved(3100, 4000, -1, -1),
            "nothing set yet: the first level is what was there before"
        );
        assert!(!user_moved(-1, 4000, 2500, 4000), "not readable: decide nothing");
    }

    // ---- GuardTests.cs ----

    #[test]
    fn brightness_save_keeps_unparsed_lines() {
        let old = lines(&[
            "# levels",
            "cs2.exe 35%  # Counter-Strike 2",
            "bad.exe 140",
            "cyberpunk2077.exe 60",
            "nolevel.exe",
        ]);
        let mut levels = parse(&old);
        levels.insert("cyberpunk2077".to_string(), 70);
        levels.insert("hades".to_string(), 20);
        let saved = file_lines(Some(&old), &levels, &|n| n.to_string());
        assert_eq!("# levels", saved[0], "a note stays");
        assert_eq!("cs2.exe 35%  # Counter-Strike 2", saved[1], "an unchanged level stays as written");
        assert_eq!("bad.exe 140", saved[2], "a level above 100 stays as written");
        assert!(
            saved[3].starts_with("cyberpunk2077.exe") && saved[3].trim_end().ends_with("70"),
            "a changed level is rewritten in place: {}",
            saved[3]
        );
        assert_eq!("nolevel.exe", saved[4], "a line without a level stays");
        assert!(
            saved[5].starts_with("hades.exe") && saved[5].ends_with("20"),
            "a new one goes at the end"
        );
        assert_eq!(6, saved.len(), "nothing else");
    }

    #[test]
    fn a_new_brightness_txt_is_the_c_sharp_apps_byte_for_byte() {
        let mut levels = BTreeMap::new();
        levels.insert("cs2".to_string(), 40);
        levels.insert("hades".to_string(), 7);
        let label = |n: &str| {
            if n == "cs2" {
                "Steam: Counter-Strike 2".to_string()
            } else {
                n.to_string()
            }
        };
        let saved = file_lines(None, &levels, &label);
        assert_eq!(&HEADER[..], &saved[..5], "the header first, with its blank line");
        assert_eq!(
            vec![
                "hades.exe                           7",
                "cs2.exe                             40    # Steam: Counter-Strike 2",
            ],
            saved[5..].to_vec(),
            "exe padded to 35, the level, the line padded to 41 and its note: in the order of their notes, case ignored"
        );
    }

    // ---- PropSafetyTests.cs ----

    // brightness.state names its display by an Id that a reboot keeps, with the level from before and the level
    // set: all three come back as written. (4271c60)
    #[test]
    fn prop_safe_bright_state_round_trip() {
        prop::for_all(
            "brightness.state reads back as written",
            0,
            |g| {
                let (display, back, set) = (display_id(g), g.int(0, 100000) as i32, g.int(0, 100000) as i32);
                let end = g.pick(&["", "\r\n", "\n", " "]);
                (display, back, set, end)
            },
            |(display, back, set, end)| {
                let text = format_state(display, *back, *set) + end;
                let read = parse_state(&text);
                (read != Some((display.clone(), *back, *set))).then(|| format!("read back as {read:?} from {text:?}"))
            },
        );
    }

    // A brightness.state that is damaged or from something else never panics and never half-reads: either it is
    // refused and nothing is taken from it, or it has a display that stands in it and two levels that can be set.
    // (4271c60)
    #[test]
    fn prop_safe_bright_state_refuses_what_it_cant_read() {
        prop::for_all(
            "a damaged brightness.state is read whole or not at all",
            0,
            |g| {
                let good = format_state(&display_id(g), g.int(0, 9000) as i32, g.int(0, 9000) as i32);
                damaged(g, &good)
            },
            |text| {
                let (display, back, set) = parse_state(text)?;
                let f: Vec<&str> = text.trim().split('|').collect();
                if f.len() != 3 {
                    return Some(format!("read, with {} fields", f.len()));
                }
                if display.is_empty() || display != f[0].trim() {
                    return Some(format!("a display the file doesn't name: {display:?}"));
                }
                (back < 0 || set < 0).then(|| format!("levels {back} and {set}"))
            },
        );
    }

    // Moving Windows' brightness slider during a game used to be undone by the next sync. A level that is neither
    // the one the app set, nor the game's, nor the one from before is the user's; any of those three is not. Before
    // the app has set a level, or when the level can't be read, nothing is decided. (4271c60)
    #[test]
    fn prop_safe_brightness_left_to_the_user() {
        prop::for_all(
            "a brightness level is the user's exactly when it is none of the app's three",
            0,
            |g| [g.int(-1, 5), g.int(-1, 5), g.int(-1, 5), g.int(-1, 5)].map(|n| n as i32),
            |&[now, want, back, set]| {
                let users = user_moved(now, want, back, set);
                let why = if back < 0 || set < 0 {
                    "nothing was set yet, so there is nothing to have moved away from"
                } else if now < 0 {
                    "the level couldn't be read"
                } else if now == set {
                    "it is the level the app set"
                } else if now == want {
                    "it is the game's level"
                } else if now == back {
                    "it is the level from before"
                } else {
                    return (!users).then(|| "none of the app's levels, yet not left to the user".to_string());
                };
                users.then(|| why.to_string())
            },
        );
    }

    fn brightness_line(g: &mut Gen, name: &str) -> String {
        let level = g.int(0, 100);
        let level = g.pick(&[level, 0, 100, 7]);
        let mut line = g.pick(&["", "", " ", "\t"]).to_string() + &spelled(g, name);
        line += g.pick(&[" ", "  ", "\t", "     "]);
        line += &format!("{level}{}", g.pick(&["", "", "%", " %"]));
        line + &note(g) + g.pick(&["", "", " "])
    }

    fn levels_text(levels: &BTreeMap<String, i32>) -> String {
        levels.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(", ")
    }

    #[derive(Debug)]
    struct LevelsFile {
        /// brightness.txt as it is; None: there is none yet.
        old: Option<Vec<String>>,
        want: BTreeMap<String, i32>,
    }

    fn levels_file(g: &mut Gen, one_line_per_game: bool, changes: bool) -> LevelsFile {
        let mut old = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..g.sized(0, 14) {
            let name = game(g);
            if g.one_in(3) {
                old.push(other_line(g, &name));
            } else if seen.insert(name.clone()) || !one_line_per_game {
                old.push(brightness_line(g, &name));
            }
        }
        if one_line_per_game {
            // A line meant as something else can still be a level ("2048.exe 140" is not, "a 7" is).
            let mut names = std::collections::HashSet::new();
            old.retain(|l| parse_line(l).is_none_or(|(name, _)| names.insert(name)));
        }
        let mut want = parse(&old);
        let mut old = Some(old);
        if changes {
            if g.one_in(10) {
                old = None;
                want.clear();
            }
            for _ in 0..g.sized(0, 5) {
                let names: Vec<String> = want.keys().cloned().collect();
                let name = if names.is_empty() || g.one_in(3) { game(g) } else { g.pick(&names) };
                if g.one_in(3) {
                    want.remove(&name);
                } else {
                    want.insert(name, g.int(0, 100) as i32);
                }
            }
        }
        LevelsFile { old, want }
    }

    // brightness.txt is kept the same way as resolutions.txt: saved without a change, it is the same file. (6140340)
    #[test]
    fn prop_safe_brightness_save_without_changes_is_the_same_file() {
        prop::for_all(
            "brightness.txt loaded and saved again is the same file, line for line",
            0,
            |g| levels_file(g, true, false),
            |f| {
                let saved = file_lines(f.old.as_deref(), &f.want, &label);
                (Some(&saved) != f.old.as_ref()).then(|| format!("saved as {saved:?}"))
            },
        );
    }

    // … and saved with changes, it keeps every line that isn't a game's level where it was, an unchanged level as
    // written, a changed one in its place, new ones at the end, and reads back as exactly what was wanted. (6140340)
    #[test]
    fn prop_safe_brightness_save_keeps_the_users_lines() {
        prop::for_all(
            "saving brightness.txt keeps every line that is not a changed game's",
            0,
            |g| levels_file(g, false, true),
            |f| {
                let saved = file_lines(f.old.as_deref(), &f.want, &label);
                let reloaded = parse(&saved);
                if levels_text(&reloaded) != levels_text(&f.want) {
                    return Some(format!("reads back as {}", levels_text(&reloaded)));
                }
                if saved.iter().filter(|l| parse_line(l).is_some()).count() != f.want.len() {
                    return Some(format!("not one line per game: {saved:?}"));
                }
                if file_lines(Some(&saved), &f.want, &label) != saved {
                    return Some("saved a second time, it changes again".to_string());
                }
                let Some(old) = &f.old else {
                    return (saved.len() <= f.want.len()).then(|| "a new file has no explanation at its top".to_string());
                };
                let mut at = 0;
                let mut done = std::collections::HashSet::new();
                for raw in old {
                    let Some((name, level)) = parse_line(raw) else {
                        if saved.get(at) != Some(raw) {
                            return Some(format!("a line that is no level changed or moved: {raw:?} in {saved:?}"));
                        }
                        at += 1;
                        continue;
                    };
                    let Some(&want) = f.want.get(&name) else { continue };
                    if !done.insert(name.clone()) {
                        continue;
                    }
                    let Some(there) = saved.get(at) else {
                        return Some(format!("the line of {name} is missing"));
                    };
                    if level == want && there != raw {
                        return Some(format!("an unchanged line was rewritten: {raw:?} became {there:?}"));
                    }
                    if parse_line(there).is_none_or(|(n, _)| n != name) {
                        return Some(format!("{name} is not where its line was: {saved:?}"));
                    }
                    at += 1;
                }
                let added = &saved[at..];
                let new = f.want.keys().filter(|k| !done.contains(*k)).count();
                (!(added.iter().all(|l| parse_line(l).is_some()) && added.len() == new))
                    .then(|| format!("after the old lines come {added:?}"))
            },
        );
    }
}
