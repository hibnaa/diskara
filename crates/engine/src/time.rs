//! Calendar conversion without a date library.
use diskara_platform::local_offset;

const DAY: i64 = 86_400;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Date {
    pub year: i64,
    pub month: u32,
    pub day: u32,
}
/// Days since 1970 in the proleptic Gregorian calendar.
pub fn days(d: Date) -> i64 {
    let y = d.year - i64::from(d.month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let shifted = i64::from((d.month + 9) % 12);
    let doy = (153 * shifted + 2) / 5 + i64::from(d.day) - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}
pub fn date(days: i64) -> Date {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    Date {
        year: yoe + era * 400 + i64::from(month <= 2),
        month,
        day: (doy - (153 * mp + 2) / 5 + 1) as u32,
    }
}
/// `2026-12-27 03:15` in local time.
pub fn format(seconds: u32) -> String {
    let t = i64::from(seconds) + i64::from(local_offset(seconds));
    let d = date(t.div_euclid(DAY));
    let s = t.rem_euclid(DAY);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        d.year,
        d.month,
        d.day,
        s / 3600,
        s % 3600 / 60
    )
}
/// Unix time at which a local calendar day starts.
pub fn day_start(d: Date) -> u32 {
    let t = days(d) * DAY;
    let clamp = |t: i64| t.clamp(0, u32::MAX.into()) as u32;
    clamp(t - i64::from(local_offset(clamp(t))))
}
pub fn now() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().min(u32::MAX.into()) as u32)
}
pub fn today() -> Date {
    let n = now();
    date((i64::from(n) + i64::from(local_offset(n))).div_euclid(DAY))
}

/// Half-open range covered by `2026`, `2026-12` or `2026-12-27`.
pub fn period(s: &str) -> Option<(u32, u32)> {
    let mut parts = s.split(['-', '.', '/']);
    let year: i64 = parts.next().filter(|y| y.len() == 4)?.parse().ok()?;
    let month: Option<u32> = parts.next().map(str::parse).transpose().ok()?;
    let day: Option<u32> = parts.next().map(str::parse).transpose().ok()?;
    if parts.next().is_some() || !(1970..=2105).contains(&year) {
        return None;
    }
    let first = Date {
        year,
        month: month.unwrap_or(1),
        day: day.unwrap_or(1),
    };
    // Rejects months above twelve and days beyond the end of a month.
    if first.month == 0 || first.month > 12 || date(days(first)) != first {
        return None;
    }
    let next = match (month, day) {
        (None, _) => Date {
            year: year + 1,
            ..first
        },
        (Some(12), None) => Date {
            year: year + 1,
            month: 1,
            day: 1,
        },
        (Some(m), None) => Date {
            month: m + 1,
            ..first
        },
        _ => date(days(first) + 1),
    };
    Some((day_start(first), day_start(next)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn calendar_roundtrip_and_periods() {
        for d in (-200_000..200_000).step_by(17) {
            assert_eq!(days(date(d)), d);
        }
        let d = date(20_449);
        assert_eq!((d.year, d.month, d.day), (2025, 12, 27));
        let (a, b) = period("2024-02-29").unwrap();
        assert!((82_800..=90_000).contains(&(b - a)));
        let (a, b) = period("2024").unwrap();
        assert_eq!((b - a) / 86_400, 366);
        assert_eq!(period("2024-12").unwrap().1, period("2025").unwrap().0);
        for bad in ["2023-02-29", "2023-13", "23", "2023-1-1-1", "x"] {
            assert_eq!(period(bad), None, "{bad}");
        }
        assert!(format(a).starts_with("2024-01-01 0"));
    }
}
