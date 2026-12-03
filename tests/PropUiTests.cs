// Property checks for the flyout, the games library and a game's page, rolling text, springs, the palette and the
// island's colours: each a bug that was fixed, as the rule its fix established, tried on made-up inputs (Property.cs).
// Only the decisions that need no window are checked here; nothing measures text or opens a form.

using System;
using System.Collections.Generic;
using System.Drawing;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;

namespace HdrSwitch.Tests
{
    static partial class Checks
    {
        // ---- helpers ----

        /// <summary>The flyout's S(): a length at scale k, rounded as the flyout rounds it.</summary>
        static int PropUiPx(double v, double k) { return (int)Math.Round(v * k); }

        static readonly double[] PropUiScales = { 1, 1.25, 1.5, 1.75, 2, 2.25, 2.5, 3, 3.5 };

        static readonly string[] PropUiMonitors = { @"\\.\DISPLAY1", @"\\.\DISPLAY2", @"\\.\DISPLAY3", @"\\.\DISPLAY4", @"\\.\DISPLAY5" };

        static Color PropUiColour(Gen g, bool opaque)
        {
            return Color.FromArgb(opaque ? 255 : g.Pick(0, 1, 127, 128, 254, 255, g.Int(0, 255)), g.Int(0, 255), g.Int(0, 255), g.Int(0, 255));
        }

        static string PropUiHex(Color c) { return c.ToArgb().ToString("X8", CultureInfo.InvariantCulture); }

        static bool PropUiBetween(int v, int a, int b) { return v >= Math.Min(a, b) && v <= Math.Max(a, b); }

        static Resolution.Mode PropUiMode(int w, int h, int hz) { return new Resolution.Mode { Width = w, Height = h, Hz = hz }; }

        static readonly int[][] PropUiSizes =
        {
            new[] { 3840, 2160 }, new[] { 3440, 1440 }, new[] { 2560, 1440 }, new[] { 2368, 1332 }, new[] { 2072, 1296 }, new[] { 1920, 1440 },
            new[] { 1920, 1200 }, new[] { 1920, 1080 }, new[] { 1776, 1332 }, new[] { 1680, 1050 }, new[] { 1600, 900 }, new[] { 1440, 1080 },
            new[] { 1280, 1024 }, new[] { 1280, 960 }, new[] { 1280, 720 }, new[] { 1024, 768 }, new[] { 800, 600 }, new[] { 640, 480 }
        };

        static Resolution.Mode PropUiAnyMode(Gen g)
        {
            if (g.OneIn(3)) return PropUiMode(2 * g.Int(160, 1920), 2 * g.Int(120, 1080), 0);
            int[] s = g.Pick(PropUiSizes);
            return PropUiMode(s[0], s[1], 0);
        }

        // ---- the flyout: its monitor ----

        sealed class PropUiScreenCase
        {
            public string Opened;
            public List<string> Present;
            public List<string> Mouse;   // the monitor under the mouse at each later rebuild or frame
        }

        // The flyout asked for the mouse's monitor on every rebuild and every frame, so moving the mouse to another
        // monitor while it was open carried it there. It keeps the monitor it opened on until it closes (54e813c).
        public static void PropUiFlyoutKeepsItsMonitor()
        {
            Prop.ForAll("an open flyout stays on the monitor it opened on, wherever the mouse goes",
                g =>
                {
                    var present = g.Shuffle(PropUiMonitors).Take(g.Int(1, PropUiMonitors.Length)).ToList();
                    return new PropUiScreenCase { Present = present, Opened = g.Pick<string>(present), Mouse = g.List(1, 12, x => x.Pick<string>(present)) };
                },
                c =>
                {
                    // Opening: nothing kept yet, so it opens under the mouse.
                    if (TrayApp.FlyoutScreen(null, c.Present, c.Opened) != c.Opened) return "it didn't open under the mouse";
                    string on = c.Opened;
                    foreach (string mouse in c.Mouse)
                    {
                        on = TrayApp.FlyoutScreen(on, c.Present, mouse);
                        if (on != c.Opened) return "moved to " + on + " with the mouse on " + mouse;
                    }
                    return null;
                },
                c => "opened on " + c.Opened + " of " + Prop.Show(c.Present) + ", mouse on " + Prop.Show(c.Mouse));

            Prop.ForAll("a flyout whose monitor was unplugged goes to the one under the mouse, which is always one that is there",
                g =>
                {
                    var all = g.Shuffle(PropUiMonitors);
                    var present = all.Skip(1).Take(g.Int(1, all.Count - 1)).ToList();
                    return new PropUiScreenCase { Present = present, Opened = all[0], Mouse = g.List(1, 6, x => x.Pick<string>(present)) };
                },
                c =>
                {
                    foreach (string mouse in c.Mouse)
                        if (TrayApp.FlyoutScreen(c.Opened, c.Present, mouse) != mouse) return "not the mouse's monitor " + mouse;
                    return null;
                },
                c => "opened on " + c.Opened + ", left: " + Prop.Show(c.Present) + ", mouse on " + Prop.Show(c.Mouse));
        }

        // ---- the flyout: how many rows, and where it sits ----

        sealed class PropUiPanelCase
        {
            public double K;
            public Rectangle Bounds, Work;
            public int Edge;          // the taskbar: 0 bottom, 1 top, 2 left, 3 right, 4 none (hidden)
            public bool SubView, Search;
            public int Extra;         // more above the rows than the frame: an update bar, a notice
            public int Count;
            public string Show()
            {
                return "scale " + K.ToString(CultureInfo.InvariantCulture) + ", monitor " + Bounds + ", working area " + Work + ", taskbar " + Edge
                    + ", subView " + SubView + ", search " + Search + ", extra " + Extra + ", " + Count + " rows in the list";
            }
        }

        static PropUiPanelCase PropUiPanel(Gen g)
        {
            var c = new PropUiPanelCase { K = g.Pick(PropUiScales), Edge = g.Int(0, 4), SubView = g.Bool(), Count = g.OneIn(8) ? 0 : g.Int(1, 30) };
            c.Search = !c.SubView && g.Bool();
            c.Extra = g.OneIn(3) ? PropUiPx(g.Pick(52, 60, 112), c.K) : 0;
            int bar = PropUiPx(g.Pick(40, 48, 62), c.K);
            // Wide enough for the panel beside a taskbar; any height from a small laptop's up.
            int w = g.Int(PropUiPx(372 + 24, c.K) + bar, 5120), h = g.Int(480, 2880);
            c.Bounds = new Rectangle(g.Pick(0, 0, -w, 1920, 2560), g.Pick(0, 0, -h, 1080), w, h);
            c.Work = c.Bounds;
            if (c.Edge == 0) c.Work.Height -= bar;
            else if (c.Edge == 1) { c.Work.Y += bar; c.Work.Height -= bar; }
            else if (c.Edge == 2) { c.Work.X += bar; c.Work.Width -= bar; }
            else if (c.Edge == 3) c.Work.Width -= bar;
            return c;
        }

        // The flyout always showed five list rows, which ran off the top of a 1080p screen at 175 % (and at 150 % with
        // an update button and a notice). The rows are as many as fit in the working area, at most five, at least one,
        // and the panel sits in the corner by the taskbar, inside the working area (54e813c).
        public static void PropUiFlyoutRowsFitTheWorkingArea()
        {
            Prop.ForAll("the list shows as many rows as fit above the taskbar, at most five and at least one, and the panel lies inside the working area",
                PropUiPanel,
                c =>
                {
                    int margin = PropUiPx(12, c.K), rowH = PropUiPx(44, c.K);
                    int fixedH = TrayApp.GamesFixed((float)c.K, c.SubView, c.Search) + c.Extra;
                    int rows = TrayApp.FlyoutRows(c.Work.Height, margin, fixedH, rowH, c.Count);
                    int room = c.Work.Height - 2 * margin - fixedH;
                    if (rows < 1 || rows > 5) return rows + " rows";
                    if (rows > Math.Max(1, c.Count)) return rows + " rows for a list of " + c.Count;
                    if (rows > 1 && rows * rowH > room) return rows + " rows of " + rowH + " px don't fit in " + room + " px";
                    if (rows < Math.Min(5, c.Count) && (rows + 1) * rowH <= room) return "only " + rows + " rows, and one more would fit in " + room + " px";

                    var size = new Size(PropUiPx(372, c.K), fixedH + rows * rowH);
                    if (size.Height > c.Work.Height - 2 * margin) return null;   // one row that can't fit either: nothing more to say
                    Point slide;
                    Point at = TrayApp.FlyoutCorner(c.Work, c.Bounds, size, margin, PropUiPx(24, c.K), out slide);
                    var r = new Rectangle(at, size);
                    if (!c.Work.Contains(r)) return "the panel " + r + " is not inside the working area";
                    // In the corner by the taskbar, a margin in from it.
                    if (c.Edge == 1 ? r.Top != c.Work.Top + margin : r.Bottom != c.Work.Bottom - margin) return "not a margin from the taskbar's side, vertically: " + r;
                    if (c.Edge == 2 ? r.Left != c.Work.Left + margin : r.Right != c.Work.Right - margin) return "not a margin from the taskbar's side, horizontally: " + r;
                    // It slides in from the taskbar's side.
                    Point want = c.Edge == 1 ? new Point(0, -1) : c.Edge == 2 ? new Point(-1, 0) : c.Edge == 3 ? new Point(1, 0) : new Point(0, 1);
                    if (Math.Sign(slide.X) != want.X || Math.Sign(slide.Y) != want.Y) return "slides in from " + slide;
                    return null;
                },
                c => c.Show());
        }

        // The same for Live and Settings, whose body is not a list of rows: all of it when it fits above the taskbar,
        // else what fits (it scrolls), never less than one card row and never more than there is (54e813c).
        public static void PropUiFlyoutBodyFitsTheWorkingArea()
        {
            Prop.ForAll("Live's and Settings' body is all of its content when that fits above the taskbar, else what fits, never under one row",
                g => new[] { g.Int(300, 2880), g.Int(8, 42), g.Int(60, 900), g.Int(0, 2400), g.Int(30, 160) },
                c =>
                {
                    int workH = c[0], margin = c[1], fixedH = c[2], content = c[3], minH = c[4];
                    int shown = TrayApp.FlyoutBody(workH, margin, fixedH, content, minH), room = workH - 2 * margin - fixedH;
                    if (shown > content) return shown + " px shown of " + content;
                    if (shown < Math.Min(content, minH)) return shown + " px: less than a row";
                    if (shown > Math.Min(content, minH) && shown > room) return shown + " px don't fit in " + room;
                    if (shown < content && shown < room) return shown + " px shown, with room for " + room + " of " + content;
                    return null;
                },
                c => "working area " + c[0] + ", margin " + c[1] + ", the rest of the panel " + c[2] + ", content " + c[3] + ", a row " + c[4]);
        }

