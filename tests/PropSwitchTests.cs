// Property checks for the display-mode decisions: keeping the competitive mode while its game runs (ModeKeeper.cs),
// what is switched to when the profile can't be had exactly (Fallback.cs), which screen the mode and HDR go on
// (Follow.cs, TrayApp.PlanScreens), NVIDIA's scaling setting, and a page's size list (TrayApp.SizeRows). Each one is a
// bug this app had, as the rule its fix established, tried on a few hundred made-up situations (see Property.cs).

using System;
using System.Collections.Generic;
using System.Linq;

namespace HdrSwitch.Tests
{
    static partial class Checks
    {
        // ---- what the properties are made from ----

        static readonly int[][] PropSwModePool =
        {
            new[] { 2560, 1440, 240 }, new[] { 2368, 1332, 240 }, new[] { 1776, 1332, 240 }, new[] { 1920, 1080, 240 },
            new[] { 2560, 1440, 144 }, new[] { 2368, 1332, 144 }, new[] { 1280, 960, 240 }
        };

        static readonly int[][] PropSwSizePool =
        {
            new[] { 3840, 2160 }, new[] { 2560, 1440 }, new[] { 2560, 1080 }, new[] { 2368, 1332 }, new[] { 2368, 1080 }, new[] { 1920, 1440 },
            new[] { 1920, 1080 }, new[] { 1776, 1332 }, new[] { 1600, 900 }, new[] { 1440, 1080 }, new[] { 1280, 960 }, new[] { 1024, 768 }, new[] { 800, 600 }
        };

        static readonly int[] PropSwRatePool = { 59, 60, 61, 120, 143, 144, 145, 165, 238, 239, 240, 241, 242, 360 };

        static readonly ModeKeeper.How[] PropSwHows = (ModeKeeper.How[])Enum.GetValues(typeof(ModeKeeper.How));

        static Resolution.Mode PropSwM(int w, int h, int hz) { return new Resolution.Mode { Width = w, Height = h, Hz = hz }; }

        static Resolution.Mode PropSwCopy(Resolution.Mode m) { return m == null ? null : PropSwM(m.Width, m.Height, m.Hz); }

        static Resolution.Mode PropSwMode(Gen g)
        {
            int[] m = g.Pick(PropSwModePool);
            return PropSwM(m[0], m[1], m[2]);
        }

        /// <summary>A mode from the pool that isn't this one.</summary>
        static Resolution.Mode PropSwOther(Gen g, Resolution.Mode not)
        {
            for (; ; )
            {
                var m = PropSwMode(g);
                if (!m.Same(not)) return m;
            }
        }

        static string PropSwT(Resolution.Mode m) { return m == null ? "none" : m.Width + "x" + m.Height + "@" + m.Hz; }

        static string PropSwT(Resolution.Picture p) { return p == null ? "none" : p.SourceW + "x" + p.SourceH + ">" + p.TargetW + "x" + p.TargetH + "/" + p.Scaling; }

        static string PropSwT(ModeKeeper.Seen s)
        {
            return "want=" + PropSwT(s.Want) + " area=" + PropSwT(s.Area) + " back=" + PropSwT(s.Back) + " current=" + PropSwT(s.Current) + " saved=" + PropSwT(s.Saved)
                + " picture=" + PropSwT(s.Picture) + " stretched=" + s.Stretched + " wasCentred=" + s.WasCentred + " running=" + s.GameRunning + " paused=" + s.Paused
                + " retries=" + s.Retries + " gaveUp=" + s.GaveUp + " sinceChangeMs=" + s.SinceChangeMs + " how=" + s.How;
        }

        static List<int> PropSwRates(Gen g)
        {
            var rates = new List<int>();
            foreach (int r in PropSwRatePool) if (g.OneIn(4)) rates.Add(r);
            return g.Shuffle(rates);
        }

        /// <summary>Written out again here, so the checks don't lean on the function they check: the rate itself or one Hz off it.</summary>
        static bool PropSwHasNear(int wanted, IEnumerable<int> rates)
        {
            return rates != null && rates.Any(r => r > 0 && Math.Abs(r - wanted) <= 1);
        }

        static int PropSwHighestUpTo(int limit, IEnumerable<int> rates)
        {
            int best = 0;
            if (rates != null) foreach (int r in rates) if (r > 0 && r <= limit && r > best) best = r;
            return best;
        }

        // ---- keeping the competitive mode (ModeKeeper.Decide) ----

        /// <summary>Anything the app might see, likely or not.</summary>
        static ModeKeeper.Seen PropSwSeen(Gen g)
        {
            var s = new ModeKeeper.Seen();
            s.Want = g.OneIn(12) ? null : PropSwMode(g);
            s.Area = s.Want == null || g.Bool() ? null : PropSwOther(g, s.Want);
            s.Back = g.OneIn(6) ? null : PropSwMode(g);
            // The desktop: ours, the saved mode, or any other; now and then Windows gives none.
            s.Saved = g.OneIn(8) ? null : g.Bool() ? PropSwCopy(s.Back) ?? PropSwMode(g) : PropSwMode(g);
            int where = g.Int(0, 9);
            s.Current = where == 0 ? null : where <= 3 ? PropSwCopy(s.Want) ?? PropSwMode(g) : where <= 6 ? PropSwCopy(s.Saved) ?? PropSwMode(g) : PropSwMode(g);
            var shown = s.Current ?? PropSwM(2560, 1440, 240);
            s.Picture = g.OneIn(5) ? null : new Resolution.Picture { SourceW = shown.Width, SourceH = shown.Height, TargetW = 2560, TargetH = 1440, Scaling = g.Pick(1, 2, 3, 4) };
            s.Stretched = g.Bool();
            s.WasCentred = g.Bool();
            s.GameRunning = !g.OneIn(8);
            s.Paused = g.OneIn(8);
            s.Retries = g.Int(0, 5);
            s.GaveUp = g.OneIn(3);
            s.SinceChangeMs = g.Pick(-1, 0, g.Int(1, ModeKeeper.QuietMs - 1), ModeKeeper.QuietMs, g.Int(ModeKeeper.QuietMs, 90000));
            s.How = g.Pick(PropSwHows);
            return s;
        }

        static bool PropSwMidBurst(ModeKeeper.Seen s)
        {
            return s.How == ModeKeeper.How.Scan && s.SinceChangeMs >= 0 && s.SinceChangeMs < ModeKeeper.QuietMs;
        }

