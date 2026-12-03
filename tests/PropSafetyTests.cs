// Property checks for what keeps the user's PC and files safe: the updater (what it believes and when it installs),
// the one way the app saves its own files, the two logs, the crash-recovery notes (*.state) and the lists the user
// can edit by hand. Each property is a bug that was fixed, as the rule the fix established; the commit is named above
// it. See Property.cs for how a property is run.
//
// The updater's properties sign with two throwaway RSA keys made once per run, as the example checks do; no key is
// kept in the repository. The inputs are the same on every run, only the signatures' bytes differ.

using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;

namespace HdrSwitch.Tests
{
    static partial class Checks
    {
        // ---- the updater ----

        static System.Security.Cryptography.RSACryptoServiceProvider[] PropSafeKeys;

        /// <summary>The key the checks sign with, or another one the app is not told about.</summary>
        static System.Security.Cryptography.RSACryptoServiceProvider PropSafeKey(bool other)
        {
            if (PropSafeKeys == null)
            {
                var keys = new[] { new System.Security.Cryptography.RSACryptoServiceProvider(2048), new System.Security.Cryptography.RSACryptoServiceProvider(2048) };
                keys[0].PersistKeyInCsp = keys[1].PersistKeyInCsp = false;
                PropSafeKeys = keys;
            }
            return PropSafeKeys[other ? 1 : 0];
        }

        /// <summary>The public half the app is given in these checks.</summary>
        static string PropSafePublicKey()
        {
            return PropSafeKey(false).ToXmlString(false);
        }

        /// <summary>Signed as the release workflow signs: RSA, SHA256, PKCS#1 v1.5, base64.</summary>
        static string PropSafeSign(byte[] data, bool otherKey)
        {
            return Convert.ToBase64String(PropSafeKey(otherKey).SignData(data, "SHA256"));
        }

        static string PropSafeVersionText(Version v)
        {
            return v.Major + "." + v.Minor + "." + v.Build;
        }

        /// <summary>A version from a small range, so that two of them are often the same or one apart.</summary>
        static Version PropSafeVersion(Gen g)
        {
            return new Version(g.Int(0, 2), g.Int(0, 2), g.Int(0, 3));
        }

        const string PropSafeOwnDownloads = "https://github.com/sxnfer/game-display-switch/releases/download/";
        const string PropSafeOldDownloads = "https://github.com/sxnfer/hdr-auto-switch/releases/download/";

        /// <summary>A release as GitHub lists it. A file whose address is null is not in the release.</summary>
        static string PropSafeReleaseJson(string tag, string exeUrl, string sumsUrl, string sigUrl)
        {
            var assets = new List<string>();
            if (exeUrl != null) assets.Add("{\"name\":\"HdrSwitch.exe\",\"browser_download_url\":\"" + exeUrl + "\"}");
            if (sumsUrl != null) assets.Add("{\"name\":\"SHA256SUMS.txt\",\"browser_download_url\":\"" + sumsUrl + "\"}");
            if (sigUrl != null) assets.Add("{\"name\":\"SHA256SUMS.txt.sig\",\"browser_download_url\":\"" + sigUrl + "\"}");
            return "{\"tag_name\":\"" + tag + "\",\"assets\":[" + string.Join(",", assets) + "]}";
        }

        sealed class PropSafeOffer
        {
            public Version Current, Tag, Signed;
            public int VersionLines;   // how many "# version" lines the signed file has
            public bool HashLine;      // it has the exe's checksum
            public int Sig;            // 0 signed by the key, 1 by another key, 2 empty, 3 not a signature
            public int Foreign;        // which of the three files is hosted elsewhere, or -1
            public bool SigAsset;      // the release has a .sig file at all
            public string Sums;

            public override string ToString()
            {
                return "running " + Current + ", tag " + Tag + ", sig " + Sig + ", foreign " + Foreign + ", .sig " + SigAsset + ", sums " + Prop.Quote(Sums);
            }
        }

        // An old signed build could be put up under a higher tag and every copy would install it, again and again: the
        // signature covered a file that named no version. And a release was offered before anything was checked. Now a
        // release is offered only if its checksum file is signed by the key, names exactly one version, that version is
        // the tag and newer than the running copy – and only the two small files are fetched to decide. (5f14e84, 06a11fd)
        public static void PropSafeUpdateOfferedOnlyWhenEverythingHolds()
        {
            string dir = TempDir();   // a release that isn't offered is logged with the reason
            int offered = 0;
            try
            {
                string pub = PropSafePublicKey();
                Prop.ForAll("an update is offered exactly when it is signed, names one version, and that is the tag and newer", g =>
                {
                    var o = new PropSafeOffer { Current = PropSafeVersion(g) };
                    o.Tag = g.OneIn(4) ? PropSafeVersion(g) : new Version(o.Current.Major, o.Current.Minor + g.Int(0, 1), o.Current.Build + 1);
                    o.Signed = g.OneIn(4) ? PropSafeVersion(g) : o.Tag;
                    o.VersionLines = g.Pick(1, 1, 1, 1, 1, 0, 2, 3);
                    o.HashLine = !g.OneIn(8);
                    o.Sig = g.Pick(0, 0, 0, 0, 0, 1, 2, 3);
                    o.Foreign = g.OneIn(8) ? g.Int(0, 2) : -1;
                    o.SigAsset = !g.OneIn(8);

                    var lines = new List<string>();
                    if (g.Bool()) lines.Add("# built by CI");
                    for (int i = 0; i < o.VersionLines; i++)
                        lines.Add("# version " + PropSafeVersionText(i == 0 || g.Bool() ? o.Signed : PropSafeVersion(g)));
                    lines.Add("0123abcd  " + (o.HashLine ? "HdrSwitch.exe" : "other.exe"));
                    string nl = g.Pick("\n", "\r\n");
                    o.Sums = string.Join(nl, g.Shuffle(lines)) + nl;
                    return o;
                }, o =>
                {
                    byte[] sums = Encoding.ASCII.GetBytes(o.Sums);
                    string sig = o.Sig == 0 ? PropSafeSign(sums, false) : o.Sig == 1 ? PropSafeSign(sums, true) : o.Sig == 2 ? "" : "not base64!";
                    var fetched = new List<string>();
                    Func<string, byte[]> serve = url =>
                    {
                        string name = url.Substring(url.LastIndexOf('/') + 1);
                        fetched.Add(name);
                        if (name == "SHA256SUMS.txt") return sums;
                        if (name == "SHA256SUMS.txt.sig") return Encoding.ASCII.GetBytes(sig);
                        throw new InvalidOperationException("fetched before the release was checked: " + url);
                    };
                    string tag = "v" + PropSafeVersionText(o.Tag);
                    string ours = PropSafeOwnDownloads + tag + "/", theirs = "https://github.com/someone-else/game-display-switch/releases/download/" + tag + "/";
                    string json = PropSafeReleaseJson(tag, (o.Foreign == 0 ? theirs : ours) + "HdrSwitch.exe", (o.Foreign == 1 ? theirs : ours) + "SHA256SUMS.txt",
                        o.SigAsset ? (o.Foreign == 2 ? theirs : ours) + "SHA256SUMS.txt.sig" : null);

                    bool listed = o.Foreign < 0 && o.SigAsset && o.Tag > o.Current;
                    bool believed = o.Sig == 0 && o.VersionLines == 1 && o.Signed == o.Tag && o.Signed > o.Current && o.HashLine;

                    var r = Updater.Offer(json, o.Current, serve, pub);
                    if (r != null) offered++;
                    if ((r != null) != (listed && believed)) return r != null ? "offered, but it must not be" : "not offered, but everything holds";
                    if (r != null && r.Version != o.Tag) return "offered as " + r.VersionText;
                    string got = string.Join(",", fetched);
                    if (got != (listed ? "SHA256SUMS.txt,SHA256SUMS.txt.sig" : "")) return "fetched to decide: \"" + got + "\"";

                    // The same decision once more at install, where the tag is whatever was offered earlier.
                    string problem = Updater.Problem(new Updater.Release { Version = o.Tag }, sums, sig, pub, o.Current);
                    if ((problem == null) != believed) return problem == null ? "believed at install, but it must not be" : "refused at install: " + problem;
                    return null;
                }, cases: 150);
                Run.True(offered >= 10, "some of the releases tried are ones to offer: " + offered);
            }
            finally { Clean(dir); }
        }

        sealed class PropSafeTamper
        {
            public byte[] Exe;
            public int Kind, At, Xor;
            public string Nl, Extra;

            public override string ToString()
            {
                return "change " + Kind + " at " + At + " xor " + Xor + " extra " + Prop.Quote(Extra) + ", exe " + Prop.Show(Exe);
            }
        }

