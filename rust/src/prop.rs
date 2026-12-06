//! Property checks: a rule that must hold for every input, tried on a few hundred made-up inputs instead of the one
//! or two an example check names (tests\Property.cs, ported). The generator's numbers come from its own arithmetic,
//! so a case is the same here as in the C# checks and on every run. A failure names the property, the case and the
//! seed, and prints the failing input whose description is shortest. To try more inputs or other ones:
//!   DS_PROP_CASES=5000     (default 200 per property)
//!   DS_PROP_SEED=12345     (default 0; any other number gives other inputs)

use std::fmt::Debug;
use std::panic::{catch_unwind, AssertUnwindSafe};

pub const LOWER: &str = "abcdefghijklmnopqrstuvwxyz";
pub const DIGITS: &str = "0123456789";
pub const WORD: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

/// A source of made-up values. `size` grows from 0 to 1 over a property's cases, so the first inputs are small ones
/// (short lists, short strings) and a failure tends to show up in a readable one.
pub struct Gen {
    state: u64,
    pub size: f64,
}

impl Gen {
    pub fn new(seed: u64, size: f64) -> Gen {
        Gen { state: seed, size }
    }

    /// SplitMix64.
    pub fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A whole number from lo to hi, both included.
    pub fn int(&mut self, lo: i64, hi: i64) -> i64 {
        if hi <= lo {
            return lo;
        }
        let span = (hi - lo) as u64 + 1;
        lo + (self.next() % span) as i64
    }

    /// From lo to hi, but no further above lo than the case's size allows: small early, the full range late.
    pub fn sized(&mut self, lo: i64, hi: i64) -> i64 {
        self.int(lo, lo + ((hi - lo) as f64 * self.size).ceil() as i64)
    }

    pub fn bool(&mut self) -> bool {
        self.next() & 1 == 1
    }

    /// True about once in n.
    pub fn one_in(&mut self, n: i64) -> bool {
        self.int(1, n) == 1
    }

    /// From lo (included) to hi (excluded).
    pub fn double(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * ((self.next() >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0))
    }

    pub fn pick<T: Clone>(&mut self, items: &[T]) -> T {
        items[self.int(0, items.len() as i64 - 1) as usize].clone()
    }

    /// A string of min to max characters of the alphabet (fewer early on, see `size`).
    pub fn text(&mut self, alphabet: &str, min: i64, max: i64) -> String {
        let alphabet: Vec<char> = alphabet.chars().collect();
        (0..self.sized(min, max)).map(|_| self.pick(&alphabet)).collect()
    }

    /// A list of min to max items (fewer early on).
    pub fn list<T>(&mut self, min: i64, max: i64, item: impl Fn(&mut Gen) -> T) -> Vec<T> {
        (0..self.sized(min, max)).map(|_| item(self)).collect()
    }

    pub fn bytes(&mut self, min: i64, max: i64) -> Vec<u8> {
        (0..self.sized(min, max)).map(|_| self.int(0, 255) as u8).collect()
    }

    /// The items in another order.
    pub fn shuffle<T>(&mut self, mut items: Vec<T>) -> Vec<T> {
        for i in (1..items.len()).rev() {
            let j = self.int(0, i as i64) as usize;
            items.swap(i, j);
        }
        items
    }
}

// Why: .NET's int.TryParse takes a sign and spaces round the number; a negative one falls back, as there.
fn env_int(name: &str, fallback: u64) -> u64 {
    std::env::var(name).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(fallback)
}

/// FNV-1a over the name's UTF-16 units, as the C# checks hash it: each property gets its own inputs.
fn hash(s: &str) -> u64 {
    s.encode_utf16().fold(14_695_981_039_346_656_037, |h, c| {
        (h ^ u64::from(c)).wrapping_mul(1_099_511_628_211)
    })
}