        // The competitive mode was fought for where it shouldn't have been, and dropped where it shouldn't: a mode picked
        // by hand in display settings was overridden, a game's own exclusive-fullscreen mode was set over, and a desktop
        // that was still in our mode was touched (7d3d54d, 3d4e7d5; the rules are ModeKeeper.Decide's since b52a232).
        // Whatever is seen: our mode is only ever set again when the desktop is back at the saved mode or our own mode
        // has lost its picture – never over changed settings, never over a third mode, never when it is intact.
        public static void PropSwOnlyAResetIsFought()
        {
            Prop.ForAll("the mode is set again only after a reset: never over changed settings, a game's own mode, or our mode still intact", PropSwSeen, s =>
            {
                var v = ModeKeeper.Decide(s);
                if (s.Want == null || s.Paused || !s.GameRunning) return v == ModeKeeper.Verdict.None ? null : "nothing of ours to judge, but " + v;
                if (v == ModeKeeper.Verdict.None) return "a held mode under a running game wasn't judged";
                if (s.Current == null) return v == ModeKeeper.Verdict.Wait ? null : "Windows gives no mode, but " + v;
                bool fought = v == ModeKeeper.Verdict.Reapply || v == ModeKeeper.Verdict.GiveUp;
                if (s.Want.Same(s.Current))
                {
                    bool intact = s.Area != null ? s.Stretched : !(s.WasCentred && s.Picture != null && !s.Picture.Centered);
                    if (intact && v != ModeKeeper.Verdict.Keep && v != ModeKeeper.Verdict.Wait) return "the desktop is in our mode, picture intact, but " + v;
                    if (!intact && v == ModeKeeper.Verdict.Keep) return "our mode lost its picture, but it is kept as it is";
                    if (v == ModeKeeper.Verdict.GameOwnMode || v == ModeKeeper.Verdict.UserChanged) return "the desktop is in our mode, but " + v;
                }
                else
                {
                    bool onPurpose = s.Saved != null && s.Back != null && !s.Saved.Same(s.Back) && !s.Saved.Same(s.Want);
                    if (onPurpose && fought) return "the saved mode was changed on purpose, but " + v;
                    if (!s.Current.Same(s.Saved) && fought) return "the desktop is in a third mode (the game's own), but " + v;
                    if (v == ModeKeeper.Verdict.Keep) return "the desktop isn't in our mode, but it is called kept";
                    if (v == ModeKeeper.Verdict.UserChanged && !onPurpose) return "let go of, though the saved mode is what it was";
                    if (v == ModeKeeper.Verdict.GameOwnMode && s.Current.Same(s.Saved)) return "back at the saved mode, but called the game's own";
                }
                if (v == ModeKeeper.Verdict.Wait && !PropSwMidBurst(s)) return "waits, though no display change is under way";
                return null;
            }, PropSwT);
        }

        /// <summary>
        /// Our mode held for a running game and lost to a reset: the desktop back at the saved mode, or still at our size
        /// with the stretch gone. Budget, give-up and what made us look are anything.
        /// </summary>
        static ModeKeeper.Seen PropSwReset(Gen g)
        {
            var s = new ModeKeeper.Seen { GameRunning = true };
            s.Want = PropSwMode(g);
            s.Back = g.OneIn(6) ? null : PropSwOther(g, s.Want);
            s.Saved = PropSwCopy(s.Back) ?? PropSwOther(g, s.Want);
            s.Area = g.Bool() ? PropSwOther(g, s.Want) : null;
            bool lostStretch = s.Area != null && g.OneIn(3);
            s.Current = PropSwCopy(lostStretch ? s.Want : s.Saved);
            s.Stretched = false;
            s.WasCentred = g.Bool();
            s.Picture = g.OneIn(4) ? null : new Resolution.Picture { SourceW = s.Current.Width, SourceH = s.Current.Height, TargetW = 2560, TargetH = 1440, Scaling = g.Pick(1, 2, 3) };
            s.Retries = g.Int(0, 5);
            s.GaveUp = g.OneIn(3);
            s.How = g.Pick(PropSwHows);
            s.SinceChangeMs = g.Pick(-1, ModeKeeper.QuietMs, g.Int(ModeKeeper.QuietMs, 90000));
            return s;
        }

        // A competitive mode that Windows reset under a running game was never set again (b52a232), and after this app's
        // own HDR switch – which always resets it – the mode was lost and let go of (7d3d54d). A reset is answered by
        // setting the mode again: always after our own HDR switch, otherwise unless that was done three times in the last
        // minute, or was given up and only the scan or a retry is asking. Then, and only then, it is given up.
        public static void PropSwAResetIsSetAgain()
        {
            Prop.ForAll("a reset mode is set again – always after our own HDR switch, else within the budget – and given up only past it", PropSwReset, s =>
            {
                var v = ModeKeeper.Decide(s);
                bool again = s.How == ModeKeeper.How.OwnSwitch
                    || (s.Retries < ModeKeeper.Budget && !(s.GaveUp && (s.How == ModeKeeper.How.Scan || s.How == ModeKeeper.How.Retry)));
                var expected = again ? ModeKeeper.Verdict.Reapply : ModeKeeper.Verdict.GiveUp;
                return v == expected ? null : "expected " + expected + ", got " + v;
            }, PropSwT);
        }

        // One step of a game's session: ms since the step before, what happened (0 a look at a reset desktop, 1 a look at
        // a desktop back in our mode, 2 the game was started again), and what made us look.
        static List<int[]> PropSwSession(Gen g)
        {
            return g.List(1, 60, x => new[]
            {
                x.OneIn(4) ? x.Int(0, 70000) : x.Int(0, 15000),
                x.Pick(0, 0, 0, 0, 0, 0, 1, 2),
                (int)x.Pick(ModeKeeper.How.Scan, ModeKeeper.How.Scan, ModeKeeper.How.Scan, ModeKeeper.How.Retry, ModeKeeper.How.DisplayChange, ModeKeeper.How.DisplayChange,
                    ModeKeeper.How.Resume, ModeKeeper.How.Session, ModeKeeper.How.HdrVerify, ModeKeeper.How.GameStart, ModeKeeper.How.OwnSwitch)
            });
        }

        // The other half of b52a232: a driver that resets the mode every time must not be fought for ever. Decisions are
        // carried out here the way TrayApp.CheckMode does (re-applies are timed, ModeKeeper.Recent counts them, waking
        // and unlocking clear the give-up, the notice goes through Notices). Over any session: no more than three
        // re-applies in any 60 s (our own HDR switch aside), nothing set again on the scan's or a retry's asking once it
        // was given up, and "Windows keeps resetting the resolution" said at most once per start of the game.
        public static void PropSwReappliesStayInBudget()
        {
            Prop.ForAll("over any session: at most three re-applies in any minute, none after giving up until something new happens, and that said once per start", PropSwSession, steps =>
            {
                var want = PropSwM(2368, 1332, 240);
                var native = PropSwM(2560, 1440, 240);
                var at = new List<long>();     // ActiveMode.Reapplied
                var done = new List<long>();   // every counted re-apply, never trimmed
                var notices = new Notices();
                bool gaveUp = false, stuck = false;
                int said = 0;
                long now = 0;
                foreach (int[] step in steps)
                {
                    now += step[0];
                    var how = (ModeKeeper.How)step[2];
                    if (step[1] == 2)
                    {
                        notices.Launch("cs2");
                        said = 0;
                        continue;
                    }
                    if (how == ModeKeeper.How.Resume || how == ModeKeeper.How.Session) gaveUp = false;
                    if (how != ModeKeeper.How.Scan && how != ModeKeeper.How.Retry) stuck = false;
                    var s = new ModeKeeper.Seen { Want = want, Back = native, Saved = PropSwCopy(native), Current = PropSwCopy(step[1] == 1 ? want : native), GameRunning = true,
                        Retries = ModeKeeper.Recent(at, now), GaveUp = gaveUp, How = how };
                    var v = ModeKeeper.Decide(s);
                    if (v == ModeKeeper.Verdict.Keep) gaveUp = stuck = false;
                    else if (v == ModeKeeper.Verdict.Reapply)
                    {
                        if (stuck) return "given up, nothing new happened, and set again at " + now + " ms because the " + how + " asked";
                        if (how != ModeKeeper.How.OwnSwitch) { at.Add(now); done.Add(now); }
                    }
                    else if (v == ModeKeeper.Verdict.GiveUp)
                    {
                        gaveUp = stuck = true;
                        if (notices.Tell("cs2", "reset", "Windows keeps resetting the resolution") && ++said > 1) return "the give-up was said twice since the game was started, at " + now + " ms";
                    }
                    else return "a reset under a running game got " + v;
                }
                for (int i = 0; i + ModeKeeper.Budget < done.Count; i++)
                    if (done[i + ModeKeeper.Budget] - done[i] < ModeKeeper.BudgetMs)
                        return (ModeKeeper.Budget + 1) + " re-applies within a minute: at " + string.Join(", ", done.Skip(i).Take(ModeKeeper.Budget + 1)) + " ms";
                return null;
            });
        }