        // Only a signed checksum file is believed, and the exe only if it matches that file: one byte changed anywhere –
        // in the checksum file, the signature or the exe – and nothing is installed. A signature that is empty, cut short
        // or no base64 is refused, not thrown on (an empty one used to throw inside the RSA check). (06a11fd, 5f14e84)
        public static void PropSafeUpdateRefusesAnythingChanged()
        {
            string pub = PropSafePublicKey();
            var current = new Version(1, 6, 1);
            Prop.ForAll("a release with any one thing changed after signing is never installed", g => new PropSafeTamper
            {
                Exe = g.Bytes(1, 64), Kind = g.Int(0, 7), At = g.Int(0, 100000), Xor = g.Int(1, 255), Nl = g.Pick("\n", "\r\n"),
                Extra = g.Pick("!", "*", "-", "_", "\u00e9", "%")
            }, t =>
            {
                string hash;
                using (var sha = System.Security.Cryptography.SHA256.Create())
                    hash = BitConverter.ToString(sha.ComputeHash(t.Exe)).Replace("-", "").ToLowerInvariant();
                byte[] sums = Encoding.ASCII.GetBytes("# version 1.7.0" + t.Nl + hash + "  HdrSwitch.exe" + t.Nl);
                string sig = PropSafeSign(sums, false);
                byte[] raw = Convert.FromBase64String(sig);
                var exe = (byte[])t.Exe.Clone();
                switch (t.Kind)
                {
                    case 1: sums[t.At % sums.Length] ^= (byte)t.Xor; break;                                  // the checksum file
                    case 2: raw[t.At % raw.Length] ^= (byte)t.Xor; sig = Convert.ToBase64String(raw); break;     // the signature
                    case 3: sig = Convert.ToBase64String(raw, 0, t.Xor % 2 == 0 ? 0 : t.At % raw.Length); break;   // cut short, or empty
                    case 4: sig = sig.Insert(t.At % (sig.Length + 1), t.Extra); break;                           // no longer base64
                    case 5: exe[t.At % exe.Length] ^= (byte)t.Xor; break;                                        // the exe
                    case 6: sig = PropSafeSign(sums, true); break;                                               // someone else's key
                    case 7: sig = " " + sig + t.Nl; break;                                                       // as a file holds it: still good
                }
                bool intact = t.Kind == 0 || t.Kind == 7;
                bool signed = intact || t.Kind == 5;

                if (Updater.Verified(sums, sig, pub) != signed) return signed ? "a good signature was refused" : "the signature was accepted";
                var r = new Updater.Release { Version = new Version(1, 7, 0) };
                if ((Updater.Problem(r, sums, sig, pub, current) == null) != signed) return signed ? "a good checksum file was refused" : "the checksum file was believed";
                bool installed;
                try { installed = Updater.Checked(r, sums, sig, exe, pub, current) == exe; }
                catch (Exception e)
                {
                    if (!e.Message.EndsWith("nothing was changed.")) return "threw " + e.GetType().Name + ": " + e.Message;
                    installed = false;
                }
                return installed == intact ? null : intact ? "an untouched release was refused" : "it would have been installed";
            }, cases: 150);
        }

        sealed class PropSafeSums
        {
            public string Text;
            public Version Want;
            public override string ToString() { return Prop.Quote(Text) + " should give " + (Want == null ? "nothing" : Want.ToString()); }
        }

        // The version a checksum file was signed for is its one "# version 1.2.3" line, wherever it stands and however
        // it is spaced. No such line, two of them (even the same twice), or one that is no version: none is believed. (5f14e84)
        public static void PropSafeSignedVersionIsTheOneVersionLine()
        {
            Prop.ForAll("a checksum file names a version only through exactly one well-formed version line", g =>
            {
                var v = new Version(g.Int(0, 30), g.Int(0, 30), g.Int(0, 30));
                string text = v.Build == 0 && g.Bool() ? v.Major + "." + v.Minor : PropSafeVersionText(v);
                int count = g.Pick(1, 1, 1, 1, 0, 2, 3);
                bool broken = g.OneIn(6);

                var lines = new List<string>();
                for (int i = 0; i < count; i++)
                    lines.Add(g.Pick("", " ", "\t", "  ") + "#" + g.Pick("", " ", "  ", "\t") + "version" + g.Pick(" ", "\t", "  ", " \t ")
                        + (i == 0 || g.Bool() ? text : g.Int(0, 30) + "." + g.Int(0, 30) + "." + g.Int(0, 30)) + g.Pick("", " ", "\t"));
                if (broken)
                    lines.Add(g.Pick("# version", "# version one.two", "# version " + text + " extra", "# version v" + text, "# version 7", "#version " + text + ";"));
                int noise = g.Sized(0, 5);
                for (int i = 0; i < noise; i++)
                    lines.Add(g.Pick("0123abcd  HdrSwitch.exe", "beef *HdrSwitch.exe", "# built by CI", "", "  ", "version 9.9.9", "# Version 9.9.9", "# versions 9.9.9",
                        "#", "9.9.9", "# the version 9.9.9", "ffff  version 9.9.9"));
                var sb = new StringBuilder();
                foreach (string l in g.Shuffle(lines)) sb.Append(l).Append(g.Pick("\n", "\r\n"));
                string all = sb.ToString();
                if (g.OneIn(5)) all = all.TrimEnd('\r', '\n');
                return new PropSafeSums { Text = all, Want = count == 1 && !broken ? v : null };
            }, s =>
            {
                var got = Updater.SignedVersion(s.Text);
                return Equals(got, s.Want) ? null : "gave " + (got == null ? "nothing" : got.ToString());
            });
        }

        // A file is downloaded only from the app's own repository, under its new name or its old one. A release whose
        // exe, checksum file or signature is hosted anywhere else is not offered at all. (ebbe317)
        public static void PropSafeUpdateOnlyFromOwnRepository()
        {
            Prop.ForAll("a release with a file hosted outside the app's repository is ignored", g =>
            {
                var urls = new string[4];
                string[] names = { "HdrSwitch.exe", "SHA256SUMS.txt", "SHA256SUMS.txt.sig" };
                int foreign = g.OneIn(3) ? -1 : g.Int(0, 2);
                for (int i = 0; i < 3; i++)
                {
                    string own = g.Pick(PropSafeOwnDownloads, PropSafeOldDownloads);
                    if (g.OneIn(3)) own = new string(own.Select(c => g.Bool() ? char.ToUpperInvariant(c) : c).ToArray());   // GitHub doesn't mind the case
                    string word = g.Text(Prop.Lower, 1, 8);
                    string prefix = i != foreign ? own : g.Pick(
                        "https://github.com/" + word + "/game-display-switch/releases/download/",
                        "https://github.com/sxnfer/" + word + "/releases/download/",
                        "https://github.com/sxnfer/game-display-switch-" + word + "/releases/download/",
                        "https://github.com/sxnfer-" + word + "/game-display-switch/releases/download/",
                        "https://github.com." + word + ".example/sxnfer/game-display-switch/releases/download/",
                        "https://" + word + ".github.com/sxnfer/game-display-switch/releases/download/",
                        "http://github.com/sxnfer/game-display-switch/releases/download/",
                        "https://" + word + ".example/?from=" + own,
                        "https://" + word + ".example/sxnfer/game-display-switch/releases/download/",
                        "https://github.com/sxnfer/game-display-switch/archive/",
                        "https://github.com/sxnfer/game-display-switch/releases/",
                        own.Remove(g.Int(8, own.Length - 1), 1),
                        "");
                    urls[i] = prefix + "v1.7.0/" + names[i];
                }
                urls[3] = foreign < 0 ? "" : "foreign";
                return urls;
            }, urls =>
            {
                var r = Updater.Parse(PropSafeReleaseJson("v1.7.0", urls[0], urls[1], urls[2]), new Version(1, 6, 1));
                if (urls[3].Length > 0) return r == null ? null : "accepted";
                if (r == null) return "a release from the app's own repository was ignored";
                return r.ExeUrl == urls[0] && r.SumsUrl == urls[1] && r.SigUrl == urls[2] ? null : "the addresses were mixed up";
            });
        }

        // An update restarts the app, which puts back what it switched – in the middle of a game. So it waits whenever
        // a followed game runs, the countdown back to SDR runs, or Steam is starting a game: any one of them is enough. (5f14e84)
        public static void PropSafeUpdateWaitsWhileAnythingHoldsIt()
        {
            Prop.ForAll("an update is put in place only when no game runs, no countdown runs and Steam starts nothing", g => new[]
            {
                g.Pick(0, 0, 1, 2, g.Int(0, 50), int.MaxValue), g.Bool() ? 1 : 0, g.Bool() ? 1 : 0
            }, x =>
            {
                bool waits = TrayApp.UpdateMustWait(x[0], x[1] == 1, x[2] == 1);
                return waits == !(x[0] == 0 && x[1] == 0 && x[2] == 0);
            });
        }

        // ---- saving the app's own files ----

        static readonly string PropSafeLineChars = Prop.Word + "    ##x×-.%@:\"'";

        static List<string> PropSafeLines(Gen g)
        {
            return g.List(0, 12, x => x.Text(PropSafeLineChars, 0, 30));
        }

