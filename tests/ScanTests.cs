// Checks for the game scan's filter and its error isolation: tools and launchers are never added as games, whichever
// pass finds their folder, and one manifest that can't be read skips only that game; for the walk through a game's
// folder, which finds the same exe as the plain walk it replaced; and for the process list asked from Windows directly,
// which is the one a Toolhelp snapshot gives. Each check that needs folders makes them in a temporary folder of its own
// (TempDir, in GuardTests.cs); no path here has a backslash in it.

using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;

namespace HdrSwitch.Tests
{
    static partial class Checks
    {
        // ---- game scan ----

        public static void ScanFilterRejectsToolsAndLaunchers()
        {
            Run.True(GameScanner.NotAGame("wallpaper_engine", "wallpaper_engine", "common"), "Wallpaper Engine's Steam folder");
            Run.True(GameScanner.NotAGame("Steam: Wallpaper Engine", "wallpaper_engine", "common"), "Wallpaper Engine by its Steam name");
            Run.True(GameScanner.NotAGame("Steamworks Shared", "Steamworks Shared", "common"), "Steamworks Shared");
            Run.True(GameScanner.NotAGame("SteamLinuxRuntime_sniper", "SteamLinuxRuntime_sniper", "common"), "Steam Linux Runtime's folder");
            Run.True(GameScanner.NotAGame("UE_5.4", "UE_5.4", "Epic Games"), "an Unreal Engine install");
            Run.True(GameScanner.NotAGame("Riot Client", "Riot Client", "Riot Games"), "Riot Client");
            Run.True(GameScanner.NotAGame("Social Club", "Social Club", "Rockstar Games"), "Rockstar's Social Club");
            Run.True(GameScanner.NotAGame("Launcher", "Launcher", "Rockstar Games"), "Rockstar's launcher");
            Run.True(GameScanner.NotAGame("Launcher", "Launcher", "Epic Games"), "Epic's launcher");
            Run.True(GameScanner.NotAGame("Xbox: Riot Client", "Content", "Riot Client"), "a launcher by its label");
        }

        public static void ScanFilterKeepsGames()
        {
            foreach (string game in new[] { "Counter-Strike Global Offensive", "Cyberpunk 2077", "VALORANT", "League of Legends", "GTAV",
                "Red Dead Redemption 2", "Grand Theft Auto V", "Riot Games", "Launcher Of Doom" })
                Run.True(!GameScanner.NotAGame(game, game, "common"), game + " is a game");
            Run.True(!GameScanner.NotAGame("Steam: Counter-Strike 2", "Counter-Strike Global Offensive", "common"), "a Steam game by its name");
            Run.True(!GameScanner.NotAGame("Launcher", "Launcher", "Games"), "a folder called Launcher elsewhere is left to the scan");
            Run.True(!GameScanner.NotAGame(null, null, null), "nothing to go by");
        }

        /// <summary>Games in folders made under dir; null for a folder kept out as a tool or launcher.</summary>
        static string LabelIn(Dictionary<string, string> folders, string dir, string name)
        {
            string label;
            return folders.TryGetValue(Path.GetFullPath(Path.Combine(dir, name)), out label) ? label : "(not seen)";
        }

        public static void ScanNeverAddsSteamToolsByFolderName()
        {
            string dir = TempDir();
            try
            {
                string apps = Path.Combine(dir, "steamapps"), common = Path.Combine(apps, "common");
                foreach (string f in new[] { "wallpaper_engine", "Steamworks Shared", "Counter-Strike Global Offensive" })
                    Directory.CreateDirectory(Path.Combine(common, f));
                File.WriteAllText(Path.Combine(apps, "appmanifest_431960.acf"), "\"AppState\"\n{\n\t\"name\"\t\t\"Wallpaper Engine\"\n\t\"installdir\"\t\t\"wallpaper_engine\"\n}\n");
                File.WriteAllText(Path.Combine(apps, "appmanifest_730.acf"), "\"AppState\"\n{\n\t\"name\"\t\t\"Counter-Strike 2\"\n\t\"installdir\"\t\t\"Counter-Strike Global Offensive\"\n}\n");

                var folders = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
                GameScanner.SteamLibraries(new[] { apps }, folders);
                GameScanner.Subfolders(common, folders);   // the drives' pass, which goes by folder names

                Run.Equal<string>(null, LabelIn(folders, common, "wallpaper_engine"), "Wallpaper Engine is kept out");
                Run.Equal<string>(null, LabelIn(folders, common, "Steamworks Shared"), "Steamworks Shared is kept out");
                Run.Equal("Steam: Counter-Strike 2", LabelIn(folders, common, "Counter-Strike Global Offensive"), "the game keeps Steam's name");
                Run.True(!GameScanner.AddFolder(folders, Path.Combine(common, "wallpaper_engine"), "Some Game"), "a folder kept out stays out under another name");
                Run.Equal<string>(null, LabelIn(folders, common, "wallpaper_engine"), "… and keeps no label");
            }
            finally { Clean(dir); }
        }

