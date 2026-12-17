use unicode_normalization::{IsNormalized, UnicodeNormalization, is_nfc_quick};

pub(crate) fn unescape(text: &str) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut it = text.chars();
    while let Some(c) = it.next() {
        match c {
            '$' | '%' if it.as_str().as_bytes().starts_with(&[c as u8, b'{']) => {
                it.next();
                it.next();
                out.push(c);
                out.push('{');
            }
            '\\' => match it.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(h @ ('u' | 'U')) => {
                    let n = if h == 'u' { 4 } else { 8 };
                    let rest = it.as_str();
                    let hex = rest
                        .get(..n)
                        .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
                    let cp = hex
                        .and_then(|h| u32::from_str_radix(h, 16).ok())
                        .ok_or_else(|| "invalid unicode escape".to_string())?;
                    it = rest[n..].chars();
                    out.push(
                        char::from_u32(cp).ok_or("invalid unicode escape (not a scalar value)")?,
                    );
                }
                _ => return Err("invalid escape sequence".into()),
            },
            c => out.push(c),
        }
    }
    Ok(out)
}

pub(crate) fn nfc(s: String) -> String {
    match is_nfc_quick(s.chars()) {
        IsNormalized::Yes => s,
        _ => s.nfc().collect(),
    }
}

pub(crate) fn literal_text(raw: &str, heredoc: bool, indented: bool) -> Result<String, String> {
    if !heredoc {
        return unescape(raw).map(nfc);
    }
    let raw = raw.replace("$${", "${").replace("%%{", "%{");
    if !indented {
        return Ok(nfc(raw));
    }
    // Blank lines (whitespace-only lines ending in a newline) neither count
    // toward the common indent nor get trimmed. For the other lines, count
    // leading Unicode whitespace the way HCL's flush-heredoc pass does.
    let blank = |l: &str| l.ends_with('\n') && l.chars().all(char::is_whitespace);
    let indent = |l: &str| {
        let mut n = 0;
        for c in l.chars() {
            if !c.is_whitespace() {
                break;
            }
            n += 1;
        }
        n
    };
    let min = raw
        .split_inclusive('\n')
        .filter(|l| !blank(l))
        .map(indent)
        .min()
        .unwrap_or(0);
    let mut out = String::new();
    for l in raw.split_inclusive('\n') {
        if blank(l) {
            out.push_str(l);
            continue;
        }
        let cut = l.char_indices().nth(min).map_or(l.len(), |(i, _)| i);
        out.push_str(&l[cut..]);
    }
    Ok(nfc(out))
}