        sealed class PropSafeSave
        {
            public List<string> Old, New;   // Old null: there is no file yet
            public int Kind, FailAfter;
            public override string ToString()
            {
                return "kind " + Kind + ", fails after " + FailAfter + ", old " + (Old == null ? "none" : Prop.Show(Old)) + ", new " + Prop.Show(New);
            }
        }

        /// <summary>Lines that can't all be had: the disk fills up, the drive goes away.</summary>
        static IEnumerable<string> PropSafeFailingLines(List<string> lines, int after)
        {
            for (int i = 0; i < lines.Count && i < after; i++) yield return lines[i];
            throw new IOException("There is not enough space on the disk.");
        }

        // A save used to write over the file itself, so a save that stopped half-way left a short or empty file. A save
        // now holds exactly what was to be saved, with nothing left beside it. (6140340)
        public static void PropSafeSaveHoldsExactlyWhatWasSaved()
        {
            string dir = TempDir();
            int n = 0;
            try
            {
                Prop.ForAll("a saved file reads back as what was saved, over any older content", g => new PropSafeSave
                {
                    Old = g.OneIn(4) ? null : PropSafeLines(g), New = PropSafeLines(g), Kind = g.Int(0, 1)
                }, s =>
                {
                    string path = Path.Combine(dir, "list" + n++ + ".txt");
                    if (s.Old != null) File.WriteAllLines(path, s.Old);
                    string text = string.Join("\r\n", s.New);
                    bool saved = s.Kind == 0 ? Guard.Save(path, s.New) : Guard.Save(path, text);
                    if (!saved) return "the save reported failure";
                    if (File.Exists(path + ".tmp")) return "a .tmp was left beside it";
                    bool same = s.Kind == 0 ? File.ReadAllLines(path).SequenceEqual(s.New) : File.ReadAllText(path) == text;
                    File.Delete(path);
                    return same ? null : "it reads back differently";
                }, cases: 60);
            }
            finally { Clean(dir); }
        }

        // A save that fails – the disk fills up half-way, the file is read-only, something is in the way – leaves the old
        // file as it was, byte for byte, says so by returning false, and doesn't throw. (6140340)
        public static void PropSafeFailedSaveLeavesTheOldFileWhole()
        {
            string dir = TempDir();
            int n = 0;
            try
            {
                Prop.ForAll("a save that fails leaves the old file untouched and returns false", g =>
                {
                    var s = new PropSafeSave { Old = g.OneIn(5) ? null : PropSafeLines(g), New = PropSafeLines(g), Kind = g.Pick(0, 0, 1, 2) };
                    s.FailAfter = g.Int(0, s.New.Count);
                    if (s.Old == null && s.Kind == 2) s.Kind = 0;   // only a file that exists can be read-only
                    return s;
                }, s =>
                {
                    string path = Path.Combine(dir, "list" + n++ + ".txt");
                    if (s.Old != null) File.WriteAllLines(path, s.Old);
                    byte[] before = s.Old == null ? null : File.ReadAllBytes(path);
                    if (s.Kind == 1) Directory.CreateDirectory(path + ".tmp");                 // the name the save writes to first is taken
                    if (s.Kind == 2) File.SetAttributes(path, FileAttributes.ReadOnly);

                    bool saved = s.Kind == 0 ? Guard.Save(path, PropSafeFailingLines(s.New, s.FailAfter)) : Guard.Save(path, s.New);

                    if (s.Kind == 2) File.SetAttributes(path, FileAttributes.Normal);
                    if (saved) return "the save reported success";
                    if (s.Kind == 1 ? !Directory.Exists(path + ".tmp") : File.Exists(path + ".tmp")) return s.Kind == 1 ? "what was in the way was removed" : "a .tmp was left beside it";
                    if (before == null) return File.Exists(path) ? "a file appeared: " + File.ReadAllBytes(path).Length + " bytes" : null;
                    if (!File.Exists(path)) return "the old file is gone";
                    byte[] after = File.ReadAllBytes(path);
                    File.Delete(path);
                    return after.SequenceEqual(before) ? null : "the old file changed: " + before.Length + " bytes before, " + after.Length + " after";
                }, cases: 80);
            }
            finally { Clean(dir); }
        }

        // ---- the error log ----

        sealed class PropSafeError : Exception
        {
            readonly string text;
            public PropSafeError(string text) { this.text = text; }
            public override string ToString() { return text; }
        }

        static string PropSafeFiller(string word, int bytes)
        {
            var sb = new StringBuilder(bytes + 64);
            for (int i = 0; sb.Length < bytes; i++) sb.Append(word).Append(' ').Append(i).Append('.', i % 7).Append("\r\n");   // lines of no regular length
            return sb.ToString();
        }

        // error.log could grow without end. It is capped: over 256 KB it keeps its newest half, from the start of a
        // line, and the entry just written is always its last. The same error again at once is not written twice. (6140340)
        public static void PropSafeErrorLogStaysCapped()
        {
            string dir = TempDir();
            int n = 0;
            var whole = new Regex(@"^(old line \d+\.*|detail \d+\.*|\d{4}-\d\d-\d\d \d\d:\d\d:\d\d  PropSafe case \d+ entry \d+|)$");
            try
            {
                Prop.ForAll("the error log never passes its cap by more than the entry just written, which is its last", g => new[]
                {
                    g.Bool() ? g.Int(Guard.MaxLog + 1, Guard.MaxLog * 2) : g.Sized(0, Guard.MaxLog),   // what is in the log already
                    g.Int(0, 40000), g.Int(0, 40000), g.Int(0, 40000), g.Int(1, 3)                     // the entries' sizes, and how many
                }, x =>
                {
                    int id = n++;
                    Guard.LogFile = Path.Combine(dir, "error" + id + ".log");
                    string old = PropSafeFiller("old line", x[0]);
                    File.WriteAllText(Guard.LogFile, old);
                    string newestOld = old.Substring(old.LastIndexOf('\n', Math.Max(0, old.Length - 2)) + 1);
                    for (int j = 0; j < x[4]; j++)
                    {
                        long before = new FileInfo(Guard.LogFile).Length;
                        string where = "PropSafe case " + id + " entry " + j, details = PropSafeFiller("detail", x[1 + j]).TrimEnd();
                        long entry = 19 + 2 + where.Length + 2 + details.Length + 4;

                        Guard.Log(where, new PropSafeError(details));
                        long size = new FileInfo(Guard.LogFile).Length;
                        string log = File.ReadAllText(Guard.LogFile);
                        if (!log.EndsWith("  " + where + "\r\n" + details + "\r\n\r\n")) return "entry " + j + " is not the last thing in the log";
                        if (size > Guard.MaxLog + entry) return "after entry " + j + " the log is " + size + " bytes";
                        if (before > Guard.MaxLog && size > Guard.MaxLog / 2 + entry) return "over its cap at " + before + " bytes, cut only to " + size;
                        if (before <= Guard.MaxLog && size != before + entry) return "under its cap at " + before + " bytes, yet " + (before + entry - size) + " bytes went";
                        if (j == 0 && !log.Contains(newestOld)) return "the newest of the older lines went";
                        string first = log.Substring(0, log.IndexOf("\r\n"));
                        if (!whole.IsMatch(first)) return "the log starts in the middle of a line: " + Prop.Quote(first.Length > 40 ? first.Substring(0, 40) : first);

                        Guard.Log(where, new PropSafeError(details));
                        if (new FileInfo(Guard.LogFile).Length != size) return "the same error again at once was written twice";
                    }
                    File.Delete(Guard.LogFile);
                    return null;
                }, cases: 16);
            }
            finally { Clean(dir); }
        }

        // Writing to the error log must never be the next error: whatever is logged, and wherever the log can't be
        // written, nothing is thrown. (6140340)
        public static void PropSafeErrorLogNeverThrows()
        {
            string dir = TempDir();
            string blocker = Path.Combine(dir, "blocker"), folder = Path.Combine(dir, "folder");
            File.WriteAllText(blocker, "not a folder");
            Directory.CreateDirectory(folder);
            int n = 0;
            try
            {
                Prop.ForAll("logging an error never throws", g => new[]
                {
                    g.Text("abc \r\n\t\0\"\\/:*?<>|\u00e9\u00d7", 0, 40), g.Pick("here", "under a file", "a folder", "empty", "none", "no path"), g.Pick("error", "nothing", "text")
                }, x =>
                {
                    Guard.LogFile = x[1] == "here" ? Path.Combine(dir, "error.log") : x[1] == "under a file" ? Path.Combine(blocker, "error.log")
                        : x[1] == "a folder" ? folder : x[1] == "empty" ? "" : x[1] == "none" ? null : "bad\0name";
                    string what = x[0] + n++;
                    if (x[2] == "error") Guard.Log(what, Thrown(x[0]));
                    else if (x[2] == "nothing") Guard.Log(what, null);
                    else Guard.Log(what);
                    return true;
                });
            }
            finally
            {
                Guard.LogFile = Path.Combine(dir, "error.log");
                Clean(dir);
            }
        }

        // ---- the switch log ----

