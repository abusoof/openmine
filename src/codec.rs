//! Base64, form encoding, UUIDs and timestamps.

use crate::error::{Error, Result};
use std::time::{SystemTime, UNIX_EPOCH};

const STANDARD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Standard alphabet, padded.
pub fn b64(data: &[u8]) -> String {
    let mut out = encode(data, STANDARD);
    while !out.len().is_multiple_of(4) {
        out.push('=');
    }
    out
}

/// URL alphabet, no padding.
pub fn b64url(data: &[u8]) -> String {
    encode(data, URL)
}

fn encode(data: &[u8], alphabet: &[u8; 64]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let word = chunk.iter().enumerate().fold(0u32, |w, (i, b)| w | (*b as u32) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(alphabet[(word >> (18 - 6 * i)) as usize & 63] as char);
        }
    }
    out
}

/// Accepts both alphabets, with or without padding.
pub fn unb64(text: &str) -> Result<Vec<u8>> {
    let bad = || Error::Protocol("not base64".into());
    let digits = text.trim_end_matches('=').as_bytes();
    let mut out = Vec::with_capacity(digits.len() * 3 / 4);
    for chunk in digits.chunks(4) {
        if chunk.len() == 1 {
            return Err(bad());
        }
        let mut word = 0u32;
        for (i, byte) in chunk.iter().enumerate() {
            let value = match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' | b'-' => 62,
                b'/' | b'_' => 63,
                _ => return Err(bad()),
            };
            word |= (value as u32) << (18 - 6 * i);
        }
        out.extend_from_slice(&word.to_be_bytes()[1..chunk.len()]);
    }
    Ok(out)
}

/// `application/x-www-form-urlencoded`
pub fn form(fields: &[(&str, &str)]) -> String {
    let pairs: Vec<String> = fields.iter().map(|(k, v)| format!("{}={}", form_text(k), form_text(v))).collect();
    pairs.join("&")
}

fn form_text(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => out.push(byte as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Lowercase and dashed.
pub fn uuid_v4(mut random: [u8; 16]) -> String {
    random[6] = random[6] & 0x0f | 0x40;
    random[8] = random[8] & 0x3f | 0x80;
    let hex = hex(&random);
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

pub fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Reads `2026-12-15T10:20:30.1234567Z`.
pub fn iso_to_unix_ms(text: &str) -> Result<i64> {
    let read = || {
        let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
        let mut date = date.split('-');
        let (year, month, day) = (number(date.next()?, 4)?, number(date.next()?, 2)?, number(date.next()?, 2)?);
        let (clock, fraction) = time.split_once('.').unwrap_or((time, "0"));
        if date.next().is_some() || fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let ms: i64 = format!("{fraction:0<3}")[..3].parse().ok()?;
        Some(unix(year, month, day, clock)? * 1000 + ms)
    };
    read().ok_or_else(|| Error::Protocol("not a timestamp".into()))
}

/// Reads an HTTP `Date` header such as `Tue, 15 Dec 2026 10:20:30 GMT`, in seconds.
pub fn http_date_to_unix(text: &str) -> Result<i64> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let read = || {
        let parts: Vec<&str> = text.split(' ').collect();
        let [_, day, month, year, clock, "GMT"] = parts[..] else { return None };
        let month = MONTHS.iter().position(|m| *m == month)? as i64 + 1;
        unix(number(year, 4)?, month, number(day, 2)?, clock)
    };
    read().ok_or_else(|| Error::Protocol("not an HTTP date".into()))
}

fn number(text: &str, digits: usize) -> Option<i64> {
    (text.len() == digits && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse().ok())?
}

fn unix(year: i64, month: i64, day: i64, clock: &str) -> Option<i64> {
    let mut clock = clock.split(':');
    let (h, m, s) = (number(clock.next()?, 2)?, number(clock.next()?, 2)?, number(clock.next()?, 2)?);
    let valid = clock.next().is_none() && (1..=12).contains(&month) && (1..=31).contains(&day) && h < 24 && m < 60 && s <= 60;
    valid.then(|| days_of(year, month, day) * 86_400 + h * 3600 + m * 60 + s)
}

/// Days since 1970-01-01. The year is counted from March, so the leap day comes last.
pub(crate) fn days_of(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + day_of_year - 719_468
}

/// The inverse of `days_of`.
pub(crate) fn date_of(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (month <= 2) as i64, month, doy - (153 * mp + 2) / 5 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_forms() {
        assert_eq!(b64(b"\xfb\xff\x00a"), "+/8AYQ==");
        assert_eq!(b64url(b"\xfb\xff\x00a"), "-_8AYQ");
        assert_eq!(unb64("-_8AYQ").unwrap(), b"\xfb\xff\x00a");
        assert_eq!(unb64("+/8AYQ==").unwrap(), b"\xfb\xff\x00a");
        assert_eq!(unb64("").unwrap(), b"");
        assert!(unb64("a").is_err() && unb64("****").is_err());
    }

    #[test]
    fn form_encoding() {
        assert_eq!(
            form(&[("scope", "service::user.auth.xboxlive.com::MBI_SSL"), ("a", "b c&d")]),
            "scope=service%3A%3Auser.auth.xboxlive.com%3A%3AMBI_SSL&a=b+c%26d"
        );
    }

    #[test]
    fn uuid_sets_version_and_variant() {
        assert_eq!(uuid_v4([0xff; 16]), "ffffffff-ffff-4fff-bfff-ffffffffffff");
    }

    #[test]
    fn timestamps() {
        assert_eq!(iso_to_unix_ms("1970-01-01T00:00:01Z").unwrap(), 1_000);
        assert_eq!(iso_to_unix_ms("2024-02-29T12:00:00.5Z").unwrap(), 1_709_208_000_500);
        assert_eq!(iso_to_unix_ms("2024-02-29T12:00:00.1234567Z").unwrap(), 1_709_208_000_123);
        assert_eq!(http_date_to_unix("Thu, 29 Feb 2024 12:00:00 GMT").unwrap(), 1_709_208_000);
        for bad in ["yesterday", "2024-13-01T00:00:00Z", "2024-01-01T00:00:00", "é024-01-01T00:00:00Z"] {
            assert!(iso_to_unix_ms(bad).is_err(), "{bad}");
        }
        assert!(http_date_to_unix("Thu, 29 Foo 2024 12:00:00 GMT").is_err());
    }
}
