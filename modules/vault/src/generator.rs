//! Password and passphrase generator.
//!
//! One request shape serves both: `words` set means a passphrase of that
//! many words from the EFF large list (7776 words, CC BY 3.0, credited
//! in data/README.md), otherwise a password drawn from the chosen
//! character classes. Every field has a default, so the older
//! `{"cmd":"generate_password","length":..,"upper":..}` requests still work.
//!
//! Randomness comes from `OsRng` only. `gen_range` rejects instead of taking
//! a remainder, so no character or word is favoured.

use std::sync::OnceLock;

use rand::rngs::OsRng;
use rand::seq::SliceRandom;
use rand::Rng;
use serde::{Deserialize, Serialize};

const UPPER: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const LOWER: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
const DIGITS: &[u8] = b"0123456789";
const SYMBOLS: &[u8] = b"!@#$%^&*()-_=+[]{};:,.?";

const MAX_LENGTH: usize = 256;
const MIN_WORDS: usize = 3;
const MAX_WORDS: usize = 20;
const MAX_SEPARATOR_CHARS: usize = 4;

fn default_length() -> usize {
    20
}

fn yes() -> bool {
    true
}

fn default_separator() -> String {
    "-".into()
}

#[derive(Deserialize)]
pub struct Options {
    #[serde(default = "default_length")]
    pub length: usize,
    #[serde(default = "yes")]
    pub upper: bool,
    #[serde(default = "yes")]
    pub lower: bool,
    #[serde(default = "yes")]
    pub digits: bool,
    #[serde(default = "yes")]
    pub symbols: bool,
    /// At least this many characters from the class; the class must be on.
    #[serde(default)]
    pub min_upper: usize,
    #[serde(default)]
    pub min_lower: usize,
    #[serde(default)]
    pub min_digits: usize,
    #[serde(default)]
    pub min_symbols: usize,
    /// Some(n) makes a passphrase of n words; the character options are then ignored.
    #[serde(default)]
    pub words: Option<usize>,
    #[serde(default = "default_separator")]
    pub separator: String,
    #[serde(default)]
    pub capitalize: bool,
    /// Adds one random digit at the end of a passphrase.
    #[serde(default)]
    pub number: bool,
}

#[derive(Serialize)]
pub struct Generated {
    pub value: String,
    /// Bits of randomness drawn. For a password with minimums this counts the
    /// draws only, not the shuffle, so it is a little under the truth.
    pub entropy_bits: f64,
}

fn word_list() -> &'static [&'static str] {
    static LIST: OnceLock<Vec<&'static str>> = OnceLock::new();
    LIST.get_or_init(|| include_str!("../data/eff-large-wordlist.txt").lines().filter(|l| !l.is_empty()).collect())
}

pub fn generate(opts: &Options) -> Result<Generated, String> {
    match opts.words {
        Some(n) => passphrase(opts, n),
        None => password(opts),
    }
}

fn password(opts: &Options) -> Result<Generated, String> {
    if opts.length == 0 || opts.length > MAX_LENGTH {
        return Err(format!("długość hasła musi być między 1 a {MAX_LENGTH}"));
    }
    let classes: [(bool, usize, &[u8]); 4] = [
        (opts.upper, opts.min_upper, UPPER),
        (opts.lower, opts.min_lower, LOWER),
        (opts.digits, opts.min_digits, DIGITS),
        (opts.symbols, opts.min_symbols, SYMBOLS),
    ];
    if classes.iter().any(|(on, min, _)| !on && *min > 0) {
        return Err("minimum dotyczy wyłączonego zestawu znaków".into());
    }
    let union: Vec<u8> = classes.iter().filter(|(on, _, _)| *on).flat_map(|(_, _, set)| set.iter().copied()).collect();
    if union.is_empty() {
        return Err("wybierz przynajmniej jeden zestaw znaków".into());
    }
    let total_min: usize = classes.iter().map(|(_, min, _)| min).sum();
    if total_min > opts.length {
        return Err("minima zestawów są dłuższe niż samo hasło".into());
    }

    let mut rng = OsRng;
    let mut chars: Vec<u8> = Vec::with_capacity(opts.length);
    let mut bits = 0.0;
    for (_, min, set) in classes.iter().filter(|(on, _, _)| *on) {
        for _ in 0..*min {
            chars.push(set[rng.gen_range(0..set.len())]);
        }
        bits += *min as f64 * (set.len() as f64).log2();
    }
    let rest = opts.length - total_min;
    for _ in 0..rest {
        chars.push(union[rng.gen_range(0..union.len())]);
    }
    bits += rest as f64 * (union.len() as f64).log2();
    chars.shuffle(&mut rng);
    Ok(Generated { value: chars.into_iter().map(char::from).collect(), entropy_bits: bits })
}