        const string PropSafeNasty = "abcXYZ019  \"\"'=\r\n\t\0\u0085\u001b-_/\\:>\u00d7\u00e9";
        static readonly DateTime PropSafeAt = new DateTime(2026, 11, 27, 12, 3, 4, 512);

        /// <summary>A line's words: split at spaces, except inside quotes.</summary>
        static List<string> PropSafeTokens(string s)
        {
            var tokens = new List<string>();
            var sb = new StringBuilder();
            bool quoted = false;
            foreach (char c in s)
            {
                if (c == '"') quoted = !quoted;
                if (c == ' ' && !quoted) { tokens.Add(sb.ToString()); sb.Length = 0; }
                else sb.Append(c);
            }
            tokens.Add(sb.ToString());
            return tokens;
        }

        static string PropSafeNoControls(string s)
        {
            return new string(s.Select(c => char.IsControl(c) ? ' ' : c).ToArray());
        }

        sealed class PropSafeLogLine
        {
            public string What, Outcome;
            public bool HasOutcome;
            public List<string> Keys = new List<string>();
            public List<object> Values = new List<object>();
            public override string ToString()
            {
                return Prop.Quote(What) + " " + string.Join(" ", Keys.Select((k, i) => k + "=" + Prop.Show(Values[i])))
                    + (HasOutcome ? " -> " + Prop.Show(Outcome) : "");
            }
        }

        // One event is one line of name=value pairs. A value with a line break, a quote or a space in it (a game's
        // name, a hint, an error text) can't break that: no line break gets into a line, and each pair stays one word. (eb6b956)
        public static void PropSafeSwitchLogLineStaysOneLine()
        {
            Prop.ForAll("whatever is logged, a switch log line is one line with one word per pair", g =>
            {
                var l = new PropSafeLogLine { What = g.Text(Prop.Word + "-", 1, 12), HasOutcome = g.Bool() };
                l.Outcome = g.OneIn(6) ? null : g.Text(PropSafeNasty, 0, 30);
                int pairs = g.Sized(0, 6);
                for (int i = 0; i < pairs; i++)
                {
                    l.Keys.Add(g.Text(Prop.Word, 1, 8));
                    switch (g.Int(0, 7))
                    {
                        case 0: l.Values.Add(null); break;
                        case 1: l.Values.Add(g.Bool()); break;
                        case 2: l.Values.Add(g.Int(-5000, 5000)); break;
                        case 3: l.Values.Add(g.Double(-10, 10)); break;
                        case 4: l.Values.Add(new Resolution.Mode { Width = g.Int(320, 7680), Height = g.Int(200, 4320), Hz = g.Int(24, 500) }); break;
                        case 5: l.Values.Add(g.Text(Prop.Word + @"\.-", 1, 12)); break;
                        default: l.Values.Add(g.Text(PropSafeNasty, 0, 30)); break;
                    }
                }
                return l;
            }, l =>
            {
                var kv = new List<object>();
                for (int i = 0; i < l.Keys.Count; i++) { kv.Add(l.Keys[i]); kv.Add(l.Values[i]); }
                if (l.HasOutcome) { kv.Add(SwitchLog.Then); kv.Add(l.Outcome); }
                string line = SwitchLog.Line(PropSafeAt, l.What, kv.ToArray());

                if (line.Any(char.IsControl)) return "a control character got into the line: " + Prop.Quote(line);
                string start = "2026-11-27 12:03:04.512 " + l.What;
                if (!line.StartsWith(start)) return "it doesn't start with the time and what happened: " + Prop.Quote(line);
                string rest = line.Substring(start.Length);
                if (l.HasOutcome)
                {
                    string end = " -> " + (l.Outcome == null ? "-" : PropSafeNoControls(l.Outcome));
                    if (!rest.EndsWith(end)) return "the outcome is not at the end as written: " + Prop.Quote(line);
                    rest = rest.Substring(0, rest.Length - end.Length);
                }
                var words = rest.Length == 0 ? new List<string>() : PropSafeTokens(rest.Substring(1));
                if (rest.Length > 0 && rest[0] != ' ') return "no space after what happened: " + Prop.Quote(line);
                if (words.Count != l.Keys.Count) return l.Keys.Count + " pairs came out as " + words.Count + " words: " + Prop.Quote(line);
                for (int i = 0; i < words.Count; i++)
                {
                    if (!words[i].StartsWith(l.Keys[i] + "=") || words[i].Length == l.Keys[i].Length + 1) return "pair " + i + " reads " + Prop.Quote(words[i]);
                    string value = words[i].Substring(l.Keys[i].Length + 1);
                    var text = l.Values[i] as string;
                    object v = l.Values[i];
                    string plain = v == null ? "-" : v is bool ? ((bool)v ? "yes" : "no") : v is int ? ((int)v).ToString(System.Globalization.CultureInfo.InvariantCulture)
                        : text != null && text.Length > 0 && !text.Any(c => c == ' ' || c == '"' || char.IsControl(c)) ? text : null;
                    if (plain != null && value != plain) return "pair " + i + " should read " + plain + " but reads " + Prop.Quote(value);
                }
                return null;
            });
        }

        static readonly Regex PropSafeLogged = new Regex(@"^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d{3} (old n=(\d+)|propsafe case=\d+ n=(\d+) pad=.* -> done (\d+))$");

        // display.log is capped like the error log: over 512 KB it keeps its newest half. Whatever is written and
        // however full it is, the file holds only whole lines, in the order written, the last one written last. (eb6b956)
        public static void PropSafeSwitchLogFileHoldsWholeLines()
        {
            string dir = SwitchLogDir();
            int n = 0;
            try
            {
                Prop.ForAll("the switch log holds only whole lines, the newest last, and stays under its cap", g => new PropSafeSave
                {
                    Kind = g.OneIn(3) ? g.Int(SwitchLog.MaxLog + 1, SwitchLog.MaxLog + 200000) : g.Sized(0, 60000),   // what is in the log already
                    New = g.List(1, 12, x => x.Text(PropSafeNasty, 0, x.OneIn(8) ? 3000 : 200))
                }, s =>
                {
                    int id = n++;
                    SwitchLog.LogFile = Path.Combine(dir, "display" + id + ".log");
                    var old = new StringBuilder();
                    int oldLines = 0;
                    for (; old.Length < s.Kind; oldLines++) old.Append("2026-01-01 00:00:00.000 old n=").Append(oldLines).Append("\r\n");
                    File.WriteAllText(SwitchLog.LogFile, old.ToString());

                    long written = old.Length;
                    for (int j = 0; j < s.New.Count; j++)
                    {
                        long before = new FileInfo(SwitchLog.LogFile).Length;
                        SwitchLog.Write("propsafe", "case", id, "n", j, "pad", s.New[j], SwitchLog.Then, "done " + j);
                        long size = new FileInfo(SwitchLog.LogFile).Length, line = 80 + 3 * s.New[j].Length;
                        written += size - before;
                        if (size > SwitchLog.MaxLog + line) return "after line " + j + " the log is " + size + " bytes";
                        if (before > SwitchLog.MaxLog && size > SwitchLog.MaxLog / 2 + line) return "over its cap at " + before + " bytes, cut only to " + size;
                        if (before <= SwitchLog.MaxLog && size <= before) return "under its cap, yet line " + j + " added nothing";
                    }

                    string log = File.ReadAllText(SwitchLog.LogFile);
                    if (!log.EndsWith("\r\n")) return "the last line has no end";
                    string[] lines = log.Substring(0, log.Length - 2).Split(new[] { "\r\n" }, StringSplitOptions.None);
                    int wantOld = -1, wantNew = 0;
                    foreach (string l in lines)
                    {
                        var m = PropSafeLogged.Match(l);
                        if (!m.Success || l.IndexOf('\r') >= 0 || l.IndexOf('\n') >= 0) return "not a whole line: " + Prop.Quote(l.Length > 80 ? l.Substring(0, 80) : l);
                        if (m.Groups[2].Success)
                        {
                            int i = int.Parse(m.Groups[2].Value);
                            if (wantNew > 0 || (wantOld >= 0 && i != wantOld)) return "old line " + i + " is out of place";
                            wantOld = i + 1;
                        }
                        else
                        {
                            if (m.Groups[3].Value != wantNew + "" || m.Groups[4].Value != wantNew + "") return "line " + wantNew + " is missing or out of place";
                            wantNew++;
                        }
                    }
                    if (wantNew != s.New.Count) return "only " + wantNew + " of the " + s.New.Count + " lines written are there";
                    if (s.Kind <= SwitchLog.MaxLog && wantOld >= 0 && wantOld != oldLines) return "the newest of the older lines went";
                    if (s.Kind <= SwitchLog.MaxLog && old.Length + 14000 * s.New.Count <= SwitchLog.MaxLog && lines.Length != oldLines + s.New.Count)
                        return "nothing had to go, yet " + (oldLines + s.New.Count - lines.Length) + " lines went";
                    File.Delete(SwitchLog.LogFile);
                    return null;
                }, s => "starts at " + s.Kind + " bytes, pads " + Prop.Show(s.New), cases: 30);
            }
            finally { Clean(dir); }
        }

