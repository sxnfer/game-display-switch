//! "SDR while recording": an HDR game captured into an SDR recording comes out washed out, so with the setting on,
//! nothing switches HDR on while a recording app runs. Which apps those are: a built-in list, and recorders.txt for
//! the rest. The hold itself is the engine's (it notices a recorder in the same look at the process list that finds
//! games); here is the list and how it is read.

use std::collections::HashMap;

use crate::games::normalize;

/// Recording apps, by process name, and the name shown. Only apps that are opened to record or stream belong here:
/// one that runs in the background all day (the NVIDIA overlay, Xbox Game Bar, Discord, Medal) would keep HDR off
/// all day. Anything else can go in recorders.txt.
pub const BUILT_IN: [(&str, &str); 10] = [
    ("obs64", "OBS Studio"),
    ("obs32", "OBS Studio"),
    ("streamlabs obs", "Streamlabs"),
    ("streamlabs desktop", "Streamlabs"),
    ("xsplit.core", "XSplit"),
    ("prismlivestudio", "PRISM Live Studio"),
    ("twitchstudio", "Twitch Studio"),
    ("vmix64", "vMix"),
    ("vmix", "vMix"),
    ("bdcam", "Bandicam"),
];

/// A new recorders.txt: what it is for, and nothing on it yet.
pub fn header() -> Vec<String> {
    let mut known: Vec<&str> = Vec::new();
    for (_, shown) in BUILT_IN {
        if !known.contains(&shown) {
            known.push(shown); // Why: .NET's Distinct keeps the first of each, in order
        }
    }
    vec![
        "# Display Switch - more recording apps for \"SDR while recording\". While one of these runs, HDR stays off.".to_string(),
        format!(
            "# One exe per line; text after # is the name shown. Already known: {}.",
            known.join(", ")
        ),
        "# Only add an app you open to record or stream: one that runs in the background all day keeps HDR off all day.".to_string(),
        "# For example:  recorder.exe  # My recorder".to_string(),
        String::new(),
    ]
}

/// The built-in recording apps and the lines of recorders.txt ("medal.exe  # Medal"): exe → the name shown, ""
/// for a line without one. A built-in app listed again keeps its name unless the line gives another.
pub fn parse(lines: &[String]) -> HashMap<String, String> {
    let mut all: HashMap<String, String> = BUILT_IN.iter().map(|&(exe, shown)| (exe.to_string(), shown.to_string())).collect();
    for raw in lines {
        let (line, label) = raw.split_once('#').map_or((raw.as_str(), ""), |(line, label)| (line, label.trim()));
        let Some(name) = normalize(line) else { continue };
        let label = if label.is_empty() {
            all.get(&name).cloned().unwrap_or_default()
        } else {
            label.to_string()
        };
        all.insert(name, label);
    }
    all
}