pub(crate) fn is_number(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let run = |s: &str| -> usize { s.bytes().take_while(u8::is_ascii_digit).count() };
    let mut rest = digits;
    let int = run(rest);
    if int == 0 {
        return false;
    }
    rest = &rest[int..];
    if let Some(frac) = rest.strip_prefix('.') {
        let n = run(frac);
        if n == 0 {
            return false;
        }
        rest = &frac[n..];
    }
    if let Some(exp) = rest.strip_prefix(['e', 'E']) {
        let exp = exp.strip_prefix(['+', '-']).unwrap_or(exp);
        let n = run(exp);
        if n == 0 {
            return false;
        }
        rest = &exp[n..];
    }
    rest.is_empty() && text.parse::<f64>().is_ok_and(f64::is_finite)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Decimal {
    pub neg: bool,
    pub digits: String,
    pub exp: i64,
}

const MAX_PLAIN_EXP: u64 = 1000;

impl Decimal {
    pub fn parse(text: &str) -> Option<Decimal> {
        let (neg, rest) = match text.strip_prefix('-') {
            Some(r) => (true, r),
            None => (false, text),
        };
        let (mantissa, exp) = match rest.find(['e', 'E']) {
            Some(i) => (&rest[..i], Some(&rest[i + 1..])),
            None => (rest, None),
        };
        let (int, frac) = match mantissa.split_once('.') {
            Some((i, f)) => (i, f),
            None => (mantissa, ""),
        };
        let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if !all_digits(int) || (mantissa.contains('.') && !all_digits(frac)) {
            return None;
        }
        let mut e: i64 = match exp {
            None => 0,
            Some(x) => {
                let (eneg, d) = match x.as_bytes().first() {
                    Some(b'-') => (true, &x[1..]),
                    Some(b'+') => (false, &x[1..]),
                    _ => (false, x),
                };
                if !all_digits(d) {
                    return None;
                }

                let v = d.parse::<i64>().unwrap_or(i64::MAX / 4).min(i64::MAX / 4);
                if eneg { -v } else { v }
            }
        };
        e -= frac.len() as i64;
        let joined = format!("{int}{frac}");
        let trimmed = joined.trim_start_matches('0');
        let digits = trimmed.trim_end_matches('0');
        e += (trimmed.len() - digits.len()) as i64;
        if digits.is_empty() {
            return Some(Decimal {
                neg: false,
                digits: String::new(),
                exp: 0,
            });
        }
        Some(Decimal {
            neg,
            digits: digits.to_string(),
            exp: e,
        })
    }

    fn as_i128(&self) -> Option<i128> {
        if self.digits.is_empty() {
            return Some(0);
        }
        if self.exp < 0 || self.digits.len() as i64 + self.exp > 38 {
            return None;
        }
        let mut v: i128 = self.digits.parse().ok()?;
        for _ in 0..self.exp {
            v = v.checked_mul(10)?;
        }
        Some(if self.neg { -v } else { v })
    }

    pub fn plain(&self) -> Option<String> {
        if self.digits.is_empty() {
            return Some("0".into());
        }
        if self.exp.unsigned_abs() > MAX_PLAIN_EXP {
            return None;
        }
        let sign = if self.neg { "-" } else { "" };
        let d = &self.digits;
        Some(if self.exp >= 0 {
            format!("{sign}{d}{}", "0".repeat(self.exp as usize))
        } else {
            let point = d.len() as i64 + self.exp;
            if point > 0 {
                let (i, f) = d.split_at(point as usize);
                format!("{sign}{i}.{f}")
            } else {
                format!("{sign}0.{}{d}", "0".repeat((-point) as usize))
            }
        })
    }
}

pub(crate) fn number_i64(text: &str) -> Option<i64> {
    Decimal::parse(text)?.as_i128()?.try_into().ok()
}

pub(crate) fn number_u64(text: &str) -> Option<u64> {
    Decimal::parse(text)?.as_i128()?.try_into().ok()
}

pub(crate) fn number_f64(text: &str) -> Option<f64> {
    text.parse().ok()
}

pub(crate) fn literal_key(text: &str) -> String {
    if !is_number(text) {
        return text.to_string();
    }
    Decimal::parse(text)
        .and_then(|d| d.plain())
        .unwrap_or_else(|| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals_are_exact() {
        let d = |s| Decimal::parse(s).unwrap();
        assert_eq!(d("1e3"), d("1000.000"));
        assert_eq!(d("-0"), d("0.0e5"));
        assert_ne!(d("9007199254740993"), d("9007199254740992.0"));
        assert_eq!(number_i64("9007199254740993.0"), Some(9007199254740993));
        assert_eq!(number_i64("1.5"), None);
        assert_eq!(number_i64("1e-400"), None);
        assert_eq!(number_u64("-1"), None);
        assert_eq!(number_u64("-0"), Some(0));
        assert_eq!(literal_key("1.50"), "1.5");
        assert_eq!(literal_key("1e2"), "100");
        assert_eq!(literal_key("0.0012"), "0.0012");
        assert_eq!(
            literal_key("123456789012345678901"),
            "123456789012345678901"
        );
        assert_eq!(number_i64("9223372036854775808"), None);
        assert_eq!(number_i64("-9223372036854775808"), Some(i64::MIN));
    }
}
