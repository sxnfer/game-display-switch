// Property checks for the EDID engine (Edid.cs), the resolution creator (Creator.cs) and the game scan
// (GameScanner in HdrSwitch.cs). Each is a bug that was fixed, or a guarantee later fixes lean on, as a rule tried on
// generated inputs: made-up sizes and rates on the sample EDIDs of EdidTests.cs, made-up registry states and
// sequences of additions on the in-memory registry of CreatorTests.cs, made-up libraries in a temporary folder.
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
        // ---- made-up EDIDs, sizes and rates ----

        sealed class PropEsSample
        {
            public byte[] Bytes;
            public string What;
        }

        static readonly double[] PropEsRates = { 60, 75, 100, 119.88, 120, 143.912, 144, 165, 180, 200, 239.97, 240, 280, 300, 360 };
        static readonly int[][] PropEsShapes = { new[] { 16, 9 }, new[] { 16, 10 }, new[] { 4, 3 }, new[] { 5, 4 }, new[] { 21, 9 }, new[] { 3, 2 }, new[] { 1, 1 }, new[] { 32, 9 }, new[] { 15, 9 } };

        /// <summary>The ASRock sample with exactly this many bytes free in its CTA-861 block (a filler data block takes the rest).</summary>
        static byte[] PropEsCtaFree(int free)
        {
            byte[] e = EdidAsrock();
            var c = Edid.Parse(e).Extensions[0].Cta;
            int fill = c.FreeBytes - free, o = 128, d = c.DtdOffset;
            if (fill < 1 || fill > 32) throw new ArgumentException("the sample can't be given " + free + " free bytes");
            var block = new byte[128];
            Array.Copy(e, o, block, 0, d);
            block[d] = (byte)((7 << 5) | (fill - 1));                       // an extended-tag data block of fill bytes, all told
            Array.Copy(e, o + d, block, d + fill, c.FreeOffset - d);        // the DTDs, moved up
            block[2] = (byte)(d + fill);
            Array.Copy(block, 0, e, o, 128);
            Edid.FixBlock(e, 1);
            return e;
        }

        /// <summary>One of the real samples, or one made from them: a free descriptor, CTA room to the byte, any rate, DisplayID 1.x or 2.0.</summary>
        static PropEsSample PropEsAnEdid(Gen g)
        {
            switch (g.Int(0, 8))
            {
                case 0: return new PropEsSample { Bytes = EdidAoc(), What = "AOC" };
                case 1: return new PropEsSample { Bytes = EdidAsrock(), What = "ASRock" };
                case 2: return new PropEsSample { Bytes = EdidAsus(), What = "ASUS" };
                case 3: return new PropEsSample { Bytes = EdidWithFreeSlot(), What = "ASRock with a free descriptor" };
                case 4:
                    int free = g.Int(15, 24);
                    return new PropEsSample { Bytes = PropEsCtaFree(free), What = "ASRock with " + free + " CTA bytes free" };
                default:
                    double hz = g.Pick(PropEsRates);
                    bool slot = g.Bool(), cta = g.Bool(), vii = g.Bool();
                    return new PropEsSample { Bytes = EdidForRate(hz, slot, cta, vii), What = "ASRock at " + Prop.Show(hz) + " Hz" + (slot ? ", free descriptor" : "") + (cta ? ", CTA room" : "") + (vii ? ", DisplayID 2.0" : "") };
            }
        }

        /// <summary>A size for a display of nw × nh: mostly one of a known shape up to native, with odd widths and heights among them; now and then anything.</summary>
        static int[] PropEsSize(Gen g, int nw, int nh)
        {
            if (g.OneIn(8)) return new[] { g.Int(300, nw + 64), g.Int(180, nh + 64) };
            int[] s = g.Pick(PropEsShapes);
            int w = g.Int(320, nw);
            int h = (int)Math.Round((double)w * s[1] / s[0]) + (g.OneIn(4) ? g.Int(-1, 1) : 0);
            return new[] { w, h };
        }

        sealed class PropEsAdd
        {
            public PropEsSample Sample;
            public List<int[]> Sizes = new List<int[]>();   // w, h, which of the native rates, whether to ask for it rounded
            public string Show()
            {
                return Sample.What + " + " + string.Join(", ", Sizes.Select(s => s[0] + "x" + s[1] + " at rate #" + s[2] + (s[3] == 1 ? " (rounded)" : "")).ToArray());
            }
        }

        static PropEsAdd PropEsAnAdd(Gen g, int most)
        {
            var a = new PropEsAdd { Sample = PropEsAnEdid(g) };
            var native = Edid.Parse(a.Sample.Bytes).Native;
            int n = Math.Max(1, g.Sized(1, most));
            for (int i = 0; i < n; i++)
            {
                int[] s = PropEsSize(g, native.Width, native.Height);
                a.Sizes.Add(new[] { s[0], s[1], g.Int(0, 7), g.Bool() ? 1 : 0 });
            }
            return a;
        }

        /// <summary>Null if every block's checksum and every DisplayID section's add up, the length matches byte 126 and there are at most four blocks.</summary>
        static string PropEsUnsound(byte[] e)
        {
            if (e == null) return "no EDID";
            if (e.Length < 128 || e.Length != (e[126] + 1) * 128) return "it is " + e.Length + " bytes but byte 126 says " + e[126] + " extension(s)";
            if (e.Length / 128 > Edid.MaxBlocks) return "it has " + e.Length / 128 + " blocks";
            for (int b = 0; b * 128 < e.Length; b++)
                if (!Edid.BlockChecksumOk(e, b)) return "the checksum of block " + b + " is wrong";
            string error;
            var p = Edid.Parse(e, out error);
            if (p == null) return "it doesn't parse: " + error;
            foreach (var x in p.Extensions)
            {
                if (x.DisplayId != null && !(x.DisplayId.Valid && x.DisplayId.ChecksumOk)) return "the DisplayID section of block " + x.Block + " doesn't add up";
                if (x.Cta != null && !x.Cta.Valid) return "the CTA-861 block " + x.Block + " doesn't add up";
            }
            return null;
        }

        /// <summary>
        /// What is wrong with the one timing that after has and before hasn't, as w × h at the native rate: null when its
        /// clock is a multiple of the step its format stores, its rate is not under the native one, and one step less
        /// would be. kind: where it is.
        /// </summary>
        static string PropEsAddedWrong(Edid.Parsed before, Edid.Parsed after, int w, int h, double rate, out string kind)
        {
            kind = null;
            var fresh = after.Timings.Where(t => !before.Timings.Any(b => b.SameTiming(t))).ToList();
            if (fresh.Count != 1 || after.Timings.Count != before.Timings.Count + 1)
                return "expected one new timing, found " + fresh.Count + " (" + before.Timings.Count + " timings before, " + after.Timings.Count + " after)";
            foreach (var b in before.Timings)
                if (!after.Timings.Any(t => t.SameTiming(b))) return "a timing that was there is gone: " + b.Text;
            var a = fresh[0];
            if (a.Width != w || a.Height != h || a.Interlaced) return "the new timing is " + a.Text + ", not " + w + " × " + h;
            long step = 10000;
            kind = after.Descriptors.Any(d => d.Timing == a) ? "base" : "cta";
            foreach (var x in after.Extensions)
                if (x.DisplayId != null && x.DisplayId.Timings.Contains(a))
                {
                    step = x.DisplayId.IsV2 ? 1000 : 10000;
                    kind = x.DisplayId.IsV2 ? "type7" : "type1";
                }
            long total = (long)a.HTotal * a.VTotal;
            string text = a.Text + " in " + kind + " for a native " + rate.ToString("R", System.Globalization.CultureInfo.InvariantCulture);
            if (a.ClockHz % step != 0) return "the clock is not a multiple of " + step + " Hz: " + text;
            if (a.Hz < rate) return "the rate is under the native one: " + a.Hz.ToString("R", System.Globalization.CultureInfo.InvariantCulture) + ", " + text;
            if ((double)(a.ClockHz - step) / total >= rate) return "a clock one step lower would do: " + text;
            return null;
        }

        // 4ead73a: a resolution made with the creator had its clock rounded down (twice for a DTD or a DisplayID Type I
        // timing), so its rate was a hair under the native mode's and Windows listed 239 Hz next to 240. Now: the lowest
        // clock its format can store at which the rate is not below the native one.
        public static void PropEsAddedRateIsNeverUnderTheNativeOne()
        {
            var went = new Dictionary<string, int>();
            Prop.ForAll("EDID: a resolution that is added has the lowest storable clock that is not under the native rate",
                g => PropEsAnAdd(g, 1),
                a =>
                {
                    var before = Edid.Parse(a.Sample.Bytes);
                    var rates = Edid.NativeRates(before);
                    int[] s = a.Sizes[0];
                    double rate = rates[s[2] % rates.Count];
                    string where, kind;
                    byte[] r = Edid.AddResolution(a.Sample.Bytes, s[0], s[1], s[3] == 1 ? Math.Round(rate) : rate, out where);
                    if (r == null) return null;   // refused: the next check is about those
                    var after = Edid.Parse(r);
                    if (after == null) return "the result doesn't parse";
                    string wrong = PropEsAddedWrong(before, after, s[0], s[1], rate, out kind);
                    if (wrong != null) return wrong + " (" + where + ")";
                    int n;
                    went.TryGetValue(kind, out n);
                    went[kind] = n + 1;
                    return null;
                }, a => a.Show(), Math.Max(Prop.Cases, 300));
            foreach (string kind in new[] { "base", "cta", "type1", "type7" })
                Run.True(went.ContainsKey(kind), "… and the inputs reached a timing in " + kind + " (" + (went.ContainsKey(kind) ? went[kind] : 0) + " times)");
        }

        // 4ead73a, the arithmetic itself: for any totals, rate and clock step, WithRateAtLeast gives a multiple of the
        // step at which the rate is not under the one asked for, and one step less would be under it.
        public static void PropEsClockForARateAtLeast()
        {
            Prop.ForAll("EDID: WithRateAtLeast gives the lowest multiple of the step that reaches the rate",
                g => new[] { g.Int(320, 8000), g.Int(40, 600), g.Int(200, 4400), g.Int(4, 300), g.Pick(1000, 10000, 250000), g.Int(0, 3), g.Int(0, 1000000) },
                v =>
                {
                    double hz = v[5] == 0 ? PropEsWholeRate(v[6]) : v[5] == 1 ? 24 + v[6] / 1000000.0 * 476 : v[5] == 2 ? Math.Round(24 + v[6] / 1000000.0 * 476) : PropEsRates[v[6] % PropEsRates.Length];
                    var t = new Edid.Timing { Width = v[0], HFront = 8, HSync = 32, HBack = v[1], Height = v[2], VFront = 1, VSync = 8, VBack = v[3], ClockHz = 1 };
                    var c = Edid.WithRateAtLeast(t, hz, v[4]);
                    if (c == null) return "nothing worked out";
                    long total = (long)t.HTotal * t.VTotal;
                    if (c.HTotal != t.HTotal || c.VTotal != t.VTotal || c.Width != t.Width || c.Height != t.Height) return "more than the clock changed";
                    if (c.ClockHz <= 0 || c.ClockHz % v[4] != 0) return "the clock " + c.ClockHz + " is not a multiple of the step";
                    if (c.Hz < hz) return c.Hz.ToString("R") + " Hz is under " + hz.ToString("R");
                    if (c.ClockHz > v[4] && (double)(c.ClockHz - v[4]) / total >= hz) return "one step less (" + (c.ClockHz - v[4]) + ") would reach " + hz.ToString("R") + " too";
                    return null;
                });
        }

        /// <summary>A rate that is a whole number of 1 kHz steps for some totals: the case where rounding has nothing to do.</summary>
        static double PropEsWholeRate(int n) { return 30 + n % 331; }

        // ed714d3: what the engine promises about anything it returns, at every step of a row of additions: checksums and
        // lengths add up, at most four blocks, the native mode, the name, the range limits and the serial are untouched,
        // every timing that was there still is, a CTA-861 block keeps two bytes unused, the input array is never changed,
        // and a size above native or a mode that is there already is refused.
        public static void PropEsAddKeepsTheEdidSound()
        {
            int added = 0, full = 0;
            Prop.ForAll("EDID: after any row of additions the EDID is sound and nothing that was there has changed",
                g => PropEsAnAdd(g, 12),
                a =>
                {
                    byte[] cur = a.Sample.Bytes;
                    string bad = PropEsUnsound(cur);
                    if (bad != null) return "the made-up EDID itself: " + bad;
                    foreach (int[] s in a.Sizes)
                    {
                        var before = Edid.Parse(cur);
                        var rates = Edid.NativeRates(before);
                        double rate = rates[s[2] % rates.Count];
                        string what = s[0] + "x" + s[1] + ": ", where, kind;
                        byte[] kept = (byte[])cur.Clone();
                        byte[] r = Edid.AddResolution(cur, s[0], s[1], rate, out where);
                        if (!cur.SequenceEqual(kept)) return what + "the input array was changed";
                        if (string.IsNullOrEmpty(where)) return what + "no word on where it went or why not";
                        bool above = s[0] > before.Native.Width || s[1] > before.Native.Height;
                        if (r == null)
                        {
                            if (where.Contains("full")) full++;
                            continue;
                        }
                        if (above) return what + "a size above native was added";
                        if ((bad = PropEsUnsound(r)) != null) return what + bad + " (" + where + ")";
                        if (r.Length < cur.Length) return what + "the EDID shrank";
                        var after = Edid.Parse(r);
                        if ((bad = PropEsAddedWrong(before, after, s[0], s[1], rate, out kind)) != null) return what + bad;

                        // The base block: only a descriptor that was unused may differ (and the checksum, and byte 126 when a block was added).
                        for (int i = 0; i < 126; i++)
                        {
                            if (r[i] == cur[i]) continue;
                            int d = i < 54 ? -1 : (i - 54) / 18;
                            if (d < 1 || before.Descriptors[d].Kind != Edid.DescriptorKind.Dummy) return what + "byte " + i + " of the base block changed (" + where + ")";
                        }
                        int changed = 0;
                        for (int b = 0; b < before.BlockCount; b++)
                            if (!r.Skip(b * 128).Take(128).SequenceEqual(cur.Skip(b * 128).Take(128))) changed++;
                        if (changed > (r.Length > cur.Length ? 2 : 1)) return what + changed + " blocks changed (" + where + ")";
                        for (int x = 0; x < before.Extensions.Count; x++)
                        {
                            var was = before.Extensions[x].Cta;
                            var now = after.Extensions[x].Cta;
                            if (was != null && now != null && now.Timings.Count > was.Timings.Count && now.FreeBytes < Edid.CtaPadding)
                                return what + "the CTA-861 block is left with " + now.FreeBytes + " unused byte(s)";
                        }
                        string again;
                        if (Edid.AddResolution(r, s[0], s[1], rate, out again) != null) return what + "the same mode was added a second time";
                        cur = r;
                        added++;
                    }
                    return null;
                }, a => a.Show());
            Run.True(added > 0 && full > 0, "… and the inputs both added modes (" + added + ") and ran into a full EDID (" + full + ")");
        }

        static Edid.Timing PropEsTiming(Gen g, bool wide)
        {
            // Mostly within the fields' ranges, with each limit and the first value past it among them.
            int size = wide ? 65536 : 4095, porch = wide ? 32768 : 1023, lines = wide ? 32768 : 63, sync = wide ? 65536 : 1023, vsync = wide ? 65536 : 63;
            var t = new Edid.Timing();
            t.Width = PropEsField(g, 1, size);
            t.Height = PropEsField(g, 1, size);
            t.HFront = PropEsField(g, wide ? 1 : 0, Math.Min(porch, 2000));
            t.HSync = PropEsField(g, 1, Math.Min(sync, 1023));
            t.HBack = PropEsField(g, 0, 1500);
            t.VFront = PropEsField(g, wide ? 1 : 0, Math.Min(lines, 300));
            t.VSync = PropEsField(g, 1, Math.Min(vsync, 63));
            t.VBack = PropEsField(g, 0, 1500);
            t.HPositive = g.Bool();
            t.VPositive = g.Bool();
            t.Preferred = wide && g.Bool();
            t.Interlaced = g.OneIn(40);
            return t;
        }

        static int PropEsField(Gen g, int lo, int hi)
        {
            int k = g.Int(0, 19);
            return k == 0 ? lo : k == 1 ? hi : k == 2 ? hi + 1 : k == 3 ? lo - 1 : g.Int(lo, hi);
        }

        // ed714d3: a DTD is 12-bit sizes, 10- and 6-bit porches and a 16-bit clock. Whatever EncodeDtd accepts reads back
        // as the same timing; what doesn't fit (a clock above 655.35 MHz, for one) is refused, never cut to fit.
        public static void PropEsDtdRoundTrips()
        {
            int fit = 0;
            Prop.ForAll("EDID: a timing a DTD takes reads back the same, and one it can't hold is refused",
                g =>
                {
                    var t = PropEsTiming(g, false);
                    t.ClockHz = g.OneIn(10) ? g.Int(1, 70000) * 9973L : g.Int(1, g.OneIn(8) ? 70000 : 65535) * 10000L;
                    t.WidthMm = PropEsField(g, 0, 4095);
                    t.HeightMm = PropEsField(g, 0, 4095);
                    return t;
                },
                t =>
                {
                    byte[] b = Edid.EncodeDtd(t);
                    if (b == null) return Edid.FitsDtd(t) ? "a timing that fits was refused" : null;
                    fit++;
                    if (b.Length != 18) return "a DTD of " + b.Length + " bytes";
                    var padded = new byte[5].Concat(b).Concat(new byte[3]).ToArray();
                    var back = Edid.DecodeDtd(padded, 5);
                    if (!back.SameTiming(t)) return "it reads back as " + back.Text + " " + PropEsBlanking(back);
                    if (back.WidthMm != t.WidthMm || back.HeightMm != t.HeightMm) return "the image size reads back as " + back.WidthMm + " × " + back.HeightMm + " mm";
                    if (t.ClockHz > Edid.MaxDtdClock) return "a clock above 655.35 MHz went into a DTD";
                    return null;
                }, t => t.Text + " " + PropEsBlanking(t) + ", " + t.WidthMm + "×" + t.HeightMm + " mm");
            Run.True(fit >= Prop.Cases / 4, "… and enough of the made-up timings fit a DTD (" + fit + ")");
        }

        static string PropEsBlanking(Edid.Timing t)
        {
            return "h " + t.HFront + "/" + t.HSync + "/" + t.HBack + (t.HPositive ? "+" : "-") + " v " + t.VFront + "/" + t.VSync + "/" + t.VBack + (t.VPositive ? "+" : "-")
                + (t.Interlaced ? " interlaced" : "") + (t.Preferred ? " preferred" : "") + " clock " + t.ClockHz;
        }

        // ed714d3: the same for DisplayID's 20-byte timings, Type I (clock in 10 kHz) and Type VII (1 kHz).
        public static void PropEsDisplayIdTimingRoundTrips()
        {
            int fit = 0;
            Prop.ForAll("EDID: a timing a DisplayID block takes reads back the same, and one it can't hold is refused",
                g =>
                {
                    var t = PropEsTiming(g, true);
                    t.VPositive ^= g.Bool();
                    long unit = g.Bool() ? 1000 : 10000;
                    t.ClockHz = g.OneIn(10) ? g.Int(1, 2000000) * 997L : (long)g.Int(1, g.OneIn(8) ? 0x1000400 : 0x1000000) * unit;
                    t.Source = unit == 1000 ? "VII" : "I";   // carries the type to the check
                    return t;
                },
                t =>
                {
                    bool vii = t.Source == "VII";
                    byte[] b = Edid.EncodeDisplayIdTiming(t, vii);
                    if (b == null) return Edid.FitsDisplayId(t, vii) ? "a timing that fits was refused" : null;
                    fit++;
                    if (b.Length != 20) return "a timing of " + b.Length + " bytes";
                    var back = Edid.DecodeDisplayIdTiming(new byte[7].Concat(b).ToArray(), 7, vii);
                    if (!back.SameTiming(t)) return "it reads back as " + back.Text + " " + PropEsBlanking(back);
                    if (back.Preferred != t.Preferred) return "the preferred flag reads back as " + back.Preferred;
                    return null;
                }, t => "Type " + t.Source + ": " + t.Text + " " + PropEsBlanking(t));
            Run.True(fit >= Prop.Cases / 4, "… and enough of the made-up timings fit (" + fit + ")");
        }

        /// <summary>Bytes that are no EDID, or a sample cut short or with bytes changed – with the checksums put right again or not.</summary>
        static byte[] PropEsBrokenEdid(Gen g)
        {
            int kind = g.Int(0, 5);
            if (kind == 0) return g.Bytes(0, 600);
            byte[] e = kind == 1 ? g.Bytes(128, 520) : (byte[])PropEsAnEdid(g).Bytes.Clone();
            if (kind == 1)
            {
                byte[] header = { 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00 };
                Array.Copy(header, e, 8);
                e[126] = (byte)g.Int(0, 4);
            }
            if (kind == 2) return e.Take(g.Int(0, e.Length)).ToArray();
            if (kind >= 3)
            {
                int n = g.Int(1, kind == 5 ? 40 : 4);
                for (int i = 0; i < n; i++) e[g.Int(8, e.Length - 1)] = (byte)g.Int(0, 255);
            }
            if (kind != 3)   // put the checksums right, so the reader gets past them and into the blocks
            {
                for (int b = 1; (b + 1) * 128 <= e.Length; b++)
                    if (e[b * 128] == 0x70 && e[b * 128 + 2] <= Edid.DisplayIdRoom && g.Bool())
                        e[b * 128 + 5 + e[b * 128 + 2]] = Edid.Checksum(e, b * 128 + 1, e[b * 128 + 2] + 5);
                for (int b = 0; (b + 1) * 128 <= e.Length; b++) Edid.FixBlock(e, b);
            }
            return e;
        }

        // ed714d3: whatever the bytes are – noise, a sample cut short, a sample with bytes changed and its checksums put
        // right – the reader says an EDID or not an EDID and never throws; and if AddResolution takes it as a base, what
        // comes out still adds up and the input is as it was.
        public static void PropEsParseNeverThrows()
        {
            int parsed = 0, addedTo = 0;
            Prop.ForAll("EDID: any bytes are read or refused, never thrown on, and a base that is taken gives a sound result",
                g => PropEsBrokenEdid(g),
                e =>
                {
                    byte[] kept = (byte[])e.Clone();
                    string error, where;
                    var p = Edid.Parse(e, out error);
                    if ((p == null) == (error == null)) return "Parse gave " + (p == null ? "nothing and no reason" : "an EDID and an error");
                    if (Edid.Describe(e) == null) return "Describe gave nothing";
                    if (p == null)
                        return Edid.AddResolution(e, 1920, 1080, 60, out where) == null && !string.IsNullOrEmpty(where) && e.SequenceEqual(kept) ? null : "an EDID that can't be read was added to";
                    parsed++;
                    if (p.Bytes.Length != p.BlockCount * 128 || p.Extensions.Count != p.BlockCount - 1) return "the blocks don't match the count";
                    var rates = Edid.NativeRates(p);
                    foreach (double hz in rates.Concat(new[] { 60.0 }))
                        foreach (int[] s in new[] { new[] { 1920, 1080 }, new[] { 1280, 960 }, new[] { 801, 601 } })
                        {
                            byte[] r = Edid.AddResolution(e, s[0], s[1], hz, out where);
                            if (!e.SequenceEqual(kept)) return "the input array was changed";
                            if (string.IsNullOrEmpty(where)) return "no word on where it went or why not";
                            if (r == null) continue;
                            addedTo++;
                            if (r.Length != (r[126] + 1) * 128 || r.Length / 128 > Edid.MaxBlocks) return "the result's length is off (" + where + ")";
                            for (int b = 0; b * 128 < r.Length; b++)
                                if (!Edid.BlockChecksumOk(r, b)) return "the result's block " + b + " has a wrong checksum (" + where + ")";
                            var after = Edid.Parse(r);
                            if (after == null) return "the result doesn't parse (" + where + ")";
                            if (!after.Timings.Any(t => t.Width == s[0] && t.Height == s[1])) return "the result doesn't have the mode (" + where + ")";
                        }
                    return null;
                });
            Run.True(parsed >= Prop.Cases / 8 && addedTo > 0, "… and enough of the broken EDIDs still parsed (" + parsed + ") and took a mode (" + addedTo + ")");
        }

        // ed714d3: the size for a diagonal is never larger than native, has even sides, keeps the shape within 0.5 % and
        // fits the diagonal asked for; a longer diagonal never gives a narrower size; the panel's own diagonal and shape
        // give the native size.
        public static void PropEsSizeForADiagonal()
        {
            Prop.ForAll("EDID: the size for a diagonal fits it, fits the panel, keeps the shape and grows with the diagonal",
                g =>
                {
                    bool real = g.Bool();
                    int w = real ? 8 * g.Int(100, 640) : g.Int(640, 5120), h = real ? 2 * g.Int(240, 1440) : g.Int(480, 2880);
                    int[] shape = g.OneIn(3) ? new[] { w, h } : g.Pick(PropEsShapes);
                    double panel = g.Double(10, 60), a = g.Double(0.3, 1.25), b = g.Double(0.3, 1.25);
                    return new[] { w, h, shape[0], shape[1], panel, panel * Math.Min(a, b), panel * Math.Max(a, b), real ? 1 : 0 };
                },
                v =>
                {
                    int nw = (int)v[0], nh = (int)v[1], aw = (int)v[2], ah = (int)v[3];
                    double panel = v[4], aspect = (double)aw / ah, nativeDiagonal = Math.Sqrt((double)nw * nw + (double)nh * nh);
                    Edid.Size small = Edid.SizeFor(nw, nh, panel, v[5], aw, ah), large = Edid.SizeFor(nw, nh, panel, v[6], aw, ah);
                    foreach (var pair in new[] { new KeyValuePair<double, Edid.Size>(v[5], small), new KeyValuePair<double, Edid.Size>(v[6], large) })
                    {
                        var s = pair.Value;
                        if (s == null) continue;
                        string what = PropEsSizeText(s) + " for " + Prop.Show(pair.Key) + "″: ";
                        if (s.Width <= 0 || s.Height <= 0 || s.Width > nw || s.Height > nh) return what + "not within the panel";
                        if (s.Width % 2 != 0 || s.Height % 2 != 0) return what + "an odd side";
                        if (Math.Abs((double)s.Width / s.Height - aspect) > aspect * 0.005 + 1e-9) return what + "not the shape";
                        double diagonal = Math.Sqrt((double)s.Width * s.Width + (double)s.Height * s.Height);
                        if (diagonal > nativeDiagonal * Math.Min(1, pair.Key / panel) + 1e-6) return what + "longer than the diagonal asked for";
                        if (Math.Abs(s.Inches - panel * diagonal / nativeDiagonal) > 1e-6 || Math.Abs(s.Percent - 100 * diagonal / nativeDiagonal) > 1e-6) return what + "its inches or percent are not its own";
                    }
                    if (small != null && large == null) return "a size for " + Prop.Show(v[5]) + "″ but none for " + Prop.Show(v[6]) + "″";
                    if (small != null && small.Width % 8 == 0 && large.Width < small.Width)
                        return PropEsSizeText(small) + " for " + Prop.Show(v[5]) + "″ but the narrower " + PropEsSizeText(large) + " for " + Prop.Show(v[6]) + "″";
                    if (v[7] == 1)
                    {
                        var whole = Edid.SizeFor(nw, nh, panel, panel, nw, nh);
                        if (whole == null || whole.Width != nw || whole.Height != nh) return "the panel's own diagonal gives " + PropEsSizeText(whole) + ", not native";
                        whole = Edid.SizeFor(nw, nh, panel, panel * 1.5, nw, nh);
                        if (whole == null || whole.Width != nw || whole.Height != nh) return "a diagonal beyond the panel's gives " + PropEsSizeText(whole) + ", not native";
                    }
                    return null;
                },
                v => (int)v[0] + "x" + (int)v[1] + " panel of " + Prop.Show(v[4]) + "″, shape " + (int)v[2] + ":" + (int)v[3] + ", for " + Prop.Show(v[5]) + "″ and " + Prop.Show(v[6]) + "″");
        }

        static string PropEsSizeText(Edid.Size s) { return s == null ? "nothing" : s.Width + "x" + s.Height; }

        // ---- the creator: Apply and Undo against a made-up registry ----

        /// <summary>Everything the made-up registry holds for the monitor, as text: two states are the same when this is.</summary>
        static string PropEsState(FakeRegistry reg)
        {
            var m = reg.Keys[AsusKey];
            return (m.OverrideExisted ? "override" : "no override") + PropEsValues(m.Values) + " | EDID " + (m.Edid == null ? "none" : BitConverter.ToString(m.Edid));
        }

        static string PropEsValues(IEnumerable<Creator.Value> values)
        {
            return string.Concat(values.OrderBy(v => v.Name, StringComparer.Ordinal).Select(v => " | " + Prop.Quote(v.Name) + "=" + BitConverter.ToString(v.Data)).ToArray());
        }

        /// <summary>A request for w × h at the base's native rate, made over what the registry holds now (a made-up hash if that can't be a base).</summary>
        static Creator.Request PropEsRequest(FakeRegistry reg, string dir, int w, int h)
        {
            bool fromOverride;
            string error;
            byte[] b = Creator.ChooseBase(reg.Read(AsusKey), out fromOverride, out error);
            return new Creator.Request
            {
                Display = AsusPath, Name = "PG27AQN", Width = w, Height = h, Hz = b == null ? 60 : NativeRate(b),
                BaseHash = b == null ? Creator.BaseHash(new byte[0], false) : Creator.BaseHash(b, fromOverride), CruFolder = "C:/Tools/CRU", Dir = dir
            };
        }

        sealed class PropEsRun
        {
            public PropEsSample Edid, Over;
            public int Start;                                 // 0 no override, 1 an empty key, 2 the user's own override, 3 one that can't be read
            public List<Creator.Value> Unreadable;
            public string Why;
            public List<int[]> Steps = new List<int[]>();     // size factor, kind
            public bool UndoRestartFails;
            public const int Normal = 0, Stale = 4, FailWrite = 5, FailTwice = 6, NoRestart = 7, BadRate = 8;

            public FakeRegistry Registry()
            {
                var reg = new FakeRegistry();
                var m = new Creator.Monitor { Edid = (byte[])Edid.Bytes.Clone() };
                if (Start >= 1) m.OverrideExisted = true;
                if (Start == 2) m.Values = Creator.OverrideValues(Over.Bytes);
                if (Start == 3) foreach (var v in Unreadable) m.Values.Add(new Creator.Value { Name = v.Name, Data = (byte[])v.Data.Clone() });
                reg.Keys[AsusKey] = m;
                return reg;
            }

            public string Show()
            {
                string[] kinds = { "add", "add", "add", "add", "stale request", "write fails", "write fails twice", "restart fails", "a rate it hasn't" };
                return Edid.What + (Start == 0 ? ", no override" : Start == 1 ? ", an empty override key" : Start == 2 ? ", the user's override (" + Over.What + ")" : ", an unreadable override (" + Why + ")")
                    + ": " + string.Join(", ", Steps.Select(s => kinds[s[1]] + " " + 32 * s[0] + "x" + 18 * s[0]).ToArray()) + (UndoRestartFails ? ", undo without a restart" : ", undo");
            }
        }

        static PropEsRun PropEsARun(Gen g)
        {
            var run = new PropEsRun { Edid = PropEsAnEdid(g), Start = g.Int(0, 3), UndoRestartFails = g.OneIn(5) };
            if (run.Start == 2) run.Over = PropEsAnEdid(g);
            if (run.Start == 3)
            {
                run.Unreadable = Creator.OverrideValues(PropEsAnEdid(g).Bytes);
                switch (g.Int(0, 4))
                {
                    case 0:
                        var v = run.Unreadable[g.Int(0, run.Unreadable.Count - 1)];
                        v.Data[g.Int(0, 127)] ^= (byte)g.Int(1, 255);
                        run.Why = "a byte of block " + v.Name + " changed";
                        break;
                    case 1:
                        run.Unreadable.Add(new Creator.Value { Name = g.Pick("x", "01", "EDID", "", "1.0"), Data = new byte[128] });
                        run.Why = "a value that is no block";
                        break;
                    case 2:
                        run.Unreadable[0].Data = run.Unreadable[0].Data.Take(g.Int(0, 127)).ToArray();
                        run.Why = "a short block";
                        break;
                    case 3:
                        run.Unreadable.RemoveAt(0);
                        run.Why = "no block 0";
                        break;
                    default:
                        run.Unreadable = new List<Creator.Value> { new Creator.Value { Name = "0", Data = g.Bytes(128, 128) } };
                        while (run.Unreadable[0].Data.Length < 128) run.Unreadable[0].Data = run.Unreadable[0].Data.Concat(new byte[1]).ToArray();
                        run.Why = "noise";
                        break;
                }
            }
            int n = Math.Max(1, g.Sized(1, 5));
            for (int i = 0; i < n; i++) run.Steps.Add(new[] { g.Int(20, 80), g.Int(0, 8) });
            return run;
        }

        // a916e94, the creator's safety rules as one rule: on any registry state (no override, the user's own, one that
        // can't be read) and for any row of additions – ones that go through, stale requests, writes that fail, restarts
        // that fail – every refusal leaves the registry exactly as it was, an unreadable override is never written
        // over, the backup is there before the first write and keeps holding the state from before it, and Undo puts
        // exactly that state back.
        public static void PropEsUndoRestoresTheRegistry()
        {
            string dir = TempDir(), log = SwitchLog.LogFile, errors = Guard.LogFile;
            SwitchLog.LogFile = Path.Combine(dir, "display.log");
            int n = 0, wrote = 0;
            try
            {
                Prop.ForAll("creator: whatever is added and whatever fails, Undo puts the registry back exactly as it was before the first write",
                    g => PropEsARun(g),
                    run =>
                    {
                        string home = Path.Combine(dir, "run" + n++), file = Creator.BackupFile(home, AsusPath);
                        var reg = run.Registry();
                        string initial = PropEsState(reg), initialValues = PropEsValues(reg.Keys[AsusKey].Values), error;
                        bool existed = reg.Keys[AsusKey].OverrideExisted, backedUp = false;
                        int restarts = 0;
                        foreach (int[] step in run.Steps)
                        {
                            int kind = step[1], w = 32 * step[0], h = 18 * step[0];
                            string what = "adding " + w + "x" + h + ": ", before = PropEsState(reg);
                            var r = PropEsRequest(reg, home, w, h);
                            bool hadBase = r.BaseHash != Creator.BaseHash(new byte[0], false);
                            if (kind == PropEsRun.Stale) r.BaseHash = Creator.BytesHash(Encoding.ASCII.GetBytes(r.BaseHash));
                            if (kind == PropEsRun.BadRate) r.Hz = 77.7;
                            reg.FailWrites = kind == PropEsRun.FailWrite ? 1 : kind == PropEsRun.FailTwice ? 2 : 0;
                            int writes = reg.Writes, removes = reg.Removes, restarted = restarts;
                            var res = Creator.Apply(r, reg, () => { restarts++; return kind == PropEsRun.NoRestart ? "it didn't run" : null; }, CreatorNow);
                            bool failedWrite = reg.FailWrites < (kind == PropEsRun.FailWrite ? 1 : kind == PropEsRun.FailTwice ? 2 : 0);
                            reg.FailWrites = 0;
                            string after = PropEsState(reg);
                            bool done = res.Code == Creator.Ok || res.Code == Creator.RestartFailed;

                            if (res.Code == Creator.BackupFailed || res.Code == Creator.Crashed || res.Code == Creator.BadRequest) return what + "code " + res.Code + ": " + res.Message;
                            if (!done && kind != PropEsRun.FailTwice && after != before) return what + "refused with code " + res.Code + ", yet the registry changed";
                            if (!done && restarts != restarted) return what + "refused, yet the driver was restarted";
                            if ((run.Start == 3 || !hadBase) && (res.Code != Creator.CantAdd || reg.Writes != writes || reg.Removes != removes || after != before))
                                return what + "an override that can't be read was not left alone (code " + res.Code + ")";
                            if (hadBase && kind == PropEsRun.Stale && (res.Code != Creator.Changed || reg.Writes != writes || reg.Removes != removes)) return what + "a stale request got code " + res.Code;
                            if (hadBase && kind == PropEsRun.BadRate && res.Code != Creator.CantAdd) return what + "a rate the display hasn't got code " + res.Code;
                            if (failedWrite && res.Code != Creator.WriteFailed) return what + "a write that failed got code " + res.Code;
                            if (kind == PropEsRun.NoRestart && done && res.Code != Creator.RestartFailed) return what + "a restart that failed got code " + res.Code;
                            if (done)
                            {
                                wrote++;
                                var now = reg.Read(AsusKey);
                                byte[] written = Creator.OverrideBytes(now.Values, out error);
                                if (!now.OverrideExisted || written == null || PropEsUnsound(written) != null) return what + "what was written is not a sound EDID";
                                if (EdidFind(written, w, h, r.Hz) == null) return what + "what was written doesn't have the mode";
                                if (!File.Exists(file)) return what + "written without a backup";
                            }
                            if (reg.Writes != writes && !File.Exists(file)) return what + "the registry was written before there was a backup";
                            if (backedUp && !File.Exists(file)) return what + "the backup is gone";
                            if (File.Exists(file))
                            {
                                backedUp = true;
                                var backup = Creator.ParseBackup(File.ReadAllText(file), out error);
                                if (backup == null) return what + "the backup can't be read: " + error;
                                if (backup.Existed != existed || PropEsValues(backup.Values) != initialValues) return what + "the backup no longer holds the state before the first write";
                                if (done && backup.Written != Creator.BytesHash(Creator.OverrideBytes(reg.Read(AsusKey).Values, out error))) return what + "the backup doesn't note what was written last";
                            }
                        }

                        var undo = Creator.Undo(new Creator.Request { Undo = true, Display = AsusPath, Name = "PG27AQN", CruFolder = "C:/Tools/CRU", Dir = home }, reg,
                            () => run.UndoRestartFails ? "it didn't run" : null);
                        if (PropEsState(reg) != initial) return "after Undo (code " + undo.Code + ") the registry is not as it was at the start";
                        if (backedUp && undo.Code != (run.UndoRestartFails ? Creator.RestartFailed : Creator.Ok)) return "Undo with a backup got code " + undo.Code + ": " + undo.Message;
                        if (!backedUp && undo.Code != Creator.NoBackup) return "Undo without a backup got code " + undo.Code;
                        if (File.Exists(file)) return "the backup is still there after Undo";
                        if (Creator.Undo(new Creator.Request { Undo = true, Display = AsusPath, Dir = home }, reg, () => null).Code != Creator.NoBackup || PropEsState(reg) != initial)
                            return "a second Undo did something";
                        return null;
                    }, run => run.Show(), 80);
                Run.True(wrote >= 20, "… and enough of the additions went through (" + wrote + ")");
            }
            finally
            {
                SwitchLog.LogFile = log;
                Guard.LogFile = errors;
                Clean(dir);
            }
        }

        // a916e94, the hash guard: if what the registry holds is not what the user was shown – any byte of the EDID or of
        // the override, an override that appeared or went – nothing is written, no backup is made and the driver is left
        // alone. (CreatorHashGuard has six such changes by name; this is any byte.)
        public static void PropEsApplyRefusesAChangedBase()
        {
            string dir = TempDir(), log = SwitchLog.LogFile, errors = Guard.LogFile;
            SwitchLog.LogFile = Path.Combine(dir, "display.log");
            int n = 0;
            try
            {
                Prop.ForAll("creator: a request made for another EDID or override than the registry holds now writes nothing",
                    g => new object[] { PropEsAnEdid(g), g.Bool() ? PropEsAnEdid(g) : null, g.Int(0, 5), g.Int(0, 1000000), g.Int(1, 255), g.Int(20, 79) },
                    v =>
                    {
                        var edid = (PropEsSample)v[0];
                        var over = (PropEsSample)v[1];
                        int change = (int)v[2], at = (int)v[3], bits = (int)v[4], k = (int)v[5];
                        string home = Path.Combine(dir, "guard" + n++);
                        var shown = RegistryWith(edid.Bytes, over == null ? null : over.Bytes);
                        var r = PropEsRequest(shown, home, 32 * k, 18 * k);

                        // What the registry holds by the time the request is carried out.
                        byte[] e = (byte[])edid.Bytes.Clone(), o = over == null ? null : (byte[])over.Bytes.Clone();
                        byte[] target = o ?? e;
                        int pos = at % target.Length;
                        if (pos % 128 == 127) pos--;
                        if (change <= 1) target[pos] ^= (byte)bits;                              // a byte changed …
                        if (change == 1) Edid.FixBlock(target, pos / 128);                       // … in an edit that is an EDID again
                        if (change == 2) { if (o == null) o = (byte[])e.Clone(); else o = null; }   // an override appeared (with the EDID's own bytes), or went
                        if (change == 3) { if (o == null) o = PropEsCtaFree(15 + at % 10); else e[pos % e.Length] ^= (byte)bits; }   // another override; or the EDID under an override, which doesn't count
                        if (change == 4) target = null;                                           // nothing: the request holds
                        if (change == 5) { if (o == null) e = e.Concat(new byte[128]).ToArray(); else target = null; }   // bytes after the EDID's blocks don't count either
                        var reg = RegistryWith(e, o);
                        bool same = PropEsRequest(reg, home, 32 * k, 18 * k).BaseHash == r.BaseHash;
                        bool mustDiffer = change <= 2 || (change == 3 && over == null);
                        if (mustDiffer && same) return "the changed registry gives the same hash";
                        if (!mustDiffer && !same) return "an unchanged base gives another hash";

                        string before = PropEsState(reg);
                        int restarts = 0;
                        var res = Creator.Apply(r, reg, () => { restarts++; return null; }, CreatorNow);
                        if (same) return res.Code == Creator.Ok || res.Code == Creator.CantAdd ? null : "the same base as shown got code " + res.Code;
                        if (res.Code != Creator.Changed && res.Code != Creator.CantAdd) return "code " + res.Code + ": " + res.Message;
                        bool readable = Edid.Parse(o ?? e) != null;
                        if (readable && res.Code != Creator.Changed) return "a changed base that still reads got code " + res.Code + ", not “changed”";
                        if (PropEsState(reg) != before || reg.Writes != 0 || reg.Removes != 0) return "the registry was written";
                        if (File.Exists(Creator.BackupFile(home, AsusPath))) return "a backup was made for a write that didn't happen";
                        if (restarts != 0) return "the driver was restarted";
                        return null;
                    },
                    v => ((PropEsSample)v[0]).What + (v[1] == null ? "" : " under an override (" + ((PropEsSample)v[1]).What + ")") + ", change " + v[2] + " at " + v[3] + " xor " + v[4] + ", adding " + 32 * (int)v[5] + "x" + 18 * (int)v[5],
                    80);
            }
            finally
            {
                SwitchLog.LogFile = log;
                Guard.LogFile = errors;
                Clean(dir);
            }
        }

        // a916e94: EDID_OVERRIDE's values make an EDID only as blocks "0", "1", … of 128 bytes each, in whatever order
        // the registry lists them; anything else is no EDID, with the reason, and is what Apply never writes over.
        public static void PropEsOverrideValues()
        {
            Prop.ForAll("creator: an override's values make the EDID they were written from in any order, and nothing when one is off",
                g =>
                {
                    var blocks = g.List(1, 12, x => x.Bytes(128, 128)).Select(b => b.Length == 128 ? b : b.Concat(new byte[128 - b.Length]).ToArray()).ToList();
                    if (blocks.Count == 0) blocks.Add(new byte[128]);
                    return new object[] { blocks, g.Int(0, 6), g.Int(0, 1000), g.Next() };
                },
                v =>
                {
                    var blocks = (List<byte[]>)v[0];
                    int fault = (int)v[1], at = (int)v[2] % blocks.Count;
                    var order = new Gen((ulong)v[3], 1);
                    byte[] all = blocks.SelectMany(b => b).ToArray();
                    string error;
                    var values = order.Shuffle(Creator.OverrideValues(all));
                    byte[] back = Creator.OverrideBytes(values, out error);
                    if (back == null || error != null || !back.SequenceEqual(all)) return "the values don't make the EDID again: " + error;
                    if (values.Count != blocks.Count || values.Any(x => x.Data.Length != 128)) return "not one value of 128 bytes per block";

                    var named = values.First(x => x.Name == at.ToString());
                    if (fault == 0) named.Data = named.Data.Take(order.Int(0, 127)).ToArray();
                    else if (fault == 1) named.Data = named.Data.Concat(new byte[order.Int(1, 128)]).ToArray();
                    else if (fault == 2) named.Name = order.Pick("", "x", "0" + at, "-1", " " + at, at + " ", "0x" + at, "1234", at + ".0");
                    else if (fault == 3) named.Name = (blocks.Count + order.Int(1, 5)).ToString();   // a gap
                    else if (fault == 4) values.Add(new Creator.Value { Name = named.Name, Data = new byte[128] });   // twice
                    else if (fault == 5) named.Data = null;
                    else values[order.Int(0, values.Count - 1)] = null;
                    return Creator.OverrideBytes(values, out error) == null && !string.IsNullOrEmpty(error) ? null : "values with fault " + fault + " were taken as an EDID";
                });
        }

        const string PropEsLineChars = "abcXYZ 019 =:\t\\/\"'#&{}()-_.,é日";

        static string PropEsLine(Gen g, int min)
        {
            string s = g.Text(PropEsLineChars, min, 30);
            return g.OneIn(10) ? s + g.Pick("\r\n", "\n", "\r") + g.Text(PropEsLineChars, 0, 5) : s;
        }

        static string PropEsOneLine(string s) { return s.Replace("\r", " ").Replace("\n", " "); }

        static string PropEsDisplay(Gen g)
        {
            const string id = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcxyz0123456789&_-.";
            string a = g.Text(id, 1, 12), b = g.Text(id, 1, 20);
            if (a.Trim('.').Length == 0) a = "A" + a;
            if (b.Trim('.').Length == 0) b = "5&" + b;
            return @"\\?\DISPLAY#" + a + "#" + b + "#{" + PropEsHex(g, 8) + "-" + PropEsHex(g, 4) + "-" + PropEsHex(g, 4) + "-" + PropEsHex(g, 4) + "-" + PropEsHex(g, 12) + "}";
        }

        static string PropEsHex(Gen g, int n)
        {
            var sb = new StringBuilder();
            for (int i = 0; i < n; i++) sb.Append((g.Bool() ? "0123456789abcdef" : "0123456789ABCDEF")[g.Int(0, 15)]);
            return sb.ToString();
        }

        // a916e94: the request, the backup and the result travel as files between the app and its elevated copy, and the
        // backup is all there is to undo with: whatever goes in comes out the same (a line break in a value becomes a
        // space, and can't take the next line's place).
        public static void PropEsCreatorFilesRoundTrip()
        {
            Prop.ForAll("creator: a request reads back as it was written",
                g => new Creator.Request
                {
                    Undo = g.OneIn(4), Display = PropEsDisplay(g), Name = PropEsLine(g, 0), Width = g.Int(320, 16384), Height = g.Int(200, 16384),
                    Hz = g.Bool() ? g.Double(1, 1000) : g.Pick(PropEsRates), BaseHash = PropEsHex(g, 64).ToLowerInvariant(), CruFolder = PropEsLine(g, 1) + "x", Dir = PropEsLine(g, 1) + "x"
                },
                r =>
                {
                    string error;
                    var back = Creator.ParseRequest(Creator.Serialize(r), out error);
                    if (back == null) return "it doesn't read back: " + error;
                    if (back.Undo != r.Undo || back.Display != r.Display || back.Name != PropEsOneLine(r.Name) || back.BaseHash != r.BaseHash
                        || back.CruFolder != PropEsOneLine(r.CruFolder) || back.Dir != PropEsOneLine(r.Dir)) return "a field reads back differently";
                    // The rate to 12 digits: .NET Framework's "R" is known to lose the last bit of a few doubles, and
                    // the rate is matched to the display's own again before it is used (Edid.MatchNativeRate).
                    if (!r.Undo && (back.Width != r.Width || back.Height != r.Height || Math.Abs(back.Hz - r.Hz) > r.Hz * 1e-12)) return "the mode reads back as " + back.Width + "x" + back.Height + " at " + back.Hz.ToString("R");
                    return null;
                }, r => Prop.Quote(Creator.Serialize(r)));

            Prop.ForAll("creator: a backup reads back with exactly the values it was written with",
                g =>
                {
                    var b = new Creator.Backup { Display = PropEsDisplay(g), Name = PropEsLine(g, 0), Saved = PropEsLine(g, 0), Existed = !g.OneIn(4), Written = g.Bool() ? null : PropEsHex(g, 64).ToLowerInvariant() };
                    if (b.Existed)
                        b.Values = g.List(0, 5, x => new Creator.Value { Name = x.Text(PropEsLineChars, 0, 12), Data = x.OneIn(3) ? x.Bytes(128, 128) : x.Bytes(0, 300) });
                    return b;
                },
                b =>
                {
                    string error;
                    var back = Creator.ParseBackup(Creator.Serialize(b), out error);
                    if (back == null) return "it doesn't read back: " + error;
                    if (back.Display != b.Display || back.Name != PropEsOneLine(b.Name) || back.Saved != PropEsOneLine(b.Saved) || back.Existed != b.Existed || back.Written != b.Written) return "a field reads back differently";
                    if (back.Values.Count != b.Values.Count) return back.Values.Count + " values read back";
                    for (int i = 0; i < b.Values.Count; i++)
                        if (back.Values[i].Name != b.Values[i].Name || !back.Values[i].Data.SequenceEqual(b.Values[i].Data)) return "value " + i + " (" + Prop.Quote(b.Values[i].Name) + ") reads back differently";
                    return null;
                }, b => Prop.Quote(Creator.Serialize(b)));

            Prop.ForAll("creator: a result reads back as it was written",
                g => new Creator.Result { Code = g.OneIn(5) ? g.Int(int.MinValue, int.MaxValue) : g.Int(0, 101), Message = PropEsLine(g, 0), Where = PropEsLine(g, 0) },
                r =>
                {
                    var back = Creator.ParseResult(Creator.Serialize(r));
                    return back != null && back.Code == r.Code && back.Message == PropEsOneLine(r.Message) && back.Where == PropEsOneLine(r.Where) && back.Ok == (r.Code == 0);
                }, r => Prop.Quote(Creator.Serialize(r)));
        }

        // a916e94: the elevated copy reads a file it is handed, and Settings lists whatever is in the backups folder: a
        // file that is noise, cut short or edited is refused with a reason (or read), and never throws.
        public static void PropEsCreatorFilesSurviveGarbage()
        {
            Prop.ForAll("creator: a request, backup or result file that is noise, cut short or edited never throws",
                g =>
                {
                    string text;
                    switch (g.Int(0, 3))
                    {
                        case 0:
                            text = Creator.Serialize(new Creator.Request { Undo = g.Bool(), Display = PropEsDisplay(g), Name = PropEsLine(g, 0), Width = g.Int(0, 20000), Height = g.Int(0, 20000), Hz = g.Double(0, 1200), BaseHash = PropEsHex(g, 64), CruFolder = PropEsLine(g, 0), Dir = PropEsLine(g, 0) });
                            break;
                        case 1:
                            text = Creator.Serialize(new Creator.Backup { Display = PropEsDisplay(g), Name = PropEsLine(g, 0), Saved = "2026-11-27 12:03:04", Existed = g.Bool(), Values = g.List(0, 3, x => new Creator.Value { Name = x.Text(PropEsLineChars, 0, 5), Data = x.Bytes(0, 40) }) });
                            break;
                        case 2:
                            text = Creator.Serialize(new Creator.Result { Code = g.Int(0, 9), Message = PropEsLine(g, 0), Where = PropEsLine(g, 0) });
                            break;
                        default:
                            text = g.Pick("Display Switch EDID request 1", "Display Switch EDID backup 1", "Display Switch EDID result 1", "") + g.Pick("\r\n", "\n", "") + g.Text(PropEsLineChars + "\r\n\n\n==", 0, 200);
                            break;
                    }
                    int edits = g.Int(0, 4);
                    for (int i = 0; i < edits && text.Length > 0; i++)
                    {
                        int at = g.Int(0, text.Length - 1);
                        switch (g.Int(0, 3))
                        {
                            case 0: text = text.Substring(0, at); break;
                            case 1: text = text.Remove(at, 1); break;
                            case 2: text = text.Insert(at, g.Pick("\n", "=", "\t", "\0", "value=", "existed=no\n", "width=99999999999\n", "hz=NaN\n", "code=x\n", "zz")); break;
                            default: text = text.Substring(0, at) + text.Substring(g.Int(at, text.Length - 1)); break;
                        }
                    }
                    return g.OneIn(50) ? null : text;
                },
                text =>
                {
                    string error;
                    var r = Creator.ParseRequest(text, out error);
                    if ((r == null) == (error == null)) return "ParseRequest gave " + (r == null ? "nothing and no reason" : "a request and an error");
                    if (r != null && (Creator.KeyPath(r.Display) == null || r.Dir.Length == 0 || r.CruFolder.Length == 0)) return "a request that names no monitor or folder was taken";
                    if (r != null && !r.Undo && (r.Width < 320 || r.Height < 200 || !(r.Hz >= 1 && r.Hz <= 1000) || r.BaseHash.Length != 64)) return "a request for a mode that makes no sense was taken";
                    var b = Creator.ParseBackup(text, out error);
                    if ((b == null) == (error == null)) return "ParseBackup gave " + (b == null ? "nothing and no reason" : "a backup and an error");
                    if (b != null && (Creator.KeyPath(b.Display) == null || (!b.Existed && b.Values.Count > 0) || b.Values.Any(x => x.Data == null || x.Name == null))) return "a backup that isn't whole was taken";
                    Creator.ParseResult(text);
                    return null;
                });
        }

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