        public static void ScanSkipsLauncherFoldersNextToGames()
        {
            string dir = TempDir();
            try
            {
                string riot = Path.Combine(dir, "Riot Games"), rockstar = Path.Combine(dir, "Program Files", "Rockstar Games");
                foreach (string f in new[] { "Riot Client", "VALORANT", "League of Legends" }) Directory.CreateDirectory(Path.Combine(riot, f));
                foreach (string f in new[] { "Launcher", "Social Club", "GTAV", "Red Dead Redemption 2" }) Directory.CreateDirectory(Path.Combine(rockstar, f));

                var folders = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
                GameScanner.Subfolders(riot, folders);
                GameScanner.Subfolders(rockstar, folders);

                foreach (string f in new[] { "Riot Client" }) Run.Equal<string>(null, LabelIn(folders, riot, f), f + " is kept out");
                foreach (string f in new[] { "Launcher", "Social Club" }) Run.Equal<string>(null, LabelIn(folders, rockstar, f), f + " is kept out");
                foreach (string f in new[] { "VALORANT", "League of Legends" }) Run.Equal(f, LabelIn(folders, riot, f), f + " is found");
                foreach (string f in new[] { "GTAV", "Red Dead Redemption 2" }) Run.Equal(f, LabelIn(folders, rockstar, f), f + " is found");
            }
            finally { Clean(dir); }
        }

        public static void ScanSkipsOnlyTheBrokenManifest()
        {
            string dir = TempDir();
            try
            {
                string apps = Path.Combine(dir, "steamapps"), common = Path.Combine(apps, "common");
                foreach (string f in new[] { "Locked", "Portal 2", "Cyberpunk 2077" }) Directory.CreateDirectory(Path.Combine(common, f));
                // 1: an install folder no path can have (a NUL); 2: locked by another program; 3 and 4: fine.
                File.WriteAllText(Path.Combine(apps, "appmanifest_1.acf"), "\"name\" \"Broken\"\n\"installdir\" \"bad\0dir\"\n");
                File.WriteAllText(Path.Combine(apps, "appmanifest_2.acf"), "\"name\" \"Locked\"\n\"installdir\" \"Locked\"\n");
                File.WriteAllText(Path.Combine(apps, "appmanifest_3.acf"), "\"name\" \"Portal 2\"\n\"installdir\" \"Portal 2\"\n");
                File.WriteAllText(Path.Combine(apps, "appmanifest_4.acf"), "\"name\" \"Cyberpunk 2077\"\n\"installdir\" \"Cyberpunk 2077\"\n");

                var folders = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
                using (new FileStream(Path.Combine(apps, "appmanifest_2.acf"), FileMode.Open, FileAccess.ReadWrite, FileShare.None))
                    GameScanner.SteamLibraries(new[] { Path.Combine(dir, "no such library"), apps }, folders);

                Run.Equal("Steam: Portal 2", LabelIn(folders, common, "Portal 2"), "a game after the broken manifests is found");
                Run.Equal("Steam: Cyberpunk 2077", LabelIn(folders, common, "Cyberpunk 2077"), "the next one too");
                Run.True(LogText().Contains("appmanifest_1.acf"), "the broken manifest is logged");
            }
            finally { Clean(dir); }
        }

        /// <summary>
        /// The largest exe in a game folder the plain way – each folder listed once for its exes and once for its
        /// folders, each exe asked for its size – which is how the scan did it before it listed a folder once.
        /// </summary>
        static string PlainMainExe(string folder)
        {
            string best = null;
            long bestSize = 0;
            var stack = new Stack<KeyValuePair<string, int>>();
            stack.Push(new KeyValuePair<string, int>(folder, 0));
            while (stack.Count > 0)
            {
                var cur = stack.Pop();
                foreach (string f in Directory.EnumerateFiles(cur.Key, "*.exe"))
                {
                    if (GameScanner.SkippedExe(Path.GetFileNameWithoutExtension(f))) continue;
                    long size = new FileInfo(f).Length;
                    if (size > bestSize) { best = f; bestSize = size; }
                }
                if (cur.Value < 5)
                    foreach (string d in Directory.EnumerateDirectories(cur.Key))
                        if (!GameScanner.SkippedDir(Path.GetFileName(d))) stack.Push(new KeyValuePair<string, int>(d, cur.Value + 1));
            }
            return best;
        }

        static void Exe(string path, int size) { File.WriteAllBytes(path, new byte[size]); }

