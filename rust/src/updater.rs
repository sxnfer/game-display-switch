//! Updates from this project's GitHub releases. Only api.github.com and the release downloads of this repository
//! are ever contacted, and a download is only installed if its SHA256 matches the release's SHA256SUMS.txt, and
//! that file is only believed if SHA256SUMS.txt.sig is its signature by the project's update key. The checksum
//! alone shows the download arrived intact; the signature shows SHA256SUMS.txt came from the release workflow,
//! which holds the key as a secret, and not from a file changed or added to the release afterwards.
//! The signed file also names the version it was built as ("# version 1.2.3"), and that must be the release's
//! tag: the tag itself isn't signed, so without it an old signed build could be put up under a newer tag. Every
//! copy would "update" to the old build, which would then find the same release newer than itself, again and again.
//! The check runs before a release is offered (SHA256SUMS.txt and its signature are small) and again on install.
//! Install: the running exe is renamed to HdrSwitch.old.exe (Windows allows that), the new one takes its name
//! and is started with --updated; it waits for this copy to exit and removes the old file.
//!
//! The steps are plain functions that are handed the download, the signature check and the hash (`Net`), so the
//! checks run them anywhere with their own. A normal run has no switch that points it at another server or another
//! key; a test run (HDRSWITCH_DATA set) asks only the address on this PC that its update.url names.

use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::contract::UpdateStep;
use crate::guard::Guard;

// The repository was renamed from hdr-auto-switch to game-display-switch. Releases are looked up under the new
// name first and the old one as a fallback, and downloads from either are accepted (GitHub serves the same
// repository under both), so updates keep working on either side of the rename.
const REPO: &str = "sxnfer/game-display-switch";
const OLD_REPO: &str = "sxnfer/hdr-auto-switch";
const EXE_NAME: &str = "HdrSwitch.exe"; // kept: copies before 1.6.0 look for this asset name
const DOWNLOAD_PREFIXES: [&str; 2] = [
    "https://github.com/sxnfer/game-display-switch/releases/download/",
    "https://github.com/sxnfer/hdr-auto-switch/releases/download/",
];

/// The public half of the update key (RSA 3072), as `Updater.PublicKeyXml` has it: base64, big-endian. The private
/// half signs SHA256SUMS.txt in the release workflow. A new key means only copies built with it accept the
/// releases signed by it.
const KEY_MODULUS: &str = "x2yxTidmEx/SLfU+h1US6nznvuUl+VxJ+0KgQZciLRio04OU8sJYRxco6bF8r5nMFqrMcMiGXoUTkG+peJVqTypTgyodY6jpQt0VIlRjz01Qm0NWdCiOBglvtuREaxJdrzTTEDPO6cEtrlSM31C0/OKH+wEvZmcyrevcbnyNNiN0/mZb7bZZY68rJa6gfRAh/23OGHW9Iaxoj+qNmPN8/BbX4WkjUJKFuWaU9G1k9ncsfgRmouG/CQtPBUzMe5N3Tt2JKBU0852gBi5h6N2nvUT7s2/H6RNf7Vr9t25ty1Lm0x1kAV+7PP78GpJ53tjZ0bHLnOpBy1GVUkiaHot0Qzv07tSLs9FYeiuQXy6HNH4HBjSGL56H+8i3aCQYEtpckS0s9dOhaNQXtigra6XhuXdGO4vnxNmd9lIlBgL7urxHnYCjtbDho0LuofwuFoxMPG0UBHGNmVDMDB1uJRzRgh1/Y5S8rU/ds7d/GSVYdPKxsTw2EHJyHdU9W5g0PHM/";
const KEY_EXPONENT: &str = "AQAB";

/// The most a release's JSON, checksum file or signature may weigh. (.NET's JSON reader stops at 2 MB as well.)
pub const TEXT_LIMIT: usize = 2 * 1024 * 1024;
/// The most the exe may weigh: far above any build of this app, far below what would fill memory.
pub const EXE_LIMIT: usize = 64 * 1024 * 1024;

/// Each update step stays on the button at least this long (`StepMs`).
pub const STEP_MS: u64 = 700;
/// "Update failed" stays on the button this long before it opens up again with the reason underneath.
pub const FAILED_MS: u64 = 1400;

/// Fetches an address, up to so many bytes.
pub type Get<'a> = &'a dyn Fn(&str, usize) -> Result<Vec<u8>, String>;
/// Whether the text (base64) is the update key's signature of the bytes.
pub type Verify<'a> = &'a dyn Fn(&[u8], &str) -> bool;
/// The SHA256 of the bytes, as lower-case hex.
pub type Sha256<'a> = &'a dyn Fn(&[u8]) -> String;

// ---- versions ----

/// Three numbers, as the tag has them: 1.2.3.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub i32, pub i32, pub i32);

impl Version {
    /// Two to four numbers with dots between; a missing third is 0 and a fourth is dropped (`ThreeParts`).
    // Why: .NET's Version.TryParse, which the C# app reads the tag and the signed line with.
    pub fn parse(text: &str) -> Option<Version> {
        let parts: Vec<&str> = text.split('.').collect();
        if !(2..=4).contains(&parts.len()) {
            return None;
        }
        let mut numbers = [0; 4];
        for (number, part) in numbers.iter_mut().zip(parts) {
            *number = version_number(part)?;
        }
        Some(Version(numbers[0], numbers[1], numbers[2]))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

// Why: .NET reads each number with NumberStyles.Integer: spaces round it and a sign are allowed, and it must not
// be below zero or above int.MaxValue.
fn version_number(text: &str) -> Option<i32> {
    let text = text.trim_matches(|c| matches!(c, '\t'..='\r' | ' '));
    let (negative, digits) = match text.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|&n| n == 0 || !negative)
}

/// This copy's version: the tag it was built from, or 0.0.0.
pub fn current() -> Version {
    Version::parse(crate::VERSION).unwrap_or(Version(0, 0, 0))
}

/// Dev builds (0.0.0, built without a version) never update themselves.
pub fn enabled(current: Version) -> bool {
    current > Version(0, 0, 0)
}

// ---- GitHub's JSON ----

/// What the release's JSON holds, as far as the updater looks: numbers, true, false and null are `Other`.
#[derive(Debug, PartialEq)]
enum Json {
    Text(String),
    List(Vec<Json>),
    Object(Vec<(String, Json)>),
    Other,
}

/// The text read as one JSON value with nothing after it, or None.
fn json(text: &str) -> Option<Json> {
    let mut reader = JsonReader {
        text: text.as_bytes(),
        at: 0,
    };
    let value = reader.value(0)?;
    reader.space();
    (reader.at == reader.text.len()).then_some(value)
}

struct JsonReader<'a> {
    text: &'a [u8],
    at: usize,
}

impl JsonReader<'_> {
    fn space(&mut self) {
        while matches!(self.text.get(self.at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    /// Passes over spaces, then over `c` if it is next.
    fn eat(&mut self, c: u8) -> bool {
        self.space();
        let found = self.text.get(self.at) == Some(&c);
        self.at += usize::from(found);
        found
    }

    fn value(&mut self, depth: u32) -> Option<Json> {
        // The text comes from the network and this function calls itself: .NET's reader stops at 100 levels too.
        if depth > 100 {
            return None;
        }
        self.space();
        let rest = &self.text[self.at..];
        match *rest.first()? {
            b'"' => self.string().map(Json::Text),
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                if self.eat(b']') {
                    return Some(Json::List(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    if self.eat(b']') {
                        return Some(Json::List(items));
                    }
                    self.eat(b',').then_some(())?;
                }
            }
            b'{' => {
                self.at += 1;
                let mut fields = Vec::new();
                if self.eat(b'}') {
                    return Some(Json::Object(fields));
                }
                loop {
                    self.space();
                    let name = self.string()?;
                    self.eat(b':').then_some(())?;
                    fields.push((name, self.value(depth + 1)?));
                    if self.eat(b'}') {
                        return Some(Json::Object(fields));
                    }
                    self.eat(b',').then_some(())?;
                }
            }
            _ => {
                let word = ["true", "false", "null"].into_iter().find(|w| rest.starts_with(w.as_bytes()));
                let len = match word {
                    Some(word) => word.len(),
                    None => {
                        let len = rest.iter().take_while(|b| b"+-.0123456789eE".contains(b)).count();
                        std::str::from_utf8(&rest[..len]).ok()?.parse::<f64>().ok()?;
                        len
                    }
                };
                self.at += len;
                Some(Json::Other)
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        if self.text.get(self.at) != Some(&b'"') {
            return None;
        }
        self.at += 1;
        let mut out = Vec::new();
        loop {
            let c = *self.text.get(self.at)?;
            self.at += 1;
            match c {
                // Only ever cut at a quote or a backslash, so the pieces of a valid text stay valid.
                b'"' => return String::from_utf8(out).ok(),
                b'\\' => {
                    let escape = *self.text.get(self.at)?;
                    self.at += 1;
                    let c = match escape {
                        b'"' | b'\\' | b'/' => char::from(escape),
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let unit = self.hex4()?;
                            // A character outside the first 65536 is written as two escapes, a pair. Half a pair
                            // is no character: it reads as the replacement mark, and what follows is read afresh.
                            let after = self.at;
                            let low = match self.text[self.at..].starts_with(b"\\u") {
                                true if (0xD800..0xDC00).contains(&unit) => {
                                    self.at += 2;
                                    self.hex4().filter(|low| (0xDC00..0xE000).contains(low))
                                }
                                _ => None,
                            };
                            match low {
                                Some(low) => char::from_u32(0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00))?,
                                None => {
                                    self.at = after;
                                    char::from_u32(unit).unwrap_or(char::REPLACEMENT_CHARACTER)
                                }
                            }
                        }
                        _ => return None,
                    };
                    out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                }
                _ => out.push(c),
            }
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let digits = self.text.get(self.at..self.at + 4)?;
        self.at += 4;
        if !digits.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        u32::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
    }
}

/// The field of that name. Named twice, the later one counts, as in .NET's dictionary.
fn field<'a>(fields: &'a [(String, Json)], name: &str) -> Option<&'a Json> {
    fields.iter().rev().find(|(n, _)| n == name).map(|(_, value)| value)
}

// ---- what a release must show before it is believed ----

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    pub exe_url: String,
    pub sums_url: String,
    pub sig_url: String,
}

/// Where downloads are accepted from: this project's releases, under either of its names.
pub fn github_downloads() -> Vec<String> {
    DOWNLOAD_PREFIXES.map(String::from).to_vec()
}

/// The release in GitHub's JSON if it is newer than current and has all three files, each from one of the
/// `downloads` addresses, otherwise None.
pub fn parse_release(text: &str, current: Version, downloads: &[String]) -> Option<Release> {
    let Json::Object(data) = json(text)? else { return None };
    let Some(Json::Text(tag)) = field(&data, "tag_name") else {
        return None;
    };
    let version = Version::parse(tag.trim_start_matches(['v', 'V']))?;
    if version <= current {
        return None;
    }
    let Json::List(assets) = field(&data, "assets")? else { return None };

    let (mut exe_url, mut sums_url, mut sig_url) = (None, None, None);
    for asset in assets {
        let Json::Object(asset) = asset else { continue };
        // A file without a name or an address is no release of ours: the C# app gives up on the whole answer.
        let (name, url) = (field(asset, "name")?, field(asset, "browser_download_url")?);
        let Json::Text(url) = url else { continue };
        // Compared byte by byte, with only A to Z folded: stricter than .NET's OrdinalIgnoreCase, which also folds
        // letters such as ı to I, and a host spelled with one of those is not github.com.
        let ours = |prefix: &str| {
            url.as_bytes()
                .get(..prefix.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(prefix.as_bytes()))
        };
        if !downloads.iter().any(|prefix| ours(prefix)) {
            continue;
        }
        match name {
            Json::Text(name) if name == EXE_NAME => exe_url = Some(url.clone()),
            Json::Text(name) if name == "SHA256SUMS.txt" => sums_url = Some(url.clone()),
            Json::Text(name) if name == "SHA256SUMS.txt.sig" => sig_url = Some(url.clone()),
            _ => {}
        }
    }
    // An unsigned release is never offered.
    Some(Release {
        version,
        exe_url: exe_url?,
        sums_url: sums_url?,
        sig_url: sig_url?,
    })
}

// Why: .NET's Encoding.ASCII.GetString, which the C# app reads both small files with: a byte above 127 is a "?".
fn ascii(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| if b < 128 { char::from(b) } else { '?' }).collect()
}

/// The version a checksum file was signed for, from its "# version 1.2.3" line (sha256sum -c passes over lines
/// that start with #), or None: no such line, one that isn't a version, or more than one.
pub fn signed_version(sums: &str) -> Option<Version> {
    let mut found = None;
    for line in sums.split('\n') {
        let Some(comment) = line.trim().strip_prefix('#') else { continue };
        let parts: Vec<&str> = comment.split([' ', '\t']).filter(|p| !p.is_empty()).collect();
        if parts.first() != Some(&"version") {
            continue; // some other comment
        }
        if found.is_some() || parts.len() != 2 {
            return None; // trust neither of two
        }
        found = Some(Version::parse(parts[1])?);
    }
    found
}

