use chrono::{DateTime, Local, TimeZone};
use std::fmt::Display;

pub fn now_text() -> String {
    text_for(Local::now())
}

pub fn text_for<Tz: TimeZone>(t: DateTime<Tz>) -> String
where
    Tz::Offset: Display,
{
    t.format("%A, %-d %B %Y, %H:%M (UTC%:z)").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    #[test]
    fn formats_weekday_date_time_and_offset() {
        let tz = FixedOffset::east_opt(-5 * 3600).unwrap();
        let t = tz.with_ymd_and_hms(2025, 12, 18, 14, 5, 0).unwrap();
        assert_eq!(text_for(t), "Thursday, 18 December 2025, 14:05 (UTC-05:00)");
    }
}