        // The log is written from the UI thread, the scan and the watchers at once: every line still comes out whole,
        // once, and each thread's lines in the order it wrote them. (eb6b956)
        public static void PropSafeSwitchLogFromAnyThreads()
        {
            string dir = SwitchLogDir();
            int n = 0;
            try
            {
                Prop.ForAll("lines written from several threads at once all arrive whole", g => new[] { g.Int(2, 6), g.Int(5, 30), g.Int(0, 400) }, x =>
                {
                    SwitchLog.LogFile = Path.Combine(dir, "display" + n++ + ".log");
                    string pad = new string('p', x[2]);
                    var go = new ManualResetEvent(false);
                    var all = Enumerable.Range(0, x[0]).Select(t => new Thread(() =>
                    {
                        go.WaitOne();
                        for (int i = 0; i < x[1]; i++) SwitchLog.Write("smoke", "thread", t, "n", i, "pad", pad, SwitchLog.Then, "done " + t + "/" + i);
                    })).ToList();
                    foreach (var t in all) t.Start();
                    go.Set();
                    foreach (var t in all) t.Join();

                    var lines = SwitchLogLines();
                    var whole = new Regex(@"^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d{3} smoke thread=(\d+) n=(\d+) pad=" + (pad.Length == 0 ? "\"\"" : pad) + @" -> done \1/\2$");
                    var next = new int[x[0]];
                    foreach (string l in lines)
                    {
                        var m = whole.Match(l);
                        if (!m.Success) return "not a whole line: " + Prop.Quote(l.Length > 80 ? l.Substring(0, 80) : l);
                        int t = int.Parse(m.Groups[1].Value), i = int.Parse(m.Groups[2].Value);
                        if (t >= next.Length || next[t] != i) return "thread " + t + "'s line " + i + " is out of place";
                        next[t]++;
                    }
                    File.Delete(SwitchLog.LogFile);
                    return next.All(c => c == x[1]) ? null : "lines are missing: " + string.Join(",", next) + " of " + x[1] + " each";
                }, cases: 8);
            }
            finally { Clean(dir); }
        }

        // ---- crash recovery ----

        const string PropSafeIdChars = Prop.Word + @"\\??##&&{}-.:_  ";
        const string PropSafeJunk = "||-+0123456789  x#\r\n\t\u0001:\\.?";

        /// <summary>What names a display in a state file: its device path, its GDI name, or an older version's key.</summary>
        static string PropSafeDisplayId(Gen g)
        {
            switch (g.Int(0, 3))
            {
                case 0: return @"\\.\DISPLAY" + g.Int(1, 9);
                case 1: return @"\\?\DISPLAY#" + g.Text("ABCDEFGHIJ0123456789", 7, 7) + "#5&" + g.Text("0123456789abcdef", 1, 8) + "&0&UID" + g.Int(0, 99999) + "#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
                case 2: return g.Int(0, 3) + ":" + g.Int(1, 99999) + ":" + g.Int(0, 99999);
                default:
                    string s = g.Text(PropSafeIdChars, 1, 40).Trim();
                    return s.Length == 0 || s[0] == '#' ? "D" + s : s;
            }
        }

        /// <summary>A state file that something went wrong with: cut short, a character lost or added, or nothing like one.</summary>
        static string PropSafeDamaged(Gen g, string good)
        {
            if (g.OneIn(6)) return g.Text(PropSafeJunk, 0, 30);
            string s = good;
            for (int edits = g.Int(1, 4); edits > 0; edits--)
            {
                int at = g.Int(0, s.Length);
                string junk = g.Text(PropSafeJunk, 1, 1);
                switch (g.Int(0, 6))
                {
                    case 0: if (at < s.Length) s = s.Remove(at, 1); break;
                    case 6: if (s.IndexOf('|', at) >= 0) s = s.Insert(s.IndexOf('|', at) + 1, "-"); break;   // a number below nothing
                    case 1: s = s.Insert(at, junk); break;
                    case 2: s = s.Substring(0, at); break;
                    case 3: s += g.Pick("|", "|9", "\r\n", "|x", "\n" + good, "|-1"); break;
                    case 4: if (at < s.Length) s = s.Remove(at, 1).Insert(at, junk); break;
                    default: s = s.Insert(at, new string('y', g.Pick(1, 500, 520))); break;
                }
            }
            return s;
        }

        // After a kill mid-game the next start found HDR on and didn't know it was its own. The displays it switched
        // are kept in hdr.state: whatever was owned is read back exactly, each display once, in order. (4271c60)
        public static void PropSafeHdrStateRoundTrip()
        {
            Prop.ForAll("the displays written to hdr.state are the ones read back", g =>
            {
                var ids = g.List(0, 6, PropSafeDisplayId);
                int extra = g.Sized(0, 3);
                for (int i = 0; i < extra && ids.Count > 0; i++)   // one display listed twice, spelled differently, or not at all
                {
                    string again = g.Pick<string>(ids) ?? "";
                    ids.Insert(g.Int(0, ids.Count), g.Pick(again, again.ToUpperInvariant(), again.ToLowerInvariant(), null));
                }
                return ids;
            }, ids =>
            {
                var want = new List<string>();
                foreach (string id in ids)
                    if (!string.IsNullOrEmpty(id) && !want.Contains(id, StringComparer.OrdinalIgnoreCase)) want.Add(id);
                string text = TrayApp.FormatHdrState(ids);
                var got = TrayApp.ParseHdrState(text);
                if (!got.SequenceEqual(want)) return "read back " + Prop.Show(got) + " from " + Prop.Quote(text);
                return want.Count == 0 && text.Length > 0 ? "nothing owned, yet the text is " + Prop.Quote(text) : null;
            });
        }

        // A display hdr.state doesn't list is never taken for the app's own – HDR the user turned on must not be turned
        // off. So a damaged file yields only displays that stand in it, line for line, and never throws. (4271c60)
        public static void PropSafeHdrStateNeverInventsADisplay()
        {
            Prop.ForAll("a damaged hdr.state gives only displays it lists", g => PropSafeDamaged(g, TrayApp.FormatHdrState(g.List(0, 4, PropSafeDisplayId))), text =>
            {
                var got = TrayApp.ParseHdrState(text);
                var listed = text.Split('\n').Select(l => l.Trim()).ToList();
                foreach (string id in got)
                {
                    if (!listed.Contains(id)) return "a display the file doesn't list: " + Prop.Quote(id);
                    if (id.Length == 0 || id.Length > 512 || id[0] == '#' || id.Any(char.IsControl)) return "no display has this Id: " + Prop.Quote(id);
                }
                if (got.Distinct(StringComparer.OrdinalIgnoreCase).Count() != got.Count) return "a display twice";
                foreach (string l in listed)
                    if (l.Length > 0 && l.Length <= 512 && l[0] != '#' && !l.Any(char.IsControl) && !got.Contains(l, StringComparer.OrdinalIgnoreCase))
                        return "a listed display was dropped: " + Prop.Quote(l);
                return TrayApp.ParseHdrState(TrayApp.FormatHdrState(got)).SequenceEqual(got) ? null : "written again, it reads back differently";
            });
        }

        // brightness.state names its display by an Id that a reboot keeps, with the level from before and the level
        // set: all three come back as written. (4271c60)
        public static void PropSafeBrightStateRoundTrip()
        {
            Prop.ForAll("brightness.state reads back as written", g => new[] { PropSafeDisplayId(g), g.Int(0, 100000) + "", g.Int(0, 100000) + "", g.Pick("", "\r\n", "\n", " ") }, x =>
            {
                string display;
                int back, set;
                string text = TrayApp.FormatBrightState(x[0], int.Parse(x[1]), int.Parse(x[2])) + x[3];
                if (!TrayApp.ParseBrightState(text, out display, out back, out set)) return "not read: " + Prop.Quote(text);
                return display == x[0] && back + "" == x[1] && set + "" == x[2] ? null : "read back as " + Prop.Quote(display) + ", " + back + ", " + set;
            });
        }

        // A brightness.state that is damaged or from something else never throws and never half-reads: either it is
        // refused and nothing is taken from it, or it has a display that stands in it and two levels that can be set. (4271c60)
        public static void PropSafeBrightStateRefusesWhatItCantRead()
        {
            Prop.ForAll("a damaged brightness.state is read whole or not at all", g => PropSafeDamaged(g, TrayApp.FormatBrightState(PropSafeDisplayId(g), g.Int(0, 9000), g.Int(0, 9000))), text =>
            {
                string display;
                int back, set;
                if (!TrayApp.ParseBrightState(text, out display, out back, out set))
                    return display == null && back == -1 && set == -1 ? null : "refused, but left " + Prop.Quote(display ?? "") + ", " + back + ", " + set;
                string[] f = text.Trim().Split('|');
                if (f.Length != 3) return "read, with " + f.Length + " fields";
                if (display == null || display.Length == 0 || display != f[0].Trim()) return "a display the file doesn't name: " + Prop.Show(display);
                return back >= 0 && set >= 0 ? null : "levels " + back + " and " + set;
            });
        }