        // ---- the flyout: Enter and Space ----

        // Enter and Space pressed the focused control even after the mouse had hidden the focus ring (Tab to Exit, use
        // the mouse, Enter: the app quit), and a held key pressed it with every repeat. The first press after the mouse
        // only shows the ring, and repeats press nothing (54e813c).
        public static void PropUiFlyoutEnterPressesOnlyWithTheRing()
        {
            // 0: the mouse moves (hides the ring), 1: Tab or an arrow (shows it), 2: Enter goes down or repeats,
            // 3: Enter comes up, 4: the focus goes to nothing, 5: … to a control.
            Prop.ForAll("whatever the mouse and the keys do, Enter presses a control only on a fresh key-down with the ring showing, once per hold",
                g => g.List(1, 40, x => x.Pick(0, 1, 2, 2, 2, 2, 3, 3, 4, 5)),
                events =>
                {
                    bool ring = false, down = false, focus = true, mouseSince = true;
                    int pressesThisHold = 0, n = 0;
                    foreach (int e in events)
                    {
                        n++;
                        if (e == 0) { ring = false; mouseSince = true; }
                        else if (e == 1) { ring = true; mouseSince = false; }
                        else if (e == 3) { down = false; pressesThisHold = 0; }
                        else if (e == 4) focus = false;
                        else if (e == 5) focus = true;
                        else
                        {
                            bool repeat = down;   // Windows marks every key-down after the first of a hold
                            down = true;
                            var act = TrayApp.FlyoutKeyAction(ring, repeat, focus);
                            if (act == TrayApp.FlyoutKey.Click)
                            {
                                if (repeat) return "event " + n + ": a repeat pressed the control";
                                if (mouseSince) return "event " + n + ": pressed with the ring hidden by the mouse";
                                if (!focus) return "event " + n + ": pressed with nothing focused";
                                if (++pressesThisHold > 1) return "event " + n + ": pressed twice in one hold";
                            }
                            else if (!repeat && focus && ring) return "event " + n + ": a fresh press with the ring showing did nothing";
                            if (act == TrayApp.FlyoutKey.Ring)
                            {
                                if (ring || repeat || !focus) return "event " + n + ": showed the ring when it had no reason to";
                                ring = true;
                                mouseSince = false;
                            }
                            else if (!repeat && focus && !ring) return "event " + n + ": a fresh press with the ring hidden didn't show it";
                        }
                    }
                    return null;
                });
        }

        // ---- the flyout: the wheel ----

        sealed class PropUiWheelCase
        {
            public int Lines, RowH, Rows;
            public List<int> Deltas;
            public string Show() { return "lines " + Lines + ", row " + RowH + " px, " + Rows + " rows, deltas " + Prop.Show(Deltas); }
        }

        static PropUiWheelCase PropUiWheel(Gen g, Func<Gen, List<int>> deltas)
        {
            var c = new PropUiWheelCase { Lines = g.Pick(-1, 0, 1, 2, 3, 3, 5, 20, 100), RowH = g.Int(20, 154), Rows = g.Int(1, 5) };
            c.Deltas = deltas(g);
            return c;
        }

        // The wheel moved two rows per event whatever the delta, so a touchpad's many small deltas raced to the end.
        // It scrolls in proportion to the delta – a notch is at most the list less a row – and what is less than a
        // pixel is kept for the next delta (54e813c).
        public static void PropUiWheelScrollsInProportion()
        {
            Prop.ForAll("any run of wheel deltas scrolls their total in proportion, within a pixel, and no event more than its share",
                g => PropUiWheel(g, x => x.List(0, 40, y => y.OneIn(3) ? y.Pick(120, -120, 240, -240, 360) : y.Int(-130, 130))),
                c =>
                {
                    int step = TrayApp.WheelStep(c.Lines, c.RowH, c.Rows), page = Math.Max(1, c.Rows - 1) * c.RowH;
                    if (step < 0 || step > page) return "a notch scrolls " + step + " px; the list less a row is " + page;
                    if ((step == 0) != (c.Lines == 0)) return "a notch scrolls " + step + " px at " + c.Lines + " lines";
                    int carry = 0;
                    long px = 0, sum = 0;
                    foreach (int d in c.Deltas)
                    {
                        int moved = TrayApp.WheelPixels(ref carry, d, step);
                        px += moved;
                        sum += d;
                        if (Math.Abs(carry) >= 120) return "kept " + carry + " of 120 after " + d;
                        if (Math.Abs(d) <= 120 && Math.Abs(moved) > step) return "a delta of " + d + " scrolled " + moved + " px, more than a notch's " + step;
                        if (Math.Abs(moved) * 120L > Math.Abs((long)d) * step + 119) return "a delta of " + d + " scrolled " + moved + " px";
                        if (px * 120 + carry != sum * step) return "after " + d + ": scrolled " + px + " px and kept " + carry + " of 120, for a total delta of " + sum;
                    }
                    return null;
                },
                c => c.Show());
        }

        // The original bug as a rule: a notch a touchpad sends in pieces ends where the wheel's one event does (54e813c).
        public static void PropUiTouchpadEndsWhereANotchDoes()
        {
            Prop.ForAll("whole notches sent in any number of small pieces scroll exactly as far as the notches themselves",
                g => PropUiWheel(g, x =>
                {
                    // n notches one way, cut into pieces at made-up places.
                    int sign = x.Bool() ? 1 : -1, left = 120 * x.Int(1, 4);
                    var parts = new List<int>();
                    while (left > 0)
                    {
                        int p = Math.Min(left, x.OneIn(4) ? 1 : x.Int(1, 60));
                        parts.Add(sign * p);
                        left -= p;
                    }
                    return x.Shuffle(parts);
                }),
                c =>
                {
                    int step = TrayApp.WheelStep(c.Lines, c.RowH, c.Rows), carry = 0, px = 0;
                    foreach (int d in c.Deltas) px += TrayApp.WheelPixels(ref carry, d, step);
                    int notches = c.Deltas.Sum() / 120, whole = 0, none = 0;
                    for (int i = 0; i < Math.Abs(notches); i++) whole += TrayApp.WheelPixels(ref none, 120 * Math.Sign(notches), step);
                    if (px != whole) return c.Deltas.Count + " pieces scrolled " + px + " px, the " + notches + " notches " + whole;
                    if (px != notches * step) return "scrolled " + px + " px for " + notches + " notches of " + step;
                    return carry == 0 ? null : "kept " + carry + " of 120 after whole notches";
                },
                c => c.Show());
        }

        // ---- the flyout: the way back ----

        // Leaving a resolution, brightness or add-program view scrolled the games list home and lost the focus. Each
        // open view remembers the control that opened it and where the list below was scrolled, and going back – one
        // level or several at once – restores exactly those (54e813c).
        public static void PropUiFlyoutBackRestoresTheRow()
        {
            // An op: { depth to go back to, or -1 to open a view; the opening control's number; the scroll offset }.
            Prop.ForAll("going back from any view, any number of levels, lands on the control that opened it with the list scrolled where it was",
                g => g.List(1, 30, x => new[] { x.OneIn(3) ? x.Int(0, 4) : -1, x.Int(0, 999), x.Int(0, 4000) }),
                ops =>
                {
                    var trail = new TrayApp.FlyoutTrail();
                    var model = new List<KeyValuePair<string, double>>();
                    foreach (int[] op in ops)
                    {
                        if (op[0] < 0)
                        {
                            trail.Push("row:" + op[1], op[2] / 2.0);
                            model.Add(new KeyValuePair<string, double>("row:" + op[1], op[2] / 2.0));
                        }
                        else
                        {
                            string from;
                            double at;
                            bool went = trail.Pop(op[0], out from, out at);
                            if (went != (model.Count > op[0])) return "back to depth " + op[0] + " from " + model.Count + ": " + went;
                            if (went)
                            {
                                if (from != model[op[0]].Key) return "back to depth " + op[0] + ": on " + from + ", opened from " + model[op[0]].Key;
                                if (at != model[op[0]].Value) return "back to depth " + op[0] + ": scrolled to " + at + ", was at " + model[op[0]].Value;
                                model.RemoveRange(op[0], model.Count - op[0]);
                            }
                        }
                        if (trail.Count != model.Count) return trail.Count + " views open, " + model.Count + " expected";
                    }
                    return null;
                },
                ops => Prop.Show(ops.Select(o => o[0] < 0 ? "open from row:" + o[1] + " at " + o[2] / 2.0 : "back to " + o[0])));
        }

        // ---- the flyout: the pencil ----

        // The pencil opened resolutions.txt in the brightness levels. Each view opens the file behind what it shows:
        // brightness.txt only on a game's page with its SDR brightness card open (54e813c).
        public static void PropUiFlyoutPencilOpensItsViewsFile()
        {
            Prop.ForAll("the pencil opens the file behind the view: games.txt, resolutions.txt, or brightness.txt for the open brightness card only",
                g => new KeyValuePair<string, bool>(g.Pick("games", "add", "game", "res", "stretch"), g.Bool()),
                c =>
                {
                    string file = Path.GetFileName(TrayApp.FlyoutFile(c.Key, c.Value));
                    string want = c.Key == "games" || c.Key == "add" ? "games.txt" : c.Key == "game" && c.Value ? "brightness.txt" : "resolutions.txt";
                    if (file != want) return file + ", not " + want;
                    if (c.Key != "game" && TrayApp.FlyoutFile(c.Key, !c.Value) != TrayApp.FlyoutFile(c.Key, c.Value)) return "the brightness card changes the file of a view that has none";
                    return null;
                },
                c => c.Key + (c.Value ? ", brightness open" : ""));
        }

        // ---- the tabs ----

