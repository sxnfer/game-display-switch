// Property checks for the game scan (GameScanner in HdrSwitch.cs). Each is a bug that was fixed, or a guarantee
// later fixes lean on, as a rule tried on generated inputs: made-up libraries in a temporary folder.
// No path here has a backslash that a file is made from, so the checks run the same on Windows and on Mono.

using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;

namespace HdrSwitch.Tests
{
    static partial class Checks
    {
        // ---- the game scan ----

        static readonly string[] PropEsTools =
        {
            "Wallpaper Engine", "Steamworks Shared", "Steamworks Common Redistributables", "SteamVR", "Proton 8.0", "Proton Experimental", "Proton Hotfix",
            "Steam Linux Runtime", "Steam Linux Runtime 3.0 (sniper)", "SteamLinuxRuntime", "Lossless Scaling", "Soundpad", "Unreal Engine", "Steam Controller Configs",
            "Riot Client", "Social Club"
        };

        // Words a game's name is made of here. Some are half of a tool's or launcher's name (Engine, Scaling, Riot,
        // Client, Club, Launcher, Runtime, Unreal …); none is a whole one, and PropEsGameWords keeps the pairs apart.
        static readonly string[] PropEsWords =
        {
            "Cyberpunk", "2077", "Portal", "2", "Counter", "Strike", "Elden", "Ring", "Red", "Dead", "Redemption", "Grand", "Theft", "Auto", "V", "Half", "Life", "Doom",
            "Eternal", "Hades", "II", "The", "Witcher", "3", "Wild", "Hunt", "of", "League", "Legends", "Valorant", "Unreal", "Tournament", "Engine", "Scaling", "Riot",
            "Club", "Client", "Launcher", "Social", "Runtime", "Linux", "Controller", "Configs", "Wallpapers", "Games", "Shared", "Steamboat", "Willie"
        };

        static List<string> PropEsGameWords(Gen g, int min, int max)
        {
            var words = new List<string>();
            int n = g.Int(min, max);
            for (int i = 0; i < n; i++) words.Add(g.Pick(PropEsWords));
            for (int i = 0; i + 1 < words.Count; i++)
                if ((words[i] == "Unreal" && words[i + 1] == "Engine") || (words[i] == "Riot" && words[i + 1] == "Client") || (words[i] == "Social" && words[i + 1] == "Club"))
                    words[i + 1] = "Tournament";
            return words;
        }

        static string PropEsAnyCase(Gen g, string s)
        {
            int how = g.Int(0, 3);
            if (how == 0) return s;
            if (how == 1) return s.ToLowerInvariant();
            if (how == 2) return s.ToUpperInvariant();
            var sb = new StringBuilder();
            foreach (char c in s) sb.Append(g.Bool() ? char.ToUpperInvariant(c) : char.ToLowerInvariant(c));
            return sb.ToString();
        }

        /// <summary>The name as a folder might spell it: any case, and each space as a space, _ or -.</summary>
        static string PropEsSpelled(Gen g, string name, bool doubled)
        {
            var sb = new StringBuilder();
            foreach (char c in PropEsAnyCase(g, name))
                sb.Append(c != ' ' ? c.ToString() : doubled ? g.Pick(" ", "_", "-", "__", " - ", "  ") : g.Pick(" ", "_", "-"));
            return sb.ToString();
        }

        /// <summary>A tool or launcher in some spelling: also SteamLinuxRuntime with its suffixes and an Unreal Engine install of any version.</summary>
        static string PropEsToolFolder(Gen g, bool doubled)
        {
            int k = g.Int(0, PropEsTools.Length + 1);
            if (k == PropEsTools.Length) return PropEsAnyCase(g, "UE") + g.Pick("_", " ", "-") + g.Int(4, 5) + "." + g.Int(0, 27);
            if (k == PropEsTools.Length + 1) return PropEsSpelled(g, g.Pick("SteamLinuxRuntime", "Steam Linux Runtime", "SteamLinux Runtime"), doubled) + g.Pick("", "_sniper", "_soldier", " 3.0", "-4.0 (medic)");
            return PropEsSpelled(g, PropEsTools[k], doubled);
        }