        // A burst of display changes got a decision each, and the scan could set the mode in the middle of one (b52a232:
        // KeepModeWaitsOutABurst). While Windows reported a change less than a second ago the scan decides nothing at
        // all; once it is quiet, how long ago the change was makes no difference to what is decided.
        public static void PropSwScanWaitsOutABurst()
        {
            Prop.ForAll("the scan decides nothing within a second of a display change, and the same thing whenever it asks after that", g =>
            {
                var s = PropSwSeen(g);
                s.Want = s.Want ?? PropSwMode(g);
                s.Current = s.Current ?? PropSwMode(g);
                s.GameRunning = true;
                s.Paused = false;
                s.How = ModeKeeper.How.Scan;
                return s;
            }, s =>
            {
                var v = ModeKeeper.Decide(s);
                bool quiet = s.SinceChangeMs < 0 || s.SinceChangeMs >= ModeKeeper.QuietMs;
                if (!quiet) return v == ModeKeeper.Verdict.Wait ? null : "decided " + v + " in the middle of a burst";
                if (v == ModeKeeper.Verdict.Wait) return "still waiting, though the display has been quiet";
                int since = s.SinceChangeMs;
                s.SinceChangeMs = -1;
                var settled = ModeKeeper.Decide(s);
                s.SinceChangeMs = since;
                return v == settled ? null : v + " this long after the change, " + settled + " when none was reported";
            }, PropSwT);
        }

        // After a crash the mode to "go back" to was whatever display settings had saved – also when that was this app's
        // own temporary mode, which then stayed for good (b52a232). Whenever anything else is known – another saved
        // mode, the mode resolution.state recorded, or a panel signal of another size – the mode gone back to is never
        // ours; a saved mode that isn't ours always wins; and only with nothing else known is the saved mode returned as is.
        public static void PropSwRecoveredBackIsNeverOurOwn()
        {
            Prop.ForAll("after a crash the mode gone back to is never our own temporary one while any other is known", g =>
            {
                var ours = PropSwMode(g);
                int saved = g.Int(0, 3), recorded = g.Int(0, 3), pic = g.Int(0, 3);
                return new object[]
                {
                    ours,
                    saved == 0 ? null : saved == 1 ? PropSwCopy(ours) : PropSwOther(g, ours),
                    recorded == 0 ? null : recorded == 1 ? PropSwCopy(ours) : PropSwOther(g, ours),
                    pic == 0 ? null : new Resolution.Picture { SourceW = ours.Width, SourceH = ours.Height, Scaling = g.Pick(1, 2, 3),
                        TargetW = pic == 1 ? ours.Width : pic == 2 ? 0 : g.Pick(2560, 3840, ours.Width), TargetH = pic == 1 ? ours.Height : pic == 2 ? 0 : g.Pick(1440, 2160) }
                };
            }, x =>
            {
                var ours = (Resolution.Mode)x[0];
                var saved = (Resolution.Mode)x[1];
                var recorded = (Resolution.Mode)x[2];
                var picture = (Resolution.Picture)x[3];
                string why;
                var back = ModeKeeper.RecoveredBack(ours, saved, recorded, picture, out why);
                if (string.IsNullOrEmpty(why)) return "the log isn't told where the mode came from";
                if (saved != null && !saved.Same(ours)) return saved.Same(back) ? null : "a saved mode that isn't ours didn't win: " + PropSwT(back);
                bool fromRecord = recorded != null && !recorded.Same(ours);
                bool fromSignal = picture != null && picture.TargetW > 0 && picture.TargetH > 0 && (picture.TargetW != ours.Width || picture.TargetH != ours.Height);
                if (fromRecord) return recorded.Same(back) ? null : "the recorded mode wasn't used: " + PropSwT(back);
                if (fromSignal)
                    return back != null && back.Width == picture.TargetW && back.Height == picture.TargetH && back.Hz == ours.Hz ? null : "the panel's signal wasn't used: " + PropSwT(back);
                return back == saved ? null : "nothing else is known, but the saved mode wasn't returned as it is: " + PropSwT(back);
            }, x => "ours=" + PropSwT((Resolution.Mode)x[0]) + " saved=" + PropSwT((Resolution.Mode)x[1]) + " recorded=" + PropSwT((Resolution.Mode)x[2]) + " picture=" + PropSwT((Resolution.Picture)x[3]));
        }

        // The mode to go back to wasn't in resolution.state, so a crash while our temporary mode was the saved one had
        // nothing to recover from (b52a232). Whatever is written is read back the same, the mode to go back to
        // included, and an older version – which reads the first seven fields – still gets the same mode, scaling and area.
        public static void PropSwStateKeepsTheModeToGoBackTo()
        {
            Prop.ForAll("resolution.state reads back as written, the mode to go back to included, and its first seven fields as before", g =>
            {
                var size = g.Pick(PropSwSizePool);
                var area = g.Pick(PropSwSizePool);
                bool stretched = g.OneIn(3), back = !g.OneIn(4);
                return new TrayApp.ModeState
                {
                    Gdi = @"\\.\DISPLAY" + g.Int(1, 9), Id = g.OneIn(3) ? null : @"\\?\DISPLAY#" + g.Text(Prop.Word + "#&{}-", 1, 30),
                    Width = size[0], Height = size[1], Hz = g.Pick(PropSwRatePool), ScalingBack = g.Int(-1, 9),
                    AreaWidth = stretched ? area[0] : 0, AreaHeight = stretched ? area[1] : 0,
                    BackWidth = back ? g.Int(320, 7680) : 0, BackHeight = back ? g.Int(200, 4320) : 0, BackHz = back ? g.Pick(PropSwRatePool) : 0
                };
            }, m =>
            {
                string text = TrayApp.FormatModeState(m);
                var r = TrayApp.ParseModeState(text);
                if (r == null) return "not read back: " + text;
                if (r.Gdi != m.Gdi || r.Id != m.Id || r.Width != m.Width || r.Height != m.Height || r.Hz != m.Hz || r.ScalingBack != m.ScalingBack || r.AreaWidth != m.AreaWidth || r.AreaHeight != m.AreaHeight)
                    return "the mode, scaling, area or Id changed on the way: " + text + " -> " + TrayApp.FormatModeState(r);
                if (m.Back() == null ? r.Back() != null : !m.Back().Same(r.Back())) return "the mode to go back to was " + PropSwT(m.Back()) + ", read back as " + PropSwT(r.Back()) + ": " + text;
                var old = TrayApp.ParseModeState(string.Join("|", text.Split('|').Take(7)));
                if (old == null || old.Gdi != m.Gdi || old.Width != m.Width || old.Height != m.Height || old.Hz != m.Hz || old.ScalingBack != m.ScalingBack || old.AreaWidth != m.AreaWidth || old.AreaHeight != m.AreaHeight)
                    return "the first seven fields no longer say what they did: " + text;
                return null;
            }, m => TrayApp.FormatModeState(m));
        }

