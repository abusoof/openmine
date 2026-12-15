//! The local date and time, for daily logs and backups.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

pub fn local_now() -> LocalTime {
    let (year, month, day, hour, minute, second) = crate::win::time::local_time();
    LocalTime { year, month, day, hour, minute, second }
}

impl LocalTime {
    /// `2026-12-15`
    pub fn date(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// `2026-12-15 04:00`, as the window shows a moment.
    pub fn minute(&self) -> String {
        format!("{} {:02}:{:02}", self.date(), self.hour, self.minute)
    }

    /// `2026-12-15_0400`, a name that sorts by time.
    pub fn stamp(&self) -> String {
        format!("{}_{:02}{:02}", self.date(), self.hour, self.minute)
    }

    pub fn day_number(&self) -> i64 {
        day_number(self.year.into(), self.month.into(), self.day.into())
    }
}

/// Days since 1970-01-01.
pub fn day_number(year: i64, month: i64, day: i64) -> i64 {
    crate::codec::days_of(year, month, day)
}

/// The day number of `YYYY-MM-DD`, if it is a real date.
pub fn parse_date(text: &str) -> Option<i64> {
    let mut parts = text.split('-');
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || y.len() != 4 || m.len() != 2 || d.len() != 2 {
        return None;
    }
    let (y, m, d): (i64, i64, i64) = (y.parse().ok()?, m.parse().ok()?, d.parse().ok()?);
    let day = day_number(y, m, d);
    (crate::codec::date_of(day) == (y, m, d)).then_some(day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_counts_days() {
        let t = LocalTime { year: 2026, month: 12, day: 5, hour: 4, minute: 7, second: 9 };
        assert_eq!((t.date(), t.stamp()), ("2026-12-05".to_string(), "2026-12-05_0407".to_string()));
        assert_eq!(day_number(2026, 12, 15) - day_number(2026, 11, 1), 44);
        assert_eq!(day_number(2025, 1, 1) - day_number(2024, 12, 31), 1);
        assert_eq!(parse_date("2026-12-10"), Some(day_number(2026, 12, 10)));
        assert_eq!(parse_date("2026-13-10"), None);
        let now = local_now();
        assert!(now.year >= 2026 && (1..=12).contains(&now.month));
    }
}