        // Moving Windows' brightness slider during a game used to be undone by the next sync. A level that is neither
        // the one the app set, nor the game's, nor the one from before is the user's; any of those three is not. Before
        // the app has set a level, or when the level can't be read, nothing is decided. (4271c60)
        public static void PropSafeBrightnessLeftToTheUser()
        {
            Prop.ForAll("a brightness level is the user's exactly when it is none of the app's three", g => new[] { g.Int(-1, 5), g.Int(-1, 5), g.Int(-1, 5), g.Int(-1, 5) }, x =>
            {
                int now = x[0], want = x[1], back = x[2], set = x[3];
                bool users = TrayApp.UserMovedBrightness(now, want, back, set);
                if (back < 0 || set < 0) return users ? "nothing was set yet, so there is nothing to have moved away from" : null;
                if (now < 0) return users ? "the level couldn't be read" : null;
                if (now == set) return users ? "it is the level the app set" : null;
                if (now == want) return users ? "it is the game's level" : null;
                if (now == back) return users ? "it is the level from before" : null;
                return users ? null : "none of the app's levels, yet not left to the user";
            }, x => "now " + x[0] + ", game wants " + x[1] + ", before " + x[2] + ", set " + x[3]);
        }

        static TrayApp.ModeState PropSafeModeState(Gen g, bool full)
        {
            bool scalingOnly = !full && g.OneIn(4), stretched = full || g.OneIn(3), back = full || g.Bool();
            return new TrayApp.ModeState
            {
                Gdi = @"\\.\DISPLAY" + g.Int(1, 9),
                Id = full || g.Bool() ? PropSafeDisplayId(g) : null,
                Width = scalingOnly ? 0 : g.Int(320, 7680), Height = scalingOnly ? 0 : g.Int(200, 4320), Hz = scalingOnly ? 0 : g.Int(24, 500),
                ScalingBack = scalingOnly ? g.Int(0, 128) : g.Pick(-1, -1, g.Int(0, 128)),
                AreaWidth = stretched && !scalingOnly ? g.Int(320, 7680) : 0, AreaHeight = stretched && !scalingOnly ? g.Int(200, 4320) : 0,
                BackWidth = back ? g.Int(320, 7680) : 0, BackHeight = back ? g.Int(200, 4320) : 0, BackHz = back ? g.Int(24, 500) : 0
            };
        }

        static string PropSafeModeText(TrayApp.ModeState m)
        {
            return m == null ? "nothing" : m.Gdi + " id " + (m.Id ?? "(none)") + " " + m.Width + "x" + m.Height + "@" + m.Hz + " scaling " + m.ScalingBack
                + " area " + m.AreaWidth + "x" + m.AreaHeight + " back " + m.BackWidth + "x" + m.BackHeight + "@" + m.BackHz;
        }

        // resolution.state is what puts the desktop back after a crash. Every record comes back as written – also the
        // record of the NVIDIA scaling alone (no mode), which used to be lost to a second crash, and the display's Id
        // in the eighth field, without which the scaling went back on whichever display was the target. (4271c60)
        public static void PropSafeModeStateRoundTrip()
        {
            Prop.ForAll("resolution.state reads back as written", g => PropSafeModeState(g, false), m =>
            {
                string text = TrayApp.FormatModeState(m);
                var r = TrayApp.ParseModeState(text + "\r\n");
                return PropSafeModeText(r) == PropSafeModeText(m) ? null : "read back as " + PropSafeModeText(r) + " from " + Prop.Quote(text);
            }, PropSafeModeText);
        }

        // Versions before and after read each other's resolution.state: the first seven fields mean what they always
        // did, a file that stops after the mode, the scaling, the area or the Id is one an older version wrote, and
        // fields a later version adds at the end change nothing. (4271c60)
        public static void PropSafeModeStateAcrossVersions()
        {
            Prop.ForAll("a resolution.state cut to an older version's fields reads as that version's record", g =>
            {
                var m = PropSafeModeState(g, true);
                return new KeyValuePair<TrayApp.ModeState, int>(m, g.Pick(4, 5, 7, 8, 11, 12, 13));
            }, x =>
            {
                var m = x.Key;
                string[] f = TrayApp.FormatModeState(m).Split('|');
                if (f.Length != 11) return "written with " + f.Length + " fields";
                if (string.Join("|", f.Take(7)) != m.Gdi + "|" + m.Width + "|" + m.Height + "|" + m.Hz + "|" + m.ScalingBack + "|" + m.AreaWidth + "|" + m.AreaHeight)
                    return "the first seven fields are not what older versions read";
                int n = x.Value;
                string text = string.Join("|", f.Take(n)) + (n > 11 ? string.Join("", Enumerable.Repeat("|later", n - 11)) : "");
                var want = new TrayApp.ModeState
                {
                    Gdi = m.Gdi, Width = m.Width, Height = m.Height, Hz = m.Hz, ScalingBack = n > 4 ? m.ScalingBack : -1,
                    AreaWidth = n > 6 ? m.AreaWidth : 0, AreaHeight = n > 6 ? m.AreaHeight : 0, Id = n > 7 ? m.Id : null,
                    BackWidth = n > 10 ? m.BackWidth : 0, BackHeight = n > 10 ? m.BackHeight : 0, BackHz = n > 10 ? m.BackHz : 0
                };
                var r = TrayApp.ParseModeState(text);
                return PropSafeModeText(r) == PropSafeModeText(want) ? null : "read as " + PropSafeModeText(r) + " from " + Prop.Quote(text);
            }, x => PropSafeModeText(x.Key) + ", first " + x.Value + " fields");
        }

        // A damaged resolution.state never throws, and what is read from it can be acted on: the display is the one the
        // file names, no size or rate is negative, and the mode to go back to is whole or absent. (4271c60)
        public static void PropSafeModeStateRefusesWhatItCantRead()
        {
            Prop.ForAll("a damaged resolution.state is refused or gives a record that can be used", g => PropSafeDamaged(g, TrayApp.FormatModeState(PropSafeModeState(g, g.Bool()))), text =>
            {
                var r = TrayApp.ParseModeState(text);
                if (r == null) return null;
                string[] f = text.Trim().Split('|');
                if (string.IsNullOrEmpty(r.Gdi) || r.Gdi != f[0].Trim()) return "a display the file doesn't name: " + Prop.Show(r.Gdi);
                if (r.Id != null && (r.Id.Length == 0 || f.Length < 8 || r.Id != f[7].Trim())) return "an Id the file doesn't have: " + Prop.Show(r.Id);
                if (r.Width < 0 || r.Height < 0 || r.Hz < 0 || r.AreaWidth < 0 || r.AreaHeight < 0 || r.ScalingBack < -1) return "a negative number: " + PropSafeModeText(r);
                bool none = r.BackWidth == 0 && r.BackHeight == 0 && r.BackHz == 0, whole = r.BackWidth > 0 && r.BackHeight > 0 && r.BackHz > 0;
                return none || whole ? null : "half a mode to go back to: " + PropSafeModeText(r);
            });
        }

        // ---- the lists the user can edit ----

        static readonly string[] PropSafeGames = { "cs2", "valorant", "r5apex", "half life 2", "doom 64", "game_x-1", "a.b", "2048", "cyberpunk2077", "hades" };

        static string PropSafeGame(Gen g)
        {
            return g.OneIn(4) ? "g" + g.Text(Prop.Lower + Prop.Digits, 0, 7) : g.Pick(PropSafeGames);
        }

        /// <summary>A game's exe as someone might type it: any case, with or without .exe, perhaps in quotes.</summary>
        static string PropSafeSpelled(Gen g, string name)
        {
            string s = new string(name.Select(c => g.OneIn(3) ? char.ToUpperInvariant(c) : c).ToArray()) + g.Pick(".exe", ".exe", ".EXE", ".Exe", "");
            return g.OneIn(5) ? "\"" + s + "\"" : s;
        }

        static string PropSafeNote(Gen g)
        {
            return g.OneIn(3) ? g.Pick(" # ", "#", "   # ", "\t# ") + g.Text(Prop.Word + "  #", 0, 14) : "";
        }

        static Resolution.Mode PropSafeMode(Gen g, bool withRate)
        {
            return new Resolution.Mode
            {
                Width = g.Pick(g.Int(320, 7680), 1920, 2368, 2560, 10240), Height = g.Pick(g.Int(200, 4320), 1080, 1332, 1440),
                Hz = withRate && g.Bool() ? g.Pick(g.Int(24, 1000), 60, 144, 240) : 0
            };
        }