        // ---- fallbacks (Fallback.cs) ----

        // A size reported at 239 Hz didn't count for 240, and a profile without @Hz got nothing instead of the highest
        // rate up to the desktop's (ccdc640). For any rates a size has: the wanted rate if it is there, else one Hz off
        // it, else – only when the profile names no rate – the highest that isn't above the desktop's, else none; and
        // never a rate the size doesn't have.
        public static void PropSwRateIsOneTheSizeHas()
        {
            Prop.ForAll("the rate a size is switched at: the wanted one, else one Hz off, else (no @Hz) the highest up to the desktop's – never one it doesn't have", g =>
            {
                int wanted = g.Pick(60, 144, 239, 240, 241, 165);
                return new object[] { wanted, g.Bool(), g.Pick(wanted, 60, 144, 240, 360), PropSwRates(g) };
            }, x =>
            {
                int wanted = (int)x[0], desktop = (int)x[2];
                bool explicitHz = (bool)x[1];
                var rates = (List<int>)x[3];
                int hz = Fallback.Rate(wanted, explicitHz, desktop, rates);
                if (hz != 0 && !rates.Contains(hz)) return "chose " + hz + " Hz, which the size doesn't have";
                if (rates.Contains(wanted)) return hz == wanted ? null : "the wanted rate is there, but " + hz + " was chosen";
                if (PropSwHasNear(wanted, rates)) return Math.Abs(hz - wanted) == 1 ? null : "one Hz off is there, but " + hz + " was chosen";
                if (explicitHz) return hz == 0 ? null : "the profile names " + wanted + " Hz, but " + hz + " was chosen";
                int highest = PropSwHighestUpTo(desktop, rates);
                return hz == highest ? null : "expected the highest up to the desktop's, " + highest + ", got " + hz;
            }, x => "wanted=" + x[0] + " explicitHz=" + x[1] + " desktopHz=" + x[2] + " rates=" + Prop.Show(x[3]));
        }

        // The same bug from the other side (ccdc640, and 4ead73a for the lists): 239 and 240 are one rate whichever of
        // the two is asked for. Near finds a rate in itself, finds b from a exactly when it finds a from b, and that is
        // exactly when the two are at most one Hz apart.
        public static void PropSwNearGoesBothWays()
        {
            Prop.ForAll("one Hz off counts in both directions, two never do", g =>
            {
                int a = g.Int(24, 500);
                return new[] { a, g.OneIn(3) ? g.Int(24, 500) : a + g.Int(-3, 3) };
            }, x =>
            {
                int a = x[0], b = x[1];
                if (Fallback.Near(a, new[] { a }) != a) return a + " Hz isn't found in itself";
                int ab = Fallback.Near(a, new[] { b }), ba = Fallback.Near(b, new[] { a });
                bool near = Math.Abs(a - b) <= 1;
                if ((ab > 0) != near) return "asked for " + a + ", has " + b + ": " + ab;
                if ((ba > 0) != near) return "asked for " + b + ", has " + a + ": " + ba;
                return near && (ab != b || ba != a) ? "found, but not the rate the size has" : null;
            });
        }

        /// <summary>area, stretch (or null), wanted Hz, @Hz in the profile, the desktop's Hz, the area's rates, the stretch's rates.</summary>
        static object[] PropSwChoice(Gen g)
        {
            int[] a = g.Pick(PropSwSizePool), s = g.Pick(PropSwSizePool);
            int wanted = g.Pick(60, 144, 239, 240, 165);
            bool stretch = g.Bool() && (s[0] != a[0] || s[1] != a[1]);
            return new object[] { PropSwM(a[0], a[1], 0), stretch ? PropSwM(s[0], s[1], 0) : null, wanted, g.Bool(), g.Pick(wanted, wanted, 60, 144, 240, 360),
                g.OneIn(8) ? new List<int>() : PropSwRates(g), g.OneIn(10) ? null : PropSwRates(g) };
        }

        static string PropSwChoiceText(object[] x)
        {
            return "area=" + PropSwT((Resolution.Mode)x[0]) + " stretch=" + PropSwT((Resolution.Mode)x[1]) + " wantedHz=" + x[2] + " explicitHz=" + x[3] + " desktopHz=" + x[4]
                + " areaRates=" + Prop.Show(x[5]) + " stretchRates=" + Prop.Show(x[6]);
        }

        // A game started at the wrong size without a word: a stretched resolution missing at the rate skipped the whole
        // switch, though the plain area was there (ccdc640). For any sizes and rates the display has: nothing is
        // switched only if neither the stretch nor the area exists at an acceptable rate; the stretch is used whenever it
        // exists at the wanted rate (or one Hz off), else the plain area at that rate – the stretch is given up before the
        // rate; a lower rate only without @Hz, and then the highest either has up to the desktop's; and the mode chosen
        // is always one the display has.
        public static void PropSwPlanTakesWhatExists()
        {
            Prop.ForAll("the plan is nothing only when neither stretch nor area exists at an acceptable rate, and never a mode the display doesn't have", PropSwChoice, x =>
            {
                var area = (Resolution.Mode)x[0];
                var stretch = (Resolution.Mode)x[1];
                int wanted = (int)x[2], desktop = (int)x[4];
                bool explicitHz = (bool)x[3];
                var areaRates = (List<int>)x[5];
                var stretchRates = (List<int>)x[6];
                var p = Fallback.Choose(area, stretch, wanted, explicitHz, desktop, areaRates, stretchRates, "Game");

                bool sNear = stretch != null && PropSwHasNear(wanted, stretchRates), aNear = PropSwHasNear(wanted, areaRates);
                int sLow = stretch == null || explicitHz ? 0 : PropSwHighestUpTo(desktop, stretchRates), aLow = explicitHz ? 0 : PropSwHighestUpTo(desktop, areaRates);
                bool possible = sNear || aNear || sLow > 0 || aLow > 0;

                if ((p.Mode == null) != (p.Kind == Fallback.Kind.Nothing)) return "kind " + p.Kind + " with mode " + PropSwT(p.Mode);
                if (p.Mode == null)
                {
                    if (possible) return "nothing is switched, though something exists at an acceptable rate";
                    return p.Area == null && p.Reason == "missing" && p.Message != null ? null : "nothing can be switched, and the user isn't told what to create";
                }
                if (!possible) return "switches to " + PropSwT(p.Mode) + ", which can't exist";

                bool stretched = p.Area != null;
                if (stretched)
                {
                    if (stretch == null) return "stretched, though the profile has no stretch";
                    if (p.Mode.Width != stretch.Width || p.Mode.Height != stretch.Height) return "stretched, but the desktop isn't at the stretch's size: " + PropSwT(p.Mode);
                    if (p.Area.Width != area.Width || p.Area.Height != area.Height || p.Area.Hz != p.Mode.Hz) return "stretched over " + PropSwT(p.Area) + ", not the area at the same rate";
                    if (stretchRates == null || !stretchRates.Contains(p.Mode.Hz)) return "the stretch doesn't exist at " + p.Mode.Hz + " Hz";
                }
                else
                {
                    if (p.Mode.Width != area.Width || p.Mode.Height != area.Height) return "1:1, but not at the area's size: " + PropSwT(p.Mode);
                    if (!areaRates.Contains(p.Mode.Hz)) return "the area doesn't exist at " + p.Mode.Hz + " Hz";
                }

                bool atRate = Math.Abs(p.Mode.Hz - wanted) <= 1;
                if (sNear && !(stretched && atRate)) return "the stretch exists at the rate, but the plan is " + p.Kind + " " + PropSwT(p.Mode);
                if (!sNear && aNear && (stretched || !atRate)) return "the area exists at the rate (the stretch doesn't), but the plan is " + p.Kind + " " + PropSwT(p.Mode);
                if (stretched ? stretchRates.Contains(wanted) && p.Mode.Hz != wanted : !sNear && areaRates.Contains(wanted) && p.Mode.Hz != wanted) return "the wanted rate is there, but " + p.Mode.Hz + " was chosen";
                if (!atRate)
                {
                    if (explicitHz) return "the profile names " + wanted + " Hz, but the plan is at " + p.Mode.Hz;
                    if (p.Mode.Hz > desktop) return p.Mode.Hz + " Hz is above the desktop's " + desktop;
                    if (p.Mode.Hz != Math.Max(sLow, aLow)) return "not the highest rate either has up to the desktop's (" + Math.Max(sLow, aLow) + "): " + p.Mode.Hz;
                    if (stretched != (sLow >= aLow)) return "at a lower rate the stretch is kept exactly when it has the higher or the same rate";
                }

                var kind = stretch != null && !stretched ? Fallback.Kind.NoStretch : p.Mode.Hz == wanted ? Fallback.Kind.AsWanted : atRate ? Fallback.Kind.NearRate : Fallback.Kind.OtherRate;
                if (p.Kind != kind) return "expected kind " + kind + ", got " + p.Kind;
                bool told = kind == Fallback.Kind.NoStretch || kind == Fallback.Kind.OtherRate;
                if (told != (p.Message != null) || told != (p.Reason != null)) return kind + (told ? " isn't said" : " is said, though there is nothing to say");
                return string.IsNullOrEmpty(p.Why) ? "nothing for the log" : null;
            }, PropSwChoiceText);
        }