        // The flyout became three tabs. Ctrl+Tab goes round them and Ctrl+Shift+Tab back the same way, and it opens on
        // Live whenever a game runs or something is held, else on the tab used last (19a5282).
        public static void PropUiFlyoutTabsGoRound()
        {
            int n = TrayApp.FlyoutTabs.Length;
            Prop.ForAll("Ctrl+Tab then Ctrl+Shift+Tab is back on the same tab, and as many steps as there are tabs goes once round",
                g => new[] { g.Int(0, n - 1), g.Bool() ? 1 : -1, g.Int(1, 40), g.Int(1, 9) },
                c =>
                {
                    FlyoutTab start = TrayApp.FlyoutTabs[c[0]];
                    int dir = c[1];
                    if (TrayApp.NextTab(TrayApp.NextTab(start, dir), -dir) != start) return "there and back is another tab";
                    if (TrayApp.NextTab(start, dir) == start) return "a step stays where it is";
                    if (TrayApp.NextTab(start, dir * c[3]) != TrayApp.NextTab(start, dir)) return "a step of " + dir * c[3] + " is not one step";
                    var t = start;
                    var seen = new HashSet<FlyoutTab>();
                    for (int i = 0; i < c[2] * n; i++)
                    {
                        t = TrayApp.NextTab(t, dir);
                        seen.Add(t);
                    }
                    if (t != start) return c[2] * n + " steps end on " + t;
                    return seen.Count == n ? null : "a round misses a tab";
                },
                c => "from " + TrayApp.FlyoutTabs[c[0]] + ", direction " + c[1] + ", " + c[2] + " rounds");

            Prop.ForAll("the flyout opens on Live when a game runs or something is held, and only then leaves the tab used last",
                g => new[] { g.Int(0, 1), g.Int(0, 1), g.Int(0, n - 1) },
                c =>
                {
                    FlyoutTab last = TrayApp.FlyoutTabs[c[2]], opens = TrayApp.OpeningTab(c[0] == 1, c[1] == 1, last);
                    return opens == (c[0] == 1 || c[1] == 1 ? FlyoutTab.Live : last);
                },
                c => (c[0] == 1 ? "a game runs, " : "") + (c[1] == 1 ? "something is held, " : "") + "last on " + TrayApp.FlyoutTabs[c[2]]);
        }

        // ---- Live: the layers and the status ----

        static TrayApp.LiveState PropUiLive(Gen g)
        {
            var s = new TrayApp.LiveState
            {
                Paused = g.OneIn(4), HdrSupported = !g.OneIn(6), HdrOurs = g.Bool(), HdrElsewhere = g.OneIn(4),
                Game = g.OneIn(3) ? null : g.Pick("Counter-Strike 2", "VALORANT", "cs2.exe", "Cyberpunk 2077"),
                GameHdr = g.Bool(), GameBrightness = g.Bool(), GameArea = g.Bool(), GameStretch = g.Bool(),
                Screen = g.Bool() ? g.Pick("LG 27GR95QE", "DELL U2723QE") : null,
                Delay = g.Pick(0, 3, 10, 30), GraceLeft = g.Bool() ? -1 : g.Int(0, 30),
                BackTo = g.Pick(null, "SDR", "2560 × 1440"),
                Brightness = g.Bool() ? -1 : g.Int(0, 100), BrightnessLeft = g.OneIn(4),
                Area = g.Bool() ? PropUiAnyMode(g) : null, Stretch = g.OneIn(3) ? PropUiAnyMode(g) : null, StretchLost = g.OneIn(4),
                AreaDetail = g.Bool() ? "92.5 % · 24.5″" : null,
                ScalingTaken = g.OneIn(3), ScalingStray = g.OneIn(5),
                RecordingOn = g.Bool(), Recorder = g.OneIn(3) ? g.Pick("OBS Studio", "Streamlabs") : null,
            };
            return s;
        }

        static string PropUiShowLive(TrayApp.LiveState s)
        {
            return (s.Paused ? "paused " : "") + (s.HdrSupported ? "" : "no-hdr-display ") + (s.HdrOurs ? "hdr-ours " : "") + (s.HdrElsewhere ? "hdr-elsewhere " : "")
                + "game=" + (s.Game ?? "none") + (s.GameHdr ? " +hdr" : "") + (s.GameBrightness ? " +bright" : "") + (s.GameArea ? " +area" : "") + (s.GameStretch ? " +stretch" : "")
                + " screen=" + (s.Screen ?? "?") + " delay=" + s.Delay + " grace=" + s.GraceLeft + " back=" + (s.BackTo ?? "null") + " bright=" + s.Brightness + (s.BrightnessLeft ? " left" : "")
                + " area=" + (s.Area != null ? s.Area.Text : "none") + " stretch=" + (s.Stretch != null ? s.Stretch.Text : "none") + (s.StretchLost ? " lost" : "")
                + (s.ScalingTaken ? " scaling-taken" : "") + (s.ScalingStray ? " scaling-stray" : "") + (s.RecordingOn ? " recording-on" : "") + " recorder=" + (s.Recorder ?? "none");
        }

        // Live shows what is switched now as five layers. They always come in the order they apply, and a layer is lit
        // only when the app has it in effect: what a game merely has set, a pause or a recorder's hold never lights
        // one – so in the countdown after a game an SDR brightness already put back isn't shown (19a5282, b63299f).
        public static void PropUiLiveLayersLitOnlyInEffect()
        {
            Prop.ForAll("Live's five layers come in the same order in every state, lit exactly when the app has them in effect, with that value",
                PropUiLive,
                s =>
                {
                    var layers = TrayApp.LiveLayers(s);
                    if (string.Join(",", layers.Select(l => l.Key)) != "hdr,bright,area,stretch,scaling") return "the layers: " + string.Join(",", layers.Select(l => l.Key));
                    if (string.Join(",", layers.Select(l => l.Title)) != "HDR,SDR brightness,Competitive area,Stretch,NVIDIA scaling") return "the titles: " + string.Join(",", layers.Select(l => l.Title));
                    bool game = s.Game != null;
                    bool[] inEffect = { s.HdrOurs, s.Brightness >= 0, s.Area != null, s.Stretch != null, s.ScalingTaken || s.ScalingStray };
                    string[] lit = { "ON", s.Brightness + " of 100", s.Area != null ? s.Area.Text : null, s.Stretch != null ? s.Stretch.Text : null, "No scaling" };
                    string[] unlit = { s.HdrElsewhere ? "On" : game ? "Off" : TrayApp.NoValue, game ? "Windows'" : TrayApp.NoValue, game ? "Off" : TrayApp.NoValue,
                        game ? "Off" : TrayApp.NoValue, game || s.Area != null ? "Unchanged" : TrayApp.NoValue };
                    for (int i = 0; i < 5; i++)
                    {
                        var l = layers[i];
                        if (l.Active != inEffect[i]) return l.Key + " is " + (l.Active ? "lit" : "not lit") + " and " + (inEffect[i] ? "in effect" : "not in effect");
                        if (l.Value != (inEffect[i] ? lit[i] : unlit[i])) return l.Key + " says " + l.Value + ", not " + (inEffect[i] ? lit[i] : unlit[i]);
                        if (string.IsNullOrEmpty(l.Desc)) return l.Key + " explains nothing";
                    }
                    // Why a layer isn't lit: paused says so; a recorder holding HDR off is named.
                    if (s.Paused)
                        for (int i = 0; i < 4; i++)
                            if (!inEffect[i] && !(i == 0 && s.HdrElsewhere) && layers[i].Desc != "Paused") return layers[i].Key + " while paused: " + layers[i].Desc;
                    if (!s.HdrOurs && !s.HdrElsewhere && !s.Paused && s.HdrSupported && game && s.GameHdr && s.Recorder != null
                        && layers[0].Desc != "Held off: " + s.Recorder + " is running") return "HDR held off for a recorder: " + layers[0].Desc;
                    // NVIDIA scaling under a stretch that needs none.
                    if (s.Stretch != null && !s.ScalingTaken && !s.ScalingStray && layers[4].Desc != "Not needed for a stretch") return "scaling under a stretch: " + layers[4].Desc;
                    return null;
                },
                PropUiShowLive);
        }

        // The status line: the countdown back to SDR is said only while the wait runs, never as "0s", and never while
        // paused (19a5282; the wait and the pause are 04aeb90's).
        public static void PropUiLiveStatusCountsDownOnlyWhileWaiting()
        {
            Prop.ForAll("Live's status says the countdown exactly while the wait runs and the app isn't paused, with at least 1s left",
                PropUiLive,
                s =>
                {
                    string title, sub;
                    TrayApp.LiveStatus(s, out title, out sub);
                    if (string.IsNullOrEmpty(title) || string.IsNullOrEmpty(sub)) return "an empty status";
                    bool counting = !s.Paused && s.GraceLeft >= 0;
                    string countdown = "back to " + (s.BackTo ?? "SDR") + " in " + Math.Max(1, s.GraceLeft) + "s";
                    bool says = sub.EndsWith(countdown, StringComparison.Ordinal);
                    if (counting != says) return "\"" + title + " | " + sub + "\" " + (says ? "counts down" : "doesn't count down");
                    if (!counting && System.Text.RegularExpressions.Regex.IsMatch(sub, @" in \d+s$")) return "\"" + sub + "\" counts down";
                    if (sub.EndsWith(" in 0s", StringComparison.Ordinal)) return "\"" + sub + "\" says 0s";
                    if (s.Paused) return title == "Paused" ? null : "paused, and the title is " + title;
                    if (title != (s.Game ?? (counting ? "Switching back" : !s.HdrSupported ? "No HDR display" : "Waiting for a game"))) return "the title is " + title;
                    if (s.Screen != null && (s.Game != null || counting) != sub.StartsWith(s.Screen + " · ", StringComparison.Ordinal)) return "the monitor's name in \"" + sub + "\"";
                    return null;
                },
                PropUiShowLive);
        }

        // ---- the games library ----

        sealed class PropUiLibraryCase
        {
            public List<KeyValuePair<string, string>> Games;   // name, exe
            public string Query;
            public string Show() { return "query " + Prop.Quote(Query ?? "(null)") + " in " + Prop.Show(Games.Select(x => x.Key + " (" + x.Value + ")")); }
        }

        const string PropUiNameLetters = "abcdeilnorstuACDEILNORST0123456789 -:'.";