        public static void ScanTakesTheLargestExe()
        {
            string dir = TempDir();
            try
            {
                string game = Path.Combine(dir, "Game");
                string bin = Path.Combine(game, "Engine", "Binaries", "Win64");
                Directory.CreateDirectory(bin);
                Directory.CreateDirectory(Path.Combine(game, "redist"));
                Directory.CreateDirectory(Path.Combine(game, "a", "b", "c", "d", "e", "f"));
                Directory.CreateDirectory(Path.Combine(dir, "Empty"));
                Exe(Path.Combine(game, "Play.exe"), 100);                         // the small starter at the top
                Exe(Path.Combine(bin, "Game-Win64-Shipping.EXE"), 5000);         // the game itself
                Exe(Path.Combine(bin, "UnityCrashHandler64.exe"), 9000);         // larger, but a crash handler
                Exe(Path.Combine(game, "redist", "vc_redist.x64.exe"), 9000);    // in a folder that is never looked in
                Exe(Path.Combine(game, "redist", "other.exe"), 9000);
                Exe(Path.Combine(bin, "data.exe.bak"), 9000);                    // not an exe
                Exe(Path.Combine(game, "a", "b", "c", "d", "e", "deep.exe"), 6000);        // five folders down: still seen
                Exe(Path.Combine(game, "a", "b", "c", "d", "e", "f", "deeper.exe"), 9000); // six: not looked for

                Run.Equal("deep.exe", Path.GetFileName(GameScanner.MainExe(game) ?? ""), "the largest exe that counts, five folders down");
                File.Delete(Path.Combine(game, "a", "b", "c", "d", "e", "deep.exe"));
                Run.Equal("Game-Win64-Shipping.EXE", Path.GetFileName(GameScanner.MainExe(game) ?? ""), "the game itself, whatever the case of .exe");
                Run.Equal(null, GameScanner.MainExe(Path.Combine(dir, "Empty")), "a folder without an exe");
                Run.Equal(null, GameScanner.MainExe(Path.Combine(dir, "no such folder")), "a folder that is gone");

                var all = GameScanner.MainExes(new[] { game, Path.Combine(dir, "no such folder"), Path.Combine(dir, "Empty"), game });
                Run.Equal(4, all.Length, "one answer per folder");
                Run.Equal("Game-Win64-Shipping.EXE", Path.GetFileName(all[0] ?? ""), "in the folders' order: first");
                Run.Equal(null, all[1], "a folder that is gone gives none, and the others are still looked through");
                Run.Equal(null, all[2], "a folder without an exe gives none");
                Run.Equal("Game-Win64-Shipping.EXE", Path.GetFileName(all[3] ?? ""), "last");
            }
            finally { Clean(dir); }
        }

        /// <summary>
        /// A library of made-up games, looked through the plain way and the scan's way: the same exe for every game. How
        /// long each took is printed, for whoever reads the build's output.
        /// </summary>
        public static void ScanFindsWhatThePlainWalkFinds()
        {
            string dir = TempDir();
            try
            {
                var rnd = new Random(7);
                var games = new List<string>();
                string[] exes = { "game", "Game-Win64-Shipping", "launcher", "UnityCrashHandler64", "setup", "play", "client" };
                string[] kept = { "redist", "Movies", "tools", "Localization" };
                for (int g = 0; g < 24; g++)
                {
                    string root = Path.Combine(dir, "Game " + g);
                    games.Add(root);
                    var stack = new Stack<KeyValuePair<string, int>>();
                    stack.Push(new KeyValuePair<string, int>(root, 0));
                    while (stack.Count > 0)
                    {
                        var cur = stack.Pop();
                        Directory.CreateDirectory(cur.Key);
                        for (int i = rnd.Next(2, 9); i > 0; i--) File.WriteAllBytes(Path.Combine(cur.Key, "f" + i + (i % 2 == 0 ? ".pak" : ".dll")), new byte[0]);
                        if (rnd.Next(4) == 0)
                            for (int i = 0; i < 2; i++) Exe(Path.Combine(cur.Key, exes[rnd.Next(exes.Length)] + ".exe"), rnd.Next(1, 4000));
                        if (cur.Value < 6)
                            for (int i = cur.Value == 0 ? 3 : rnd.Next(0, 3); i > 0; i--)
                                stack.Push(new KeyValuePair<string, int>(Path.Combine(cur.Key, rnd.Next(12) == 0 ? kept[rnd.Next(kept.Length)] : "d" + i), cur.Value + 1));
                    }
                }

                double plainMs = double.MaxValue, scanMs = double.MaxValue;
                string[] plain = null, scan = null;
                for (int run = 0; run < 3; run++)
                {
                    var sw = System.Diagnostics.Stopwatch.StartNew();
                    plain = games.Select(PlainMainExe).ToArray();
                    plainMs = Math.Min(plainMs, sw.Elapsed.TotalMilliseconds);
                    sw.Restart();
                    scan = GameScanner.MainExes(games);
                    scanMs = Math.Min(scanMs, sw.Elapsed.TotalMilliseconds);
                }
                Run.True(plain.Count(p => p != null) > games.Count / 2, "most of the made-up games have an exe");
                for (int i = 0; i < games.Count; i++)
                    Run.Equal(plain[i], scan[i], "game " + i + " has the same exe both ways");
                Console.WriteLine("        (" + games.Count + " game folders: the plain walk " + plainMs.ToString("F1", System.Globalization.CultureInfo.InvariantCulture)
                    + " ms, the scan " + scanMs.ToString("F1", System.Globalization.CultureInfo.InvariantCulture) + " ms)");
            }
            finally { Clean(dir); }
        }