        // Notices shared one key and were said once per session instead of once per start of the game (ccdc640). For any
        // interleaving of games, reasons and new starts: a reason is notified exactly when it hasn't been said for that
        // game since the game was last started; one game's start brings back only its own; and the latest text stays on
        // the game's page until the next switch for it.
        public static void PropSwNoticesOncePerStart()
        {
            string[] games = { "cs2", "cs2.exe", "CS2", "valorant", "Valorant" };
            string[] reasons = { "missing", "no-stretch", "rate", "reset", "own", "OWN" };
            Prop.ForAll("each reason is notified once per start of its game, whatever else is said and started in between", g => g.List(1, 80, x => new[] { x.Pick(0, 0, 0, 0, 1, 2), x.Int(0, games.Length - 1), x.Int(0, reasons.Length - 1) }), ops =>
            {
                var n = new Notices();
                var said = new HashSet<string>();
                var latest = new Dictionary<string, string>();
                int step = 0;
                foreach (int[] op in ops)
                {
                    string game = games[op[1]], key = game.ToLowerInvariant(), reason = reasons[op[2]];
                    step++;
                    if (op[0] == 0)
                    {
                        string text = "text " + step;
                        bool expected = said.Add(key + "/" + reason.ToLowerInvariant());
                        if (n.Tell(game, reason, text) != expected)
                            return "step " + step + ": " + reason + " for " + game + (expected ? " wasn't notified, though it hasn't been said since the game started" : " was notified again in the same start");
                        latest[key] = text;
                    }
                    else if (op[0] == 1)
                    {
                        n.Launch(game);
                        said.RemoveWhere(k => k.StartsWith(key + "/", StringComparison.Ordinal));
                    }
                    else
                    {
                        n.Clear(game);
                        latest.Remove(key);
                    }
                    foreach (string name in games)
                    {
                        string kept;
                        latest.TryGetValue(name.ToLowerInvariant(), out kept);
                        if (n.Latest(name) != kept) return "step " + step + ": the page of " + name + " shows " + Prop.Show(n.Latest(name)) + ", expected " + Prop.Show(kept);
                    }
                }
                return null;
            });
        }

        // ---- NVIDIA's scaling setting ----

        // RestoreScaling took a setting it couldn't read for one the user had changed, and forgot the value to put back
        // (ccdc640); only a No scaling this app set is put back, a change by the user is kept, and the setting is only
        // written while the desktop is at its saved mode, because the driver saves the current mode with it (4be2b60).
        public static void PropSwScalingIsPutBackOnlyWhenOurs()
        {
            Prop.ForAll("the scaling to put back is never forgotten over an unreadable setting, and only written at the saved mode over our own No scaling",
                g => new[] { g.Int(-2, 8), g.Int(-2, 8), g.Int(0, 1) }, x =>
            {
                int now = x[0], back = x[1];
                bool atSaved = x[2] == 1;
                var r = Fallback.RestoreScaling(now, back, atSaved);
                if (back < 0) return r == Fallback.Restore.Nothing ? null : "nothing of ours to put back, but " + r;
                if (r == Fallback.Restore.Nothing) return "a setting to put back was forgotten";
                if (now < 0) return r == Fallback.Restore.Unreadable ? null : "the setting can't be read, but " + r;
                if (now != Nvidia.NoScaling) return r == Fallback.Restore.UserChanged ? null : "the user changed it, but " + r;
                return r == (atSaved ? Fallback.Restore.PutBack : Fallback.Restore.Defer) ? null : "still our No scaling, " + (atSaved ? "at" : "not at") + " the saved mode, but " + r;
            }, x => "now=" + x[0] + " back=" + x[1] + " atSaved=" + (x[2] == 1));
        }

        // What was set wasn't checked: a driver that said yes and kept Full screen left the app with a setting to "put
        // back" and nothing said (ccdc640). The app only has a setting to put back when No scaling really is there – or
        // the driver took it and it can't be read – and it says so exactly when it isn't.
        public static void PropSwScalingReadBackDecides()
        {
            Prop.ForAll("No scaling counts as taken only if it reads back as centring (or can't be read after a yes); otherwise the user is told",
                g => new[] { g.Int(0, 1), g.Int(-2, 8) }, x =>
            {
                bool set = x[0] == 1;
                int after = x[1];
                var t = Fallback.Took(set, after);
                bool ours = after >= 0 ? Nvidia.Centres(after) : set;
                if (Fallback.Changed(t) != ours) return t + (ours ? ": nothing to put back, though the setting is ours" : ": a setting to put back, though ours isn't there");
                return (Fallback.ScalingHint(t) == null) == ours ? null : t + (ours ? " is said, though it worked" : " isn't said");
            }, x => "driverSaidYes=" + (x[0] == 1) + " readsBackAs=" + x[1]);
        }

        // ---- a page's size list (TrayApp.SizeRows) ----

        /// <summary>The modes of a display, the rate asked for, the panel's size (or null) and the area a stretch has to fit in (or null).</summary>
        static object[] PropSwSizeList(Gen g)
        {
            int hz = g.Pick(60, 144, 240, 239, 240, 0);
            var all = g.List(0, 40, x =>
            {
                if (x.OneIn(25)) return null;
                int[] s = x.Pick(PropSwSizePool);
                return PropSwM(x.OneIn(30) ? 0 : s[0], s[1], x.OneIn(20) ? 0 : x.Bool() ? x.Pick(PropSwRatePool) : hz + x.Int(-2, 2));
            });
            int[] f = g.Pick(PropSwSizePool), a = g.Pick(PropSwSizePool);
            bool stretch = g.Bool();
            return new object[] { all, hz, stretch && g.Bool() ? null : PropSwM(f[0], f[1], hz), stretch ? PropSwM(a[0], a[1], 0) : null };
        }

