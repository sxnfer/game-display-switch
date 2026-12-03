// Property checks: a rule that must hold for every input, tried on a few hundred made-up inputs instead of the one
// or two an example check names. Each property in tests\Prop*.cs is a bug this app once had, turned into the rule
// its fix established, with the commit that fixed it named above the check.
//
// Nothing to install: the generator below is the whole library. Its numbers come from its own arithmetic, not
// System.Random, so a case is the same on .NET Framework, on Mono and on every run; a failure names the property,
// the case and its seed, and prints the smallest failing input found. To try more inputs or other ones:
//   set DS_PROP_CASES=5000     (default 200 per property)
//   set DS_PROP_SEED=12345     (default 0; any other number gives other inputs)

using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Text;

namespace HdrSwitch.Tests
{
    /// <summary>A source of made-up values. <see cref="Size"/> grows from 0 to 1 over a property's cases, so the first
    /// inputs are small ones (short lists, short strings) and a failure tends to show up in a readable one.</summary>
    sealed class Gen
    {
        ulong state;
        public readonly double Size;

        public Gen(ulong seed, double size) { state = seed; Size = size; }

        /// <summary>SplitMix64.</summary>
        public ulong Next()
        {
            unchecked
            {
                ulong z = (state += 0x9E3779B97F4A7C15UL);
                z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9UL;
                z = (z ^ (z >> 27)) * 0x94D049BB133111EBUL;
                return z ^ (z >> 31);
            }
        }

        /// <summary>A whole number from lo to hi, both included.</summary>
        public int Int(int lo, int hi)
        {
            if (hi <= lo) return lo;
            ulong span = (ulong)((long)hi - lo) + 1;
            return (int)(lo + (long)(Next() % span));
        }

        /// <summary>From lo to hi, but no further above lo than the case's size allows: small early, the full range late.</summary>
        public int Sized(int lo, int hi)
        {
            return Int(lo, lo + (int)Math.Ceiling((hi - lo) * Size));
        }

        public bool Bool() { return (Next() & 1) == 1; }

        /// <summary>True about once in n.</summary>
        public bool OneIn(int n) { return Int(1, n) == 1; }

        /// <summary>From lo (included) to hi (excluded).</summary>
        public double Double(double lo, double hi)
        {
            return lo + (hi - lo) * ((Next() >> 11) * (1.0 / 9007199254740992.0));
        }

        public T Pick<T>(params T[] items) { return items[Int(0, items.Length - 1)]; }

        public T Pick<T>(IList<T> items) { return items[Int(0, items.Count - 1)]; }

        /// <summary>A string of min to max characters of the alphabet (fewer early on, see <see cref="Size"/>).</summary>
        public string Text(string alphabet, int min, int max)
        {
            int n = Sized(min, max);
            var sb = new StringBuilder(n);
            for (int i = 0; i < n; i++) sb.Append(alphabet[Int(0, alphabet.Length - 1)]);
            return sb.ToString();
        }

        /// <summary>A list of min to max items (fewer early on).</summary>
        public List<T> List<T>(int min, int max, Func<Gen, T> item)
        {
            int n = Sized(min, max);
            var list = new List<T>(n);
            for (int i = 0; i < n; i++) list.Add(item(this));
            return list;
        }

        public byte[] Bytes(int min, int max)
        {
            int n = Sized(min, max);
            var b = new byte[n];
            for (int i = 0; i < n; i++) b[i] = (byte)Int(0, 255);
            return b;
        }

        /// <summary>The items in another order.</summary>
        public List<T> Shuffle<T>(IEnumerable<T> items)
        {
            var list = items.ToList();
            for (int i = list.Count - 1; i > 0; i--)
            {
                int j = Int(0, i);
                T t = list[i]; list[i] = list[j]; list[j] = t;
            }
            return list;
        }
    }

    static class Prop
    {
        public const string Lower = "abcdefghijklmnopqrstuvwxyz";
        public const string Digits = "0123456789";
        public const string Word = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

        public static readonly int Cases = EnvInt("DS_PROP_CASES", 200);
        public static readonly ulong Seed = (ulong)EnvInt("DS_PROP_SEED", 0);

