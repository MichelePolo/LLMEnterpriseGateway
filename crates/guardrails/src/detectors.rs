//! Detectors of personal data and secrets (ADR-0063).
//!
//! The guardrails and the redaction of recorded payloads (ADR-0025) share them, with two
//! differences: a guardrail stops at the first line of a private key, which a stream cannot
//! hold whole, and wants a card number to belong to a network, because a false positive
//! stops a request. Card numbers must pass the Luhn check and IBANs the ISO 7064 checksum.

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

/// A built-in detector, by its name in the configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Detector {
    Secret,
    Email,
    Iban,
    Card,
    Phone,
}

impl Detector {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Secret => "secret",
            Self::Email => "email",
            Self::Iban => "iban",
            Self::Card => "card",
            Self::Phone => "phone",
        }
    }
}

/// The parts of a match that pass the check of the detector, as byte ranges in the match.
type Check = fn(&str) -> Vec<(usize, usize)>;

/// One pattern of a detector, with the check its matches must pass.
pub struct Search {
    pub detector: Detector,
    re: Regex,
    check: Check,
}

impl Search {
    /// The valid matches in `text`, as byte ranges in order.
    ///
    /// The search goes on from the end of the valid part: the pattern can run into the next
    /// IBAN. One that fails its check hides nothing: the search goes on from its second
    /// word, not from its end ("AB12 IT60 X054..."). Its matches have a maximum length, so
    /// the time stays linear; [`cards`] has already looked inside the whole run.
    pub fn find(&self, text: &str) -> Vec<(usize, usize)> {
        let mut found = Vec::new();
        let mut position = 0;
        while let Some(m) = self.re.find_at(text, position) {
            let parts = (self.check)(m.as_str());
            position = match parts.last() {
                Some((_, end)) => m.start() + end,
                None if self.detector == Detector::Iban => m.start() + first_word_end(m.as_str()),
                None => m.end(),
            };
            found.extend(parts.iter().map(|(a, b)| (m.start() + a, m.start() + b)));
        }
        found
    }
}

/// Where the first word of an IBAN match ends: its first character is a letter.
fn first_word_end(s: &str) -> usize {
    s.find(' ').unwrap_or(s.len())
}

fn whole(s: &str) -> Vec<(usize, usize)> {
    vec![(0, s.len())]
}

fn digits(s: &str) -> Vec<u32> {
    s.chars().filter_map(|c| c.to_digit(10)).collect()
}