        // 51e6e86: Wallpaper Engine was dropped by its Steam name and added again by the pass over the drives under its
        // folder's name, wallpaper_engine. Now a tool or launcher is one in every spelling – any case, _ or - for a space,
        // SteamLinuxRuntime_sniper, UE_5.4 – whether it is the label, the folder or both that name it.
        public static void PropEsToolsAreRejectedInEverySpelling()
        {
            Prop.ForAll("scan: a tool or launcher is kept out however its label or folder spells it",
                g =>
                {
                    string tool = PropEsToolFolder(g, true), game = string.Join(" ", PropEsGameWords(g, 2, 3).ToArray());
                    string prefix = g.Pick("", "Steam: ", "Epic: ", "GOG: ", "Xbox: ", "Ubisoft: ", "EA: ");
                    string parent = g.Pick("common", "Games", "XboxGames", "Riot Games", "Rockstar Games", "Epic Games", null);
                    switch (g.Int(0, 3))
                    {
                        case 0: return new[] { tool, tool, parent };                       // the drives' pass: the folder's name is all there is
                        case 1: return new[] { prefix + PropEsSpelled(g, g.Pick(PropEsTools), true), "app" + g.Int(1, 99999), parent };   // a launcher's name for it, a folder that says nothing
                        case 2: return new[] { prefix + game, tool, parent };              // a folder that says it, whatever the label
                        default: return new[] { prefix + PropEsSpelled(g, "Launcher", false), PropEsAnyCase(g, "Launcher"), PropEsSpelled(g, g.Pick("Rockstar Games", "Epic Games"), true) };
                    }
                },
                v => GameScanner.NotAGame(v[0], v[1], v[2]),
                v => "label " + Prop.Show(v[0]) + ", folder " + Prop.Show(v[1]) + " in " + Prop.Show(v[2]));
        }

        // 51e6e86, the other way round: the filter must not start taking games for tools. A name made of ordinary words –
        // half a tool's name among them – is a game under any launcher's label, in any folder spelling, anywhere; and a
        // folder called Launcher is one only directly under Rockstar Games or Epic Games.
        public static void PropEsOrdinaryGamesAreKept()
        {
            Prop.ForAll("scan: a game whose name is no tool's or launcher's is never kept out",
                g =>
                {
                    bool launcher = g.OneIn(10);
                    var words = launcher ? new List<string> { "Launcher" } : PropEsGameWords(g, 1, 4);
                    if (words.Count == 1 && words[0] == "Launcher") launcher = true;
                    string name = string.Join(" ", words.ToArray());
                    string prefix = g.Pick("", "Steam: ", "Epic: ", "GOG: ", "Xbox: ", "Ubisoft: ", "Riot: ", "Rockstar: ", "Battle.net: ");
                    string parent = launcher ? g.Pick("common", "Games", "XboxGames", "Riot Games", "Content", "Rockstar", "Epic Games Launcher", null)
                        : g.Pick("common", "Games", "XboxGames", "Riot Games", "Rockstar Games", "Epic Games", "Content", null);
                    string folder = g.OneIn(6) ? "Content" : PropEsSpelled(g, g.Bool() ? name : string.Join(" ", PropEsGameWords(g, 2, 3).ToArray()), true);
                    if (!launcher && folder.Equals("Launcher", StringComparison.OrdinalIgnoreCase)) folder += " 2";
                    return new[] { prefix + (g.Bool() ? name : PropEsAnyCase(g, name)), folder, parent };
                },
                v => !GameScanner.NotAGame(v[0], v[1], v[2]),
                v => "label " + Prop.Show(v[0]) + ", folder " + Prop.Show(v[1]) + " in " + Prop.Show(v[2]));
        }

        static string PropEsManifest(int id, string name, string installDir)
        {
            return "\"AppState\"\n{\n\t\"appid\"\t\t\"" + id + "\"\n" + (name == null ? "" : "\t\"name\"\t\t\"" + name + "\"\n") + (installDir == null ? "" : "\t\"installdir\"\t\t\"" + installDir + "\"\n") + "}\n";
        }