        static int EnvInt(string name, int fallback)
        {
            int v;
            string s = Environment.GetEnvironmentVariable(name);
            return int.TryParse(s, NumberStyles.Integer, CultureInfo.InvariantCulture, out v) && v >= 0 ? v : fallback;
        }

        /// <summary>FNV-1a: each property gets its own inputs, the same ones on every runtime (string.GetHashCode differs).</summary>
        static ulong Hash(string s)
        {
            unchecked
            {
                ulong h = 14695981039346656037UL;
                foreach (char c in s) { h ^= c; h *= 1099511628211UL; }
                return h;
            }
        }

        /// <summary>
        /// Makes an input <see cref="Cases"/> times and asks <paramref name="check"/> about each: null when the rule holds,
        /// otherwise what went wrong. Counts as one passed check when it held every time; otherwise fails once, with the
        /// failing input whose description is shortest. A check that throws has failed.
        /// </summary>
        public static void ForAll<T>(string what, Func<Gen, T> make, Func<T, string> check, Func<T, string> show = null, int cases = 0)
        {
            if (cases <= 0) cases = Cases;
            ulong root = Hash(what) ^ (Seed * 0x9E3779B97F4A7C15UL);
            string worst = null;
            int failures = 0;
            for (int i = 0; i < cases; i++)
            {
                ulong seed = unchecked(root + (ulong)i * 0xD1B54A32D192ED03UL);
                double size = cases == 1 ? 1 : Math.Min(1.0, (i + 1) / (cases * 0.75));
                string problem, shown = null;
                T value = default(T);
                bool made = false;
                try
                {
                    value = make(new Gen(seed, size));
                    made = true;
                    problem = check(value);
                }
                catch (Exception e)
                {
                    problem = (made ? "threw " : "making the input threw ") + e.GetType().Name + ": " + e.Message;
                }
                if (problem == null) continue;

                failures++;
                try { shown = !made ? "(no input)" : show != null ? show(value) : Show(value); }
                catch (Exception e) { shown = "(input can't be shown: " + e.GetType().Name + ")"; }
                string report = "case " + i + ": " + problem + " | input: " + shown;
                if (worst == null || report.Length < worst.Length) worst = report;
            }

            if (failures == 0) { Run.True(true, what); return; }
            Run.Fail(what + ": fails for " + failures + " of " + cases + " inputs (DS_PROP_SEED=" + Seed + "). Smallest, " + worst);
        }

        /// <summary>The same, for a rule written as true or false.</summary>
        public static void ForAll<T>(string what, Func<Gen, T> make, Func<T, bool> holds, Func<T, string> show = null, int cases = 0)
        {
            ForAll(what, make, v => holds(v) ? null : "does not hold", show, cases);
        }

        /// <summary>A readable form of an input: strings quoted with their control characters escaped, lists item by item.</summary>
        public static string Show(object value)
        {
            if (value == null) return "null";
            var s = value as string;
            if (s != null) return Quote(s);
            var bytes = value as byte[];
            if (bytes != null) return bytes.Length + " bytes " + BitConverter.ToString(bytes, 0, Math.Min(bytes.Length, 32));
            var list = value as System.Collections.IEnumerable;
            if (list != null) return "[" + string.Join(", ", list.Cast<object>().Select(Show)) + "]";
            var f = value as IFormattable;
            return f != null ? f.ToString(null, CultureInfo.InvariantCulture) : value.ToString();
        }

        public static string Quote(string s)
        {
            var sb = new StringBuilder("\"");
            foreach (char c in s)
            {
                if (c == '\r') sb.Append("\\r");
                else if (c == '\n') sb.Append("\\n");
                else if (c == '\t') sb.Append("\\t");
                else if (c == '"') sb.Append("\\\"");
                else if (c == '\\') sb.Append("\\\\");
                else if (c < ' ' || c > '~') sb.Append("\\u").Append(((int)c).ToString("x4"));
                else sb.Append(c);
            }
            return sb.Append('"').ToString();
        }
    }
}