        static string PropSwSizeListText(object[] x)
        {
            return "hz=" + x[1] + " full=" + PropSwT((Resolution.Mode)x[2]) + " area=" + PropSwT((Resolution.Mode)x[3])
                + " modes=[" + string.Join(" ", ((List<Resolution.Mode>)x[0]).Select(PropSwT)) + "]";
        }

        static string PropSwRowsText(List<TrayApp.SizeRow> rows)
        {
            return string.Join(" | ", rows.Select(r => r.Mode.Width + "x" + r.Mode.Height + (r.Only != null ? " (" + r.Only + ")" : "@" + r.Mode.Hz)));
        }

        // A size the display has at 239 Hz was missing from the list of a game switched at 240, while the switch itself
        // would have taken it (4ead73a); and a stretch larger than its area could be offered (123ffd1). For any modes a
        // display reports: a size is listed once; it can be picked exactly when the display has it at the rate or one Hz
        // off – the very test the switch uses (Fallback.Near, which is all Resolution.Available is) – and then at a rate
        // it really has, the exact one if that is there; sizes at other rates only come after those, with no rate and
        // not to be picked; nothing is listed that doesn't fit inside the panel, or the area for a stretch; and the
        // order the display reports its modes in makes no difference.
        public static void PropSwSizeListAgreesWithTheSwitch()
        {
            Prop.ForAll("a size is listed once, can be picked exactly when the switch would find it (the rate or one Hz off), and always fits inside the panel or the area", PropSwSizeList, x =>
            {
                var all = (List<Resolution.Mode>)x[0];
                int hz = (int)x[1];
                var full = (Resolution.Mode)x[2];
                var area = (Resolution.Mode)x[3];
                var rows = TrayApp.SizeRows(all, hz, full, area);
                var limit = area ?? full;

                // What should be there, worked out separately: each size inside the limit, with the rates the display has it at.
                var rates = new Dictionary<string, List<int>>();
                foreach (var m in all)
                {
                    if (m == null || m.Width <= 0 || m.Height <= 0 || m.Hz <= 0) continue;
                    if (m.Width > limit.Width || m.Height > limit.Height || (m.Width == limit.Width && m.Height == limit.Height)) continue;
                    string key = m.Width + "x" + m.Height;
                    if (!rates.ContainsKey(key)) rates[key] = new List<int>();
                    rates[key].Add(m.Hz);
                }

                var seen = new HashSet<string>();
                bool greyed = false;
                foreach (var r in rows)
                {
                    string key = r.Mode.Width + "x" + r.Mode.Height;
                    if (!seen.Add(key)) return key + " is listed twice";
                    if (!rates.ContainsKey(key)) return key + " is listed, but doesn't fit inside " + PropSwT(limit) + " or the display doesn't have it";
                    bool switchable = hz > 0 && Fallback.Near(hz, rates[key]) > 0;
                    if (switchable != PropSwHasNear(hz, rates[key]) && hz > 0) return key + ": the switch's own test disagrees with one Hz off";
                    if (switchable != (r.Only == null)) return key + (switchable ? " exists at the rate or one Hz off, but can't be picked" : " doesn't exist at the rate, but can be picked");
                    if (r.Only == null)
                    {
                        if (greyed) return key + " can be picked, but comes after a size that can't";
                        if (!rates[key].Contains(r.Mode.Hz)) return key + " is offered at " + r.Mode.Hz + " Hz, which the display doesn't have it at";
                        if (rates[key].Contains(hz) && r.Mode.Hz != hz) return key + " exists at " + hz + " Hz, but is offered at " + r.Mode.Hz;
                    }
                    else
                    {
                        greyed = true;
                        if (r.Mode.Hz != 0) return key + " can't be picked, but carries a rate";
                        foreach (int rate in rates[key]) if (!r.Only.Contains(rate.ToString())) return key + " doesn't say it exists at " + rate + " Hz: " + r.Only;
                    }
                }
                foreach (string key in rates.Keys) if (!seen.Contains(key)) return key + " fits and the display has it, but it isn't listed";

                var again = TrayApp.SizeRows(Enumerable.Reverse(all).ToList(), hz, full, area);
                return PropSwRowsText(again) == PropSwRowsText(rows) ? null : "the same modes in another order give another list: " + PropSwRowsText(rows) + " / " + PropSwRowsText(again);
            }, PropSwSizeListText);
        }

        // ---- the right screen (Follow.cs) ----

        static readonly string[] PropSwScreens = { @"\\.\DISPLAY1", @"\\.\DISPLAY2", @"\\.\DISPLAY3", @"\\.\DISPLAY4" };

        static List<string> PropSwConnected(Gen g)
        {
            var list = new List<string>();
            foreach (string s in PropSwScreens) if (g.Bool()) list.Add(s);
            return list;
        }

        // With two screens the competitive mode went on the display HDR would pick, not the game's (4feec3b). Whatever a
        // game remembers and whatever is plugged in: its mode goes on the screen it was on last time if that is
        // connected, and on the main display otherwise – never on any third one.
        public static void PropSwTargetIsTheGamesScreenOrTheMainOne()
        {
            Prop.ForAll("the mode's display is the game's last screen if connected, else the main display, never another", g =>
            {
                var connected = PropSwConnected(g);
                return new object[] { g.Pick(null, "", PropSwScreens[0], PropSwScreens[1], PropSwScreens[2], PropSwScreens[3]), g.Pick(PropSwScreens), g.OneIn(10) ? null : connected };
            }, x =>
            {
                string remembered = (string)x[0], primary = (string)x[1], why;
                var connected = (List<string>)x[2];
                string target = Follow.TargetDisplay(remembered, primary, connected, out why);
                bool there = !string.IsNullOrEmpty(remembered) && connected != null && connected.Contains(remembered);
                if (target != (there ? remembered : primary)) return "goes on " + target;
                return string.IsNullOrEmpty(why) || why.StartsWith(there ? "games-screen" : "primary") != true ? "the log says: " + why : null;
            }, x => "remembered=" + Prop.Show(x[0]) + " primary=" + x[1] + " connected=" + Prop.Show(x[2]));
        }

        // The mode stayed on the screen it was first set on when the game's window was elsewhere (4feec3b). The looks
        // are counted here as TrayApp.FollowModeScreen counts them. For any path a window takes: the mode follows
        // once the window has been on another connected screen for two looks in a row, and only then – never after a
        // single look, never to a screen that isn't connected – and at most three times per start of the game.
        public static void PropSwModeFollowsItsWindow()
        {
            Prop.ForAll("the mode follows its game's window after two looks on another connected screen, never after one, never to an unplugged one, three times at most", g =>
            {
                var connected = PropSwConnected(g);
                return new object[] { connected, g.List(1, 50, x => x.OneIn(6) ? null : x.OneIn(3) ? x.Pick(PropSwScreens) : x.Pick(PropSwScreens[0], PropSwScreens[1])) };
            }, x =>
            {
                var connected = (List<string>)x[0];
                var path = (List<string>)x[1];
                string held = PropSwScreens[0], following = null, before = null;
                int scans = 0, moves = 0, look = 0;
                foreach (string on in path)
                {
                    look++;
                    string previous = before;
                    before = on;
                    if (on == null || on == held)
                    {
                        if (Follow.MoveMode(held, on, connected, 9, 0) != Follow.Move.Stay) return "look " + look + ": the window is where the mode is (or nowhere), and it doesn't stay";
                        following = null;
                        scans = 0;
                        continue;
                    }
                    if (following == on) scans++;
                    else { following = on; scans = 1; }
                    var v = Follow.MoveMode(held, on, connected, scans, moves);
                    bool due = connected.Contains(on) && previous == on;
                    if (v == Follow.Move.Go)
                    {
                        if (!connected.Contains(on)) return "look " + look + ": moved to " + on + ", which isn't connected";
                        if (previous != on) return "look " + look + ": moved after a single look at " + on;
                        if (++moves > Follow.Moves) return "look " + look + ": moved a " + moves + "th time since the game started";
                        held = on;
                        following = null;
                        scans = 0;
                        before = null;   // the count starts again: the next move needs two new looks
                    }
                    else if (due && moves < Follow.Moves && scans >= 2) return "look " + look + ": on " + on + " for two looks, but the mode " + v + "s on " + held;
                    else if (due && moves >= Follow.Moves && v != Follow.Move.Spent) return "look " + look + ": the moves are spent, but " + v;
                }
                return null;
            }, x => "connected=" + Prop.Show(x[0]) + " window=" + Prop.Show(x[1]));
        }