        sealed class PropEsLibrary
        {
            // Steam: folder, the name its manifest gives it (null: no manifest), 1 for a game.
            public List<string[]> Steam = new List<string[]>();
            public List<string> Riot = new List<string>(), Rockstar = new List<string>(), RiotTools = new List<string>(), RockstarTools = new List<string>();
            public List<int> Passes = new List<int>();   // 0 Steam's manifests, 1 the drives' pass over its common folder, 2 Riot Games, 3 Rockstar Games
            public string Show()
            {
                return "Steam [" + string.Join(", ", Steam.Select(s => (s[2] == "1" ? "game " : "tool ") + Prop.Quote(s[0]) + (s[1] == null ? "" : " as " + Prop.Quote(s[1]))).ToArray())
                    + "], Riot Games [" + string.Join(", ", Riot.Concat(RiotTools).ToArray()) + "], Rockstar Games [" + string.Join(", ", Rockstar.Concat(RockstarTools).ToArray())
                    + "], passes " + string.Join("", Passes.Select(p => p.ToString()).ToArray());
            }
        }

        static PropEsLibrary PropEsALibrary(Gen g)
        {
            var lib = new PropEsLibrary();
            int n = 0;
            var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            int games = g.Int(1, 4), tools = g.Int(1, 4);
            for (int i = 0; i < games; i++)
            {
                string folder = PropEsSpelled(g, string.Join(" ", PropEsGameWords(g, 1, 3).ToArray()), false) + " " + n++;
                lib.Steam.Add(new[] { folder, g.OneIn(4) ? null : string.Join(" ", PropEsGameWords(g, 1, 3).ToArray()) + " " + n, "1" });
            }
            bool byLabelOnly = false;
            for (int i = 0; i < tools; i++)
            {
                if (g.OneIn(4))
                {
                    // A tool only its Steam name gives away. The passes that know a name come before the drives' in the scan.
                    lib.Steam.Add(new[] { "app " + n++, PropEsAnyCase(g, g.Pick("Wallpaper Engine", "Proton 9.0", "Steamworks Common Redistributables", "SteamVR", "Soundpad")), "0" });
                    byLabelOnly = true;
                    continue;
                }
                string folder = PropEsToolFolder(g, false).Replace(" (", " ").Replace(")", "");
                if (!seen.Add(folder)) continue;
                lib.Steam.Add(new[] { folder, g.Bool() ? null : g.Bool() ? folder : g.Pick("Wallpaper Engine", "Some Tool", "Counter-Strike 2"), "0" });
            }
            for (int i = g.Int(0, 2); i > 0; i--) lib.Riot.Add(PropEsSpelled(g, string.Join(" ", PropEsGameWords(g, 1, 2).ToArray()), false) + " " + n++);
            for (int i = g.Int(0, 2); i > 0; i--) lib.Rockstar.Add(PropEsSpelled(g, string.Join(" ", PropEsGameWords(g, 1, 2).ToArray()), false) + " " + n++);
            if (g.Bool()) lib.RiotTools.Add(PropEsSpelled(g, "Riot Client", false));
            if (g.Bool()) lib.RockstarTools.Add(PropEsAnyCase(g, "Launcher"));
            if (g.Bool()) lib.RockstarTools.Add(PropEsSpelled(g, "Social Club", false));
            lib.Steam = g.Shuffle(lib.Steam);
            lib.Passes = g.Shuffle(new[] { 0, 1, 2, 3 }.Concat(g.List(0, 3, x => x.Int(0, 3))));
            if (byLabelOnly)
            {
                lib.Passes.Remove(0);
                lib.Passes.Insert(0, 0);
            }
            return lib;
        }

        /// <summary>The folder counts as a game now, or would if a later pass brought it under a game's name.</summary>
        static bool PropEsIsIn(Dictionary<string, string> folders, string dir, string name)
        {
            string label = LabelIn(folders, dir, name);
            return (label != null && label != "(not seen)") || GameScanner.AddFolder(folders, Path.Combine(dir, name), "Steam: Some Game");
        }