/// The SHA256 that SHA256SUMS.txt gives for the exe, in lower case, or None.
pub fn expected_hash(sums: &str) -> Option<String> {
    let line = sums
        .split('\n')
        .map(str::trim)
        .find(|l| l.ends_with(" HdrSwitch.exe") || l.ends_with("*HdrSwitch.exe"))?;
    line.split(' ').next().map(str::to_ascii_lowercase)
}

/// Why a release's checksum file can't be believed, or None if it can: it must carry a valid signature by the
/// key, name a version, that version must be the release's tag and newer than current, and it must have the
/// exe's checksum.
pub fn problem(r: &Release, sums: &[u8], sig: &str, current: Version, verify: Verify) -> Option<String> {
    if !verify(sums, sig) {
        return Some("the release's signature doesn't match".to_string());
    }
    let text = ascii(sums);
    let Some(signed) = signed_version(&text) else {
        return Some("the release's checksum file doesn't say which version it is".to_string());
    };
    if signed != r.version {
        return Some(format!("the release is tagged {} but was built as {signed}", r.version));
    }
    if signed <= current {
        return Some(format!("the release isn't newer than {current}"));
    }
    if expected_hash(&text).is_none() {
        return Some(format!("the release has no checksum for {EXE_NAME}"));
    }
    None
}

/// The release to offer: newer than current, with all three files, and SHA256SUMS.txt (fetched with `get`,
/// together with its signature) signed by the key and naming the tag's version. Otherwise None, and why goes to
/// the log: a release that fails here would only fail again at "Verifying". Err: a file couldn't be fetched.
pub fn offer_release(
    text: &str,
    current: Version,
    downloads: &[String],
    get: Get,
    verify: Verify,
    guard: &Guard,
) -> Result<Option<Release>, String> {
    let Some(r) = parse_release(text, current, downloads) else {
        return Ok(None);
    };
    let sums = get(&r.sums_url, TEXT_LIMIT)?;
    let sig = ascii(&get(&r.sig_url, TEXT_LIMIT)?);
    match problem(&r, &sums, &sig, current, verify) {
        None => Ok(Some(r)),
        Some(problem) => {
            guard.log(&format!("Update to {} not offered: {problem}", r.version));
            Ok(None)
        }
    }
}

/// The exe if the checksum file vouches for this release and the exe matches it; otherwise why not.
pub fn checked(
    r: &Release,
    sums: &[u8],
    sig: &str,
    exe: Vec<u8>,
    current: Version,
    verify: Verify,
    sha256: Sha256,
) -> Result<Vec<u8>, String> {
    if let Some(problem) = problem(r, sums, sig, current, verify) {
        return Err(format!("{problem} – nothing was changed."));
    }
    let actual = sha256(&exe);
    // An empty hash is one that couldn't be taken: it vouches for nothing.
    if actual.is_empty() || Some(actual) != expected_hash(&ascii(sums)) {
        return Err("the download doesn't match its checksum – nothing was changed.".to_string());
    }
    Ok(exe)
}

/// Downloads the release and checks it all over again (the files may have changed since it was offered): the
/// signature, the signed version, and the exe against its checksum. Returns the exe; nothing is written.
/// `step`: told when it moves on to "Verifying", for the update button.
pub fn download_with(
    r: &Release,
    current: Version,
    get: Get,
    verify: Verify,
    sha256: Sha256,
    step: &dyn Fn(UpdateStep),
) -> Result<Vec<u8>, String> {
    let sums = get(&r.sums_url, TEXT_LIMIT)?;
    let sig = ascii(&get(&r.sig_url, TEXT_LIMIT)?);
    let exe = get(&r.exe_url, EXE_LIMIT)?;
    step(UpdateStep::Verifying);
    checked(r, &sums, &sig, exe, current, verify, sha256)
}

/// A signature as its file holds it (base64, perhaps with spaces or a line break round it) as bytes. None for
/// one that is empty or no base64: refused, never an error.
pub fn signature_bytes(sig: &str) -> Option<Vec<u8>> {
    base64(sig.trim()).filter(|bytes| !bytes.is_empty())
}

// Why: .NET's Convert.FromBase64String: spaces, tabs and line breaks anywhere are passed over, the rest must be
// whole groups of four with at most two = at the very end.
fn base64(text: &str) -> Option<Vec<u8>> {
    let chars: Vec<u8> = text.bytes().filter(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n')).collect();
    let padding = chars.iter().rev().take_while(|&&c| c == b'=').count();
    if !chars.len().is_multiple_of(4) || padding > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(chars.len() / 4 * 3);
    let mut group = 0u32;
    for (i, &c) in chars[..chars.len() - padding].iter().enumerate() {
        let six = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        group = group << 6 | u32::from(six);
        if i % 4 == 3 {
            out.extend_from_slice(&group.to_be_bytes()[1..]);
            group = 0;
        }
    }
    match padding {
        1 => out.extend_from_slice(&(group << 6).to_be_bytes()[1..3]),
        2 => out.push((group >> 4) as u8),
        _ => {}
    }
    Some(out)
}

// ---- the update button ----

/// An update restarts the app, and the copy that exits puts back what it switched: HDR off, the saved resolution,
/// in the middle of a game, and a game that only looks for HDR as it starts would not get it back. So the swap
/// waits while a followed game runs, while the countdown back to SDR runs, and while Steam is starting a game.
pub fn update_must_wait(games_running: usize, counting_down: bool, steam_starting: bool) -> bool {
    games_running > 0 || counting_down || steam_starting
}

/// What the update button says at each step.
pub fn step_text(step: UpdateStep) -> &'static str {
    match step {
        UpdateStep::Ready => "Update",
        UpdateStep::Downloading => "Downloading",
        UpdateStep::Verifying => "Verifying",
        UpdateStep::Restarting => "Restarting",
        UpdateStep::AfterTheGame => "After the game",
        UpdateStep::Failed => "Update failed",
    }
}

/// The line under the update button: why the last try failed, or what it is waiting for.
pub fn note(error: Option<&str>, step: UpdateStep) -> Option<String> {
    match error {
        Some(error) => Some(format!("Update failed: {error}")),
        None if step == UpdateStep::AfterTheGame => {
            Some("Downloaded and checked. It installs once the game has closed and the display is back.".to_string())
        }
        None => None,
    }
}

// ---- putting the new version in place ----

/// Puts the checked exe in place of the running one (`exe`, whatever its name). Err with a short reason if it
/// couldn't; the running version is then back under its own name, or the log says why not.
pub fn swap(exe: &Path, bytes: &[u8], guard: &Guard) -> Result<(), String> {
    let dir = exe.parent().unwrap_or(Path::new(""));
    let (fresh, old) = (dir.join("HdrSwitch.new.exe"), dir.join("HdrSwitch.old.exe"));
    let moved_aside = fs::write(&fresh, bytes)
        .and_then(|()| if old.exists() { fs::remove_file(&old) } else { Ok(()) })
        .and_then(|()| fs::rename(exe, &old));
    match moved_aside {
        Ok(()) => put_in_place(&fresh, exe, &old, guard),
        Err(e) if e.kind() == ErrorKind::PermissionDenied => Err(format!("no permission to write to {}.", dir.display())),
        Err(e) => Err(e.to_string()),
    }
}

/// The second half of `swap`: the new file takes the exe's name, or the old one goes back to it.
fn put_in_place(fresh: &Path, exe: &Path, old: &Path, guard: &Guard) -> Result<(), String> {
    let Err(e) = fs::rename(fresh, exe) else { return Ok(()) };
    guard.error("Update: putting the new version in place", &e.to_string());
    if put_back(old, exe, guard) {
        return Err(e.to_string());
    }
    Err(format!(
        "{e} {EXE_NAME} couldn't be put back either: rename HdrSwitch.old.exe to {EXE_NAME}."
    ))
}

/// After a failed swap: the running version back under its own name, so the sign-in start finds it.
fn put_back(old: &Path, exe: &Path, guard: &Guard) -> bool {
    match fs::rename(old, exe) {
        Ok(()) => return true,
        Err(e) => guard.error("Update: moving the running version back", &e.to_string()),
    }
    // The running exe can't move, but it can still be read.
    match fs::copy(old, exe) {
        Ok(_) => true,
        Err(e) => {
            guard.error("Update: copying the running version back", &e.to_string());
            false
        }
    }
}

/// Starts the new version with --updated: it waits for this copy to exit. False if it didn't start.
pub fn start(exe: &Path, guard: &Guard) -> bool {
    let mut new = std::process::Command::new(exe);
    new.arg("--updated").current_dir(exe.parent().unwrap_or(Path::new("")));
    match new.spawn() {
        Ok(_) => true,
        Err(e) => {
            guard.error("Update: starting the new version", &e.to_string());
            false
        }
    }
}

/// Puts the checked exe in place of the running one (`exe`) and starts it with --updated (`Swap`). True: the new
/// version is starting. False: it is in place but didn't start, and runs from the next start. Err: see `swap`.
pub fn install(exe: &Path, bytes: &[u8], guard: &Guard) -> Result<bool, String> {
    swap(exe, bytes, guard)?;
    Ok(start(exe, guard))
}

/// Removes what an update left behind in the exe's folder (the previous exe can only go once it has exited).
pub fn clean_up(dir: &Path) {
    for name in ["HdrSwitch.old.exe", "HdrSwitch.new.exe"] {
        let _ = fs::remove_file(dir.join(name));
    }
}

// ---- the network ----

/// An address as WinHTTP wants it: https or not, the host, the port, and the path with its query.
fn split_url(url: &str) -> Option<(bool, &str, u16, &str)> {
    let scheme = |s: &str| url.get(..s.len()).is_some_and(|start| start.eq_ignore_ascii_case(s));
    let secure = scheme("https://");
    if !secure && !scheme("http://") {
        return None;
    }
    let rest = &url[if secure { 8 } else { 7 }..];
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (authority, if secure { 443 } else { 80 }),
    };
    let plain = !host.is_empty() && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    plain.then_some((secure, host, port, if path.is_empty() { "/" } else { path }))
}

#[cfg(windows)]
use {
    std::ffi::c_void,
    windows::core::{w, Error, HSTRING, PCWSTR},
    windows::Win32::Networking::WinHttp::{
        WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
        WinHttpSendRequest, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
        WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    },
    windows::Win32::Security::Cryptography::{
        BCryptCloseAlgorithmProvider, BCryptDestroyKey, BCryptHash, BCryptImportKeyPair, BCryptOpenAlgorithmProvider,
        BCryptVerifySignature, BCRYPT_ALG_HANDLE, BCRYPT_KEY_HANDLE, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS, BCRYPT_PAD_PKCS1,
        BCRYPT_PKCS1_PADDING_INFO, BCRYPT_RSAPUBLIC_BLOB, BCRYPT_RSAPUBLIC_MAGIC, BCRYPT_RSA_ALGORITHM, BCRYPT_SHA256_ALGORITHM,
    },
};

/// A WinHTTP handle, closed when it goes out of scope.
#[cfg(windows)]
struct Internet(*mut c_void);

#[cfg(windows)]
impl Drop for Internet {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle came from WinHTTP, is not null and is closed only here.
            let _ = unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

/// What is at the address, if it is at most `limit` bytes. Redirects are followed (a release's download address
/// answers with one), but never from https to http: WinHTTP's own rule, left as it is.
#[cfg(windows)]
pub fn https_get(url: &str, limit: usize) -> Result<Vec<u8>, String> {
    let (secure, host, port, path) = split_url(url).ok_or_else(|| format!("{url} is not an address."))?;
    // Every address the app asks for is https. Plain http is only for the checks, which listen on this PC.
    if !secure && host != "127.0.0.1" {
        return Err(format!("{url} is not an https address."));
    }
    let failed = |e: Error| format!("couldn't download from {host} (error {}).", e.code().0 & 0xFFFF);
    let opened = |handle: *mut c_void| {
        if handle.is_null() {
            Err(failed(Error::from_thread()))
        } else {
            Ok(Internet(handle))
        }
    };

    // The GitHub API requires a User-Agent. The proxy is the one Windows is set to use, as with .NET's WebClient.
    let agent = HSTRING::from(format!("game-display-switch/{}", current()));
    // SAFETY: the strings are valid for the call; no proxy name is given.
    let session = opened(unsafe { WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0) })?;
    // .NET's WebClient gives up after 100 seconds; WinHTTP would otherwise wait for a name without end.
    // SAFETY: the session handle is open.
    unsafe { WinHttpSetTimeouts(session.0, 100_000, 100_000, 100_000, 100_000) }.map_err(failed)?;
    // SAFETY: the session handle is open and the host name is valid for the call.
    let connection = opened(unsafe { WinHttpConnect(session.0, &HSTRING::from(host), port, 0) })?;
    let flags = if secure {
        WINHTTP_FLAG_SECURE
    } else {
        WINHTTP_OPEN_REQUEST_FLAGS(0)
    };
    // SAFETY: the connection handle is open, the strings are valid for the call, and null means "the default".
    let request = opened(unsafe {
        WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        )
    })?;
    // SAFETY: the request handle is open; there are no extra headers and no body.
    unsafe { WinHttpSendRequest(request.0, None, None, 0, 0, 0) }.map_err(failed)?;
    // SAFETY: the request was sent; the reserved argument is null as documented.
    unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) }.map_err(failed)?;

    let (mut status, mut size) = (0u32, 4u32);
    // SAFETY: with WINHTTP_QUERY_FLAG_NUMBER the answer is a u32, and `status` and `size` say so and outlive the call.
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut c_void),
            &mut size,
            std::ptr::null_mut(),
        )
    }
    .map_err(failed)?;
    if status != 200 {
        return Err(format!("{host} answered {status}."));
    }

    let mut body = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let mut read = 0u32;
        // SAFETY: the buffer is `chunk.len()` bytes long and outlives the call, as does `read`.
        unsafe { WinHttpReadData(request.0, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut read) }.map_err(failed)?;
        if read == 0 {
            return Ok(body);
        }
        if body.len() + read as usize > limit {
            return Err(format!("the download from {host} is larger than expected."));
        }
        body.extend_from_slice(&chunk[..read as usize]);
    }
}