/// "OBS Studio", or "medal.exe" for one from recorders.txt without a name.
pub fn shown_name(recorders: &HashMap<String, String>, exe: &str) -> String {
    match recorders.get(exe) {
        Some(shown) if !shown.is_empty() => shown.clone(),
        _ => format!("{exe}.exe"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::tests::{exe_name, spelled};
    use crate::prop::{self, WORD};

    fn lines(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn recorders_from_file() {
        let r = parse(&lines(&[
            "# a comment",
            "",
            "Medal.exe   # Medal",
            "C:\\Tools\\Capture.exe",
            "obs64.exe # OBS (mine)",
        ]));
        assert_eq!("Medal", r["medal"], "a line with a name");
        assert_eq!("", r["capture"], "a path without a name");
        assert_eq!("OBS (mine)", r["obs64"], "a built-in one renamed");
        assert_eq!("Streamlabs", r["streamlabs desktop"], "the built-in ones are always there");
        assert!(
            !r.contains_key("") && !r.contains_key("# a comment"),
            "comments and blank lines are skipped"
        );
    }

    #[test]
    fn no_background_recorders() {
        // These run all day: on the list they would keep HDR off all day.
        for n in ["nvidia share", "nvcontainer", "gamebar", "gamebarftserver", "discord", "medal"] {
            assert!(!BUILT_IN.iter().any(|(exe, _)| *exe == n), "{n} is not a built-in recorder");
        }
    }

    #[test]
    fn a_recorder_is_shown_by_its_name_or_its_exe() {
        let r = parse(&lines(&["medal.exe", "capture.exe # Capture"]));
        assert_eq!("OBS Studio", shown_name(&r, "obs64"));
        assert_eq!("Capture", shown_name(&r, "capture"));
        assert_eq!("medal.exe", shown_name(&r, "medal"), "no name given: its exe");
        assert_eq!("gone.exe", shown_name(&r, "gone"), "taken off the list meanwhile: its exe");
        assert_eq!(
            "OBS Studio",
            parse(&lines(&["OBS64.EXE #   "]))["obs64"],
            "an empty name keeps the built-in one"
        );
        let odd = parse(&lines(&["\"<bad>.exe\" # x", "#medal.exe # Medal", "  # recorder.exe", "\t"]));
        assert_eq!(BUILT_IN.len(), odd.len(), "a name no exe can have, and notes, add nothing");
    }

    #[test]
    fn a_new_file_says_what_it_is_for() {
        assert_eq!(
            lines(&[
                "# Display Switch - more recording apps for \"SDR while recording\". While one of these runs, HDR stays off.",
                "# One exe per line; text after # is the name shown. Already known: OBS Studio, Streamlabs, XSplit, PRISM Live Studio, Twitch Studio, vMix, Bandicam.",
                "# Only add an app you open to record or stream: one that runs in the background all day keeps HDR off all day.",
                "# For example:  recorder.exe  # My recorder",
                "",
            ]),
            header()
        );
        assert_eq!(BUILT_IN.len(), parse(&header()).len(), "and adds nothing itself");
    }

    // recorders.txt adds recording apps to the ones the app knows. Each line is one exe, typed in any way, with the
    // name to show after #; notes and blank lines add nothing; the built-in ones are always there. (2b94ffb)
    #[test]
    fn prop_safe_recorder_lines_read_the_same_however_typed() {
        let mut built_in: Vec<&str> = BUILT_IN.iter().map(|(exe, _)| *exe).collect();
        built_in.sort(); // Why: the C# check orders them with StringComparer.Ordinal
        prop::for_all(
            "recorders.txt gives the built-in recorders and exactly the exes it lists",
            0,
            |g| {
                let mut lines = Vec::new();
                let mut want: HashMap<String, String> = parse(&[]);
                for _ in 0..g.sized(0, 10) {
                    if g.one_in(3) {
                        lines.push(
                            g.pick(&["", "   ", "\t", "# a note", "#", "  # recorder.exe", "#medal.exe # Medal"])
                                .to_string(),
                        );
                        continue;
                    }
                    let name = if g.one_in(4) { g.pick(&built_in).to_string() } else { exe_name(g) };
                    let label = if g.bool() {
                        g.text(&format!("{WORD}  #()"), 0, 14).trim().to_string()
                    } else {
                        String::new()
                    };
                    let note = if !label.is_empty() || g.one_in(4) {
                        format!("{}{label}", g.pick(&[" # ", "#", "\t#  "]))
                    } else {
                        String::new()
                    };
                    let (before, spelled, after) = (g.pick(&["", " ", "\t"]), spelled(g, &name), g.pick(&["", " ", "\t"]));
                    lines.push(format!("{before}{spelled}{note}{after}"));
                    let shown = if label.is_empty() {
                        want.get(&name).cloned().unwrap_or_default()
                    } else {
                        label
                    };
                    want.insert(name, shown);
                }
                (lines, want)
            },
            |(lines, want)| {
                let got = parse(lines);
                for (exe, shown) in want {
                    match got.get(exe) {
                        None => return Some(format!("{exe} is missing")),
                        Some(label) if label != shown => return Some(format!("{exe} is shown as {label:?}, not {shown:?}")),
                        _ => {}
                    }
                }
                let extra: Vec<&String> = got.keys().filter(|exe| !want.contains_key(*exe)).collect();
                (!extra.is_empty()).then(|| format!("a recorder nobody listed: {extra:?}"))
            },
        );
    }
}