        // 51e6e86: whether Wallpaper Engine ended up in the list depended on which pass saw its folder, and under Riot
        // Games and Rockstar Games every folder counted, launchers included. Now, in whatever order the passes run and
        // however often, the folders found are exactly the games: every source's folder goes through the one filter, and
        // a folder that was kept out stays out under any other name.
        public static void PropEsScanIsTheSameInAnyOrder()
        {
            string dir = TempDir(), errors = Guard.LogFile;
            int n = 0;
            try
            {
                Prop.ForAll("scan: in any order of the passes the folders found are the games, and never a tool or a launcher",
                    g => PropEsALibrary(g),
                    lib =>
                    {
                        string home = Path.Combine(dir, "lib" + n++), apps = Path.Combine(home, "steamapps"), common = Path.Combine(apps, "common");
                        string riot = Path.Combine(home, "Riot Games"), rockstar = Path.Combine(home, "Rockstar Games");
                        foreach (string d in new[] { common, riot, rockstar }) Directory.CreateDirectory(d);
                        int id = 100;
                        foreach (string[] s in lib.Steam)
                        {
                            Directory.CreateDirectory(Path.Combine(common, s[0]));
                            if (s[1] != null) File.WriteAllText(Path.Combine(apps, "appmanifest_" + id++ + ".acf"), PropEsManifest(id, s[1], s[0]));
                        }
                        foreach (string f in lib.Riot.Concat(lib.RiotTools)) Directory.CreateDirectory(Path.Combine(riot, f));
                        foreach (string f in lib.Rockstar.Concat(lib.RockstarTools)) Directory.CreateDirectory(Path.Combine(rockstar, f));

                        var folders = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
                        foreach (int pass in lib.Passes)
                        {
                            if (pass == 0) GameScanner.SteamLibraries(new[] { apps }, folders);
                            else GameScanner.Subfolders(pass == 1 ? common : pass == 2 ? riot : rockstar, folders);
                        }

                        var expected = new List<string>();
                        foreach (string[] s in lib.Steam)
                        {
                            string label = LabelIn(folders, common, s[0]);
                            if (s[2] == "1") expected.Add(Path.GetFullPath(Path.Combine(common, s[0])));
                            if (s[2] == "1" && (label == null || label == "(not seen)")) return "the game " + Prop.Quote(s[0]) + " is " + (label ?? "kept out");
                            if (s[2] != "1" && PropEsIsIn(folders, common, s[0])) return "the tool " + Prop.Quote(s[0]) + " is in" + (label == null ? " under another name" : ", as " + Prop.Quote(label));
                        }
                        foreach (string f in lib.Riot) expected.Add(Path.GetFullPath(Path.Combine(riot, f)));
                        foreach (string f in lib.Rockstar) expected.Add(Path.GetFullPath(Path.Combine(rockstar, f)));
                        foreach (string f in lib.RiotTools) if (PropEsIsIn(folders, riot, f)) return "Riot's " + Prop.Quote(f) + " is in";
                        foreach (string f in lib.RockstarTools) if (PropEsIsIn(folders, rockstar, f)) return "Rockstar's " + Prop.Quote(f) + " is in";
                        var found = folders.Where(kv => kv.Value != null).Select(kv => kv.Key).OrderBy(x => x, StringComparer.OrdinalIgnoreCase).ToList();
                        expected = expected.OrderBy(x => x, StringComparer.OrdinalIgnoreCase).ToList();
                        if (!found.SequenceEqual(expected, StringComparer.OrdinalIgnoreCase))
                            return "found [" + string.Join(", ", found.Select(Path.GetFileName).ToArray()) + "], not [" + string.Join(", ", expected.Select(Path.GetFileName).ToArray()) + "]";
                        return null;
                    }, lib => lib.Show(), 60);
            }
            finally
            {
                Guard.LogFile = errors;
                Clean(dir);
            }
        }