        static List<KeyValuePair<string, string>> PropUiLibrary(Gen g)
        {
            return g.List(1, 12, x => new KeyValuePair<string, string>(
                x.OneIn(3) ? x.Pick("Counter-Strike 2", "Apex Legends", "Stardew Valley", "Hades II", "VALORANT") : x.Text(PropUiNameLetters, 1, 18),
                x.Text(Prop.Lower + Prop.Digits + "-_", 1, 10)));
        }

        static string PropUiFlipCase(Gen g, string s)
        {
            var sb = new StringBuilder();
            foreach (char ch in s) sb.Append(g.Bool() ? char.ToUpperInvariant(ch) : char.ToLowerInvariant(ch));
            return sb.ToString();
        }

        // The Games tab became a searchable library. The search shows exactly the games whose name or exe has every
        // word typed, in any case, and all of them while nothing is typed (c20e740).
        public static void PropUiLibrarySearchFindsByNameOrExe()
        {
            Prop.ForAll("the search keeps exactly the games whose name or exe name has every word typed, whatever the case",
                g =>
                {
                    var c = new PropUiLibraryCase { Games = PropUiLibrary(g) };
                    var words = g.List(0, 3, x =>
                    {
                        if (x.OneIn(3)) return x.Text("acest2 .", 1, 3);
                        var from = x.Pick<KeyValuePair<string, string>>(c.Games);
                        string text = x.Bool() ? from.Key : from.Value + ".exe";
                        int at = x.Int(0, text.Length - 1);
                        return PropUiFlipCase(x, text.Substring(at, x.Int(1, Math.Min(5, text.Length - at))));
                    });
                    c.Query = g.OneIn(12) ? null : string.Join(g.Pick(" ", "  "), words.ToArray()) + g.Pick("", " ");
                    return c;
                },
                c =>
                {
                    string[] words = (c.Query ?? "").Split(new[] { ' ' }, StringSplitOptions.RemoveEmptyEntries);
                    foreach (var game in c.Games)
                    {
                        bool want = words.All(w => game.Key.ToUpperInvariant().Contains(w.ToUpperInvariant()) || (game.Value + ".exe").ToUpperInvariant().Contains(w.ToUpperInvariant()));
                        if (TrayApp.GameMatches(c.Query, game.Key, game.Value) != want) return game.Key + " (" + game.Value + ") is " + (want ? "left out" : "shown");
                    }
                    if (words.Length == 0 && c.Games.Any(x => !TrayApp.GameMatches(c.Query, x.Key, x.Value))) return "nothing typed, and a game is left out";
                    return null;
                },
                c => c.Show());

            Prop.ForAll("any part of a game's name or of its exe name, typed in any case, finds that game",
                g =>
                {
                    var c = new PropUiLibraryCase { Games = PropUiLibrary(g) };
                    var game = c.Games[0];
                    string text = g.Bool() ? game.Key : g.Bool() ? game.Value : game.Value + ".exe";
                    int at = g.Int(0, text.Length - 1);
                    c.Query = PropUiFlipCase(g, text.Substring(at, g.Int(1, text.Length - at)));
                    return c;
                },
                c => TrayApp.GameMatches(c.Query, c.Games[0].Key, c.Games[0].Value),
                c => c.Show());
        }

        static TrayApp.GameInfo PropUiGame(Gen g)
        {
            return new TrayApp.GameInfo
            {
                Exe = "cs2", Name = "Counter-Strike 2", Hdr = g.Bool(), Brightness = g.Bool() ? -1 : g.Int(0, 100),
                Area = g.Bool() ? PropUiAnyMode(g) : null, Stretch = g.Bool() ? PropUiAnyMode(g) : null, Nvidia = !g.OneIn(4),
                AreaDetail = g.Bool() ? "92.5 % · 24.5″" : null,
            };
        }

        static string PropUiShowGame(TrayApp.GameInfo g)
        {
            return (g.Hdr ? "HDR" : "never") + ", brightness " + g.Brightness + ", area " + (g.Area != null ? g.Area.Text : "none")
                + ", stretch " + (g.Stretch != null ? g.Stretch.Text : "none") + (g.Nvidia ? "" : ", no NVIDIA");
        }

        // The line under a game in the library lists what that game changes and nothing else: its SDR brightness only
        // with HDR on, a stretch only over an area (c20e740).
        public static void PropUiLibraryLineListsWhatTheGameChanges()
        {
            Prop.ForAll("the line under a game names exactly the layers that game changes",
                PropUiGame,
                g =>
                {
                    var parts = TrayApp.GameRecipe(g).Split(new[] { " · " }, StringSplitOptions.None).ToList();
                    var want = new List<string> { g.Hdr ? "HDR" : "Stays in SDR" };
                    if (g.Hdr && g.Brightness >= 0) want.Add("SDR " + g.Brightness);
                    if (g.Area != null) want.Add(g.Area.Text);
                    if (g.Area != null && g.Stretch != null) want.Add("stretched " + TrayApp.AspectText(g.Stretch));
                    return parts.SequenceEqual(want) ? null : "\"" + TrayApp.GameRecipe(g) + "\", not \"" + string.Join(" · ", want.ToArray()) + "\"";
                },
                PropUiShowGame);
        }

        // A game's page holds the same five layers as Live, in Live's order; a stretch can only be set over an area,
        // and NVIDIA scaling is only ever information: on exactly when an area without a stretch needs it (c20e740).
        public static void PropUiGamePageCardsFollowTheGame()
        {
            Prop.ForAll("a game's page has Live's five layers in Live's order, each on exactly when the game has it set, the stretch gated by the area",
                PropUiGame,
                g =>
                {
                    var cards = TrayApp.GameCards(g);
                    var live = TrayApp.LiveLayers(new TrayApp.LiveState());
                    if (!cards.Select(c => c.Key + "/" + c.Title).SequenceEqual(live.Select(l => l.Key + "/" + l.Title))) return "the cards: " + string.Join(",", cards.Select(c => c.Key));
                    bool area = g.Area != null, stretch = area && g.Stretch != null;
                    bool[] on = { g.Hdr, g.Brightness >= 0, area, stretch, g.Nvidia && area && !stretch };
                    bool[] enabled = { true, true, true, area, false };
                    for (int i = 0; i < 5; i++)
                    {
                        if (cards[i].On != on[i]) return cards[i].Key + " is " + (cards[i].On ? "on" : "off");
                        if (cards[i].Enabled != enabled[i]) return cards[i].Key + " " + (cards[i].Enabled ? "can" : "can't") + " be changed";
                        if (string.IsNullOrEmpty(cards[i].Value) || string.IsNullOrEmpty(cards[i].Desc)) return cards[i].Key + " says nothing";
                    }
                    if (cards[2].On && cards[2].Value != g.Area.Text) return "the area card says " + cards[2].Value;
                    if (cards[3].On && !cards[3].Value.StartsWith(g.Stretch.Text, StringComparison.Ordinal)) return "the stretch card says " + cards[3].Value;
                    if (!cards[3].On && cards[3].Value != "Off") return "no stretch in effect, and its card says " + cards[3].Value;
                    return null;
                },
                PropUiShowGame);
        }

        // ---- a game's page: the SDR brightness slider ----

        // The SDR brightness slider of a game's page: a level and its place on the track are the same thing both ways
        // for every level and every track, further right is never a lower level, and no place, key or level gives
        // anything outside 0…100 (c20e740, aa73003).
        public static void PropUiBrightnessSliderRoundTrips()
        {
            Prop.ForAll("every level's place on the slider, on a track of any length, reads back as that level",
                g => new[] { g.Int(0, 100), g.Int(-1, 100), g.Int(1, 4000) },
                c =>
                {
                    double w = c[2] / 2.0, f = TrayApp.SliderFraction(c[0], c[1]);
                    if (f < 0 || f > 1) return "its place is " + f;
                    int back = TrayApp.SliderLevel(f * w, w);
                    return back == c[0] ? null : "reads back as " + back;
                },
                c => "level " + c[0] + ", Windows at " + c[1] + ", a track of " + c[2] / 2.0 + " px");

            Prop.ForAll("anywhere on or off the slider's track is a level from 0 to 100, and further right is never a lower one",
                g => new[] { g.Double(-3000, 6000), g.Double(-3000, 6000), g.OneIn(8) ? g.Pick(0.0, -5.0) : g.Double(0.5, 3000) },
                c =>
                {
                    double x1 = Math.Min(c[0], c[1]), x2 = Math.Max(c[0], c[1]);
                    int l1 = TrayApp.SliderLevel(x1, c[2]), l2 = TrayApp.SliderLevel(x2, c[2]);
                    if (l1 < 0 || l1 > 100 || l2 < 0 || l2 > 100) return "levels " + l1 + " and " + l2;
                    if (l1 > l2) return "level " + l1 + " at " + x1 + " and " + l2 + " further right at " + x2;
                    if (c[2] > 0 && x1 <= 0 && l1 != 0) return "left of the track: " + l1;
                    if (c[2] > 0 && x2 >= c[2] && l2 != 100) return "right of the track: " + l2;
                    return null;
                });

            Prop.ForAll("a key on the slider and the thumb's place stay within 0…100 from any level, and a key moves it by its step",
                g => new[] { g.Pick(-1, -1, g.Int(-50, 300)), g.Pick(-1, g.Int(-50, 300)), g.Pick(1, -1, 10, -10, 100, -100, 0, g.Int(-500, 500)) },
                c =>
                {
                    int to = TrayApp.StepBrightness(c[0], c[1], c[2]);
                    double f = TrayApp.SliderFraction(c[0], c[1]);
                    if (to < 0 || to > 100) return "a key gives " + to;
                    if (f < 0 || f > 1) return "the thumb at " + f;
                    int from = c[0] >= 0 ? c[0] : c[1] >= 0 ? c[1] : TrayApp.UnknownWindowsLevel;
                    if (to != Math.Max(0, Math.Min(100, from + c[2]))) return "a key gives " + to + " from " + from;
                    int nits = TrayApp.BrightnessNits(c[0]);
                    return nits >= 80 && nits <= 480 ? null : nits + " nits";
                },
                c => "level " + c[0] + ", Windows at " + c[1] + ", a key of " + c[2]);
        }

        // ---- a game's page: the area's picture ----