fn passphrase(opts: &Options, n: usize) -> Result<Generated, String> {
    if !(MIN_WORDS..=MAX_WORDS).contains(&n) {
        return Err(format!("fraza ma mieć od {MIN_WORDS} do {MAX_WORDS} słów"));
    }
    if opts.separator.chars().count() > MAX_SEPARATOR_CHARS || opts.separator.chars().any(char::is_control) {
        return Err(format!("separator to najwyżej {MAX_SEPARATOR_CHARS} znaki, bez znaków sterujących"));
    }
    let list = word_list();
    let mut rng = OsRng;
    let words: Vec<String> = (0..n)
        .map(|_| {
            let word = list[rng.gen_range(0..list.len())];
            if opts.capitalize {
                let mut chars = word.chars();
                chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
            } else {
                word.to_string()
            }
        })
        .collect();
    let mut value = words.join(&opts.separator);
    let mut bits = n as f64 * (list.len() as f64).log2();
    if opts.number {
        value.push(char::from(DIGITS[rng.gen_range(0..DIGITS.len())]));
        bits += (DIGITS.len() as f64).log2();
    }
    Ok(Generated { value, entropy_bits: bits })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(length: usize) -> Options {
        serde_json::from_value(serde_json::json!({ "length": length })).unwrap()
    }

    #[test]
    fn an_old_request_still_works_and_has_the_requested_shape() {
        let opts: Options = serde_json::from_str(r#"{"length":24,"upper":true,"lower":true,"digits":true,"symbols":false}"#).unwrap();
        let out = generate(&opts).unwrap();
        assert_eq!(out.value.chars().count(), 24);
        assert!(out.value.chars().all(|c| c.is_ascii_alphanumeric()));
    }

    #[test]
    fn minimums_hold_every_time_and_land_anywhere() {
        let mut opts = chars(12);
        opts.min_upper = 3;
        opts.min_digits = 4;
        opts.min_symbols = 2;
        let mut digit_first = false;
        for _ in 0..500 {
            let pw = generate(&opts).unwrap().value;
            assert_eq!(pw.len(), 12);
            assert!(pw.chars().filter(char::is_ascii_uppercase).count() >= 3);
            assert!(pw.chars().filter(char::is_ascii_digit).count() >= 4);
            assert!(pw.bytes().filter(|b| SYMBOLS.contains(b)).count() >= 2);
            digit_first |= pw.as_bytes()[0].is_ascii_digit();
        }
        assert!(digit_first, "the shuffle must not leave the guaranteed characters in front");
    }

    #[test]
    fn impossible_requests_are_refused() {
        let mut opts = chars(5);
        opts.min_upper = 3;
        opts.min_digits = 3;
        assert!(generate(&opts).is_err(), "minimums longer than the password");
        let mut opts = chars(10);
        opts.symbols = false;
        opts.min_symbols = 1;
        assert!(generate(&opts).is_err(), "minimum of a class that is off");
        let mut opts = chars(10);
        (opts.upper, opts.lower, opts.digits, opts.symbols) = (false, false, false, false);
        assert!(generate(&opts).is_err());
        assert!(generate(&chars(0)).is_err());
        assert!(generate(&chars(MAX_LENGTH + 1)).is_err());
    }

    #[test]
    fn a_passphrase_has_its_words_and_its_entropy() {
        let mut opts = chars(0);
        opts.words = Some(6);
        opts.separator = " ".into();
        opts.capitalize = true;
        opts.number = true;
        let out = generate(&opts).unwrap();
        let (phrase, digit) = out.value.split_at(out.value.len() - 1);
        assert!(digit.chars().all(|c| c.is_ascii_digit()));
        let words: Vec<&str> = phrase.split(' ').collect();
        assert_eq!(words.len(), 6);
        assert!(words.iter().all(|w| w.chars().next().is_some_and(char::is_uppercase)));
        assert!((out.entropy_bits - (6.0 * 7776f64.log2() + 10f64.log2())).abs() < 1e-9);
    }

    #[test]
    fn the_word_list_is_the_whole_eff_list() {
        let list = word_list();
        assert_eq!(list.len(), 7776);
        let mut sorted = list.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), 7776, "no word twice");
    }

    #[test]
    fn a_passphrase_asks_for_sane_sizes() {
        let mut opts = chars(0);
        opts.words = Some(2);
        assert!(generate(&opts).is_err());
        opts.words = Some(6);
        opts.separator = "abcde".into();
        assert!(generate(&opts).is_err());
        opts.separator = "\n".into();
        assert!(generate(&opts).is_err());
    }
}