        // 51e6e86: one manifest that couldn't be read, or one library path with a typo, stopped the scan of all of Steam.
        // Now any number of broken manifests and libraries among the good ones costs exactly themselves: every game with
        // a good manifest is found under Steam's name, and nothing else is.
        public static void PropEsBrokenManifestsSkipOnlyThemselves()
        {
            string dir = TempDir(), errors = Guard.LogFile;
            int n = 0;
            try
            {
                Prop.ForAll("scan: broken manifests and libraries among the good ones cost only themselves",
                    g =>
                    {
                        // Each: 0 a game, 1 noise, 2 empty, 3 an install folder no path can have, 4 no install folder, 5 a folder that isn't there.
                        var items = g.Shuffle(g.List(1, 5, x => 0).Concat(g.List(0, 6, x => x.Int(1, 5))));
                        var libs = g.Shuffle(new[] { 0, 0 }.Concat(g.List(0, 3, x => x.Int(1, 3))));   // 0 a library, 1 one that isn't there, 2 a path no folder can have, 3 no path
                        return new object[] { items, libs, g.Next() };
                    },
                    v =>
                    {
                        var items = (List<int>)v[0];
                        var noise = new Gen((ulong)v[2], 1);
                        string home = Path.Combine(dir, "lib" + n++);
                        var libraries = new List<string>();
                        var expected = new List<string>();
                        int library = 0, id = 1;
                        foreach (int kind in (List<int>)v[1])
                        {
                            if (kind == 1) { libraries.Add(Path.Combine(home, "gone" + library++, "steamapps")); continue; }
                            if (kind == 2) { libraries.Add(home + "/bad\0path"); continue; }
                            if (kind == 3) { libraries.Add(""); continue; }
                            string apps = Path.Combine(home, "library" + library++, "steamapps"), common = Path.Combine(apps, "common");
                            Directory.CreateDirectory(common);
                            libraries.Add(apps);
                            foreach (int item in items)
                            {
                                string file = Path.Combine(apps, "appmanifest_" + id + ".acf"), name = "Game " + id;
                                if (item == 0)
                                {
                                    Directory.CreateDirectory(Path.Combine(common, name));
                                    File.WriteAllText(file, PropEsManifest(id, "The " + name, name));
                                    expected.Add(Path.GetFullPath(Path.Combine(common, name)) + " = Steam: The " + name);
                                }
                                else if (item == 1) File.WriteAllBytes(file, noise.Bytes(1, 300));
                                else if (item == 2) File.WriteAllText(file, "");
                                else if (item == 3) File.WriteAllText(file, PropEsManifest(id, name, "bad\0dir"));
                                else if (item == 4) File.WriteAllText(file, PropEsManifest(id, name, null));
                                else File.WriteAllText(file, PropEsManifest(id, name, "Not Installed " + id));
                                id++;
                            }
                        }
                        var folders = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
                        GameScanner.SteamLibraries(libraries, folders);
                        var found = folders.Where(kv => kv.Value != null).Select(kv => kv.Key + " = " + kv.Value).OrderBy(x => x, StringComparer.Ordinal).ToList();
                        expected.Sort(StringComparer.Ordinal);
                        return found.SequenceEqual(expected) ? null : "found " + found.Count + " of the " + expected.Count + " games: [" + string.Join(", ", found.Select(Path.GetFileName).ToArray()) + "]";
                    },
                    v => "manifests " + Prop.Show(v[0]) + " in libraries " + Prop.Show(v[1]), 50);
            }
            finally
            {
                Guard.LogFile = errors;
                Clean(dir);
            }
        }

        // 51e6e86: GOG runs each DOS and adventure classic through its own copy of DOSBox or ScummVM, and the scan took
        // that one exe for every one of them. Whatever the game's folder and however the exe is spelled (DOSBox.exe,
        // dosbox-x, dosbox_staging), it is never the game; an ordinary game's exe still is.
        public static void PropEsSharedEmulatorsAreNeverGames()
        {
            Prop.ForAll("scan: DOSBox and ScummVM are never taken as a game, whatever the title, and a game's own exe is",
                g =>
                {
                    string title = PropEsSpelled(g, string.Join(" ", PropEsGameWords(g, 1, 3).ToArray()), false);
                    bool emulator = g.Bool();
                    string exe = !emulator ? g.Pick("Cyberpunk2077", "cs2", "GTA5", "RDR2", "VALORANT-Win64-Shipping", "witcher3", "eldenring", "Hades2", "DOOMEternalx64vk", "portal2", "hl2", "bg3_dx11") + g.Pick("", "", "_x64", "-win64")
                        : g.Bool() ? "scummvm" : "dosbox" + g.Pick("", "", "-x", "_staging", "-staging", "0.74", "_x64", "-" + g.Text(Prop.Lower + Prop.Digits + "-_.", 0, 8));
                    return new[] { "C:/GOG Games/" + title + g.Pick("/", "/DOSBOX/", "/bin/") + PropEsAnyCase(g, exe) + g.Pick(".exe", ".EXE", ".Exe", ""), emulator ? "1" : "0" };
                },
                v =>
                {
                    string name = Proc.Normalize(v[0]);
                    if (name == null) return "the path has no exe name";
                    return GameScanner.SkippedExe(name) == (v[1] == "1") ? null : name + (v[1] == "1" ? " is taken as a game" : " is not taken as a game");
                }, v => v[0]);
        }