        // The to-scale picture of a competitive area: whatever the sizes, the area lies inside the screen, centred, and
        // a stretch (a size that fits the area) inside the area (c20e740).
        public static void PropUiAreaPictureStaysInsideTheScreen()
        {
            Prop.ForAll("the picture's area lies inside the screen, centred, and a stretched size inside the area, for any sizes",
                g =>
                {
                    var full = PropUiAnyMode(g);
                    // Any area, also one larger than the panel; a stretch no larger than the area either way.
                    var area = g.OneIn(4) ? PropUiAnyMode(g) : PropUiMode(g.Int(1, full.Width), g.Int(1, full.Height), 0);
                    var stretch = g.OneIn(4) ? null : PropUiMode(g.Int(1, area.Width), g.Int(1, area.Height), 0);
                    return new[] { full, area, stretch };
                },
                c =>
                {
                    var p = TrayApp.AreaPreview(c[0], c[1], c[2]);
                    const float e = 1e-5f;
                    var a = p.Area;
                    if (a.Width <= 0 || a.Height <= 0) return "no area drawn";
                    if (a.Left < -e || a.Top < -e || a.Right > 1 + e || a.Bottom > 1 + e) return "the area " + a + " leaves the screen";
                    if (Math.Abs(a.Left + a.Width / 2 - 0.5f) > e || Math.Abs(a.Top + a.Height / 2 - 0.5f) > e) return "the area " + a + " is not centred";
                    if (c[1].Width <= c[0].Width && Math.Abs(a.Width - (float)c[1].Width / c[0].Width) > e) return "the area is " + a.Width + " of the screen's width";
                    if (c[2] == null) return p.Stretch.IsEmpty ? null : "a stretch drawn for a game without one";
                    var s = p.Stretch;
                    if (s.Left < a.Left - e || s.Top < a.Top - e || s.Right > a.Right + e || s.Bottom > a.Bottom + e) return "the stretch " + s + " leaves the area " + a;
                    if (Math.Abs(s.Left + s.Width / 2 - 0.5f) > e || Math.Abs(s.Top + s.Height / 2 - 0.5f) > e) return "the stretch " + s + " is not centred";
                    return null;
                },
                c => "screen " + c[0].Text + ", area " + c[1].Text + ", stretch " + (c[2] != null ? c[2].Text : "none"));

            Prop.ForAll("no picture is drawn without a panel size or without an area",
                g => new[] { g.OneIn(3) ? null : PropUiMode(g.Pick(0, 2560), g.Pick(0, 1440), 0), g.Bool() ? PropUiAnyMode(g) : null, g.Bool() ? PropUiAnyMode(g) : null },
                c =>
                {
                    bool can = c[0] != null && c[0].Width > 0 && c[0].Height > 0 && c[1] != null;
                    var p = TrayApp.AreaPreview(c[0], c[1], c[2]);
                    return can || (p.Area.IsEmpty && p.Stretch.IsEmpty);
                },
                c => "screen " + (c[0] != null ? c[0].Text : "null") + ", area " + (c[1] != null ? c[1].Text : "null"));
        }

        // ---- a game's page: the list of sizes ----

        sealed class PropUiSizesCase
        {
            public List<Resolution.Mode> All;
            public int Hz;
            public Resolution.Mode Full, Area;
            public string Show()
            {
                return "at " + Hz + " Hz, panel " + Full.Text + (Area != null ? ", inside " + Area.Text : "") + ", modes "
                    + Prop.Show(All.Select(m => m.Width + "x" + m.Height + "@" + m.Hz));
            }
        }

        // A size made with the creator could be missing from a game's list: Windows reported it at 239 Hz next to a
        // native 240, and the list asked for exactly 240. A size counts at the game's rate or one Hz off it, each
        // size has one row, and sizes the display has at other rates only come last and can't be picked (4ead73a).
        public static void PropUiSizeListCountsARateOneHzOff()
        {
            Prop.ForAll("a game's size list has one row for every size that fits, to pick exactly when the display has it within 1 Hz of the rate, the others last",
                g =>
                {
                    int[] f = g.Pick<int[]>(PropUiSizes.Take(8).ToList());
                    var c = new PropUiSizesCase { Full = PropUiMode(f[0], f[1], 240), Hz = g.Pick(60, 120, 144, 239, 240, 240, 0) };
                    c.All = g.List(0, 24, x =>
                    {
                        int[] s = x.Pick(PropUiSizes);
                        return PropUiMode(s[0], s[1], x.Pick(0, 59, 60, 61, 119, 120, 143, 144, 145, 238, 239, 240, 241, 242));
                    });
                    if (g.OneIn(3))
                    {
                        int[] a = g.Pick(PropUiSizes);
                        c.Area = PropUiMode(a[0], a[1], 0);
                    }
                    return c;
                },
                c =>
                {
                    var rows = TrayApp.SizeRows(c.All, c.Hz, c.Full, c.Area);
                    Resolution.Mode within = c.Area ?? c.Full;
                    Func<Resolution.Mode, bool> fits = m => m.Width <= within.Width && m.Height <= within.Height && (m.Width < within.Width || m.Height < within.Height);
                    Func<Resolution.Mode, Resolution.Mode, bool> same = (a, b) => a.Width == b.Width && a.Height == b.Height;
                    bool greyed = false;
                    for (int i = 0; i < rows.Count; i++)
                    {
                        var r = rows[i];
                        var rates = c.All.Where(m => same(m, r.Mode) && m.Hz > 0).Select(m => m.Hz).ToList();
                        if (rows.Take(i).Any(o => same(o.Mode, r.Mode))) return r.Mode.Text + " has two rows";
                        if (!fits(r.Mode)) return r.Mode.Text + " doesn't fit inside " + within.Text;
                        bool near = c.Hz > 0 && rates.Any(hz => Math.Abs(hz - c.Hz) <= 1);
                        if (r.Only == null)
                        {
                            if (greyed) return r.Mode.Text + " can be picked, below a row that can't";
                            if (!near) return r.Mode.Text + " can be picked, and the display has it at " + Prop.Show(rates) + " only";
                            if (!rates.Contains(r.Mode.Hz) || Math.Abs(r.Mode.Hz - c.Hz) > 1) return r.Mode.Text + " is listed at " + r.Mode.Hz + " Hz";
                            if (rates.Contains(c.Hz) && r.Mode.Hz != c.Hz) return r.Mode.Text + " is listed at " + r.Mode.Hz + " Hz, and the display has it at the rate itself";
                        }
                        else
                        {
                            greyed = true;
                            if (near) return r.Mode.Text + " can't be picked, and the display has it at " + Prop.Show(rates);
                            if (r.Mode.Hz != 0) return r.Mode.Text + " can't be picked, and has a rate";
                            foreach (int hz in rates)
                                if (!(" " + r.Only.Replace(",", "") + " ").Contains(" " + hz + " ")) return r.Mode.Text + " says \"" + r.Only + "\", and the display has it at " + hz;
                        }
                    }
                    foreach (var m in c.All)
                        if (m.Hz > 0 && fits(m) && !rows.Any(r => same(r.Mode, m))) return m.Text + " at " + m.Hz + " Hz is missing from the list";
                    return null;
                },
                c => c.Show());
        }

        // ---- the resolution creator's slider and result line ----

        // The creator picks a size by its diagonal: a slider in steps of 0.1″ from 15″ to the panel's own. A place on
        // the track and a tenth are the same thing both ways, nothing leaves the slider's range, and the result line
        // says the size's own diagonal and share of the panel (a916e94).
        public static void PropUiCreatorSliderAndResultAgree()
        {
            Prop.ForAll("the creator's slider stays between its ends, every tenth's place on the track reads back as that tenth, and it starts inside the range",
                g => new[] { g.OneIn(5) ? 0 : g.Int(100, 650) / 10.0 + g.Pick(0, 0, 0.03, 0.07), g.Double(1, 2000), g.Double(-1, 2), g.Double(-1, 2) },
                c =>
                {
                    int min, max;
                    TrayApp.CreatorRange(c[0], out min, out max);
                    if (min < 1 || min >= max) return "the range is " + min + " to " + max;
                    if (c[0] > 0 && (max > c[0] * 10 + 1e-6 || max < c[0] * 10 - 1 || min > 150)) return "the range is " + min + " to " + max;
                    double w = c[1];
                    for (int t = min; t <= max; t++)
                    {
                        int back = TrayApp.CreatorTenths((t - min) * w / (max - min), w, min, max);
                        if (back != t) return t + " tenths on a track of " + w + " px reads back as " + back;
                    }
                    double x1 = Math.Min(c[2], c[3]) * w, x2 = Math.Max(c[2], c[3]) * w;
                    int t1 = TrayApp.CreatorTenths(x1, w, min, max), t2 = TrayApp.CreatorTenths(x2, w, min, max);
                    if (t1 < min || t2 > max || t1 > t2) return "the mouse at " + x1 + " and " + x2 + " gives " + t1 + " and " + t2 + " in " + min + "…" + max;
                    if (TrayApp.CreatorTenths(x2, 0, min, max) != min) return "no track, and not the slider's start";
                    foreach (var area in new[] { null, PropUiMode(2368, 1332, 0), PropUiMode(640, 480, 0), PropUiMode(2560, 1440, 0), PropUiMode(5120, 2880, 0) })
                    {
                        int start = TrayApp.CreatorStart(c[0], area, 2560, 1440);
                        if (start < min || start > max) return "it starts at " + start + ", outside " + min + "…" + max;
                    }
                    return null;
                },
                c => "a " + c[0].ToString(CultureInfo.InvariantCulture) + "″ panel, a track of " + c[1].ToString(CultureInfo.InvariantCulture) + " px");

            Prop.ForAll("the creator's size for a place on the slider fits the panel, reads as no more than that many tenths, and its result line says that size's own diagonal and share",
                g =>
                {
                    int[] n = g.Pick<int[]>(PropUiSizes.Take(8).ToList());
                    double inches = g.OneIn(5) ? 0 : g.Int(156, 490) / 10.0;
                    int min, max;
                    TrayApp.CreatorRange(inches, out min, out max);
                    return new[] { n[0], n[1], inches, g.Int(min, max), g.Int(0, TrayApp.CreatorShapes.Length - 1) };
                },
                c =>
                {
                    int nw = (int)c[0], nh = (int)c[1], tenths = (int)c[3];
                    double inches = c[2], panel = inches > 0 ? inches : 100;
                    var s = TrayApp.CreatorSize(nw, nh, inches, tenths, (int)c[4]);
                    if (s == null) return TrayApp.CreatorResult(s, inches > 0) == "No size of that shape fits" ? null : "nothing fits, and the line says " + TrayApp.CreatorResult(s, inches > 0);
                    if (s.Width <= 0 || s.Height <= 0 || s.Width > nw || s.Height > nh) return s.Width + " × " + s.Height + " on " + nw + " × " + nh;
                    double share = Math.Sqrt((double)s.Width * s.Width + (double)s.Height * s.Height) / Math.Sqrt((double)nw * nw + (double)nh * nh);
                    if (Math.Abs(s.Percent - 100 * share) > 1e-6) return s.Percent + " %, and its pixels are " + 100 * share + " % of the panel's diagonal";
                    if (Math.Abs(s.Inches - panel * share) > 1e-6) return s.Inches + "″, and its pixels make " + panel * share + "″";
                    if (s.Inches >= tenths / 10.0 + 0.05) return s.Inches + "″ reads as more than " + tenths / 10.0;
                    string line = TrayApp.CreatorResult(s, inches > 0);
                    string want = s.Width + " × " + s.Height + (inches > 0 ? " · " + s.Inches.ToString("0.00", CultureInfo.InvariantCulture) + "″" : "")
                        + " · " + s.Percent.ToString("0.0", CultureInfo.InvariantCulture) + " %";
                    return line == want ? null : "the line says \"" + line + "\", not \"" + want + "\"";
                },
                c => c[0] + " × " + c[1] + ", " + c[2].ToString(CultureInfo.InvariantCulture) + "″, slider at " + c[3] + ", shape " + TrayApp.CreatorShapes[(int)c[4]]);
        }