        // ---- the process list ----

        /// <summary>
        /// The process list asked from Windows directly is the one a Toolhelp snapshot gives: the same ids under the
        /// same names. Programs start and end between the two looks, so a few may differ; this one is in both. Only
        /// Windows has either, so elsewhere there is nothing to check. How long each took is printed.
        /// </summary>
        public static void ProcessListMatchesToolhelp()
        {
            if (Environment.OSVersion.Platform != PlatformID.Win32NT) return;
            var direct = new List<KeyValuePair<int, string>>();
            var toolhelp = new List<KeyValuePair<int, string>>();
            Run.True(Proc.SnapshotDirect(direct), "Windows gives the list directly");
            Proc.SnapshotToolhelp(toolhelp);
            Run.True(toolhelp.Count > 10, "Toolhelp lists the processes (" + toolhelp.Count + ")");
            Run.True(direct.Select(p => p.Key).Distinct().Count() == direct.Count, "each id once");
            var a = new HashSet<string>(direct.Select(p => p.Key + ":" + p.Value));
            var b = new HashSet<string>(toolhelp.Select(p => p.Key + ":" + p.Value));
            int differ = a.Except(b).Count() + b.Except(a).Count();
            Run.True(differ <= 6, "the same processes under the same names (" + differ + " of " + toolhelp.Count + " differ: "
                + string.Join(", ", a.Except(b).Select(x => "+" + x).Concat(b.Except(a).Select(x => "-" + x)).Take(12)) + ")");
            int me = System.Diagnostics.Process.GetCurrentProcess().Id;
            string mine = toolhelp.Where(p => p.Key == me).Select(p => p.Value).FirstOrDefault();
            Run.True(mine != null, "Toolhelp lists this process");
            Run.Equal(mine, direct.Where(p => p.Key == me).Select(p => p.Value).FirstOrDefault(), "this process, under the same name");
            Run.Equal(toolhelp.Where(p => p.Key == 0).Select(p => p.Value).FirstOrDefault(), direct.Where(p => p.Key == 0).Select(p => p.Value).FirstOrDefault(), "the idle process, under Toolhelp's name for it");
            Run.Equal(toolhelp.Where(p => p.Key == 4).Select(p => p.Value).FirstOrDefault(), direct.Where(p => p.Key == 4).Select(p => p.Value).FirstOrDefault(), "the System process");

            // The second look and every one after it: the names are known by then.
            Proc.SnapshotDirect(direct);
            var again = new HashSet<string>(direct.Select(p => p.Key + ":" + p.Value));
            Run.True(again.Except(a).Count() + a.Except(again).Count() <= 6, "the next look gives the same list");

            const int Looks = 200;
            var sw = System.Diagnostics.Stopwatch.StartNew();
            for (int i = 0; i < Looks; i++) Proc.SnapshotToolhelp(toolhelp);
            double toolhelpMs = sw.Elapsed.TotalMilliseconds / Looks;
            sw.Restart();
            for (int i = 0; i < Looks; i++) Proc.SnapshotDirect(direct);
            double directMs = sw.Elapsed.TotalMilliseconds / Looks;
            Console.WriteLine("        (" + direct.Count + " processes: a Toolhelp look " + toolhelpMs.ToString("F3", System.Globalization.CultureInfo.InvariantCulture)
                + " ms, a direct one " + directMs.ToString("F3", System.Globalization.CultureInfo.InvariantCulture) + " ms)");
        }

        public static void ScanSkipsSharedEmulators()
        {
            // GOG runs each DOS / adventure classic through its own copy of DOSBox or ScummVM: one process name for all.
            foreach (string exe in new[] { "dosbox", "DOSBox", "dosbox-x", "scummvm" })
                Run.True(GameScanner.SkippedExe(exe), exe + " is not taken as a game");
            foreach (string exe in new[] { "Cyberpunk2077", "cs2", "GTA5", "RDR2", "VALORANT" })
                Run.True(!GameScanner.SkippedExe(exe), exe + " is a game");
        }
    }
}