        static string PropSafeProfileLine(Gen g, string name)
        {
            var m = PropSafeMode(g, true);
            string line = g.Pick("", "", " ", "\t") + PropSafeSpelled(g, name) + g.Pick(" ", "  ", "\t", "     ") + m.Width + g.Pick("x", "X", "\u00d7", " x ", " \u00d7 ") + m.Height;
            if (m.Hz > 0) line += g.Pick("@", " @ ", "@ ") + m.Hz + g.Pick("", "", "hz", " Hz", "HZ");
            if (g.OneIn(3))
            {
                var own = PropSafeMode(g, false);
                line += g.Pick(" stretch ", "  stretched ", " Stretch: ", " stretch:") + (g.OneIn(8) ? 100 : own.Width) + g.Pick("x", "\u00d7") + own.Height;
            }
            return line + PropSafeNote(g) + g.Pick("", "", " ");
        }

        /// <summary>A line that is no game's line: a note, a blank, a typo, something the user keeps there.</summary>
        static string PropSafeOtherLine(Gen g, string name)
        {
            return g.Pick("", "   ", "# " + g.Text(Prop.Word + "  ", 0, 20), "#", "#" + name + ".exe 1920x1080", name + ".exe", name + ".exe 1920 by 1080", name + ".exe 100x100",
                "1920x1080", name + ".exe 1920x", name + ".exe 2368x1332 stretch", "; " + name, name + ".exe 140", name + ".exe sixty", name + ".exe 1000 %",
                g.Text(Prop.Word + "  .-", 0, 20), "\t");
        }

        /// <summary>The name shown for a game: its own for most, something else for some (as with a note in games.txt).</summary>
        static string PropSafeLabel(string name)
        {
            return name.Length % 3 == 0 ? "The " + name + " game" : name;
        }

        static bool PropSafeIsProfile(string line)
        {
            string name, label;
            Resolution.Mode mode, own;
            return TrayApp.ParseProfile(line, out name, out mode, out own, out label);
        }

        static string PropSafeProfilesText(IDictionary<string, Resolution.Mode> profiles, IDictionary<string, Resolution.Mode> stretches)
        {
            return string.Join(", ", profiles.Keys.OrderBy(k => k, StringComparer.Ordinal).Select(k => k + " " + profiles[k].Width + "x" + profiles[k].Height + "@" + profiles[k].Hz
                + (stretches.ContainsKey(k) ? " stretch " + stretches[k].Width + "x" + stretches[k].Height : "")));
        }

        sealed class PropSafeProfiles
        {
            public List<string> Old;   // resolutions.txt as it is; null: there is none yet
            public Dictionary<string, Resolution.Mode> Want, WantStretch = new Dictionary<string, Resolution.Mode>();
            public override string ToString()
            {
                return (Old == null ? "no file" : Prop.Show(Old)) + " saved with " + PropSafeProfilesText(Want, WantStretch);
            }
        }

        static PropSafeProfiles PropSafeProfilesFile(Gen g, bool oneLinePerGame, bool changes)
        {
            var f = new PropSafeProfiles { Old = new List<string>() };
            var seen = new HashSet<string>();
            int count = g.Sized(0, 14);
            for (int i = 0; i < count; i++)
            {
                string name = PropSafeGame(g);
                if (g.OneIn(3)) f.Old.Add(PropSafeOtherLine(g, name));
                else if (seen.Add(name) || !oneLinePerGame) f.Old.Add(PropSafeProfileLine(g, name));
            }
            f.Want = Profiles(f.Old, f.WantStretch);   // as the app loads them: the last line for a game counts
            if (!changes) return f;

            if (g.OneIn(10)) { f.Old = null; f.Want.Clear(); f.WantStretch.Clear(); }
            for (int edits = g.Sized(0, 5); edits > 0; edits--)   // what the flyout can do
            {
                var names = f.Want.Keys.OrderBy(k => k, StringComparer.Ordinal).ToList();
                string name = names.Count == 0 || g.OneIn(3) ? PropSafeGame(g) : g.Pick<string>(names);
                switch (g.Int(0, 3))
                {
                    case 0: f.Want[name] = PropSafeMode(g, true); break;
                    case 1: f.Want.Remove(name); f.WantStretch.Remove(name); break;
                    case 2: if (f.Want.ContainsKey(name)) f.WantStretch[name] = PropSafeMode(g, false); break;
                    default: f.WantStretch.Remove(name); break;
                }
            }
            return f;
        }

        // Saving resolutions.txt used to write the file anew from what the app understood. Now a save that changes
        // nothing changes nothing: every line comes back exactly as it was written, in any spelling. (6140340)
        public static void PropSafeProfileSaveWithoutChangesIsTheSameFile()
        {
            Prop.ForAll("resolutions.txt loaded and saved again is the same file, line for line", g => PropSafeProfilesFile(g, true, false), f =>
            {
                var saved = TrayApp.ProfileFile(f.Old, f.Want, f.WantStretch, PropSafeLabel);
                return saved.SequenceEqual(f.Old) ? null : "saved as " + Prop.Show(saved);
            });
        }

        // … and a save that does change something – a game's resolution set, changed or switched off in the flyout –
        // keeps every line that isn't a game's resolution where it was, leaves an unchanged game's line as written,
        // rewrites a changed one in its place, adds new ones at the end, and reads back as exactly what was wanted. (6140340)
        public static void PropSafeProfileSaveKeepsTheUsersLines()
        {
            Prop.ForAll("saving resolutions.txt keeps every line that is not a changed game's", g => PropSafeProfilesFile(g, false, true), f =>
            {
                var saved = TrayApp.ProfileFile(f.Old, f.Want, f.WantStretch, PropSafeLabel);

                var stretches = new Dictionary<string, Resolution.Mode>();
                var reloaded = Profiles(saved, stretches);
                if (PropSafeProfilesText(reloaded, stretches) != PropSafeProfilesText(f.Want, f.WantStretch)) return "reads back as " + PropSafeProfilesText(reloaded, stretches);
                if (saved.Count(PropSafeIsProfile) != f.Want.Count) return "not one line per game: " + Prop.Show(saved);
                if (!TrayApp.ProfileFile(saved, f.Want, f.WantStretch, PropSafeLabel).SequenceEqual(saved)) return "saved a second time, it changes again";
                if (f.Old == null) return saved.Count > f.Want.Count ? null : "a new file has no explanation at its top";

                int at = 0;
                var done = new HashSet<string>();
                foreach (string raw in f.Old)
                {
                    string name, label;
                    Resolution.Mode mode, own, want, wantOwn;
                    if (!TrayApp.ParseProfile(raw, out name, out mode, out own, out label))
                    {
                        if (at >= saved.Count || saved[at] != raw) return "a line that is no resolution changed or moved: " + Prop.Quote(raw) + " in " + Prop.Show(saved);
                        at++;
                        continue;
                    }
                    if (!f.Want.TryGetValue(name, out want) || !done.Add(name)) continue;   // switched off, or a second line for the game
                    f.WantStretch.TryGetValue(name, out wantOwn);
                    bool same = mode.Same(want) && (own == null ? wantOwn == null : own.Same(wantOwn));
                    if (at >= saved.Count) return "the line of " + name + " is missing";
                    if (same && saved[at] != raw) return "an unchanged line was rewritten: " + Prop.Quote(raw) + " became " + Prop.Quote(saved[at]);
                    string there;
                    if (!TrayApp.ParseProfile(saved[at], out there, out mode, out own, out label) || there != name) return name + " is not where its line was: " + Prop.Show(saved);
                    at++;
                }
                var added = saved.Skip(at).ToList();
                return added.All(PropSafeIsProfile) && added.Count == f.Want.Keys.Count(k => !done.Contains(k)) ? null : "after the old lines come " + Prop.Show(added);
            });
        }

        static string PropSafeBrightnessLine(Gen g, string name)
        {
            return g.Pick("", "", " ", "\t") + PropSafeSpelled(g, name) + g.Pick(" ", "  ", "\t", "     ") + g.Pick(g.Int(0, 100), 0, 100, 7) + g.Pick("", "", "%", " %")
                + PropSafeNote(g) + g.Pick("", "", " ");
        }

        static bool PropSafeIsBrightness(string line)
        {
            string name;
            int level;
            return TrayApp.ParseBrightness(line, out name, out level);
        }

        static string PropSafeLevelsText(IDictionary<string, int> levels)
        {
            return string.Join(", ", levels.Keys.OrderBy(k => k, StringComparer.Ordinal).Select(k => k + " " + levels[k]));
        }

        sealed class PropSafeLevels
        {
            public List<string> Old;
            public Dictionary<string, int> Want;
            public override string ToString() { return (Old == null ? "no file" : Prop.Show(Old)) + " saved with " + PropSafeLevelsText(Want); }
        }