        // ---- rolling text ----

        static readonly string[] PropUiRollUnits =
        {
            "a", "b", "i", "W", "S", "D", "R", " ", " ", "s", "0", "1", "2", "3", "9", "0", "1", "2", "·", "é", "…", "\U0001F3AE", "\U0001F600"
        };

        /// <summary>A character's made-up advance: by its code alone, wide and narrow ones mixed. Nothing is measured.</summary>
        static float PropUiAdvance(string ch)
        {
            if (string.IsNullOrEmpty(ch)) return 0;
            int sum = 0;
            foreach (char c in ch) sum += c;
            return 5 + 2 * (sum % 9);
        }

        static RollText PropUiRoller() { return new RollText(PropUiAdvance); }

        /// <summary>The text's characters as the roll counts them: a surrogate pair is one.</summary>
        static List<string> PropUiChars(string s)
        {
            var list = new List<string>();
            for (int i = 0; i < s.Length; i++)
            {
                if (char.IsHighSurrogate(s[i]) && i + 1 < s.Length) { list.Add(s.Substring(i, 2)); i++; }
                else list.Add(s[i].ToString());
            }
            return list;
        }

        static float PropUiTextWidth(string s)
        {
            float w = 0;
            foreach (string ch in PropUiChars(s)) w += PropUiAdvance(ch);
            return w;
        }

        static string PropUiRollString(Gen g, int min, int max)
        {
            return string.Concat(g.List(min, max, x => x.Pick(PropUiRollUnits)));
        }

        /// <summary>A text to roll to from this one: often the same but for its middle or a number in it, as a status changes.</summary>
        static string PropUiRollNext(Gen g, string from)
        {
            var a = PropUiChars(from);
            if (a.Count == 0 || g.OneIn(3)) return PropUiRollString(g, 0, 12);
            int p = g.Int(0, a.Count), s = g.Int(0, a.Count - p);
            string middle = g.Bool() ? g.Int(0, 1200).ToString(CultureInfo.InvariantCulture) : PropUiRollString(g, 0, 5);
            return string.Concat(a.Take(p)) + middle + string.Concat(a.Skip(a.Count - s));
        }

        sealed class PropUiGlyph { public string Ch; public float X, Y; public double Alpha; }

        /// <summary>Every character drawn this frame, the text's left edge at 0 and its line 20 px high.</summary>
        static List<PropUiGlyph> PropUiFrame(RollText r)
        {
            var list = new List<PropUiGlyph>();
            r.Draw(0, 0, 20, (ch, x, y, alpha, smear) => list.Add(new PropUiGlyph { Ch = ch, X = x, Y = y, Alpha = alpha }));
            return list;
        }

        /// <summary>What a frame at rest must be: each character of the text once, in its place, fully visible.</summary>
        static string PropUiAtRest(RollText r, string text)
        {
            if (r.Moving) return "still moving";
            if (r.Text != text) return "its text is " + Prop.Quote(r.Text);
            var drawn = PropUiFrame(r);
            var chars = PropUiChars(text);
            if (!drawn.Select(d => d.Ch).SequenceEqual(chars)) return "draws " + Prop.Quote(string.Concat(drawn.Select(d => d.Ch)));
            float x = 0;
            for (int i = 0; i < drawn.Count; i++)
            {
                if (drawn[i].Alpha != 1) return Prop.Quote(drawn[i].Ch) + " is drawn at alpha " + drawn[i].Alpha;
                if (Math.Abs(drawn[i].X - x) > 0.01f || Math.Abs(drawn[i].Y) > 0.01f) return Prop.Quote(drawn[i].Ch) + " is drawn at " + drawn[i].X + ", " + drawn[i].Y + ", not " + x + ", 0";
                x += PropUiAdvance(chars[i]);
            }
            if (Math.Abs(r.Width - x) > 0.01f || Math.Abs(r.TargetWidth - x) > 0.01f) return "its width is " + r.Width + " (target " + r.TargetWidth + "), not " + x;
            return null;
        }

        /// <summary>Steps at 120 a second until it rests; false if it still moves after this many seconds.</summary>
        static bool PropUiSettle(Func<double, bool> step, double seconds)
        {
            for (int i = 0; i < seconds * 120; i++)
                if (!step(1 / 120.0)) return true;
            return false;
        }

        sealed class PropUiRollCase
        {
            public string From;
            public List<string> To = new List<string>();
            public List<double[]> Steps = new List<double[]>();   // the frames after each change
            public string Show()
            {
                var sb = new StringBuilder(Prop.Quote(From));
                for (int i = 0; i < To.Count; i++)
                    sb.Append(" → ").Append(Prop.Quote(To[i])).Append(" then ").Append(Steps[i].Length).Append(" frames (")
                        .Append(Steps[i].Sum().ToString("0.###", CultureInfo.InvariantCulture)).Append(" s)");
                return sb.ToString();
            }
        }

        static PropUiRollCase PropUiRoll(Gen g, int changes)
        {
            var c = new PropUiRollCase { From = PropUiRollString(g, 0, 12) };
            string at = c.From;
            for (int i = 0; i < changes; i++)
            {
                at = PropUiRollNext(g, at);
                c.To.Add(at);
                c.Steps.Add(g.List(0, 14, x => x.Pick(0, 1 / 240.0, 1 / 120.0, 1 / 60.0, 1 / 60.0, 0.05)).ToArray());
            }
            return c;
        }

        // Text that changes rolls to its new value (089fe93). Whatever it rolls from and to, and however many times it
        // changes on the way, it comes to rest soon, on the latest text: every character once, in place, fully visible.
        public static void PropUiRollEndsOnTheLatestText()
        {
            Prop.ForAll("text that changes any number of times, at any moments of a roll, comes to rest within 3 s on the latest text, each character drawn once in its place",
                g => PropUiRoll(g, g.Int(1, 5)),
                c =>
                {
                    var r = PropUiRoller();
                    r.Snap(c.From);
                    string rest = PropUiAtRest(r, c.From);
                    if (rest != null) return "after Snap: " + rest;
                    for (int i = 0; i < c.To.Count; i++)
                    {
                        r.Set(c.To[i]);
                        if (r.Text != c.To[i]) return "after Set its text is " + Prop.Quote(r.Text);
                        if (Math.Abs(r.TargetWidth - PropUiTextWidth(c.To[i])) > 0.01f) return "heading for a width of " + r.TargetWidth + ", not " + PropUiTextWidth(c.To[i]);
                        foreach (double dt in c.Steps[i])
                        {
                            bool moving = r.Step(dt);
                            if (moving != r.Moving) return "Step said " + moving + " and Moving " + r.Moving;
                            if (float.IsNaN(r.Width) || float.IsInfinity(r.Width)) return "its width is " + r.Width;
                        }
                    }
                    string last = c.To[c.To.Count - 1];
                    if (!PropUiSettle(r.Step, 3)) return "still rolling 3 s after the last change";
                    rest = PropUiAtRest(r, last);
                    if (rest != null) return "at rest: " + rest;
                    return r.Step(1 / 120.0) ? "moves again by itself" : null;
                },
                c => c.Show());
        }