        // ---- what the scan reads: Steam's and Epic's manifests, the Xbox app's .GamingRoot, Windows' installed apps ----

        const string PropEsValueChars = "abcXYZ 019:-_'.,!&()/\\{}\t[]#é日ß";

        // 91f78cc and before: a manifest is read with two small readers, not a parser. A value written into a made-up
        // Steam manifest comes back as written – spaces, braces, backslashes and non-ASCII letters included – from among
        // any other keys, and a key that isn't there gives nothing. (Values without a quote in them: the reader stops at the first one.)
        public static void PropEsVdfValuesRoundTrip()
        {
            Prop.ForAll("scan: a value written into a Steam manifest is the value read from it",
                g =>
                {
                    int n = g.Int(1, 8);
                    var entries = new List<string[]>();
                    for (int i = 0; i < n; i++)
                        entries.Add(new[] { g.Pick("name", "installdir", "appid", "k") + (i == 0 ? "" : i.ToString()), g.OneIn(8) ? "" : g.Text(PropEsValueChars, 1, 30), g.Pick("\t\t", " ", "\t", "  \t "), g.Pick("\n", "\r\n", "\n\t", "\n}\n\"Section\"\n{\n\t") });
                    return g.Shuffle(entries);
                },
                entries =>
                {
                    var sb = new StringBuilder("\"AppState\"\n{\n");
                    foreach (string[] e in entries) sb.Append("\t\"" + e[0] + "\"" + e[2] + "\"" + e[1] + "\"" + e[3]);
                    string text = sb.Append("}\n").ToString();
                    foreach (string[] e in entries)
                    {
                        string read = GameScanner.Vdf(text, e[0]);
                        if (read != e[1]) return Prop.Quote(e[0]) + " reads back as " + Prop.Show(read) + ", not " + Prop.Quote(e[1]);
                    }
                    return GameScanner.Vdf(text, "missing") == null && GameScanner.Vdf(text, "nam") == null ? null : "a key that isn't there has a value";
                },
                entries => string.Join(" ", entries.Select(e => Prop.Quote(e[0]) + "=" + Prop.Quote(e[1])).ToArray()));
        }

        static string PropEsJsonString(Gen g, string s)
        {
            var sb = new StringBuilder("\"");
            foreach (char c in s)
            {
                if (c == '"') sb.Append("\\\"");
                else if (c == '\\') sb.Append("\\\\");
                else if (c == '\n') sb.Append("\\n");
                else if (c == '\r') sb.Append("\\r");
                else if (c == '\t') sb.Append("\\t");
                else if (c == '/' && g.Bool()) sb.Append("\\/");
                else if (c < ' ' || (c > '~' && g.Bool())) sb.Append("\\u").Append(((int)c).ToString(g.Bool() ? "x4" : "X4"));
                else sb.Append(c);
            }
            return sb.Append('"').ToString();
        }