fn luhn(digits: &[u32]) -> bool {
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, d)| {
            if i % 2 == 1 {
                let x = d * 2;
                if x > 9 { x - 9 } else { x }
            } else {
                *d
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

fn checksum(s: &str) -> Vec<(usize, usize)> {
    let d = digits(s);
    if (13..=19).contains(&d.len()) && luhn(&d) {
        whole(s)
    } else {
        Vec::new()
    }
}

/// Prefix and length of Visa, Mastercard, American Express, Diners, Discover, JCB and
/// UnionPay.
fn network(d: &[u32]) -> bool {
    let prefix = |n: usize| d[..n].iter().fold(0, |acc, x| acc * 10 + x);
    let (two, three, four) = (prefix(2), prefix(3), prefix(4));
    match d.len() {
        13 => d[0] == 4,
        14 => (300..=305).contains(&three) || matches!(two, 36 | 38 | 39),
        15 => matches!(two, 34 | 37),
        n @ 16..=19 => {
            (d[0] == 4 && n != 17 && n != 18)
                || (n == 16 && ((51..=55).contains(&two) || (2221..=2720).contains(&four)))
                || four == 6011
                || (644..=649).contains(&three)
                || matches!(two, 62 | 65)
                || (3528..=3589).contains(&four)
        }
        _ => false,
    }
}

/// The card numbers inside a run of digits, which may hold more than the number:
/// "4111 1111 1111 1111 12/25". A card is one group of digits, or groups as they are
/// printed: four digits, then groups of three to six.
fn cards(s: &str) -> Vec<(usize, usize)> {
    let mut groups: Vec<(usize, usize)> = Vec::new();
    for (i, _) in s.char_indices().filter(|(_, c)| c.is_ascii_digit()) {
        match groups.last_mut() {
            Some((_, end)) if *end == i => *end = i + 1,
            _ => groups.push((i, i + 1)),
        }
    }
    let len = |(a, b): (usize, usize)| b - a;
    let mut found = Vec::new();
    let mut i = 0;
    while i < groups.len() {
        let mut last = None;
        let mut number: Vec<u32> = Vec::new();
        for j in i..groups.len() {
            if j > i && !(len(groups[i]) == 4 && (3..=6).contains(&len(groups[j]))) {
                break;
            }
            number.extend(digits(&s[groups[j].0..groups[j].1]));
            if number.len() > 19 {
                break;
            }
            if number.len() >= 13 && network(&number) && luhn(&number) {
                last = Some(j);
            }
        }
        i = match last {
            Some(j) => {
                found.push((groups[i].0, groups[j].1));
                j + 1
            }
            None => i + 1,
        };
    }
    found
}

fn iban_valid(compact: &str) -> bool {
    if !(15..=34).contains(&compact.len()) {
        return false;
    }
    let (head, tail) = compact.split_at(4);
    let mut rem: u32 = 0;
    for c in tail.chars().chain(head.chars()) {
        let v = match c.to_digit(36) {
            Some(v) => v,
            None => return false,
        };
        // Letters count as two digits (A = 10 ... Z = 35).
        rem = if v >= 10 {
            (rem * 100 + v) % 97
        } else {
            (rem * 10 + v) % 97
        };
    }
    rem == 1
}

/// The longest prefix of the match that is a valid IBAN: the pattern can run into the next
/// word when it is in capitals.
fn iban(s: &str) -> Vec<(usize, usize)> {
    let mut ends = Vec::new();
    let mut compact = String::new();
    for (i, c) in s.char_indices() {
        if c.is_ascii_alphanumeric() {
            compact.push(c);
            ends.push(i + c.len_utf8());
        }
    }
    (15..=compact.len())
        .rev()
        .find(|n| iban_valid(&compact[..*n]))
        .map(|n| (0, ends[n - 1]))
        .into_iter()
        .collect()
}

/// The longest run of whole groups with 8 to 15 digits: another number may follow.
fn phone(s: &str) -> Vec<(usize, usize)> {
    let (mut count, mut found) = (0, None);
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if !c.is_ascii_digit() {
            continue;
        }
        count += 1;
        let ends_group = chars.peek().is_none_or(|(_, next)| !next.is_ascii_digit());
        if ends_group && (8..=15).contains(&count) {
            found = Some((0, i + 1));
        }
    }
    found.into_iter().collect()
}

const JWT: &str = r"\beyJ[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}";
const BEARER: &str = r"(?i)\bbearer\s+[A-Za-z0-9._~+/=-]{16,}";
const API_KEYS: &str = concat!(
    r"\b(?:sk-(?:ant-|proj-)?[A-Za-z0-9_-]{20,}|lgw_[A-Za-z0-9_]{20,}",
    r"|AKIA[0-9A-Z]{16}|gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{40,}",
    r"|xox[abprs]-[A-Za-z0-9-]{10,}|AIza[0-9A-Za-z_-]{35}|glpat-[A-Za-z0-9_-]{20,})"
);
const EMAIL: &str = r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}\b";

fn search(detector: Detector, pattern: &str, check: Check) -> Search {
    Search {
        detector,
        re: Regex::new(pattern).expect("static detector pattern"),
        check,
    }
}

fn searches(private_key: &str) -> Vec<Search> {
    vec![
        search(Detector::Secret, private_key, whole),
        search(Detector::Secret, JWT, whole),
        search(Detector::Secret, BEARER, whole),
        search(Detector::Secret, API_KEYS, whole),
        search(Detector::Email, EMAIL, whole),
        search(
            Detector::Iban,
            r"\b[A-Z]{2}[0-9]{2}(?: ?[A-Z0-9]){11,30}\b",
            iban,
        ),
        search(Detector::Card, r"\b[0-9](?:[ -]?[0-9]){12,}\b", cards),
        search(
            Detector::Phone,
            r"\+[0-9]{1,3}(?:[ .-]?\(?[0-9]{1,4}\)?){2,5}[0-9]",
            phone,
        ),
    ]
}

/// The searches of the redaction of payloads, in the order it applies them. After the cards
/// of a network it also takes any run of 13-19 digits with a valid checksum.
pub static REDACTION: LazyLock<Vec<Search>> = LazyLock::new(|| {
    let mut all =
        searches(r"-----BEGIN [A-Z ]*PRIVATE KEY-----(?s:.)*?-----END [A-Z ]*PRIVATE KEY-----");
    all.push(search(
        Detector::Card,
        r"\b(?:[0-9][ -]?){12,18}[0-9]\b",
        checksum,
    ));
    all
});

static GUARDRAILS: LazyLock<Vec<Search>> =
    LazyLock::new(|| searches(r"-----BEGIN [A-Z ]*PRIVATE KEY-----"));

/// The searches of a detector in a guardrail.
pub fn of(detector: Detector) -> impl Iterator<Item = &'static Search> {
    GUARDRAILS.iter().filter(move |s| s.detector == detector)
}