        // The update pill (and the island's) took its width from the new text at once, so the characters still rolling
        // out were cut off by it. The roll's own width is what a pill follows: it starts at the old text's, never
        // jumps, never gives up the room of what stays the same, and every character drawn in a frame lies around a
        // place within it (4a7899c).
        public static void PropUiRollWidthHoldsWhatIsDrawn()
        {
            Prop.ForAll("through a roll between any two texts the width goes from the old text's to the new one's without a jump, and every character is drawn around a place inside it",
                g => PropUiRoll(g, 1),
                c =>
                {
                    var r = PropUiRoller();
                    r.Snap(c.From);
                    float was = PropUiTextWidth(c.From), will = PropUiTextWidth(c.To[0]);
                    r.Set(c.To[0]);
                    if (c.From.Length == 0) return PropUiAtRest(r, c.To[0]);   // the first text just shows: nothing to roll from
                    if (Math.Abs(r.Width - was) > 0.01f) return "right after the change its width is " + r.Width + ", the old text's is " + was;
                    if (Math.Abs(r.TargetWidth - will) > 0.01f) return "it heads for " + r.TargetWidth + ", the new text's width is " + will;
                    // What the two texts share at the start and at the end keeps its room; the middle's characters
                    // change one after another, each slot from its old width to its new one, so the width lies
                    // between the kept part alone and the kept part with both middles – and the slots' springs
                    // overshoot by about 5 % of what each has to travel (Motion.Shape).
                    List<string> a = PropUiChars(c.From), b = PropUiChars(c.To[0]);
                    int p = 0, s = 0;
                    while (p < a.Count && p < b.Count && a[p] == b[p]) p++;
                    while (s < a.Count - p && s < b.Count - p && a[a.Count - 1 - s] == b[b.Count - 1 - s]) s++;
                    float kept = a.Take(p).Concat(a.Skip(a.Count - s)).Sum(ch => PropUiAdvance(ch)), change = was - kept + will - kept;
                    float lo = kept, hi = kept + change, slack = 0.08f * change + 0.5f;
                    float before = r.Width;
                    for (int frame = 1; frame <= 480; frame++)
                    {
                        bool moving = r.Step(1 / 120.0);
                        float w = r.Width;
                        if (w < lo - slack || w > hi + slack) return "frame " + frame + ": its width is " + w + ", outside " + lo + "…" + hi;
                        if (Math.Abs(w - before) > 0.1f * change + 0.5f) return "frame " + frame + ": its width jumps from " + before + " to " + w;
                        before = w;
                        foreach (var d in PropUiFrame(r))
                        {
                            if (d.Alpha <= 0 || d.Alpha > 1) return "frame " + frame + ": " + Prop.Quote(d.Ch) + " at alpha " + d.Alpha;
                            float half = PropUiAdvance(d.Ch) / 2, centre = d.X + half;
                            // A character sits centred on its slot, and a slot still opening or closing is narrower than
                            // its character: so it is the character's middle that stays inside, and an edge sticks
                            // out by half the character at most (the pill's padding is for that).
                            if (centre < -1 || centre > w + 1) return "frame " + frame + ": " + Prop.Quote(d.Ch) + " is drawn around " + centre + ", outside the text's width " + w;
                            if (d.X < -half - 1 || d.X + 2 * half > w + half + 1) return "frame " + frame + ": " + Prop.Quote(d.Ch) + " from " + d.X + " to " + (d.X + 2 * half) + " leaves the width " + w;
                        }
                        if (!moving) return PropUiAtRest(r, c.To[0]);
                    }
                    return "still rolling after 4 s";
                },
                c => c.Show());
        }

        // Rebuilding the flyout sets every text again, mostly to what it already shows: that must change nothing – not
        // start a roll at rest, and not disturb one under way (089fe93).
        public static void PropUiRollSameTextChangesNothing()
        {
            Prop.ForAll("setting the text it already has changes nothing, at rest or at any moment of a roll",
                g => PropUiRoll(g, g.Int(0, 3)),
                c =>
                {
                    var r = PropUiRoller();
                    r.Snap(c.From);
                    r.Set(c.From);
                    if (r.Moving) return "at rest, the same text started a roll";
                    for (int i = 0; i < c.To.Count; i++)
                    {
                        r.Set(c.To[i]);
                        foreach (double dt in c.Steps[i])
                        {
                            r.Step(dt);
                            float w = r.Width;
                            bool moving = r.Moving;
                            var drawn = PropUiFrame(r);
                            r.Set(c.To[i]);
                            var after = PropUiFrame(r);
                            if (Math.Abs(r.Width - w) > 0.001f || r.Moving != moving) return "the same text again changed the width from " + w + " to " + r.Width;
                            if (after.Count != drawn.Count) return "the same text again changed what is drawn: " + drawn.Count + " characters, then " + after.Count;
                            for (int k = 0; k < drawn.Count; k++)
                                if (after[k].Ch != drawn[k].Ch || after[k].X != drawn[k].X || after[k].Y != drawn[k].Y || after[k].Alpha != drawn[k].Alpha)
                                    return "the same text again moved " + Prop.Quote(drawn[k].Ch);
                        }
                    }
                    return null;
                },
                c => c.Show());
        }

        // A character outside the basic plane (a game's name with an emoji) is two chars in a string and one on
        // screen: it is measured, drawn and rolled as one, never as two halves (089fe93).
        public static void PropUiRollKeepsSurrogatePairsWhole()
        {
            Prop.ForAll("a surrogate pair is drawn as one character, at rest and in every frame of a roll",
                g =>
                {
                    var c = PropUiRoll(g, 1);
                    string emoji = g.Pick("\U0001F3AE", "\U0001F600", "\U00020000");
                    var a = PropUiChars(c.From);
                    a.Insert(g.Int(0, a.Count), emoji);
                    c.From = string.Concat(a);
                    if (g.Bool()) c.To[0] = c.To[0] + g.Pick("\U0001F3AE", "\U0001F525");
                    return c;
                },
                c =>
                {
                    var r = PropUiRoller();
                    r.Snap(c.From);
                    var drawn = PropUiFrame(r);
                    if (drawn.Count != PropUiChars(c.From).Count) return drawn.Count + " characters drawn for " + PropUiChars(c.From).Count;
                    r.Set(c.To[0]);
                    for (int frame = 0; frame < 480; frame++)
                    {
                        bool moving = r.Step(1 / 120.0);
                        foreach (var d in PropUiFrame(r))
                            if (d.Ch.Length != (char.IsSurrogate(d.Ch[0]) ? 2 : 1) || (d.Ch.Length == 2 && !char.IsSurrogatePair(d.Ch[0], d.Ch[1])))
                                return "frame " + frame + ": half a character drawn, " + Prop.Quote(d.Ch);
                        if (!moving) break;
                    }
                    return PropUiAtRest(r, c.To[0]);
                },
                c => c.Show());
        }

        // ---- springs ----

        sealed class PropUiSpringCase
        {
            public int Kind;
            public double Start;
            public List<double[]> Steps;   // { dt, a new target or NaN }
            public string Show()
            {
                return PropUiSpringNames[Kind] + " from " + Start.ToString("R", CultureInfo.InvariantCulture) + ": "
                    + string.Join(", ", Steps.Select(s => (double.IsNaN(s[1]) ? "" : "to " + s[1].ToString("R", CultureInfo.InvariantCulture) + " ") + "step " + s[0].ToString("R", CultureInfo.InvariantCulture)));
            }
        }

        static readonly string[] PropUiSpringNames = { "Shape 0.1", "Shape 0.5", "Shape 0.001", "Fade", "Control", "Thumb", "Open", "Closing", "Roll", "Scroll" };

        static Spring PropUiSpring(int kind, double v)
        {
            switch (kind)
            {
                case 0: return Motion.Shape(v, 0.1);
                case 1: return Motion.Shape(v, 0.5);
                case 2: return Motion.Shape(v, 0.001);
                case 3: return Motion.Fade(v);
                case 4: return Motion.Control(v);
                case 5: return Motion.Thumb(v);
                case 6: return Motion.Open(v);
                case 7: { var s = Motion.Open(v); Motion.Closing(s); return s; }
                case 8: return Motion.Roll(v);
                default: return Motion.Scroll(v);
            }
        }

        // Everything that moves is a damped spring stepped by the time a frame really took (5759316). Whatever the
        // frames are – none at all, a long stall, a target that changes on the way – a spring never leaves the
        // numbers, never runs away, and comes to rest exactly on its target, where it stops asking for frames.
        public static void PropUiSpringAlwaysComesToRest()
        {
            Prop.ForAll("every spring, stepped by any frame times and sent to any targets on the way, stays finite and rests exactly on its last target within 5 s",
                g => new PropUiSpringCase
                {
                    Kind = g.Int(0, PropUiSpringNames.Length - 1),
                    Start = g.Pick(0, 1, g.Double(-5000, 5000)),
                    Steps = g.List(1, 30, x => new[]
                    {
                        x.Pick(0, 0.0001, 1 / 240.0, 1 / 120.0, 1 / 60.0, 0.0333, 0.05, 0.05, 0.4, 3),
                        x.OneIn(3) ? x.Pick(0, 1, x.Double(-5000, 5000)) : double.NaN
                    }),
                },
                c =>
                {
                    var s = PropUiSpring(c.Kind, c.Start);
                    if (s.Moving || s.Step(1 / 60.0) || s.Value != c.Start) return "moves before it has anywhere to go";
                    double target = c.Start, reach = Math.Abs(c.Start);
                    c.Steps[0][1] = double.IsNaN(c.Steps[0][1]) ? c.Start + 1 : c.Steps[0][1];
                    foreach (double[] step in c.Steps)
                    {
                        if (!double.IsNaN(step[1]))
                        {
                            s.To(step[1]);
                            target = step[1];
                            reach = Math.Max(reach, Math.Abs(target));
                        }
                        bool moving = s.Step(step[0]);
                        if (double.IsNaN(s.Value) || double.IsInfinity(s.Value) || double.IsNaN(s.Velocity) || double.IsInfinity(s.Velocity)) return "value " + s.Value + ", velocity " + s.Velocity;
                        if (moving != s.Moving) return "Step said " + moving + " and Moving " + s.Moving;
                        if (!moving && s.Value != target) return "stopped at " + s.Value.ToString("R", CultureInfo.InvariantCulture) + ", not on " + target;
                        // It may overshoot, a little; it never flies off.
                        if (Math.Abs(s.Value) > 3 * reach + 10) return "ran away to " + s.Value;
                    }
                    if (!PropUiSettle(s.Step, 5)) return "still moving after 5 s, at " + s.Value.ToString("R", CultureInfo.InvariantCulture) + " for " + target;
                    if (s.Value != target || s.Velocity != 0 || s.Moving) return "rests at " + s.Value.ToString("R", CultureInfo.InvariantCulture) + ", velocity " + s.Velocity + ", not on " + target;
                    return s.Step(0.05) || s.Value != target ? "moves again by itself" : null;
                },
                c => c.Show());
        }

        // ---- colour arithmetic ----