        // 91f78cc and before: Epic's manifests are JSON. A value written the way JSON writes it – quotes, backslashes
        // (every Windows path), line breaks and \u escapes – is the value read back, from among any other keys.
        public static void PropEsJsonValuesRoundTrip()
        {
            Prop.ForAll("scan: a value written into an Epic manifest is the value read from it",
                g =>
                {
                    int n = g.Int(1, 8);
                    var entries = new List<string[]>();
                    for (int i = 0; i < n; i++)
                    {
                        string value = g.OneIn(8) ? "" : g.Text(PropEsValueChars + "\"\"\\\\\n\r\u0001\u00e9\u65e5\u2028", 1, 30);
                        if (g.OneIn(4)) value = "D:\\Epic Games\\" + value + "\\";
                        entries.Add(new[] { g.Pick("DisplayName", "InstallLocation", "LaunchExecutable", "K") + (i == 0 ? "" : i.ToString()), value, PropEsJsonString(g, value), g.Pick(": ", ":", " : ", ":\t", " :\n\t") });
                    }
                    return new object[] { g.Shuffle(entries), g.Pick("\n", " ", "\r\n\t", "") };
                },
                v =>
                {
                    var entries = (List<string[]>)v[0];
                    string gap = (string)v[1];
                    string text = "{" + gap + string.Join("," + gap, entries.Select(e => "\"" + e[0] + "\"" + e[3] + e[2]).ToArray()) + "," + gap + "\"AppCategories\": [\"public\", \"games\"]" + gap + "}";
                    foreach (string[] e in entries)
                    {
                        string read = GameScanner.Json(text, e[0]);
                        if (read != e[1]) return Prop.Quote(e[0]) + " written as " + e[2] + " reads back as " + Prop.Show(read) + ", not " + Prop.Quote(e[1]);
                    }
                    return GameScanner.Json(text, "Missing") == null && GameScanner.Json(text, "AppCategories") == null ? null : "a key without a text value has one";
                },
                v => string.Join(" ", ((List<string[]>)v[0]).Select(e => Prop.Quote(e[0]) + ":" + e[2]).ToArray()));
        }

        // 51e6e86: a manifest that is half written, or not a manifest at all, must cost only itself – so the readers
        // never throw, whatever the text: noise, a value with an escape that isn't one (\u12, \x, \c), a quote left open.
        public static void PropEsManifestReadersNeverThrow()
        {
            Prop.ForAll("scan: the manifest readers give a value or nothing for any text, and never throw",
                g =>
                {
                    const string odd = "\\\\\\uxcpPk01aZ{}[]()<>*+?|^$ :\t\n\"";
                    string key = g.Pick("name", "installdir", "DisplayName", "InstallLocation");
                    switch (g.Int(0, 3))
                    {
                        case 0: return new[] { key, g.Text(odd + "\"\"", 0, 80) };
                        case 1: return new[] { key, "{ \"" + key + "\": \"" + g.Text(odd.Replace("\"", ""), 0, 30) + "\", \"x\": \"" + g.Text(odd, 0, 10) };
                        case 2: return new[] { key, "\"" + key + "\"\t\t\"" + g.Text(odd, 0, 30) };
                        default: return new[] { key, Encoding.UTF8.GetString(g.Bytes(0, 200)) + "\"" + key + "\"" + g.Pick(" ", ":", ": \"", "\t\"") + Encoding.Unicode.GetString(g.Bytes(0, 60)) };
                    }
                },
                v =>
                {
                    GameScanner.Vdf(v[1], v[0]);
                    string json = GameScanner.Json(v[1], v[0]);
                    return json == null || v[1].Contains("\"" + v[0] + "\"") ? null : "a value for a key the text doesn't have";
                },
                v => Prop.Quote(v[0]) + " in " + Prop.Quote(v[1]));
        }

        static byte[] PropEsGamingRoot(IEnumerable<string> folders, int count)
        {
            var bytes = new List<byte>(Encoding.ASCII.GetBytes("RGBX"));
            bytes.AddRange(BitConverter.GetBytes(count));
            foreach (string f in folders) bytes.AddRange(Encoding.Unicode.GetBytes(f + "\0"));
            return bytes.ToArray();
        }