// ---- SHA256 and the signature, by Windows (CNG) ----

#[cfg(windows)]
fn sha256(data: &[u8]) -> Option<[u8; 32]> {
    let mut algorithm = BCRYPT_ALG_HANDLE::default();
    let mut hash = [0u8; 32];
    // SAFETY: the handle is used only if opening it worked, and closed before returning; the slices outlive the calls.
    unsafe {
        BCryptOpenAlgorithmProvider(
            &mut algorithm,
            BCRYPT_SHA256_ALGORITHM,
            PCWSTR::null(),
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
        .is_ok()
        .then_some(())?;
        let done = BCryptHash(algorithm, None, data, &mut hash);
        let _ = BCryptCloseAlgorithmProvider(algorithm, 0);
        done.is_ok().then_some(hash)
    }
}

/// The SHA256 of the bytes as lower-case hex; empty if Windows couldn't take it.
#[cfg(windows)]
pub fn sha256_hex(data: &[u8]) -> String {
    sha256(data).map_or(String::new(), |hash| hash.iter().map(|b| format!("{b:02x}")).collect())
}

/// True if sig (base64) is a valid RSA-SHA256 signature (PKCS#1 v1.5, as the release workflow signs) of data by
/// the key with this modulus and exponent (big-endian). Anything else is false, never an error.
#[cfg(windows)]
pub fn verified(data: &[u8], sig: &str, modulus: &[u8], exponent: &[u8]) -> bool {
    let (Some(sig), Some(hash)) = (signature_bytes(sig), sha256(data)) else {
        return false;
    };
    // A BCRYPT_RSAKEY_BLOB: six little-endian numbers, then the exponent and the modulus as .NET's XML has them.
    let mut blob = Vec::new();
    for number in [
        BCRYPT_RSAPUBLIC_MAGIC.0,
        modulus.len() as u32 * 8,
        exponent.len() as u32,
        modulus.len() as u32,
        0,
        0,
    ] {
        blob.extend_from_slice(&number.to_le_bytes());
    }
    blob.extend_from_slice(exponent);
    blob.extend_from_slice(modulus);
    let padding = BCRYPT_PKCS1_PADDING_INFO {
        pszAlgId: BCRYPT_SHA256_ALGORITHM,
    };
    let (mut algorithm, mut key) = (BCRYPT_ALG_HANDLE::default(), BCRYPT_KEY_HANDLE::default());
    // SAFETY: each handle is used only if the call before it made it, and closed before returning; the slices and
    // `padding`, which BCRYPT_PAD_PKCS1 says the pointer is to, outlive the calls.
    unsafe {
        let good = BCryptOpenAlgorithmProvider(
            &mut algorithm,
            BCRYPT_RSA_ALGORITHM,
            PCWSTR::null(),
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
        .is_ok()
            && BCryptImportKeyPair(algorithm, None, BCRYPT_RSAPUBLIC_BLOB, &mut key, &blob, 0).is_ok()
            && BCryptVerifySignature(key, Some(&padding as *const _ as *const c_void), &hash, &sig, BCRYPT_PAD_PKCS1).is_ok();
        if !key.is_invalid() {
            let _ = BCryptDestroyKey(key);
        }
        if !algorithm.is_invalid() {
            let _ = BCryptCloseAlgorithmProvider(algorithm, 0);
        }
        good
    }
}

/// True if sig is the signature of data by the update key built into the app.
#[cfg(windows)]
pub fn verified_by_update_key(data: &[u8], sig: &str) -> bool {
    match (base64(KEY_MODULUS), base64(KEY_EXPONENT)) {
        (Some(modulus), Some(exponent)) => verified(data, sig, &modulus, &exponent),
        _ => false,
    }
}

// ---- what the app calls, from a background thread ----

/// Where the updater asks, what it checks with, and what it replaces: the app's own, or a check's stand-ins.
#[derive(Clone)]
pub struct Net {
    /// The addresses that answer with the latest release, asked in order until one answers.
    pub latest: Vec<String>,
    /// What a download's address must start with.
    pub downloads: Vec<String>,
    pub get: fn(&str, usize) -> Result<Vec<u8>, String>,
    pub verify: fn(&[u8], &str) -> bool,
    pub sha256: fn(&[u8]) -> String,
    /// The version running, which a release must be newer than.
    pub current: Version,
    /// The exe the new version takes the place of.
    pub exe: PathBuf,
}

impl Net {
    /// The latest release if it is newer than this copy and its signed checksum file vouches for it; Ok(None) if
    /// there is none to offer (why goes to the log); Err if it couldn't be asked (offline, rate-limited).
    // Why: the C# app asks under the old name only when the new one fails, whatever the failure.
    pub fn latest(&self, guard: &Guard) -> Result<Option<Release>, String> {
        let mut answer = Err("no address to ask".to_string());
        for url in &self.latest {
            answer = (self.get)(url, TEXT_LIMIT);
            if answer.is_ok() {
                break;
            }
        }
        let text = String::from_utf8(answer?).map_err(|_| "GitHub's answer is not text.".to_string())?;
        offer_release(&text, self.current, &self.downloads, &self.get, &self.verify, guard)
    }

    /// Downloads the release and checks it all over again; see `download_with`.
    pub fn download(&self, r: &Release, step: &dyn Fn(UpdateStep)) -> Result<Vec<u8>, String> {
        download_with(r, self.current, &self.get, &self.verify, &self.sha256, step)
    }
}

/// What the app updates with. A normal run: GitHub, the built-in key, this exe. A test run: only the address on
/// this PC that update.url in the data folder names (`http://127.0.0.1:port/`, which answers `releases/latest` and
/// serves the downloads), still with the built-in key; without that file, nothing at all. None elsewhere than
/// Windows, which has no WinHTTP or CNG.
#[cfg(windows)]
pub fn net_for(data: &crate::data::Data) -> Option<Net> {
    let (latest, downloads) = if data.test {
        let base = fs::read_to_string(data.dir.join("update.url")).ok()?;
        let base = base.trim().trim_end_matches('/');
        if !base.starts_with("http://127.0.0.1:") {
            return None;
        }
        (vec![format!("{base}/releases/latest")], vec![format!("{base}/")])
    } else {
        let ask = |repo: &str| format!("https://api.github.com/repos/{repo}/releases/latest");
        (vec![ask(REPO), ask(OLD_REPO)], github_downloads())
    };
    Some(Net {
        latest,
        downloads,
        get: https_get,
        verify: verified_by_update_key,
        sha256: sha256_hex,
        current: current(),
        exe: std::env::current_exe().ok()?,
    })
}

#[cfg(not(windows))]
pub fn net_for(_data: &crate::data::Data) -> Option<Net> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prop::{self, Gen};

    /// The release in the JSON, with downloads from GitHub only.
    fn parse(text: &str, current: Version) -> Option<Release> {
        parse_release(text, current, &github_downloads())
    }

    fn offer(text: &str, current: Version, get: Get, verify: Verify, guard: &Guard) -> Result<Option<Release>, String> {
        offer_release(text, current, &github_downloads(), get, verify, guard)
    }
    use crate::testkit::{text_of, TempDir};
    use std::cell::RefCell;

    const V161: Version = Version(1, 6, 1);
    const V170: Version = Version(1, 7, 0);

    // ---- signing in the checks ----
    //
    // On Windows the checks sign with throwaway RSA keys made by CNG at run time and verify with `verified`, the
    // app's own check; no key is kept anywhere. Elsewhere there is no CNG: a stand-in "key" (a number) and a
    // stand-in hash keep the same checks running, so they still show what is fetched, compared and refused, but
    // say nothing about RSA or SHA256. Those two are checked on Windows only.

    fn to_base64(bytes: &[u8]) -> String {
        const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for group in bytes.chunks(3) {
            let n = group.iter().fold(0u32, |n, &b| n << 8 | u32::from(b)) << (8 * (3 - group.len()));
            for i in 0..4 {
                let c = CHARS[(n >> (18 - 6 * i) & 63) as usize];
                out.push(if i <= group.len() { char::from(c) } else { '=' });
            }
        }
        out
    }

    #[cfg(not(windows))]
    fn stand_in_hash(data: &[u8]) -> u64 {
        // FNV-1a: any one changed byte changes it.
        data.iter().fold(14_695_981_039_346_656_037, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(1_099_511_628_211)
        })
    }

    #[cfg(not(windows))]
    fn digest(data: &[u8]) -> String {
        format!("{:016x}", stand_in_hash(data))
    }

    #[cfg(windows)]
    fn digest(data: &[u8]) -> String {
        sha256_hex(data)
    }

    #[cfg(not(windows))]
    struct Signer(u8);

    #[cfg(not(windows))]
    impl Signer {
        fn new(n: u8) -> Signer {
            Signer(n)
        }

        fn raw(&self, data: &[u8]) -> Vec<u8> {
            let mut raw = vec![self.0; 8];
            for _ in 0..3 {
                raw.extend_from_slice(&stand_in_hash(data).to_be_bytes());
            }
            raw
        }

        fn sign(&self, data: &[u8]) -> String {
            to_base64(&self.raw(data))
        }

        fn verifies(&self, data: &[u8], sig: &str) -> bool {
            signature_bytes(sig) == Some(self.raw(data))
        }
    }

    #[cfg(windows)]
    use windows::Win32::Security::Cryptography::{BCryptExportKey, BCryptFinalizeKeyPair, BCryptGenerateKeyPair, BCryptSignHash};

    /// A throwaway RSA key. It lives in this process's memory until the checks end.
    #[cfg(windows)]
    struct Signer {
        key: BCRYPT_KEY_HANDLE,
        modulus: Vec<u8>,
        exponent: Vec<u8>,
    }

    #[cfg(windows)]
    impl Signer {
        fn new(_n: u8) -> Signer {
            let (mut algorithm, mut key) = (BCRYPT_ALG_HANDLE::default(), BCRYPT_KEY_HANDLE::default());
            let mut blob = vec![0u8; 4096];
            let mut len = 0u32;
            // SAFETY: each handle is used only after the call that made it was checked; the buffer outlives the calls.
            unsafe {
                BCryptOpenAlgorithmProvider(
                    &mut algorithm,
                    BCRYPT_RSA_ALGORITHM,
                    PCWSTR::null(),
                    BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
                )
                .ok()
                .expect("the RSA provider");
                BCryptGenerateKeyPair(algorithm, &mut key, 2048, 0).ok().expect("a key");
                BCryptFinalizeKeyPair(key, 0).ok().expect("a finished key");
                BCryptExportKey(key, None, BCRYPT_RSAPUBLIC_BLOB, Some(&mut blob), &mut len, 0)
                    .ok()
                    .expect("its public half");
            }
            // The blob `verified` builds, read back: six numbers, the exponent, the modulus.
            let number = |i: usize| u32::from_le_bytes(blob[i * 4..i * 4 + 4].try_into().unwrap()) as usize;
            let (exponent_len, modulus_len) = (number(2), number(3));
            Signer {
                key,
                exponent: blob[24..24 + exponent_len].to_vec(),
                modulus: blob[24 + exponent_len..24 + exponent_len + modulus_len].to_vec(),
            }
        }

        /// Signed as the release workflow signs: RSA, SHA256, PKCS#1 v1.5, base64.
        fn sign(&self, data: &[u8]) -> String {
            let hash = sha256(data).expect("a hash");
            let padding = BCRYPT_PKCS1_PADDING_INFO {
                pszAlgId: BCRYPT_SHA256_ALGORITHM,
            };
            let mut sig = vec![0u8; self.modulus.len()];
            let mut len = 0u32;
            // SAFETY: the key is this Signer's own; `padding` and the buffers outlive the call.
            unsafe {
                BCryptSignHash(
                    self.key,
                    Some(&padding as *const _ as *const c_void),
                    &hash,
                    Some(&mut sig),
                    &mut len,
                    BCRYPT_PAD_PKCS1,
                )
                .ok()
                .expect("a signature");
            }
            to_base64(&sig[..len as usize])
        }

        fn verifies(&self, data: &[u8], sig: &str) -> bool {
            verified(data, sig, &self.modulus, &self.exponent)
        }
    }

    // ---- the real v2.2.0 release ----

    const REAL_JSON: &str = include_str!("../tests/fixtures/release-v2.2.0/latest.json");
    const REAL_SIG: &str = include_str!("../tests/fixtures/release-v2.2.0/SHA256SUMS.txt.sig");
    // The release's SHA256SUMS.txt, byte for byte (98 bytes; the root .gitignore keeps a file of that name out of
    // the repository, so it is written here). Its signature and its SHA256 in latest.json vouch for every byte.
    const REAL_SUMS: &[u8] = b"# version 2.2.0\r\n63d7b98c56f298ece9d79ffecc7f891ab4670d1e516f8ad6a85afce43b98d1e9  HdrSwitch.exe\r\n";
    const REAL_EXE_HASH: &str = "63d7b98c56f298ece9d79ffecc7f891ab4670d1e516f8ad6a85afce43b98d1e9";

    fn real_release() -> Release {
        parse(REAL_JSON, Version(2, 1, 9)).expect("2.2.0 is newer than 2.1.9")
    }

    #[test]
    fn the_real_release_is_read() {
        let r = real_release();
        let at = "https://github.com/sxnfer/game-display-switch/releases/download/v2.2.0/";
        assert_eq!(Version(2, 2, 0), r.version);
        assert_eq!(
            (
                format!("{at}HdrSwitch.exe"),
                format!("{at}SHA256SUMS.txt"),
                format!("{at}SHA256SUMS.txt.sig")
            ),
            (r.exe_url, r.sums_url, r.sig_url),
            "the three files"
        );
        assert_eq!(
            Some(r.version),
            parse(REAL_JSON, Version(0, 0, 1)).map(|r| r.version),
            "from any older copy"
        );
        assert_eq!(None, parse(REAL_JSON, Version(2, 2, 0)), "the same version is not an update");
        assert_eq!(None, parse(REAL_JSON, Version(2, 2, 1)), "nor is an older one");
        assert_eq!(None, parse(REAL_JSON, Version(3, 0, 0)));

        assert_eq!(98, REAL_SUMS.len(), "the size latest.json gives for SHA256SUMS.txt");
        let sums = ascii(REAL_SUMS);
        assert_eq!(Some(Version(2, 2, 0)), signed_version(&sums), "the version it was signed for");
        assert_eq!(Some(REAL_EXE_HASH.to_string()), expected_hash(&sums), "the exe's checksum");
        assert!(
            REAL_JSON.contains(&format!("sha256:{REAL_EXE_HASH}")),
            "the one GitHub took of the exe itself"
        );
        assert_eq!(Some(384), signature_bytes(REAL_SIG).map(|s| s.len()), "an RSA 3072 signature");
    }

    #[test]
    fn the_built_in_key_is_the_c_sharp_apps() {
        let c_sharp = include_str!("../../HdrSwitch.cs");
        let xml = format!("<RSAKeyValue><Modulus>{KEY_MODULUS}</Modulus><Exponent>{KEY_EXPONENT}</Exponent></RSAKeyValue>");
        assert!(
            c_sharp.contains(&format!("PublicKeyXml = \"{xml}\";")),
            "Updater.PublicKeyXml, character for character"
        );
        let modulus = base64(KEY_MODULUS).expect("base64");
        assert!(modulus.len() == 384 && modulus[0] >= 0x80, "3072 bits, none of them a leading zero");
        assert_eq!(Some(vec![1, 0, 1]), base64(KEY_EXPONENT), "65537");
    }

    #[cfg(windows)]
    #[test]
    fn the_real_release_verifies_with_the_built_in_key() {
        assert!(verified_by_update_key(REAL_SUMS, REAL_SIG), "signed by the release workflow");
        assert!(
            REAL_JSON.contains(&format!("sha256:{}", sha256_hex(REAL_SUMS))),
            "the checksum file is the release's"
        );
        assert!(
            REAL_JSON.contains(&format!("sha256:{}", sha256_hex(REAL_SIG.as_bytes()))),
            "and so is the signature"
        );

        let r = real_release();
        assert_eq!(
            None,
            problem(&r, REAL_SUMS, REAL_SIG, Version(2, 1, 9), &verified_by_update_key),
            "believed"
        );
        let guard = Guard::new(TempDir::new().join("error.log"));
        let serve = |url: &str, _: usize| {
            Ok(if url.ends_with(".sig") {
                REAL_SIG.as_bytes().to_vec()
            } else {
                REAL_SUMS.to_vec()
            })
        };
        assert_eq!(
            Ok(Some(r.clone())),
            offer(REAL_JSON, Version(2, 1, 9), &serve, &verified_by_update_key, &guard),
            "and offered"
        );
        assert_eq!(
            Ok(None),
            offer(REAL_JSON, Version(2, 2, 0), &serve, &verified_by_update_key, &guard),
            "not to itself"
        );

        // The exe is not in the repository: a stand-in for its hash shows the rest of the install check.
        let exe_hash = |exe: &[u8]| {
            if exe == b"MZ the exe" {
                REAL_EXE_HASH.to_string()
            } else {
                sha256_hex(exe)
            }
        };
        let install = |exe: &[u8], current| checked(&r, REAL_SUMS, REAL_SIG, exe.to_vec(), current, &verified_by_update_key, &exe_hash);
        assert_eq!(Ok(b"MZ the exe".to_vec()), install(b"MZ the exe", Version(2, 1, 9)));
        assert_eq!(
            Err("the download doesn't match its checksum – nothing was changed.".to_string()),
            install(b"MZ another exe", Version(2, 1, 9))
        );
        assert_eq!(
            Err("the release isn't newer than 2.2.0 – nothing was changed.".to_string()),
            install(b"MZ the exe", Version(2, 2, 0))
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_real_release_changed_anywhere_is_refused() {
        let r = real_release();
        let believed = |sums: &[u8], sig: &str| problem(&r, sums, sig, Version(2, 1, 9), &verified_by_update_key).is_none();
        assert!(believed(REAL_SUMS, REAL_SIG), "untouched");
        for at in 0..REAL_SUMS.len() {
            let mut sums = REAL_SUMS.to_vec();
            sums[at] ^= 1;
            assert!(!believed(&sums, REAL_SIG), "byte {at} of the checksum file changed");
        }
        let raw = signature_bytes(REAL_SIG).unwrap();
        for at in 0..raw.len() {
            let mut raw = raw.clone();
            raw[at] ^= 0x10;
            assert!(!believed(REAL_SUMS, &to_base64(&raw)), "byte {at} of the signature changed");
        }
        assert!(
            !believed(REAL_SUMS, &REAL_SIG.replacen('A', "!", 1)),
            "a signature that is not base64"
        );
        assert!(!believed(REAL_SUMS, ""), "an empty signature");
        assert!(!believed(REAL_SUMS, &REAL_SIG[..REAL_SIG.len() - 4]), "a signature cut short");
        assert!(!believed(&REAL_SUMS[..REAL_SUMS.len() - 2], REAL_SIG), "a checksum file cut short");
    }

    /// What is wrong with a checksum file that `key` signed, for a release tagged 2.2.0 and a copy at `current`.
    fn problem_with(key: &Signer, sums: &str, current: Version) -> Option<String> {
        problem(
            &real_release(),
            sums.as_bytes(),
            &key.sign(sums.as_bytes()),
            current,
            &|data, sig| key.verifies(data, sig),
        )
    }

    #[test]
    fn a_signed_release_with_anything_wrong_is_refused() {
        let (key, other) = (Signer::new(1), Signer::new(2));
        let (old, hash_line) = (Version(2, 1, 9), format!("{REAL_EXE_HASH}  HdrSwitch.exe\r\n"));
        let real = ascii(REAL_SUMS);
        assert_eq!(None, problem_with(&key, &real, old), "as released: believed");
        let says = |sums: &str, current| problem_with(&key, sums, current).unwrap_or_default();
        assert_eq!(
            "the release's checksum file doesn't say which version it is",
            says(&hash_line, old),
            "no version line"
        );
        assert_eq!(
            "the release is tagged 2.2.0 but was built as 2.1.0",
            says(&format!("# version 2.1.0\r\n{hash_line}"), old),
            "a version line that differs from the tag"
        );
        assert_eq!(
            "the release isn't newer than 2.2.0",
            says(&real, Version(2, 2, 0)),
            "not newer than the running copy"
        );
        assert_eq!("the release isn't newer than 2.10.0", says(&real, Version(2, 10, 0)));
        assert_eq!(
            "the release has no checksum for HdrSwitch.exe",
            says(&format!("# version 2.2.0\r\n{REAL_EXE_HASH}  Other.exe\r\n"), old),
            "no line for the exe"
        );

        let verify = |data: &[u8], sig: &str| key.verifies(data, sig);
        let wrong = |sums: &[u8], sig: &str| problem(&real_release(), sums, sig, old, &verify);
        let unsigned = Some("the release's signature doesn't match".to_string());
        let sig = key.sign(REAL_SUMS);
        assert_eq!(None, wrong(REAL_SUMS, &sig));
        let mut flipped = REAL_SUMS.to_vec();
        flipped[20] ^= 1;
        assert_eq!(unsigned, wrong(&flipped, &sig), "one byte of the checksum file changed");
        let mut raw = signature_bytes(&sig).unwrap();
        raw[9] ^= 1;
        assert_eq!(unsigned, wrong(REAL_SUMS, &to_base64(&raw)), "one byte of the signature changed");
        assert_eq!(unsigned, wrong(REAL_SUMS, "not base64!"), "a signature that is not base64");
        assert_eq!(unsigned, wrong(REAL_SUMS, ""), "an empty signature");
        assert_eq!(unsigned, wrong(REAL_SUMS, &other.sign(REAL_SUMS)), "signed by another key");

        let exe = b"MZ made up".to_vec();
        let sums = format!("# version 2.2.0\r\n{}  HdrSwitch.exe\r\n", digest(&exe));
        let install = |exe: Vec<u8>| {
            checked(
                &real_release(),
                sums.as_bytes(),
                &key.sign(sums.as_bytes()),
                exe,
                old,
                &verify,
                &digest,
            )
        };
        assert_eq!(Ok(exe.clone()), install(exe.clone()), "the exe the file vouches for");
        assert_eq!(
            Err("the download doesn't match its checksum – nothing was changed.".to_string()),
            install(b"MZ made uq".to_vec()),
            "an exe whose hash differs"
        );
    }

    // ---- tests\Tests.cs, "updates" ----

    const RELEASE_JSON: &str = concat!(
        r#"{"tag_name":"v1.7.0","assets":["#,
        r#"{"name":"HdrSwitch.exe","browser_download_url":"https://github.com/sxnfer/game-display-switch/releases/download/v1.7.0/HdrSwitch.exe"},"#,
        r#"{"name":"SHA256SUMS.txt","browser_download_url":"https://github.com/sxnfer/game-display-switch/releases/download/v1.7.0/SHA256SUMS.txt"},"#,
        r#"{"name":"SHA256SUMS.txt.sig","browser_download_url":"https://github.com/sxnfer/game-display-switch/releases/download/v1.7.0/SHA256SUMS.txt.sig"}]}"#
    );

    #[test]
    fn update_newer_release() {
        let r = parse(RELEASE_JSON, V161).expect("1.7.0 is newer than 1.6.1");
        assert_eq!("1.7.0", r.version.to_string(), "version");
        assert!(r.exe_url.ends_with("/HdrSwitch.exe"), "exe url");
        assert!(r.sums_url.ends_with("/SHA256SUMS.txt"), "checksum url");
    }

    #[test]
    fn update_same_or_older_release() {
        assert_eq!(None, parse(RELEASE_JSON, V170), "the same version is not an update");
        assert_eq!(None, parse(RELEASE_JSON, Version(1, 10, 0)), "1.7.0 is older than 1.10.0");
    }

    #[test]
    fn update_ignores_foreign_downloads() {
        let json = RELEASE_JSON.replace("github.com/sxnfer/game-display-switch", "evil.example.com/x");
        assert_eq!(None, parse(&json, V161), "files from elsewhere are not accepted");
    }

    #[test]
    fn update_bad_tag() {
        assert_eq!(
            None,
            parse(r#"{"tag_name":"nightly","assets":[]}"#, Version(1, 0, 0)),
            "a tag that is no version"
        );
    }

    #[test]
    fn update_needs_signature() {
        let sig = RELEASE_JSON.find(r#",{"name":"SHA256SUMS.txt.sig""#).unwrap();
        let unsigned = format!("{}]}}", &RELEASE_JSON[..sig]);
        assert_eq!(None, parse(&unsigned, V161), "a release without a signature is not offered");
        let r = parse(RELEASE_JSON, V161).unwrap();
        assert!(r.sig_url.ends_with("/SHA256SUMS.txt.sig"), "the signature's url");
    }

    #[cfg(windows)]
    #[test]
    fn signature_checks() {
        let (key, other) = (Signer::new(1), Signer::new(2));
        let sums = b"0123abcd  HdrSwitch.exe\r\n";
        // Signed the way the release workflow signs: RSA, SHA256, PKCS#1 v1.5, base64.
        let sig = key.sign(sums);
        assert!(key.verifies(sums, &sig), "a good signature");
        assert!(key.verifies(sums, &format!(" {sig}\n")), "spaces and a line break round it");
        let mut changed = sums.to_vec();
        changed[0] = b'f';
        assert!(!key.verifies(&changed, &sig), "a changed checksum file");
        assert!(!key.verifies(sums, &other.sign(sums)), "signed by another key");
        assert!(!key.verifies(sums, "not base64!"), "garbage");
        assert!(!key.verifies(sums, ""), "empty");
    }

    #[cfg(windows)]
    #[test]
    fn built_in_key_loads() {
        // A signature by some other key fails cleanly. That the built-in key itself loads is shown by
        // `built_in_key_matches_the_release_key`; that it is a public key only, by its two parts being all there is.
        let other = Signer::new(2);
        let data = [1, 2, 3];
        assert!(!verified_by_update_key(&data, &other.sign(&data)), "rejected, no error");
        assert!(!verified_by_update_key(&data, ""), "and so is no signature at all");
    }

    #[cfg(windows)]
    #[test]
    fn built_in_key_matches_the_release_key() {
        // Signed once with the private update key (openssl dgst -sha256 -sign): proves the key built into the app is
        // the public half of the key the release workflow signs with.
        const SIG: &str = "EGjpLRkJCk5Ehox8d/P+rHbqAcBm59+/ipSPFF9Ki7jS7dqQfUGnUSOhu+D+sOE2kxj8hZqRz9IG+MHo6CUJd28ooJCtWyoY+HXzanspUewHduZfOkRwpt6G4FV4GgbO3L4B3Q/PC1cJs05FlHH+ENh8CmrNOrBJ0hRXLvzD1j6hYWOUKQGiVjJP5Ea7jkotkEc+5OL6X9XXV3bJaw9NceDUvCbNC/8bGl3qLPrRdUwsSRJXicxHamsCEjB9YadHcJ7LeR62zrxPzQviGksEBVoiIwei5+O65H55NtZLLzxuHMmPYxTQH0nwzXQgi1RC7hd8f+igE7dD8CfVJFbwOAbVi0dWPgbz4jHHWXCEZABEYPZNIkqS+Cm+vx6KAoSDwJeJvHBgmxjx8rpmPY84mhRCC9uCdoV8B+Rhq9CQ7W3TrwZmMGd7yd8vjmWUre0NdFpSPtV4L+O94NkmcRkchG07IJfYVGg0mmGkwamJHMEbtPKR8u8E8zXy9RTYzYtK";
        assert!(
            verified_by_update_key(b"display-switch update key check\n", SIG),
            "the release key's signature is accepted"
        );
    }

    #[test]
    fn checksum_line() {
        let sums = "0123ABCD  HdrSwitch.exe\r\nffff  other.exe\n";
        assert_eq!(Some("0123abcd".to_string()), expected_hash(sums), "the exe's line, in lower case");
        assert_eq!(Some("beef".to_string()), expected_hash("beef *HdrSwitch.exe"), "binary-mode marker");
        assert_eq!(None, expected_hash("ffff  other.exe"), "no line for the exe");
    }

    #[test]
    fn checksum_line_with_version() {
        // The format the release workflow writes since the version went into the signed file: a copy from before
        // that reads it as well, since it only looks for the line ending in " HdrSwitch.exe".
        let sums = "# version 1.8.0\r\n0123ABCD  HdrSwitch.exe\r\n";
        assert_eq!(
            Some("0123abcd".to_string()),
            expected_hash(sums),
            "the exe's line, past the version line"
        );
        assert_eq!(
            Some("0123abcd".to_string()),
            expected_hash("0123abcd  HdrSwitch.exe\n# version 1.8.0\n"),
            "in either order"
        );
    }

    #[test]
    fn signed_version_line() {
        let v180 = Some(Version(1, 8, 0));
        assert_eq!(
            v180,
            signed_version("# version 1.8.0\r\nabcd  HdrSwitch.exe\r\n"),
            "the version line"
        );
        assert_eq!(
            v180,
            signed_version("abcd  HdrSwitch.exe\n  #   version \t 1.8.0  \r\n"),
            "spaces, a tab, CRLF, last"
        );
        assert_eq!(v180, signed_version("# version 1.8\n"), "two parts read as three, as the tag is");
        assert_eq!(
            v180,
            signed_version("# built by CI\n# version 1.8.0\n"),
            "other comments are passed over"
        );
        assert_eq!(None, signed_version("abcd  HdrSwitch.exe\r\n"), "no version line");
        assert_eq!(None, signed_version(""), "empty");
        assert_eq!(None, signed_version("# version\n"), "no number");
        assert_eq!(None, signed_version("# version one.two\n"), "not a number");
        assert_eq!(None, signed_version("# version 1.8.0 extra\n"), "something after it");
        assert_eq!(None, signed_version("# version v1.8.0\n"), "the tag's v is not written");
        assert_eq!(
            None,
            signed_version("# version 1.8.0\n# version 9.0.0\n"),
            "two versions: neither is believed"
        );
        assert_eq!(None, signed_version("version 1.8.0\n"), "not a comment line");
        assert_eq!(None, signed_version("# Version 1.8.0\n"), "spelled differently");
    }

    /// A release as GitHub lists it, with the three files under the tag.
    fn release_for(tag: &str) -> String {
        RELEASE_JSON.replace("v1.7.0", tag)
    }

    /// Signs sums with key as the release workflow does, and serves the files the way `offer` fetches them.
    fn serve<'a>(key: &Signer, sums: &str, fetched: &'a RefCell<Vec<String>>) -> impl Fn(&str, usize) -> Result<Vec<u8>, String> + 'a {
        let (bytes, sig) = (sums.as_bytes().to_vec(), key.sign(sums.as_bytes()));
        move |url, _| {
            fetched.borrow_mut().push(url[url.rfind('/').unwrap() + 1..].to_string());
            if url.ends_with("/SHA256SUMS.txt") {
                Ok(bytes.clone())
            } else if url.ends_with("/SHA256SUMS.txt.sig") {
                Ok(sig.clone().into_bytes())
            } else {
                Err(format!(
                    "only the checksum file and its signature are fetched before offering: {url}"
                ))
            }
        }
    }

    #[test]
    fn update_offered_only_when_signed_for_its_tag() {
        let dir = TempDir::new(); // a release that isn't offered is logged with the reason
        let guard = Guard::new(dir.join("error.log"));
        let (key, other) = (Signer::new(1), Signer::new(2));
        let verify = |data: &[u8], sig: &str| key.verifies(data, sig);
        const SUMS: &str = "# version 1.7.0\r\n0123abcd  HdrSwitch.exe\r\n";
        let fetched = RefCell::new(Vec::new());
        let offered =
            |tag: &str, current, get: Get| offer(&release_for(tag), current, get, &verify, &guard).expect("both files are served");

        let r = offered("v1.7.0", V161, &serve(&key, SUMS, &fetched));
        assert_eq!(
            Some("1.7.0".to_string()),
            r.map(|r| r.version.to_string()),
            "signed, and built as the tag says: offered"
        );
        assert_eq!(
            "SHA256SUMS.txt,SHA256SUMS.txt.sig",
            fetched.borrow().join(","),
            "only the two small files are fetched"
        );
        assert_eq!("", text_of(&dir.join("error.log")), "and nothing is logged");

        assert_eq!(
            None,
            offered("v99.0.0", V161, &serve(&key, SUMS, &fetched)),
            "an older signed build under a newer tag is not offered"
        );
        assert!(
            text_of(&dir.join("error.log"))
                .contains("  Update to 99.0.0 not offered: the release is tagged 99.0.0 but was built as 1.7.0\r\n"),
            "and the log says why"
        );
        assert_eq!(
            None,
            offered("v1.7.1", V161, &serve(&key, SUMS, &fetched)),
            "a tag one step off is not offered"
        );
        assert_eq!(
            None,
            offered("v1.7.0", Version(1, 8, 0), &serve(&key, SUMS, &fetched)),
            "a downgrade is not offered"
        );
        assert_eq!(
            None,
            offered("v1.7.0", V161, &serve(&key, "0123abcd  HdrSwitch.exe\r\n", &fetched)),
            "a checksum file without a version (signed before it carried one) is not offered"
        );
        assert_eq!(
            None,
            offered("v1.7.0", V161, &serve(&other, SUMS, &fetched)),
            "signed by another key: not offered"
        );
        assert_eq!(
            None,
            offered("v1.7.0", V161, &serve(&key, "# version 1.7.0\r\n0123abcd  other.exe\r\n", &fetched)),
            "no checksum for the exe: not offered"
        );

        // A signature over different contents: the file was changed after signing.
        let honest = serve(&key, SUMS, &fetched);
        let changed = |url: &str, limit: usize| {
            if url.ends_with("/SHA256SUMS.txt") {
                Ok(b"# version 99.0.0\r\n0123abcd  HdrSwitch.exe\r\n".to_vec())
            } else {
                honest(url, limit)
            }
        };
        assert_eq!(
            None,
            offered("v99.0.0", V161, &changed),
            "a version changed after signing: not offered"
        );
        let no_sig = |url: &str, limit: usize| {
            if url.ends_with(".sig") {
                Ok(Vec::new())
            } else {
                honest(url, limit)
            }
        };
        assert_eq!(None, offered("v1.7.0", V161, &no_sig), "an empty signature: not offered");

        let log = text_of(&dir.join("error.log"));
        for why in [
            "Update to 1.7.1 not offered: the release is tagged 1.7.1 but was built as 1.7.0",
            "Update to 1.7.0 not offered: the release's checksum file doesn't say which version it is",
            "Update to 1.7.0 not offered: the release's signature doesn't match",
            "Update to 1.7.0 not offered: the release has no checksum for HdrSwitch.exe",
            "Update to 99.0.0 not offered: the release's signature doesn't match",
        ] {
            assert!(log.contains(&format!("  {why}\r\n")), "the log says: {why}\n{log}");
        }
        assert!(
            !log.contains("Update to 1.7.0 not offered: the release isn't newer"),
            "a downgrade isn't even fetched"
        );

        let offline = |_: &str, _: usize| Err("offline".to_string());
        assert_eq!(
            Err("offline".to_string()),
            offer(RELEASE_JSON, V161, &offline, &verify, &guard),
            "a file that can't be fetched: no offer, and the caller hears why"
        );
    }

    #[test]
    fn update_install_checks_again() {
        let key = Signer::new(1);
        let verify = |data: &[u8], sig: &str| key.verifies(data, sig);
        let exe = vec![0x4d, 0x5a, 1, 2, 3];
        let sums = format!("# version 1.7.0\r\n{}  HdrSwitch.exe\r\n", digest(&exe));
        let sig = key.sign(sums.as_bytes());
        let r = parse(RELEASE_JSON, V161).unwrap();
        let install = |r: &Release, sig: &str, exe: Vec<u8>, current| checked(r, sums.as_bytes(), sig, exe, current, &verify, &digest);

        assert_eq!(
            Ok(exe.clone()),
            install(&r, &sig, exe.clone(), V161),
            "signed, the tag's version, the exe matches"
        );
        assert_eq!(
            Err("the download doesn't match its checksum – nothing was changed.".to_string()),
            install(&r, &sig, vec![0x4d, 0x5a, 9], V161),
            "an exe that doesn't match"
        );
        assert_eq!(
            Err("the release is tagged 99.0.0 but was built as 1.7.0 – nothing was changed.".to_string()),
            install(&parse(&release_for("v99.0.0"), V161).unwrap(), &sig, exe.clone(), V161),
            "a tag that isn't the signed version"
        );
        assert_eq!(
            Err("the release isn't newer than 1.7.0 – nothing was changed.".to_string()),
            install(&r, &sig, exe.clone(), V170),
            "not newer than this copy"
        );
        assert_eq!(
            Err("the release's signature doesn't match – nothing was changed.".to_string()),
            install(&r, "", exe.clone(), V161),
            "no signature"
        );
        let no_hash = |_: &[u8]| String::new();
        assert!(
            checked(&r, sums.as_bytes(), &sig, exe, V161, &verify, &no_hash).is_err(),
            "a hash that couldn't be taken matches nothing"
        );
    }

    #[test]
    fn update_waits_for_games() {
        assert!(!update_must_wait(0, false, false), "nothing running: it installs");
        assert!(update_must_wait(1, false, false), "a followed game is running");
        assert!(update_must_wait(0, true, false), "the countdown back to SDR / the saved resolution");
        assert!(update_must_wait(0, false, true), "Steam is starting a game");
    }

    // ---- tests\PropSafetyTests.cs, "the updater" ----

    /// A version from a small range, so that two of them are often the same or one apart.
    fn small_version(g: &mut Gen) -> Version {
        Version(g.int(0, 2) as i32, g.int(0, 2) as i32, g.int(0, 3) as i32)
    }

    const OWN_DOWNLOADS: &str = "https://github.com/sxnfer/game-display-switch/releases/download/";
    const OLD_DOWNLOADS: &str = "https://github.com/sxnfer/hdr-auto-switch/releases/download/";

    /// A release as GitHub lists it. A file whose address is None is not in the release.
    fn release_json(tag: &str, exe_url: Option<&str>, sums_url: Option<&str>, sig_url: Option<&str>) -> String {
        let assets: Vec<String> = [
            ("HdrSwitch.exe", exe_url),
            ("SHA256SUMS.txt", sums_url),
            ("SHA256SUMS.txt.sig", sig_url),
        ]
        .into_iter()
        .filter_map(|(name, url)| Some(format!(r#"{{"name":"{name}","browser_download_url":"{}"}}"#, url?)))
        .collect();
        format!(r#"{{"tag_name":"{tag}","assets":[{}]}}"#, assets.join(","))
    }

    /// A release with only its version, as the install check is handed it.
    fn tagged(version: Version) -> Release {
        Release {
            version,
            exe_url: String::new(),
            sums_url: String::new(),
            sig_url: String::new(),
        }
    }

    #[derive(Debug)]
    struct OfferCase {
        current: Version,
        tag: Version,
        signed: Version,
        version_lines: i64, // how many "# version" lines the signed file has
        hash_line: bool,    // it has the exe's checksum
        sig: i64,           // 0 signed by the key, 1 by another key, 2 empty, 3 not a signature
        foreign: i64,       // which of the three files is hosted elsewhere, or -1
        sig_asset: bool,    // the release has a .sig file at all
        sums: String,
    }

    // An old signed build could be put up under a higher tag and every copy would install it, again and again: the
    // signature covered a file that named no version. And a release was offered before anything was checked. Now a
    // release is offered only if its checksum file is signed by the key, names exactly one version, that version is
    // the tag and newer than the running copy, and only the two small files are fetched to decide. (5f14e84, 06a11fd)
    #[test]
    fn prop_safe_update_offered_only_when_everything_holds() {
        let dir = TempDir::new(); // a release that isn't offered is logged with the reason
        let guard = Guard::new(dir.join("error.log"));
        let (key, other) = (Signer::new(1), Signer::new(2));
        let verify = |data: &[u8], sig: &str| key.verifies(data, sig);
        let mut offered = 0;
        prop::for_all(
            "an update is offered exactly when it is signed, names one version, and that is the tag and newer",
            150,
            |g| {
                let current = small_version(g);
                let tag = if g.one_in(4) {
                    small_version(g)
                } else {
                    Version(current.0, current.1 + g.int(0, 1) as i32, current.2 + 1)
                };
                let signed = if g.one_in(4) { small_version(g) } else { tag };
                let version_lines = g.pick(&[1, 1, 1, 1, 1, 0, 2, 3]);
                let hash_line = !g.one_in(8);
                let sig = g.pick(&[0, 0, 0, 0, 0, 1, 2, 3]);
                let foreign = if g.one_in(8) { g.int(0, 2) } else { -1 };
                let sig_asset = !g.one_in(8);

                let mut lines = Vec::new();
                if g.bool() {
                    lines.push("# built by CI".to_string());
                }
                for i in 0..version_lines {
                    let version = if i == 0 || g.bool() { signed } else { small_version(g) };
                    lines.push(format!("# version {version}"));
                }
                lines.push(format!("0123abcd  {}", if hash_line { "HdrSwitch.exe" } else { "other.exe" }));
                let nl = g.pick(&["\n", "\r\n"]);
                let sums = g.shuffle(lines).join(nl) + nl;
                OfferCase {
                    current,
                    tag,
                    signed,
                    version_lines,
                    hash_line,
                    sig,
                    foreign,
                    sig_asset,
                    sums,
                }
            },
            |o| {
                let sums = o.sums.as_bytes();
                let sig = match o.sig {
                    0 => key.sign(sums),
                    1 => other.sign(sums),
                    2 => String::new(),
                    _ => "not base64!".to_string(),
                };
                let fetched = RefCell::new(Vec::new());
                let serve = |url: &str, _: usize| {
                    let name = &url[url.rfind('/').unwrap() + 1..];
                    fetched.borrow_mut().push(name.to_string());
                    match name {
                        "SHA256SUMS.txt" => Ok(sums.to_vec()),
                        "SHA256SUMS.txt.sig" => Ok(sig.clone().into_bytes()),
                        _ => Err(format!("fetched before the release was checked: {url}")),
                    }
                };
                let tag = format!("v{}", o.tag);
                let ours = format!("{OWN_DOWNLOADS}{tag}/");
                let theirs = format!("https://github.com/someone-else/game-display-switch/releases/download/{tag}/");
                let at = |file: i64, name: &str| format!("{}{name}", if o.foreign == file { &theirs } else { &ours });
                let sig_url = o.sig_asset.then(|| at(2, "SHA256SUMS.txt.sig"));
                let json = release_json(
                    &tag,
                    Some(&at(0, "HdrSwitch.exe")),
                    Some(&at(1, "SHA256SUMS.txt")),
                    sig_url.as_deref(),
                );

                let listed = o.foreign < 0 && o.sig_asset && o.tag > o.current;
                let believed = o.sig == 0 && o.version_lines == 1 && o.signed == o.tag && o.signed > o.current && o.hash_line;

                let r = match offer(&json, o.current, &serve, &verify, &guard) {
                    Ok(r) => r,
                    Err(e) => return Some(e),
                };
                offered += usize::from(r.is_some());
                if r.is_some() != (listed && believed) {
                    return Some(
                        if r.is_some() {
                            "offered, but it must not be"
                        } else {
                            "not offered, but everything holds"
                        }
                        .to_string(),
                    );
                }
                if let Some(r) = r.filter(|r| r.version != o.tag) {
                    return Some(format!("offered as {}", r.version));
                }
                let got = fetched.borrow().join(",");
                if got != if listed { "SHA256SUMS.txt,SHA256SUMS.txt.sig" } else { "" } {
                    return Some(format!("fetched to decide: \"{got}\""));
                }

                // The same decision once more at install, where the tag is whatever was offered earlier.
                let problem = problem(&tagged(o.tag), sums, &sig, o.current, &verify);
                match problem {
                    None if !believed => Some("believed at install, but it must not be".to_string()),
                    Some(problem) if believed => Some(format!("refused at install: {problem}")),
                    _ => None,
                }
            },
        );
        assert!(offered >= 10, "some of the releases tried are ones to offer: {offered}");
    }

    #[derive(Debug)]
    struct Tamper {
        exe: Vec<u8>,
        kind: i64,
        at: usize,
        xor: u8,
        nl: &'static str,
        extra: &'static str,
    }

    // Only a signed checksum file is believed, and the exe only if it matches that file: one byte changed anywhere
    // (in the checksum file, the signature or the exe) and nothing is installed. A signature that is empty, cut short
    // or no base64 is refused, not thrown on (an empty one used to throw inside the RSA check). (06a11fd, 5f14e84)
    #[test]
    fn prop_safe_update_refuses_anything_changed() {
        let (key, other) = (Signer::new(1), Signer::new(2));
        let verify = |data: &[u8], sig: &str| key.verifies(data, sig);
        prop::for_all(
            "a release with any one thing changed after signing is never installed",
            150,
            |g| Tamper {
                exe: g.bytes(1, 64),
                kind: g.int(0, 7),
                at: g.int(0, 100_000) as usize,
                xor: g.int(1, 255) as u8,
                nl: g.pick(&["\n", "\r\n"]),
                extra: g.pick(&["!", "*", "-", "_", "\u{e9}", "%"]),
            },
            |t| {
                let mut sums = format!("# version 1.7.0{}{}  HdrSwitch.exe{}", t.nl, digest(&t.exe), t.nl).into_bytes();
                let mut sig = key.sign(&sums);
                let mut raw = signature_bytes(&sig).unwrap();
                let mut exe = t.exe.clone();
                let flip = |bytes: &mut Vec<u8>| {
                    let i = t.at % bytes.len();
                    bytes[i] ^= t.xor;
                };
                match t.kind {
                    1 => flip(&mut sums), // the checksum file
                    2 => {
                        flip(&mut raw); // the signature
                        sig = to_base64(&raw);
                    }
                    3 => sig = to_base64(&raw[..if t.xor % 2 == 0 { 0 } else { t.at % raw.len() }]), // cut short, or empty
                    4 => sig.insert_str(t.at % (sig.len() + 1), t.extra),                            // no longer base64
                    5 => flip(&mut exe),                                                             // the exe
                    6 => sig = other.sign(&sums),                                                    // someone else's key
                    7 => sig = format!(" {sig}{}", t.nl),                                            // as a file holds it: still good
                    _ => {}
                }
                let intact = t.kind == 0 || t.kind == 7;
                let signed = intact || t.kind == 5;

                if verify(&sums, &sig) != signed {
                    return Some(
                        if signed {
                            "a good signature was refused"
                        } else {
                            "the signature was accepted"
                        }
                        .to_string(),
                    );
                }
                let r = tagged(V170);
                if problem(&r, &sums, &sig, V161, &verify).is_none() != signed {
                    return Some(
                        if signed {
                            "a good checksum file was refused"
                        } else {
                            "the checksum file was believed"
                        }
                        .to_string(),
                    );
                }
                let installed = match checked(&r, &sums, &sig, exe.clone(), V161, &verify, &digest) {
                    Ok(installed) => installed == exe,
                    Err(e) if e.ends_with("nothing was changed.") => false,
                    Err(e) => return Some(format!("failed with: {e}")),
                };
                match (installed, intact) {
                    (true, false) => Some("it would have been installed".to_string()),
                    (false, true) => Some("an untouched release was refused".to_string()),
                    _ => None,
                }
            },
        );
    }

    // The version a checksum file was signed for is its one "# version 1.2.3" line, wherever it stands and however
    // it is spaced. No such line, two of them (even the same twice), or one that is no version: none is believed. (5f14e84)
    #[test]
    fn prop_safe_signed_version_is_the_one_version_line() {
        prop::for_all(
            "a checksum file names a version only through exactly one well-formed version line",
            0,
            |g| {
                let v = Version(g.int(0, 30) as i32, g.int(0, 30) as i32, g.int(0, 30) as i32);
                let text = if v.2 == 0 && g.bool() {
                    format!("{}.{}", v.0, v.1)
                } else {
                    v.to_string()
                };
                let count = g.pick(&[1, 1, 1, 1, 0, 2, 3]);
                let broken = g.one_in(6);

                let mut lines = Vec::new();
                for i in 0..count {
                    let (indent, gap, space) = (
                        g.pick(&["", " ", "\t", "  "]),
                        g.pick(&["", " ", "  ", "\t"]),
                        g.pick(&[" ", "\t", "  ", " \t "]),
                    );
                    let version = if i == 0 || g.bool() {
                        text.clone()
                    } else {
                        format!("{}.{}.{}", g.int(0, 30), g.int(0, 30), g.int(0, 30))
                    };
                    lines.push(format!("{indent}#{gap}version{space}{version}{}", g.pick(&["", " ", "\t"])));
                }
                if broken {
                    lines.push(g.pick(&[
                        "# version".to_string(),
                        "# version one.two".to_string(),
                        format!("# version {text} extra"),
                        format!("# version v{text}"),
                        "# version 7".to_string(),
                        format!("#version {text};"),
                    ]));
                }
                for _ in 0..g.sized(0, 5) {
                    let noise = [
                        "0123abcd  HdrSwitch.exe",
                        "beef *HdrSwitch.exe",
                        "# built by CI",
                        "",
                        "  ",
                        "version 9.9.9",
                        "# Version 9.9.9",
                        "# versions 9.9.9",
                        "#",
                        "9.9.9",
                        "# the version 9.9.9",
                        "ffff  version 9.9.9",
                    ];
                    lines.push(g.pick(&noise).to_string());
                }
                let mut all = String::new();
                for line in g.shuffle(lines) {
                    all += &line;
                    all += g.pick(&["\n", "\r\n"]);
                }
                if g.one_in(5) {
                    all.truncate(all.trim_end_matches(['\r', '\n']).len());
                }
                (all, (count == 1 && !broken).then_some(v))
            },
            |(text, want)| {
                let got = signed_version(text);
                (got != *want).then(|| format!("gave {got:?}"))
            },
        );
    }

    // A file is downloaded only from the app's own repository, under its new name or its old one. A release whose
    // exe, checksum file or signature is hosted anywhere else is not offered at all. (ebbe317)
    #[test]
    fn prop_safe_update_only_from_own_repository() {
        prop::for_all(
            "a release with a file hosted outside the app's repository is ignored",
            0,
            |g| {
                let names = ["HdrSwitch.exe", "SHA256SUMS.txt", "SHA256SUMS.txt.sig"];
                let foreign = if g.one_in(3) { -1 } else { g.int(0, 2) };
                let mut urls = Vec::new();
                for (i, name) in names.into_iter().enumerate() {
                    let mut own = g.pick(&[OWN_DOWNLOADS, OLD_DOWNLOADS]).to_string();
                    if g.one_in(3) {
                        // GitHub doesn't mind the case.
                        own = own.chars().map(|c| if g.bool() { c.to_ascii_uppercase() } else { c }).collect();
                    }
                    let word = g.text(prop::LOWER, 1, 8);
                    let prefix = if i as i64 != foreign {
                        own
                    } else {
                        let mut cut = own.clone();
                        cut.remove(g.int(8, own.len() as i64 - 1) as usize);
                        g.pick(&[
                            format!("https://github.com/{word}/game-display-switch/releases/download/"),
                            format!("https://github.com/sxnfer/{word}/releases/download/"),
                            format!("https://github.com/sxnfer/game-display-switch-{word}/releases/download/"),
                            format!("https://github.com/sxnfer-{word}/game-display-switch/releases/download/"),
                            format!("https://github.com.{word}.example/sxnfer/game-display-switch/releases/download/"),
                            format!("https://{word}.github.com/sxnfer/game-display-switch/releases/download/"),
                            "http://github.com/sxnfer/game-display-switch/releases/download/".to_string(),
                            format!("https://{word}.example/?from={own}"),
                            format!("https://{word}.example/sxnfer/game-display-switch/releases/download/"),
                            "https://github.com/sxnfer/game-display-switch/archive/".to_string(),
                            "https://github.com/sxnfer/game-display-switch/releases/".to_string(),
                            cut,
                            String::new(),
                        ])
                    };
                    urls.push(format!("{prefix}v1.7.0/{name}"));
                }
                (urls, foreign >= 0)
            },
            |(urls, foreign)| {
                let r = parse(&release_json("v1.7.0", Some(&urls[0]), Some(&urls[1]), Some(&urls[2])), V161);
                match r {
                    Some(_) if *foreign => Some("accepted".to_string()),
                    None if !*foreign => Some("a release from the app's own repository was ignored".to_string()),
                    Some(r) if [&r.exe_url, &r.sums_url, &r.sig_url] != [&urls[0], &urls[1], &urls[2]] => {
                        Some("the addresses were mixed up".to_string())
                    }
                    _ => None,
                }
            },
        );
    }

    // An update restarts the app, which puts back what it switched, in the middle of a game. So it waits whenever
    // a followed game runs, the countdown back to SDR runs, or Steam is starting a game: any one of them is enough. (5f14e84)
    #[test]
    fn prop_safe_update_waits_while_anything_holds_it() {
        prop::for_all_holds(
            "an update is put in place only when no game runs, no countdown runs and Steam starts nothing",
            0,
            |g| {
                let some = g.int(0, 50) as usize;
                (g.pick(&[0, 0, 1, 2, some, i32::MAX as usize]), g.bool(), g.bool())
            },
            |&(games, counting_down, steam)| update_must_wait(games, counting_down, steam) != (games == 0 && !counting_down && !steam),
        );
    }

    // ---- this port's own ----

    #[test]
    fn a_dev_build_never_updates_itself() {
        assert!(!enabled(Version(0, 0, 0)), "0.0.0: built without a version");
        assert!(enabled(Version(0, 0, 1)) && enabled(Version(2, 2, 0)), "a released one does");
        if crate::VERSION == "0.0.0" {
            assert!(!enabled(current()), "this build is one");
        }
        assert_eq!(crate::VERSION, current().to_string(), "the version the app was built as");
    }

    #[test]
    fn versions_read_as_dot_net_reads_them() {
        assert_eq!(Some(Version(1, 2, 3)), Version::parse("1.2.3"));
        assert_eq!(Some(Version(1, 2, 0)), Version::parse("1.2"), "two parts: the third is 0");
        assert_eq!(Some(Version(1, 2, 3)), Version::parse("1.2.3.4"), "a fourth is dropped");
        assert_eq!(
            Some(Version(1, 2, 3)),
            Version::parse(" 1.+2.\t03 "),
            "spaces and a plus, as int.Parse takes them"
        );
        assert_eq!(Some(Version(0, 0, 0)), Version::parse("-0.0"));
        for no in [
            "",
            "1",
            "1.2.3.4.5",
            "1..3",
            "1.2.",
            "v1.2.3",
            "1.-2.3",
            "1.2.x",
            "1.2.2147483648",
            "1.2.3-beta",
            "1.2 3.4",
            "١.٢.٣",
        ] {
            assert_eq!(None, Version::parse(no), "{no:?}");
        }
        assert!(
            Version(1, 10, 0) > Version(1, 9, 9) && Version(2, 0, 0) > Version(1, 99, 99),
            "numbers, not text"
        );
        assert_eq!("1.10.0", Version(1, 10, 0).to_string());
    }

    #[test]
    fn json_is_read_by_hand() {
        let text = |s: &str| Json::Text(s.to_string());
        assert_eq!(
            Some(text("a\"b\\c/d\u{8}\u{c}\n\r\t")),
            json(r#" "a\"b\\c\/d\b\f\n\r\t" "#),
            "the short escapes"
        );
        assert_eq!(
            Some(text("é€😀 é")),
            json(r#""\u00e9\u20AC\ud83d\ude00 é""#),
            "\\u, a pair, and plain UTF-8"
        );
        assert_eq!(
            Some(text("\u{fffd}A\u{fffd}")),
            json(r#""\ud83d\u0041\ude00""#),
            "half a pair is no character"
        );
        assert_eq!(
            Some(Json::List(vec![
                Json::Other,
                Json::Other,
                Json::Other,
                Json::Other,
                Json::Other,
                Json::Other
            ])),
            json("[1, -2.5e+3, 0, true, false, null]"),
            "numbers and the three words"
        );
        let nested = json(r#"{"a":{"b":[{"c":"d"},[],{}]},"a":"later"}"#).unwrap();
        let Json::Object(fields) = &nested else { panic!("an object") };
        assert_eq!(2, fields.len());
        assert_eq!(
            Json::Object(vec![(
                "b".to_string(),
                Json::List(vec![
                    Json::Object(vec![("c".to_string(), text("d"))]),
                    Json::List(vec![]),
                    Json::Object(vec![])
                ])
            )]),
            fields[0].1,
            "objects and lists inside each other"
        );
        assert_eq!(Some(&text("later")), field(fields, "a"), "a name given twice: the later one");
        assert_eq!(None, field(fields, "A"), "names are case-sensitive");

        for broken in [
            "",
            "{",
            "[1,]",
            "[1 2]",
            r#"{"a"}"#,
            r#"{"a":}"#,
            r#"{a:1}"#,
            r#"{"a":1,}"#,
            r#""open"#,
            r#""\x""#,
            r#""\u12""#,
            "tru",
            "nul",
            "1 2",
            "{} x",
            "--",
            "'a'",
        ] {
            assert_eq!(None, json(broken), "{broken:?}");
        }
        assert!(
            json(&format!("{}1{}", "[".repeat(100), "]".repeat(100))).is_some(),
            "100 levels are read"
        );
        assert_eq!(
            None,
            json(&format!("{}1{}", "[".repeat(100_000), "]".repeat(100_000))),
            "100000 are refused, not followed"
        );
        assert!(json(REAL_JSON).is_some(), "what GitHub really sends");
    }

    #[test]
    fn a_release_that_is_not_one_is_never_offered() {
        let own = format!("{OWN_DOWNLOADS}v1.7.0/");
        let (exe, sums, sig) = (
            format!("{own}HdrSwitch.exe"),
            format!("{own}SHA256SUMS.txt"),
            format!("{own}SHA256SUMS.txt.sig"),
        );
        let full = release_json("v1.7.0", Some(&exe), Some(&sums), Some(&sig));
        assert!(parse(&full, V161).is_some(), "all three files, from the app's repository");
        assert!(
            parse(&full.replace("game-display-switch", "hdr-auto-switch"), V161).is_some(),
            "or under its old name"
        );
        assert!(
            parse(&full.replace("https://github.com", "HTTPS://GitHub.COM"), V161).is_some(),
            "in any case"
        );
        assert_eq!(None, parse(&release_json("v1.7.0", None, Some(&sums), Some(&sig)), V161), "no exe");
        assert_eq!(
            None,
            parse(&release_json("v1.7.0", Some(&exe), None, Some(&sig)), V161),
            "no checksum file"
        );
        assert_eq!(
            None,
            parse(&release_json("v1.7.0", Some(&exe), Some(&sums), None), V161),
            "no signature"
        );
        for file in [&exe, &sums, &sig] {
            for elsewhere in [
                file.replace("https://github.com/", "https://github.com.example/"),
                file.replace("https://", "http://"),
                file.replace("sxnfer", "someone"),
                file.replace("github", "g\u{131}thub"),
                file.replace("/releases/download/", "/releases/"),
            ] {
                assert_eq!(None, parse(&full.replace(file.as_str(), &elsewhere), V161), "{elsewhere}");
            }
        }
        assert!(
            parse(&full.replace("v1.7.0\"", "V1.7\""), V161).is_some(),
            "a tag with a big V and two numbers"
        );
        for not_a_release in [
            "",
            "[]",
            "not json",
            r#"{"assets":[]}"#,
            r#"{"tag_name":17,"assets":[]}"#,
            r#"{"tag_name":"v1.7.0"}"#,
            r#"{"tag_name":"v1.7.0","assets":"none"}"#,
            r#"{"tag_name":"v1.7.0","assets":{"name":"HdrSwitch.exe"}}"#,
            r#"{"message":"API rate limit exceeded","documentation_url":"https://docs.github.com/"}"#,
        ] {
            assert_eq!(None, parse(not_a_release, V161), "{not_a_release:?}");
        }
        let nameless = full.replacen(r#""name":"HdrSwitch.exe","#, "", 1);
        assert_eq!(
            None,
            parse(&nameless, V161),
            "a file without a name: the whole answer is dropped, as the C# app does"
        );
        let odd = full.replacen("[{", r#"[7,"text",{"name":null,"browser_download_url":null},{"#, 1);
        assert_eq!(parse(&full, V161), parse(&odd, V161), "entries that are no files are passed over");
        let twice = full.replacen(
            "]}",
            &format!(r#",{{"name":"HdrSwitch.exe","browser_download_url":"{own}Later.exe"}}]}}"#),
            1,
        );
        assert_eq!(
            Some(format!("{own}Later.exe")),
            parse(&twice, V161).map(|r| r.exe_url),
            "a name listed twice: the later one"
        );
    }

    #[test]
    fn a_signature_is_base64_and_not_empty() {
        assert_eq!(Some(b"any carnal pleas".to_vec()), base64("YW55IGNhcm5hbCBwbGVhcw=="));
        assert_eq!(Some(b"any carnal pleasu".to_vec()), base64("YW55IGNhcm5hbCBwbGVhc3U="));
        assert_eq!(
            Some(b"any carnal pleasur".to_vec()),
            base64("YW55IGNh\r\ncm5hbCBw bGVhc3Vy\t"),
            "line breaks and spaces inside"
        );
        assert_eq!(Some(vec![0xfb, 0xff, 0xfe]), base64("+//+"));
        for no in [
            "YW55I",
            "YW55IA=",
            "YW=5",
            "=AAA",
            "YQ===",
            "YW55-A==",
            "YW55_A==",
            "not base64!",
            "é===",
            "YW55\u{b}",
        ] {
            assert_eq!(None, base64(no), "{no:?}");
        }
        for len in 0..40usize {
            let bytes: Vec<u8> = (0..len).map(|i| (i * 37 + len) as u8).collect();
            assert_eq!(Some(bytes.clone()), base64(&to_base64(&bytes)), "{len} bytes there and back");
        }
        assert_eq!(Some(vec![1, 2, 3]), signature_bytes(" AQID\r\n"), "as a file holds it");
        assert_eq!(None, signature_bytes(""), "empty");
        assert_eq!(None, signature_bytes(" \n"), "only spaces");
        assert_eq!(None, signature_bytes("not base64!"), "garbage");
        assert_eq!(
            "?# version 1.0\n",
            ascii(b"\xff# version 1.0\n"),
            "a byte that is no ASCII reads as a question mark"
        );
    }

    #[test]
    fn install_downloads_all_three_and_checks_them_again() {
        let key = Signer::new(1);
        let verify = |data: &[u8], sig: &str| key.verifies(data, sig);
        let exe = b"MZ new version".to_vec();
        let sums = format!("# version 1.7.0\r\n{}  HdrSwitch.exe\r\n", digest(&exe));
        let sig = key.sign(sums.as_bytes());
        let r = parse(RELEASE_JSON, V161).unwrap();
        let did = RefCell::new(Vec::new());
        let get = |url: &str, limit: usize| {
            let name = &url[url.rfind('/').unwrap() + 1..];
            did.borrow_mut().push(format!("{name} up to {limit}"));
            Ok(match name {
                "SHA256SUMS.txt" => sums.clone().into_bytes(),
                "SHA256SUMS.txt.sig" => sig.clone().into_bytes(),
                _ => exe.clone(),
            })
        };
        let step = |s: UpdateStep| did.borrow_mut().push(step_text(s).to_string());
        assert_eq!(Ok(exe.clone()), download_with(&r, V161, &get, &verify, &digest, &step));
        assert_eq!(
            [
                "SHA256SUMS.txt up to 2097152",
                "SHA256SUMS.txt.sig up to 2097152",
                "HdrSwitch.exe up to 67108864",
                "Verifying"
            ][..],
            did.borrow()[..],
            "the two small files, the exe, and only then Verifying"
        );
        assert_eq!(
            Err("the release isn't newer than 1.7.0 – nothing was changed.".to_string()),
            download_with(&r, V170, &get, &verify, &digest, &step),
            "checked against the running copy again"
        );
        let other_exe = |url: &str, limit: usize| {
            if url.ends_with(".exe") {
                Ok(b"MZ swapped".to_vec())
            } else {
                get(url, limit)
            }
        };
        assert_eq!(
            Err("the download doesn't match its checksum – nothing was changed.".to_string()),
            download_with(&r, V161, &other_exe, &verify, &digest, &step),
            "an exe changed since the offer"
        );
        did.borrow_mut().clear();
        let offline = |_: &str, _: usize| Err("couldn't download from github.com (error 12007).".to_string());
        assert_eq!(
            Err("couldn't download from github.com (error 12007).".to_string()),
            download_with(&r, V161, &offline, &verify, &digest, &step)
        );
        assert!(did.borrow().is_empty(), "a failed download never gets to Verifying");
    }

    #[test]
    fn the_button_and_the_line_under_it() {
        let steps = [
            (UpdateStep::Ready, "Update"),
            (UpdateStep::Downloading, "Downloading"),
            (UpdateStep::Verifying, "Verifying"),
            (UpdateStep::Restarting, "Restarting"),
            (UpdateStep::AfterTheGame, "After the game"),
            (UpdateStep::Failed, "Update failed"),
        ];
        for (step, text) in steps {
            assert_eq!(text, step_text(step));
        }
        assert_eq!(
            Some("Update failed: the release's signature doesn't match – nothing was changed.".to_string()),
            note(
                Some("the release's signature doesn't match – nothing was changed."),
                UpdateStep::Ready
            )
        );
        assert_eq!(
            Some("Downloaded and checked. It installs once the game has closed and the display is back.".to_string()),
            note(None, UpdateStep::AfterTheGame)
        );
        assert_eq!(None, note(None, UpdateStep::Ready));
        assert_eq!(None, note(None, UpdateStep::Downloading));
        assert_eq!((700, 1400), (STEP_MS, FAILED_MS), "how long a step and a failure stay up");
    }

    // ---- the swap ----

    /// A folder with a "running" exe in it, and the error log.
    fn installed(old_bytes: &[u8]) -> (TempDir, std::path::PathBuf, Guard) {
        let dir = TempDir::new();
        let exe = dir.join("HdrSwitch.exe");
        fs::write(&exe, old_bytes).unwrap();
        let guard = Guard::new(dir.join("error.log"));
        (dir, exe, guard)
    }

    #[test]
    fn swap_puts_the_new_version_in_place() {
        let (dir, exe, guard) = installed(b"old version");
        fs::write(dir.join("HdrSwitch.old.exe"), b"the one before").unwrap(); // left by an update that was never cleaned up
        assert_eq!(Ok(()), swap(&exe, b"new version", &guard));
        assert_eq!(
            b"new version".to_vec(),
            fs::read(&exe).unwrap(),
            "the new bytes under the exe's name"
        );
        assert_eq!(
            b"old version".to_vec(),
            fs::read(dir.join("HdrSwitch.old.exe")).unwrap(),
            "the running one kept beside it"
        );
        assert!(!dir.join("HdrSwitch.new.exe").exists(), "nothing else left");
        assert_eq!("", text_of(&dir.join("error.log")), "nothing to report");

        clean_up(exe.parent().unwrap());
        assert!(!dir.join("HdrSwitch.old.exe").exists(), "the next start removes the old one");
        assert_eq!(b"new version".to_vec(), fs::read(&exe).unwrap());

        let renamed = dir.join("Display Switch.exe");
        fs::rename(&exe, &renamed).unwrap();
        assert_eq!(Ok(()), swap(&renamed, b"newer still", &guard));
        assert_eq!(
            b"newer still".to_vec(),
            fs::read(&renamed).unwrap(),
            "an exe the user renamed keeps its name"
        );
        assert!(!exe.exists());
    }

    #[test]
    fn swap_leaves_the_running_version_when_the_new_file_cannot_be_written() {
        let (dir, exe, guard) = installed(b"old version");
        fs::create_dir(dir.join("HdrSwitch.new.exe")).unwrap(); // something in the way of the new file
        let error = swap(&exe, b"new version", &guard).expect_err("the new file can't be written");
        assert!(!error.contains("put back"), "nothing had moved yet: {error}");
        #[cfg(windows)]
        assert!(error.starts_with("no permission to write to ") && error.ends_with('.'), "{error}");
        assert_eq!(
            b"old version".to_vec(),
            fs::read(&exe).unwrap(),
            "the running version is where it was"
        );
        assert!(!dir.join("HdrSwitch.old.exe").exists());

        let gone = dir.join("no such folder").join("HdrSwitch.exe");
        assert!(swap(&gone, b"new version", &guard).is_err(), "a folder that isn't there");
    }

    #[test]
    fn swap_puts_the_running_version_back_when_the_new_one_cannot_take_its_place() {
        // As `swap` leaves things after its first half: the running exe moved aside. Here the new file is missing.
        let (dir, exe, guard) = installed(b"old version");
        let (fresh, old) = (dir.join("HdrSwitch.new.exe"), dir.join("HdrSwitch.old.exe"));
        fs::rename(&exe, &old).unwrap();
        let original = fs::rename(&fresh, &exe).expect_err("there is no new file").to_string();

        assert_eq!(
            Err(original.clone()),
            put_in_place(&fresh, &exe, &old, &guard),
            "the original error is reported"
        );
        assert_eq!(
            b"old version".to_vec(),
            fs::read(&exe).unwrap(),
            "the running version is back under its name"
        );
        assert!(!old.exists(), "moved back, not copied");
        let log = text_of(&dir.join("error.log"));
        assert!(
            log.contains(&format!("  Update: putting the new version in place\r\n{original}\r\n")),
            "{log}"
        );
        assert!(!log.contains("moving the running version back"), "the move back worked: {log}");

        // Neither the new file nor the old one: nothing can be put back, and the message says what to do.
        fs::remove_file(&exe).unwrap();
        assert_eq!(
            Err(format!(
                "{original} HdrSwitch.exe couldn't be put back either: rename HdrSwitch.old.exe to HdrSwitch.exe."
            )),
            put_in_place(&fresh, &exe, &old, &guard)
        );
        let log = text_of(&dir.join("error.log"));
        assert!(
            log.contains("  Update: moving the running version back\r\n") && log.contains("  Update: copying the running version back\r\n"),
            "both tries are in the log: {log}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn swap_copies_the_running_version_back_when_it_cannot_be_moved() {
        use std::os::windows::fs::OpenOptionsExt;
        let (dir, exe, guard) = installed(b"old version");
        let (fresh, old) = (dir.join("HdrSwitch.new.exe"), dir.join("HdrSwitch.old.exe"));
        fs::rename(&exe, &old).unwrap();
        // Open for reading and shared for reading only (1: FILE_SHARE_READ): it can be read but not renamed.
        let held = fs::OpenOptions::new().read(true).share_mode(1).open(&old).unwrap();
        let result = put_in_place(&fresh, &exe, &old, &guard);
        drop(held);
        let error = result.expect_err("there is no new file");
        assert!(!error.contains("put back"), "the original error only: {error}");
        assert_eq!(
            b"old version".to_vec(),
            fs::read(&exe).unwrap(),
            "the running version is back under its name"
        );
        assert!(old.exists(), "by copy: the one that couldn't move is still there");
        let log = text_of(&dir.join("error.log"));
        assert!(log.contains("  Update: moving the running version back\r\n"), "{log}");
        assert!(!log.contains("copying the running version back"), "{log}");
    }

    #[test]
    fn clean_up_removes_what_an_update_left_and_never_fails() {
        let (dir, exe, _guard) = installed(b"this version");
        let folder = exe.parent().unwrap();
        clean_up(folder); // nothing to remove
        fs::write(dir.join("HdrSwitch.old.exe"), b"the one before").unwrap();
        fs::write(dir.join("HdrSwitch.new.exe"), b"half a download").unwrap();
        clean_up(folder);
        assert!(
            !dir.join("HdrSwitch.old.exe").exists() && !dir.join("HdrSwitch.new.exe").exists(),
            "both are gone"
        );
        assert_eq!(b"this version".to_vec(), fs::read(&exe).unwrap(), "the exe itself is not touched");

        // Something that can't be removed as a file stays, and nothing fails.
        fs::create_dir(dir.join("HdrSwitch.old.exe")).unwrap();
        fs::write(dir.join("HdrSwitch.old.exe").join("inside"), b"x").unwrap();
        clean_up(folder);
        assert!(dir.join("HdrSwitch.old.exe").exists());
        clean_up(&dir.join("no such folder"));
    }

    #[cfg(windows)]
    #[test]
    fn clean_up_leaves_a_locked_file_and_does_not_fail() {
        use std::os::windows::fs::OpenOptionsExt;
        let (dir, exe, _guard) = installed(b"this version");
        let old = dir.join("HdrSwitch.old.exe");
        fs::write(&old, b"still running").unwrap();
        // Shared with no one (0), as the exe of a copy that hasn't exited yet can't be removed.
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(&old).unwrap();
        clean_up(exe.parent().unwrap());
        assert!(old.exists(), "it is still there");
        drop(held);
        clean_up(exe.parent().unwrap());
        assert!(!old.exists(), "and goes once it is free");
    }

    #[test]
    fn a_new_version_that_does_not_start_is_reported() {
        let (dir, exe, guard) = installed(b"not a program");
        assert!(!start(&exe, &guard), "it didn't start");
        assert!(
            text_of(&dir.join("error.log")).contains("  Update: starting the new version\r\n"),
            "and the log says so"
        );
    }

    // ---- the network ----

    #[test]
    fn addresses_are_split_for_win_http() {
        assert_eq!(
            Some((true, "api.github.com", 443, "/repos/sxnfer/game-display-switch/releases/latest")),
            split_url("https://api.github.com/repos/sxnfer/game-display-switch/releases/latest")
        );
        assert_eq!(Some((true, "GitHub.com", 443, "/a?b=c#d")), split_url("HTTPS://GitHub.com/a?b=c#d"));
        assert_eq!(Some((false, "127.0.0.1", 8080, "/ok")), split_url("http://127.0.0.1:8080/ok"));
        assert_eq!(Some((true, "github.com", 443, "/")), split_url("https://github.com"));
        for no in [
            "",
            "github.com/x",
            "ftp://github.com/x",
            "https:///x",
            "https://user@github.com/x",
            "https://github.com:port/x",
            "https://github.com:99999/x",
            "https://github.com?x/y",
            "https://g\u{131}thub.com/x",
            "https://[::1]/x",
        ] {
            assert_eq!(None, split_url(no), "{no:?}");
        }
    }

    /// Answers requests on this PC until the checks end, each with the answer its path names. Gives its address
    /// and the requests it has seen.
    #[cfg(windows)]
    fn listen() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let requests = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut request = Vec::new();
                let mut byte = [0u8; 1];
                while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                    request.push(byte[0]);
                }
                let request = String::from_utf8_lossy(&request).to_string();
                let path = request.split(' ').nth(1).unwrap_or("").to_string();
                requests.lock().unwrap().push(request);
                let (status, more, body): (&str, &str, &[u8]) = match path.as_str() {
                    "/ok" => ("200 OK", "", b"the body\x00\xff"),
                    "/moved" => ("302 Found", "Location: /ok\r\n", b""),
                    "/big" => ("200 OK", "", &[b'x'; 1001]),
                    "/exact" => ("200 OK", "", &[b'x'; 1000]),
                    "/closed" => continue, // hangs up without a word
                    _ => ("404 Not Found", "", b"no such thing"),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{more}\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(body));
            }
        });
        (at, seen)
    }

    #[cfg(windows)]
    #[test]
    fn https_get_fetches_follows_and_fails_cleanly() {
        let (at, seen) = listen();
        assert_eq!(
            Ok(b"the body\x00\xff".to_vec()),
            https_get(&format!("{at}/ok"), 1000),
            "the body, byte for byte"
        );
        let first = seen.lock().unwrap()[0].clone();
        assert!(first.starts_with("GET /ok HTTP/1.1\r\n"), "{first}");
        assert!(
            first.contains(&format!("\r\nUser-Agent: game-display-switch/{}\r\n", current())),
            "the User-Agent the GitHub API requires: {first}"
        );

        assert_eq!(
            Ok(b"the body\x00\xff".to_vec()),
            https_get(&format!("{at}/moved"), 1000),
            "a redirect is followed"
        );
        let asked: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.split(' ').nth(1).unwrap_or("").to_string())
            .collect();
        assert_eq!(["/ok", "/moved", "/ok"][..], asked[..], "to where it points");

        assert_eq!(
            Err("127.0.0.1 answered 404.".to_string()),
            https_get(&format!("{at}/missing"), 1000)
        );
        assert_eq!(
            Ok(vec![b'x'; 1000]),
            https_get(&format!("{at}/exact"), 1000),
            "exactly the limit is fine"
        );
        assert_eq!(
            Err("the download from 127.0.0.1 is larger than expected.".to_string()),
            https_get(&format!("{at}/big"), 1000),
            "one byte over the limit"
        );
        let closed = https_get(&format!("{at}/closed"), 1000).expect_err("the connection closed without an answer");
        assert!(closed.starts_with("couldn't download from 127.0.0.1 (error "), "{closed}");
        assert_eq!(
            Ok(b"the body\x00\xff".to_vec()),
            https_get(&format!("{at}/ok"), 1000),
            "and the next one works again"
        );

        assert_eq!(
            Err("http://example.com/x is not an https address.".to_string()),
            https_get("http://example.com/x", 1000),
            "plain http anywhere but this PC is refused before anything is sent"
        );
        assert_eq!(Err("nonsense is not an address.".to_string()), https_get("nonsense", 1000));
        let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert!(https_get(&format!("http://{nobody}/ok"), 1000).is_err(), "nothing listens there");
    }
}
