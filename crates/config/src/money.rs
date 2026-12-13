//! Decimal amounts without floating point: values are integers of 10^-10 currency units,
//! the precision of prices in the Admin API and of the ledger.

/// Scale of [`Amount`]: ten decimal places.
pub const SCALE: i128 = 10_000_000_000;

/// An amount in 10^-10 currency units.
pub type Amount = i128;

/// Parses `^[0-9]+(\.[0-9]{1,10})?$` (an optional leading `-` too).
pub fn parse(s: &str) -> Option<Amount> {
    let (neg, s) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let (int, frac) = s.split_once('.').map_or((s, ""), |(i, f)| (i, f));
    let digits = |x: &str| x.bytes().all(|b| b.is_ascii_digit());
    if int.is_empty() || int.len() > 24 || !digits(int) || frac.len() > 10 || !digits(frac) {
        return None;
    }
    if s.contains('.') && frac.is_empty() {
        return None;
    }
    let int: i128 = int.parse().ok()?;
    let mut f: i128 = if frac.is_empty() {
        0
    } else {
        frac.parse().ok()?
    };
    for _ in frac.len()..10 {
        f *= 10;
    }
    let v = int.checked_mul(SCALE)?.checked_add(f)?;
    Some(if neg { -v } else { v })
}

/// Formats an amount with no trailing zeros: `12.5`, `0.0003`, `7`.
pub fn format(v: Amount) -> String {
    let sign = if v < 0 { "-" } else { "" };
    let a = v.unsigned_abs();
    let int = a / SCALE as u128;
    let frac = a % SCALE as u128;
    if frac == 0 {
        return format!("{sign}{int}");
    }
    let f = format!("{frac:010}");
    format!("{sign}{int}.{}", f.trim_end_matches('0'))
}

/// `tokens × price per million tokens`, rounded half up to the scale.
pub fn per_mtok(tokens: u64, price_per_mtok: Amount) -> Amount {
    let n = i128::from(tokens) * price_per_mtok;
    (n + 500_000) / 1_000_000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        for (s, f) in [
            ("0", "0"),
            ("3", "3"),
            ("0.25", "0.25"),
            ("15.0000000001", "15.0000000001"),
            ("1.50", "1.5"),
            ("-2.5", "-2.5"),
        ] {
            assert_eq!(format(parse(s).unwrap()), f, "{s}");
        }
        for bad in ["", ".5", "1.", "1e3", "1.12345678901", "1,5", "--1"] {
            assert!(parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn token_prices() {
        // 1234 tokens at 3 per million = 0.003702
        assert_eq!(format(per_mtok(1234, parse("3").unwrap())), "0.003702");
        // one token at 0.0000001 per million rounds to zero at ten decimals
        assert_eq!(per_mtok(1, parse("0.00001").unwrap()), 0);
        assert_eq!(per_mtok(0, parse("15").unwrap()), 0);
    }
}