        // 91f78cc: the Xbox app's games are found through the .GamingRoot file at a drive's root. Any list of folders
        // written the way the Xbox app writes it reads back as that list; a file cut short gives the folders that were
        // whole (and at most one more, cut); noise gives folders or none and never throws.
        public static void PropEsGamingRootRoundTrips()
        {
            Prop.ForAll("scan: the folders written into a .GamingRoot file are the folders read from it, also when it is cut short",
                g =>
                {
                    var folders = g.List(0, 6, x => (x.Bool() ? "\\" : "") + (x.Text("abcXYZ 019_-.\\é日", 0, 14).Trim() + "x")).Distinct().ToList();
                    return new object[] { folders, g.Int(0, 1000), g.OneIn(4) ? g.Int(0, 99) : folders.Count };
                },
                v =>
                {
                    var folders = (List<string>)v[0];
                    byte[] data = PropEsGamingRoot(folders, (int)v[2]);
                    var read = GameScanner.GamingRoots(data);
                    if (!read.SequenceEqual(folders)) return "read back as " + Prop.Show(read);
                    var cut = GameScanner.GamingRoots(data.Take((int)v[1] % (data.Length + 1)).ToArray());
                    if (cut.Count > folders.Count) return "a file cut short has more folders: " + Prop.Show(cut);
                    for (int i = 0; i + 1 < cut.Count; i++)
                        if (cut[i] != folders[i]) return "a file cut short reads as " + Prop.Show(cut);
                    return null;
                },
                v => Prop.Show(v[0]) + " cut at " + v[1] + ", count " + v[2]);

            Prop.ForAll("scan: a .GamingRoot file that is noise gives folders or none, and never throws",
                g =>
                {
                    byte[] data = g.Bytes(0, 120);
                    if (!g.OneIn(4)) Array.Copy(Encoding.ASCII.GetBytes("RGBX"), data, Math.Min(4, data.Length));
                    return data;
                },
                data =>
                {
                    var read = GameScanner.GamingRoots(data);
                    return read != null && read.All(f => f.Length > 0 && f == f.Trim() && f.IndexOf('\0') < 0) && read.Distinct().Count() == read.Count;
                });
        }

        static readonly string[] PropEsLaunchers = { "EA app", "EA Desktop", "Origin", "Battle.net", "Blizzard Battle.net", "Riot Client", "Rockstar Games Launcher", "Rockstar Games Social Club", "Social Club", "Vanguard", "Riot Vanguard" };
        static readonly string[][] PropEsPublishers = { new[] { "Electronic Arts", "EA" }, new[] { "Blizzard Entertainment", "Battle.net" }, new[] { "Riot Games", "Riot" }, new[] { "Rockstar Games", "Rockstar" } };

        // 91f78cc: the EA app, Battle.net, Riot and Rockstar register their games with Windows – and themselves, under
        // the same publisher. The launcher is never a game, in any case, with a version or a note after its name and
        // spaces around it; a game of one of those publishers is, under the launcher's prefix; anyone else's app isn't.
        public static void PropEsInstalledLaunchersAreNeverGames()
        {
            Prop.ForAll("scan: a launcher in Windows' installed apps is never a game, and a game of its publisher is",
                g =>
                {
                    string[] p = g.Pick(PropEsPublishers);
                    string publisher = g.Pick("", "(c) ") + PropEsAnyCase(g, p[0]) + g.Pick("", ", Inc.", " Inc", " North America");
                    string pad = g.Pick("", "", " ", "  ", "\t");
                    int kind = g.Int(0, 2);
                    string name = kind == 0 ? PropEsAnyCase(g, g.Pick(PropEsLaunchers)) + g.Pick("", "", " 13.2.0", " (x64)", " - Beta", ".exe", ": Setup")
                        : string.Join(" ", PropEsGameWords(g, 1, 4).ToArray());
                    if (kind == 2) publisher = g.Pick("Microsoft Corporation", "Valve", "Riot", "Rockstar", "Electronic", "", null);
                    return new[] { publisher, pad + name + g.Pick("", " "), kind.ToString(), p[1] };
                },
                v =>
                {
                    string label = GameScanner.InstalledLabel(v[0], v[1]);
                    if (v[2] == "1") return label == v[3] + ": " + v[1].Trim() ? null : "the game is " + Prop.Show(label);
                    return label == null ? null : (v[2] == "0" ? "the launcher" : "another publisher's app") + " is a game: " + Prop.Show(label);
                },
                v => "publisher " + Prop.Show(v[0]) + ", name " + Prop.Show(v[1]));
        }
    }
}
