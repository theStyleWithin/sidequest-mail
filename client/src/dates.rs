//! UTC date formatting from unix seconds, without a timezone database.
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

pub struct Civil {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// 0 = Sunday.
    pub weekday: usize,
}

pub fn civil(ts: i64) -> Civil {
    let days = ts.div_euclid(86_400);
    let secs = ts.rem_euclid(86_400) as u32;
    // Howard Hinnant's days-to-civil algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    Civil { year, month, day, hour: secs / 3600, minute: secs % 3600 / 60, second: secs % 60, weekday: (days + 4).rem_euclid(7) as usize }
}

/// "2026-12-23", for file names.
pub fn iso_day(ts: i64) -> String {
    let c = civil(ts);
    format!("{:04}-{:02}-{:02}", c.year, c.month, c.day)
}

/// For the message list: "Nov 18" this year, "2025-11-18" earlier.
pub fn short(ts: i64, now: i64) -> String {
    let (c, n) = (civil(ts), civil(now));
    if c.year == n.year { format!("{} {}", MONTHS[c.month as usize - 1], c.day) } else { format!("{:04}-{:02}-{:02}", c.year, c.month, c.day) }
}

/// For the reading pane: "Wed, 18 Nov 2026, 09:14 UTC".
pub fn long(ts: i64) -> String {
    let c = civil(ts);
    format!("{}, {} {} {}, {:02}:{:02} UTC", DAYS[c.weekday], c.day, MONTHS[c.month as usize - 1], c.year, c.hour, c.minute)
}

/// For the Date header of outgoing mail.
pub fn rfc2822(ts: i64) -> String {
    let c = civil(ts);
    format!("{}, {} {} {} {:02}:{:02}:{:02} +0000", DAYS[c.weekday], c.day, MONTHS[c.month as usize - 1], c.year, c.hour, c.minute, c.second)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_known_instants() {
        let ts = 1_794_993_240; // Wed, 18 Nov 2026 09:14:00 UTC
        assert_eq!(long(ts), "Wed, 18 Nov 2026, 09:14 UTC");
        assert_eq!(rfc2822(ts), "Wed, 18 Nov 2026 09:14:00 +0000");
        assert_eq!(short(ts, ts + 86_400), "Nov 18");
        assert_eq!(short(ts, ts + 400 * 86_400), "2026-11-18");
        assert_eq!(rfc2822(0), "Thu, 1 Jan 1970 00:00:00 +0000");
        assert_eq!(rfc2822(951_782_400), "Tue, 29 Feb 2000 00:00:00 +0000"); // leap day
        assert_eq!(rfc2822(-1), "Wed, 31 Dec 1969 23:59:59 +0000");
    }
}