        // Crossfades are driven by springs, which overshoot (the island's dot from amber to grey, 4a7899c): a mix at
        // 1.08 gave channels past the colour it was heading for, or outside 0…255. A mix never leaves the range
        // between its two colours, whatever t is.
        public static void PropUiColourMixStaysBetweenItsColours()
        {
            Prop.ForAll("a mix of two colours has every channel between theirs for any t, is the first colour at or below 0 and the second at or above 1",
                g => new object[] { PropUiColour(g, false), PropUiColour(g, false),
                    g.Pick(0, 1, 1.08, -0.05, 0.5, g.Double(0, 1), g.Double(-3, 4), 1e9, -1e9, double.PositiveInfinity, double.NegativeInfinity, double.MaxValue, double.Epsilon) },
                c =>
                {
                    Color a = (Color)c[0], b = (Color)c[1];
                    double t = (double)c[2];
                    Color m = Theme.Mix(a, b, t);
                    if (!PropUiBetween(m.A, a.A, b.A) || !PropUiBetween(m.R, a.R, b.R) || !PropUiBetween(m.G, a.G, b.G) || !PropUiBetween(m.B, a.B, b.B)) return "gives " + PropUiHex(m);
                    if (t <= 0 && m.ToArgb() != a.ToArgb()) return "gives " + PropUiHex(m) + ", not the first colour";
                    if (t >= 1 && m.ToArgb() != b.ToArgb()) return "gives " + PropUiHex(m) + ", not the second colour";
                    Color f = Theme.Fade(a, t);
                    if (f.A > a.A || f.R != a.R || f.G != a.G || f.B != a.B) return "faded to " + PropUiHex(f);
                    if (t >= 1 && f.A != a.A) return "faded to " + PropUiHex(f) + " at full strength";
                    return t <= 0 && f.A != 0 ? "faded to " + PropUiHex(f) + " at none" : null;
                },
                c => PropUiHex((Color)c[0]) + " → " + PropUiHex((Color)c[1]) + " at " + ((double)c[2]).ToString("R", CultureInfo.InvariantCulture));
        }

        // GDI text has no alpha, so a translucent text token came out at full strength. Text is drawn in the opaque
        // colour the token makes over what it sits on: always opaque, between the two, the token itself when it is
        // opaque and the background when it is clear (0d500b5, acefeb5).
        public static void PropUiTextTokensBecomeOpaque()
        {
            Prop.ForAll("a text colour of any alpha over any opaque background is an opaque colour between the two: itself at full alpha, the background at none",
                g => new[] { PropUiColour(g, false), PropUiColour(g, true) },
                c =>
                {
                    Color top = c[0], under = c[1], o = Palette.Over(top, under);
                    if (o.A != 255) return "alpha " + o.A;
                    if (!PropUiBetween(o.R, top.R, under.R) || !PropUiBetween(o.G, top.G, under.G) || !PropUiBetween(o.B, top.B, under.B)) return "gives " + PropUiHex(o);
                    if (top.A == 255 && (o.R != top.R || o.G != top.G || o.B != top.B)) return "opaque, and it gives " + PropUiHex(o);
                    if (top.A == 0 && o.ToArgb() != under.ToArgb()) return "clear, and it gives " + PropUiHex(o);
                    // More alpha is never further from the token.
                    if (top.A < 255)
                    {
                        Color more = Palette.Over(Color.FromArgb(top.A + 1, top), under);
                        if (Math.Abs(more.R - top.R) > Math.Abs(o.R - top.R) || Math.Abs(more.G - top.G) > Math.Abs(o.G - top.G) || Math.Abs(more.B - top.B) > Math.Abs(o.B - top.B))
                            return "one more step of alpha gives " + PropUiHex(more) + ", further from the token than " + PropUiHex(o);
                    }
                    foreach (var p in new[] { Palette.For(Palette.Kind.Dark, null), Palette.For(Palette.Kind.Light, null) })
                        if (p.Ink(top, under).ToArgb() != o.ToArgb() || p.CardSolid.A != 255 || p.FootSolid.A != 255) return "the palette's ink differs, or its card is translucent";
                    return null;
                },
                c => PropUiHex(c[0]) + " over " + PropUiHex(c[1]));
        }

        // The accent colour comes from a registry value this app doesn't own. Whatever bytes it holds – none, too few,
        // anything – there is a whole palette: the seven shades as stored, opaque, or Windows' default blue (0d500b5).
        public static void PropUiAccentFromAnyBytes()
        {
            Prop.ForAll("any bytes in the accent's registry value give seven opaque shades – the stored ones, or the default blue when there are too few – and a whole palette",
                g => g.OneIn(12) ? null : g.OneIn(4) ? g.Bytes(28, 32) : g.Bytes(0, 64),
                data =>
                {
                    Color[] c = Palette.ParseAccent(data);
                    if (c == null || c.Length != 7) return (c == null ? "no" : c.Length.ToString()) + " shades";
                    bool stored = data != null && data.Length >= 28;
                    for (int i = 0; i < 7; i++)
                    {
                        Color want = stored ? Color.FromArgb(255, data[4 * i], data[4 * i + 1], data[4 * i + 2]) : Palette.DefaultAccent[i];
                        if (c[i].ToArgb() != want.ToArgb()) return "shade " + i + " is " + PropUiHex(c[i]) + ", not " + PropUiHex(want);
                    }
                    if (!stored) c[0] = Color.Red;   // its own copy: the default stays the default
                    if (Palette.DefaultAccent[0].ToArgb() != Color.FromArgb(0x99, 0xEB, 0xFF).ToArgb()) return "the default blue was changed";
                    c = Palette.ParseAccent(data);
                    Palette dark = Palette.For(Palette.Kind.Dark, c), light = Palette.For(Palette.Kind.Light, c);
                    if (dark.Accent.ToArgb() != c[1].ToArgb() || dark.AccentText.ToArgb() != c[0].ToArgb()) return "dark takes " + PropUiHex(dark.Accent);
                    if (light.Accent.ToArgb() != c[4].ToArgb() || light.AccentText.ToArgb() != c[5].ToArgb()) return "light takes " + PropUiHex(light.Accent);
                    return dark.Accent.A == 255 && light.Accent.A == 255 && dark.AccentHover.A < 255 ? null : "a translucent accent";
                });

            Prop.ForAll("a palette asked for with too few shades, or none, has the default blue",
                g => g.OneIn(5) ? null : g.List(0, 6, x => PropUiColour(x, true)).ToArray(),
                shades =>
                {
                    foreach (var kind in new[] { Palette.Kind.Dark, Palette.Kind.Light })
                    {
                        var p = Palette.For(kind, shades);
                        if (p.Accent.ToArgb() != Palette.DefaultAccent[kind == Palette.Kind.Dark ? 1 : 4].ToArgb()) return kind + " takes " + PropUiHex(p.Accent);
                    }
                    return null;
                },
                shades => shades == null ? "null" : Prop.Show(shades.Select(PropUiHex)));
        }

        // ---- the island's colours ----

        static readonly Color PropUiAmber = Color.FromArgb(0xF0, 0xA0, 0x20);

        // The island is drawn in Windows' colours (acefeb5). Every kind of dot has a colour in every theme; amber means
        // HDR and nothing else, the accent means on; and a contrast theme uses Windows' own colours only – the
        // highlight for HDR and what is on, the text colour for the rest and for all text, never amber.
        public static void PropUiIslandDotsInEveryTheme()
        {
            var marks = (Island.Mark[])Enum.GetValues(typeof(Island.Mark));
            Prop.ForAll("every dot has a colour in dark and light for any accent: amber for HDR alone, the accent for on, text in the palette's own colours",
                g => g.List(7, 7, x => PropUiColour(x, true)).Concat(new[] { g.Bool() ? Color.Black : Color.White }).ToArray(),
                c =>
                {
                    var shades = c.Take(7).ToArray();
                    for (int i = 0; i < 7; i++) if (shades[i].ToArgb() == PropUiAmber.ToArgb()) shades[i] = Color.FromArgb(1, 2, 3);
                    bool isDark = c[7].ToArgb() == Color.Black.ToArgb();
                    var p = Palette.For(isDark ? Palette.Kind.Dark : Palette.Kind.Light, shades);
                    foreach (var m in marks)
                    {
                        Color dot = Island.DotColor(m, p), text = Island.TextColor(m, p), sub = Island.SubColor(m, p);
                        if (dot.A == 0 || text.A == 0 || sub.A == 0) return m + " has no colour";
                        if ((dot.ToArgb() == PropUiAmber.ToArgb()) != (m == Island.Mark.Hdr)) return m + "'s dot is " + PropUiHex(dot);
                        if (m == Island.Mark.On && dot.ToArgb() != shades[isDark ? 1 : 4].ToArgb()) return "on is " + PropUiHex(dot) + ", not the accent";
                        if (text.ToArgb() != (m == Island.Mark.Hdr ? p.HdrText : p.Text1).ToArgb()) return m + "'s text is " + PropUiHex(text);
                        if (sub.ToArgb() != (m == Island.Mark.Hdr ? p.HdrText : p.Text2).ToArgb()) return m + "'s second line is " + PropUiHex(sub);
                    }
                    return null;
                },
                c => "accent " + Prop.Show(c.Take(7).Select(PropUiHex)) + (c[7].ToArgb() == Color.Black.ToArgb() ? ", dark" : ", light"));

            Prop.ForAll("in any contrast theme a dot is the highlight colour (HDR, on) or the text colour, all text is the text colour, and nothing is amber",
                g =>
                {
                    var c = g.List(7, 7, x => x.OneIn(6) ? PropUiAmber : PropUiColour(x, true)).ToArray();
                    // The theme's own colours are whatever the user chose; only amber of this app's making is ruled out.
                    for (int i = 0; i < 7; i++) if (c[i].ToArgb() == PropUiAmber.ToArgb()) c[i] = Color.FromArgb(0x1A, 0xEB, 0xFF);
                    return c;
                },
                c =>
                {
                    var p = Palette.HighContrastFrom(c[0], c[1], c[2], c[3], c[4], c[5], c[6]);
                    if (!p.HighContrast || p.StrokeWidth != 2) return "not a contrast palette";
                    foreach (var m in marks)
                    {
                        Color dot = Island.DotColor(m, p);
                        Color want = m == Island.Mark.Hdr || m == Island.Mark.On ? c[2] : c[1];
                        if (dot.ToArgb() != want.ToArgb()) return m + "'s dot is " + PropUiHex(dot) + ", not " + PropUiHex(want);
                        if (Island.TextColor(m, p).ToArgb() != c[1].ToArgb() || Island.SubColor(m, p).ToArgb() != c[1].ToArgb()) return m + "'s text is not the text colour";
                    }
                    foreach (Color token in new[] { p.HdrDot, p.HdrText, p.Accent, p.AccentText, p.Caution, p.Critical, p.Success, p.Text1, p.Text2, p.Text3, p.Stroke })
                        if (token.ToArgb() == PropUiAmber.ToArgb() || token.ToArgb() == Color.FromArgb(0xFF, 0xC3, 0x5C).ToArgb()) return "amber in a contrast theme";
                    return p.HdrSoft.A == 0 ? null : "an amber fill behind HDR";
                },
                c => Prop.Show(c.Select(PropUiHex)));
        }
    }
}