        // A game not started through Steam was found up to a second late; the fix looks four times a second, but only
        // while that can find something – and everything else the scan does must stay once a second (4feec3b).
        public static void PropSwScanIsFastOnlyWhileWaitingForAGame()
        {
            Prop.ForAll("the scan is fast only while games are listed, none runs and the app isn't paused", g => new[] { g.Int(-1, 40), g.Int(-1, 4), g.Int(0, 1) }, x =>
            {
                int ms = Follow.ScanInterval(x[0], x[1], x[2] == 1);
                bool waiting = x[0] > 0 && x[1] <= 0 && x[2] == 0;
                return ms == (waiting ? Follow.FastScanMs : Follow.ScanMs) ? null : ms + " ms";
            }, x => "gamesOnLists=" + x[0] + " running=" + x[1] + " paused=" + (x[2] == 1));

            Prop.ForAll("however fast the timer ticks, the once-a-second chores run about once a second", g => g.List(2, 80, x => x.Bool() ? x.Int(235, 265) : x.Int(985, 1015)), gaps =>
            {
                long now = 5000, last = -1;
                foreach (int gap in gaps)
                {
                    now += gap;
                    if (!Follow.ChoresDue(now, last))
                    {
                        if (now - last >= Follow.ScanMs) return "not done for " + (now - last) + " ms";
                        continue;
                    }
                    if (last >= 0 && now - last < Follow.ScanMs - 50) return "done again after " + (now - last) + " ms";
                    last = now;
                }
                return null;
            });
        }

        // A process whose start time Windows won't give (elevated, anti-cheat) was taken for one that had just started:
        // unknown was 0, so "restart the game" was never said for it (4feec3b). An unknown age is unknown, never young;
        // "late" is said after two seconds or an unknown time, and never when Steam's Play had switched before the start.
        public static void PropSwAnUnknownAgeIsNeverYoung()
        {
            Prop.ForAll("an age nobody knows is unknown, not 0, and counts as late; a known one is late after two seconds", g => new object[]
            {
                g.OneIn(3) ? -1.0 : g.Pick(0.0, g.Double(0, 5), g.Double(0, 600)), (long)g.Int(0, 600000), g.OneIn(3) ? -1L : (long)g.Int(0, 600000), g.OneIn(4)
            }, x =>
            {
                double real = (double)x[0];
                long now = (long)x[1], absent = (long)x[2];
                bool prelaunched = (bool)x[3];
                long age = Follow.AgeMs(real, now, absent);
                if (real < 0 && absent < 0)
                {
                    if (age >= 0) return "nothing is known about its start, but its age is " + age + " ms";
                    if (Follow.AgeText(age) != "unknown" || Follow.AgeSource(real, absent).StartsWith("none") != true) return "the log doesn't call it unknown";
                }
                else
                {
                    if (age < 0) return "its start is known, but its age is unknown";
                    if (real >= 0 && age != (long)(real * 1000)) return "Windows gives the start time, but the age is " + age;
                    if (real < 0 && age != Math.Max(0, now - absent)) return "at most the time since the look without it, but the age is " + age;
                }
                bool late = Follow.Late(age, prelaunched);
                bool expected = !prelaunched && (age < 0 || age > 2000);   // two seconds, not the five it used to be
                return late == expected ? null : "age " + Follow.AgeText(age) + ", prelaunched " + prelaunched + ": late is " + late;
            }, x => "startSeconds=" + Prop.Show(x[0]) + " now=" + x[1] + " absentAt=" + x[2] + " prelaunched=" + x[3]);
        }

        // Any game found running ended the 60 s wait for the game Steam was starting, so what was switched for Steam's
        // game was put back before it showed up (4feec3b). Only that game ends it: the same exe whatever the case, or
        // another exe with the same label – never a game with another name and another (or no) label.
        public static void PropSwOnlySteamsGameEndsTheWait()
        {
            string[] names = { "cs2", "CS2", "valorant", "game", "game-win64-shipping" };
            string[] labels = { null, "", "Steam: Counter-Strike 2", "steam: counter-strike 2", "VALORANT", "Steam: Some Game" };
            Prop.ForAll("the wait for Steam's game ends only for that game: its exe, or another exe with its label",
                g => new[] { g.OneIn(8) ? null : g.Pick(names), g.Pick(labels), g.Pick(names), g.Pick(labels) }, x =>
            {
                bool ends = Follow.EndsSteamWindow(x[0], x[1], x[2], x[3]);
                bool same = x[0] == null || x[0].ToLowerInvariant() == x[2].ToLowerInvariant()
                    || (!string.IsNullOrEmpty(x[1]) && x[3] != null && x[1].ToLowerInvariant() == x[3].ToLowerInvariant());
                return ends == same ? null : (ends ? "another game ended the wait" : "Steam's own game didn't end the wait");
            }, x => "steam=" + Prop.Show(x[0]) + "/" + Prop.Show(x[1]) + " found=" + Prop.Show(x[2]) + "/" + Prop.Show(x[3]));
        }