/// Makes an input `cases` times (0: DS_PROP_CASES, or 200) and asks `check` about each: None when the rule holds,
/// otherwise what went wrong. A check that panics has failed. Fails once, with the failing input whose description
/// is shortest.
pub fn for_all<T: Debug>(what: &str, cases: u64, make: impl Fn(&mut Gen) -> T, mut check: impl FnMut(&T) -> Option<String>) {
    let cases = if cases == 0 { env_int("DS_PROP_CASES", 200) } else { cases };
    let seed = env_int("DS_PROP_SEED", 0);
    let root = hash(what) ^ seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut worst: Option<String> = None;
    let mut failures = 0;
    for i in 0..cases {
        let case_seed = root.wrapping_add(i.wrapping_mul(0xD1B5_4A32_D192_ED03));
        let size = if cases == 1 {
            1.0
        } else {
            ((i + 1) as f64 / (cases as f64 * 0.75)).min(1.0)
        };
        let (problem, shown) = match catch_unwind(AssertUnwindSafe(|| make(&mut Gen::new(case_seed, size)))) {
            Err(_) => (Some("making the input panicked".to_string()), "(no input)".to_string()),
            Ok(value) => {
                let problem = catch_unwind(AssertUnwindSafe(|| check(&value))).unwrap_or_else(|_| Some("panicked".to_string()));
                (problem, format!("{value:?}"))
            }
        };
        let Some(problem) = problem else { continue };
        failures += 1;
        let report = format!("case {i}: {problem} | input: {shown}");
        if worst.as_ref().is_none_or(|w| report.len() < w.len()) {
            worst = Some(report);
        }
    }
    if let Some(worst) = worst {
        panic!("{what}: fails for {failures} of {cases} inputs (DS_PROP_SEED={seed}). Smallest, {worst}");
    }
}

/// The same, for a rule written as true or false.
pub fn for_all_holds<T: Debug>(what: &str, cases: u64, make: impl Fn(&mut Gen) -> T, mut holds: impl FnMut(&T) -> bool) {
    for_all(
        what,
        cases,
        make,
        |v| if holds(v) { None } else { Some("does not hold".to_string()) },
    );
}

#[test]
fn generator_is_split_mix_64() {
    // The reference values of SplitMix64 from seed 0: the C# checks draw the same numbers.
    let mut g = Gen::new(0, 1.0);
    assert_eq!(
        [g.next(), g.next(), g.next()],
        [0xE220_A839_7B1D_CDAF, 0x6E78_9E6A_A1B9_65F4, 0x06C4_5D18_8009_454F]
    );
    let again = |seed| {
        let mut g = Gen::new(seed, 0.5);
        (
            g.int(-5, 5),
            g.sized(0, 100),
            g.bool(),
            g.double(0.0, 1.0),
            g.text(WORD, 0, 9),
            g.bytes(0, 9),
            g.shuffle(vec![1, 2, 3, 4]),
        )
    };
    assert_eq!(again(7), again(7), "the same seed gives the same values");
    let (int, sized, _, double, text, bytes, shuffled) = again(7);
    assert!(
        (-5..=5).contains(&int) && (0..=50).contains(&sized) && (0.0..1.0).contains(&double),
        "values stay in their range"
    );
    assert!(
        text.chars().count() <= 5 && bytes.len() <= 5,
        "half-way through, lengths are at most half the range"
    );
    assert_eq!(shuffled.iter().sum::<i32>(), 10, "a shuffle keeps every item");
}

#[test]
fn a_failing_property_names_itself_the_case_and_the_seed() {
    let failed = catch_unwind(|| {
        for_all(
            "numbers stay small",
            50,
            |g| g.int(0, 1000),
            |n| (*n > 3).then(|| format!("{n} is over 3")),
        )
    });
    let message = *failed
        .expect_err("the property fails")
        .downcast::<String>()
        .expect("with a message");
    assert!(message.starts_with("numbers stay small: fails for "), "{message}");
    assert!(
        message.contains(" of 50 inputs (DS_PROP_SEED=") && message.contains("). Smallest, case "),
        "{message}"
    );
    assert!(message.contains(" is over 3 | input: "), "{message}");
    for_all_holds(
        "a rule that holds passes",
        20,
        |g| g.list(0, 5, |g| g.one_in(3)),
        |list| list.len() <= 5,
    );
}