        static PropSafeLevels PropSafeLevelsFile(Gen g, bool oneLinePerGame, bool changes)
        {
            var f = new PropSafeLevels { Old = new List<string>() };
            var seen = new HashSet<string>();
            int count = g.Sized(0, 14);
            for (int i = 0; i < count; i++)
            {
                string name = PropSafeGame(g);
                if (g.OneIn(3)) f.Old.Add(PropSafeOtherLine(g, name));
                else if (seen.Add(name) || !oneLinePerGame) f.Old.Add(PropSafeBrightnessLine(g, name));
            }
            if (oneLinePerGame)   // a line meant as something else can still be a level ("2048.exe 140" is not, "a 7" is)
            {
                var names = new HashSet<string>();
                f.Old = f.Old.Where(l => { string name; int level; return !TrayApp.ParseBrightness(l, out name, out level) || names.Add(name); }).ToList();
            }
            f.Want = TrayApp.ParseBrightness(f.Old);
            if (!changes) return f;

            if (g.OneIn(10)) { f.Old = null; f.Want.Clear(); }
            for (int edits = g.Sized(0, 5); edits > 0; edits--)
            {
                var names = f.Want.Keys.OrderBy(k => k, StringComparer.Ordinal).ToList();
                string name = names.Count == 0 || g.OneIn(3) ? PropSafeGame(g) : g.Pick<string>(names);
                if (g.OneIn(3)) f.Want.Remove(name);
                else f.Want[name] = g.Int(0, 100);
            }
            return f;
        }

        // brightness.txt is kept the same way as resolutions.txt: saved without a change, it is the same file. (6140340)
        public static void PropSafeBrightnessSaveWithoutChangesIsTheSameFile()
        {
            Prop.ForAll("brightness.txt loaded and saved again is the same file, line for line", g => PropSafeLevelsFile(g, true, false), f =>
            {
                var saved = TrayApp.BrightnessFileLines(f.Old, f.Want, PropSafeLabel);
                return saved.SequenceEqual(f.Old) ? null : "saved as " + Prop.Show(saved);
            });
        }

        // … and saved with changes, it keeps every line that isn't a game's level where it was, an unchanged level as
        // written, a changed one in its place, new ones at the end, and reads back as exactly what was wanted. (6140340)
        public static void PropSafeBrightnessSaveKeepsTheUsersLines()
        {
            Prop.ForAll("saving brightness.txt keeps every line that is not a changed game's", g => PropSafeLevelsFile(g, false, true), f =>
            {
                var saved = TrayApp.BrightnessFileLines(f.Old, f.Want, PropSafeLabel);

                var reloaded = TrayApp.ParseBrightness(saved);
                if (PropSafeLevelsText(reloaded) != PropSafeLevelsText(f.Want)) return "reads back as " + PropSafeLevelsText(reloaded);
                if (saved.Count(PropSafeIsBrightness) != f.Want.Count) return "not one line per game: " + Prop.Show(saved);
                if (!TrayApp.BrightnessFileLines(saved, f.Want, PropSafeLabel).SequenceEqual(saved)) return "saved a second time, it changes again";
                if (f.Old == null) return saved.Count > f.Want.Count ? null : "a new file has no explanation at its top";

                int at = 0;
                var done = new HashSet<string>();
                foreach (string raw in f.Old)
                {
                    string name, there;
                    int level, want;
                    if (!TrayApp.ParseBrightness(raw, out name, out level))
                    {
                        if (at >= saved.Count || saved[at] != raw) return "a line that is no level changed or moved: " + Prop.Quote(raw) + " in " + Prop.Show(saved);
                        at++;
                        continue;
                    }
                    if (!f.Want.TryGetValue(name, out want) || !done.Add(name)) continue;
                    if (at >= saved.Count) return "the line of " + name + " is missing";
                    if (level == want && saved[at] != raw) return "an unchanged line was rewritten: " + Prop.Quote(raw) + " became " + Prop.Quote(saved[at]);
                    if (!TrayApp.ParseBrightness(saved[at], out there, out level) || there != name) return name + " is not where its line was: " + Prop.Show(saved);
                    at++;
                }
                var added = saved.Skip(at).ToList();
                return added.All(PropSafeIsBrightness) && added.Count == f.Want.Keys.Count(k => !done.Contains(k)) ? null : "after the old lines come " + Prop.Show(added);
            });
        }

        /// <summary>An exe's name as the app keeps it: lower case, no .exe, nothing a path or a note is made of.</summary>
        static string PropSafeExeName(Gen g)
        {
            string s = g.Text(Prop.Lower + Prop.Digits, 1, 1) + g.Text(Prop.Lower + Prop.Digits + "_-. ", 0, 10) + g.Text(Prop.Lower + Prop.Digits, 1, 1);
            return s.EndsWith(".exe") ? s + "1" : s;
        }

        // Every list names a game by its exe, and a running game is found by that name. However an exe is typed – any
        // case, with or without .exe, in quotes, with spaces round it – it is the same game; and the name the app
        // writes back into a list reads as itself. (2b94ffb)
        public static void PropSafeExeNamesReadTheSameHoweverTyped()
        {
            Prop.ForAll("an exe typed in any case, with or without .exe, quotes or spaces, is the same game", g =>
            {
                string name = PropSafeExeName(g), pad = g.Pick("", " ", "\t", "  ");
                return new[] { name, pad + PropSafeSpelled(g, name) + g.Pick("", " ", "\t", " \t "), g.Pick("", " ", "\t", "\"\"", " \"\" ", ".exe", "\".EXE\"") };
            }, x =>
            {
                string got = Proc.Normalize(x[1]);
                if (got != x[0]) return "read as " + Prop.Show(got);
                if (Proc.Normalize(got + ".exe") != got || Proc.Normalize(got) != got) return "written back and read again it is another name";
                return Proc.Normalize(x[2]) == null ? null : "nothing at all read as a game: " + Prop.Quote(x[2]);
            });
        }

        sealed class PropSafeRecorders
        {
            public List<string> Lines = new List<string>();
            public Dictionary<string, string> Want = new Dictionary<string, string>(TrayApp.BuiltInRecorders);
            public override string ToString() { return Prop.Show(Lines); }
        }

        // recorders.txt adds recording apps to the ones the app knows. Each line is one exe, typed in any way, with the
        // name to show after #; notes and blank lines add nothing; the built-in ones are always there. (2b94ffb)
        public static void PropSafeRecorderLinesReadTheSameHoweverTyped()
        {
            Prop.ForAll("recorders.txt gives the built-in recorders and exactly the exes it lists", g =>
            {
                var r = new PropSafeRecorders();
                var builtIn = TrayApp.BuiltInRecorders.Keys.OrderBy(k => k, StringComparer.Ordinal).ToList();
                int count = g.Sized(0, 10);
                for (int i = 0; i < count; i++)
                {
                    if (g.OneIn(3))
                    {
                        r.Lines.Add(g.Pick("", "   ", "\t", "# a note", "#", "  # recorder.exe", "#medal.exe # Medal"));
                        continue;
                    }
                    string name = g.OneIn(4) ? g.Pick<string>(builtIn) : PropSafeExeName(g);
                    string label = g.Bool() ? g.Text(Prop.Word + "  #()", 0, 14).Trim() : "";
                    r.Lines.Add(g.Pick("", " ", "\t") + PropSafeSpelled(g, name) + (label.Length > 0 || g.OneIn(4) ? g.Pick(" # ", "#", "\t#  ") + label : "") + g.Pick("", " ", "\t"));
                    string known;
                    r.Want[name] = label.Length > 0 ? label : r.Want.TryGetValue(name, out known) ? known : "";
                }
                return r;
            }, r =>
            {
                var got = TrayApp.ParseRecorders(r.Lines);
                foreach (var kv in r.Want)
                {
                    string label;
                    if (!got.TryGetValue(kv.Key, out label)) return kv.Key + " is missing";
                    if (label != kv.Value) return kv.Key + " is shown as " + Prop.Quote(label) + ", not " + Prop.Quote(kv.Value);
                }
                var extra = got.Keys.Where(k => !r.Want.ContainsKey(k)).ToList();
                return extra.Count == 0 ? null : "a recorder nobody listed: " + Prop.Show(extra);
            });
        }

        // The wait before SDR comes back is one of a few lengths, stepped through with one button. From any stored
        // value – also one set by hand in the registry, or nonsense – a step lands on one of them, and stepping on goes
        // through all of them before any comes round again. What is stored is always a wait the timer can run. (04aeb90)
        public static void PropSafeDelayStepsThroughEveryChoice()
        {
            Prop.ForAll("stepping the wait reaches every choice from any stored value", g => g.Pick(g.Int(-100, 700), g.Int(0, 70), g.Pick(TrayApp.DelayChoices), int.MinValue, int.MaxValue, 0, -1), stored =>
            {
                var choices = TrayApp.DelayChoices;
                var seen = new List<int>();
                int d = stored;
                for (int i = 0; i < choices.Length; i++)
                {
                    d = TrayApp.NextDelay(d);
                    if (!choices.Contains(d)) return "a step lands on " + d;
                    if (seen.Contains(d)) return d + " comes round again after " + seen.Count + " steps";
                    seen.Add(d);
                }
                if (TrayApp.NextDelay(d) != seen[0]) return "it doesn't go round";

                int valid = TrayApp.ValidDelay(stored);
                if (valid < 1 || valid > 600) return "a stored " + stored + " is used as " + valid + " s";
                return (stored >= 1 && stored <= 600 ? valid == stored : valid == (stored < 1 ? 1 : 600)) ? null : "a stored " + stored + " became " + valid;
            });
        }
    }
}