        // HDR that Windows refused to switch was tried every second for ever, or not again at all (4feec3b). Refusals are
        // counted per game and screen against a budget of three: for any order of refusals, successes and new starts,
        // a key is tried while it has fewer than three refusals and no longer, a success or a new start of that game
        // gives back only its own tries, and the scan knows whether anything is left for it.
        public static void PropSwTriesNeverPassTheirBudget()
        {
            string[] keys = { "on|cs2|1", "ON|CS2|1", "on|cs2|2", "on|cs2x|1", "on|valorant|1", "off|1", "off|2", "OFF|2" };
            string[] prefixes = { "on|cs2|", "on|valorant|", "off|", "on|" };
            Prop.ForAll("refusals are counted per key up to three; a success or a new start gives back only that key's or that game's",
                g => g.List(1, 80, x => new[] { x.Pick(0, 0, 0, 0, 1, 2), x.Int(0, keys.Length - 1), x.Int(0, prefixes.Length - 1) }), ops =>
            {
                var t = new Tries(Follow.HdrTries);
                var count = new Dictionary<string, int>();
                int step = 0;
                foreach (int[] op in ops)
                {
                    step++;
                    string key = keys[op[1]], low = key.ToLowerInvariant(), prefix = prefixes[op[2]];
                    if (op[0] == 0)
                    {
                        // As every caller does: tried only while it may be, and a refusal is counted.
                        if (!t.May(key)) continue;
                        int n;
                        count.TryGetValue(low, out n);
                        count[low] = n + 1;
                        if (t.Fail(key) != n + 1) return "step " + step + ": refusal " + (n + 1) + " of " + key + " was counted as another number";
                    }
                    else if (op[0] == 1)
                    {
                        t.Clear(key);
                        count.Remove(low);
                    }
                    else
                    {
                        t.ClearPrefix(prefix);
                        foreach (string k in count.Keys.Where(k => k.StartsWith(prefix, StringComparison.Ordinal)).ToList()) count.Remove(k);
                    }
                    foreach (string k in keys)
                    {
                        int n;
                        count.TryGetValue(k.ToLowerInvariant(), out n);
                        if (t.Count(k) != n) return "step " + step + ": " + k + " has " + t.Count(k) + " refusals, expected " + n;
                        if (n > Follow.HdrTries) return "step " + step + ": " + k + " was tried a " + n + "th time";
                        if (t.May(k) != (n < Follow.HdrTries)) return "step " + step + ": " + k + " has " + n + " refusals and " + (t.May(k) ? "may" : "may not") + " be tried";
                    }
                    foreach (string p in prefixes)
                    {
                        bool left = count.Any(kv => kv.Key.StartsWith(p, StringComparison.Ordinal) && kv.Value < Follow.HdrTries);
                        if (t.AnyLeft(p) != left) return "step " + step + ": the scan is told there is " + (left ? "nothing" : "something") + " left to retry under " + p;
                    }
                }
                return null;
            });
        }

        // A display that Windows refused to switch back to SDR was dropped as if it had been switched, and HDR stayed on
        // for good (4feec3b). The tries are carried out here as TrayApp.ToSdr does. For any run of answers from Windows: a
        // display whose HDR is still on is never let go of; the scan tries it at most three times after each attempt
        // that had a reason of its own; and it is let go of exactly when it is switched, or has nothing left to switch.
        public static void PropSwHdrStaysOursUntilItIsOff()
        {
            // One attempt: by the scan (1) or for a reason of its own (0), whether Windows switched it, whether HDR is still on if not.
            Prop.ForAll("a display Windows won't switch to SDR stays ours, and the scan retries it three times at most per reason", g => g.List(1, 40, x => new[] { x.Pick(1, 1, 1, 0), x.OneIn(8) ? 1 : 0, x.OneIn(10) ? 0 : 1 }), tries =>
            {
                var t = new Tries(Follow.HdrTries);
                const string Key = "off|0:0:1";
                int refused = 0, step = 0;
                foreach (int[] a in tries)
                {
                    step++;
                    bool fromScan = a[0] == 1, ok = a[1] == 1, stillOn = !ok && a[2] == 1;
                    if (fromScan && !t.May(Key))
                    {
                        if (refused < Follow.HdrTries) return "step " + step + ": the scan stopped after " + refused + " refusals";
                        if (t.AnyLeft("off|")) return "step " + step + ": the scan is told there is something left to retry";
                        continue;
                    }
                    if (!fromScan) { t.Clear(Key); refused = 0; }
                    int n = ok || !stillOn ? 0 : t.Fail(Key);
                    var outcome = Follow.AfterOff(ok, stillOn, n);
                    if (ok) return outcome == Follow.Off.Done ? null : "step " + step + ": switched, but " + outcome;
                    if (!stillOn) return outcome == Follow.Off.Gone ? null : "step " + step + ": nothing left to switch, but " + outcome;
                    if (++refused > Follow.HdrTries) return "step " + step + ": refused " + refused + " times since the last reason of its own, and still tried";
                    if (outcome != (refused >= Follow.HdrTries ? Follow.Off.Rest : Follow.Off.Retry)) return "step " + step + ": refused " + refused + " times with HDR still on, but " + outcome;
                    if (t.May(Key) != (outcome == Follow.Off.Retry)) return "step " + step + ": " + outcome + ", but the scan " + (t.May(Key) ? "may" : "may not") + " try again";
                }
                return null;
            });
        }

        // ---- HDR on the game's screen (TrayApp.PlanScreens) ----

        /// <summary>The displays, the screens the HDR games' windows are on (null: no window yet), the Keys of the displays this app switched.</summary>
        static object[] PropSwArrangement(Gen g)
        {
            var all = new List<Hdr.Display>();
            int n = g.Int(1, 4);
            for (uint i = 1; i <= n; i++) all.Add(new Hdr.Display { Target = i, Gdi = @"\\.\DISPLAY" + i, Supported = !g.OneIn(4), On = g.Bool() });
            foreach (var d in all) if (!d.Supported) d.On = false;
            var games = g.List(1, 4, x => x.OneIn(5) ? null : x.OneIn(12) ? @"\\.\DISPLAY9" : @"\\.\DISPLAY" + x.Int(1, n));
            var owned = all.Where(d => g.Bool()).Select(d => d.Key).ToList();
            return new object[] { all, games, owned };
        }

        static string PropSwArrangementText(object[] x)
        {
            var owned = (List<string>)x[2];
            return "displays=[" + string.Join(" ", ((List<Hdr.Display>)x[0]).Select(d => d.Gdi.Substring(4) + (d.Supported ? d.On ? ":on" : ":off" : ":sdr-only") + (owned.Contains(d.Key) ? ":ours" : ""))) + "] games on " + Prop.Show(x[1]);
        }

        // HDR went on the main display for every game, and a screen was switched off under a game that was still
        // starting (c0999c1). For any displays, games and windows: a display this app did not switch is never switched
        // off; nothing goes off while any running game's screen isn't known, nor on a screen a game is on; and HDR
        // comes on only on a screen that can do it, hasn't got it and has a game's window – on every such screen.
        public static void PropSwOnlyOurOwnHdrGoesOff()
        {
            Prop.ForAll("HDR goes off only on a display this app switched, with no game on it, once every game's screen is known; it comes on exactly where a game is", PropSwArrangement, x =>
            {
                var all = (List<Hdr.Display>)x[0];
                var games = (List<string>)x[1];
                var owned = (List<string>)x[2];
                List<Hdr.Display> on, off;
                TrayApp.PlanScreens(games, all, owned, out on, out off);
                bool allKnown = games.All(s => s != null && all.Any(d => d.Gdi == s && d.Supported));
                foreach (var d in off)
                {
                    if (!owned.Contains(d.Key)) return d.Gdi + " goes off, but this app didn't switch it";
                    if (!d.On) return d.Gdi + " goes off, but its HDR isn't on";
                    if (games.Contains(d.Gdi)) return d.Gdi + " goes off under a game";
                    if (!allKnown) return d.Gdi + " goes off while a game's screen isn't known";
                }
                foreach (var d in on)
                    if (!d.Supported || d.On || !games.Contains(d.Gdi)) return d.Gdi + " comes on, but " + (!d.Supported ? "can't do HDR" : d.On ? "has it already" : "no game is on it");
                foreach (var d in all)
                {
                    if (d.Supported && !d.On && games.Contains(d.Gdi) && !on.Contains(d)) return d.Gdi + " has a game's window, and HDR doesn't come on";
                    if (allKnown && d.On && owned.Contains(d.Key) && !games.Contains(d.Gdi) && !off.Contains(d)) return d.Gdi + " is ours, no game is on it and every game's screen is known, but it stays on";
                }
                return null;
            }, PropSwArrangementText);
        }
    }
}
