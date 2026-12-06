//! The time on the PC's clock, as the two logs print it.

/// A date and time of day, to the millisecond.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub year: u32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub millis: u32,
}

impl Stamp {
    /// "2026-11-27 12:03:04", as error.log has it.
    // Why: .NET's "yyyy-MM-dd HH:mm:ss" pads every part with zeros, whatever the PC's language.
    pub fn to_seconds(self) -> String {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    /// "2026-11-27 12:03:04.512", as display.log has it (.NET's "yyyy-MM-dd HH:mm:ss.fff").
    pub fn to_millis(self) -> String {
        format!("{}.{:03}", self.to_seconds(), self.millis)
    }
}

/// Now, in the PC's own time zone (.NET's DateTime.Now).
#[cfg(windows)]
pub fn now() -> Stamp {
    // SAFETY: GetLocalTime takes no arguments and returns a plain struct.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    Stamp {
        year: t.wYear.into(),
        month: t.wMonth.into(),
        day: t.wDay.into(),
        hour: t.wHour.into(),
        minute: t.wMinute.into(),
        second: t.wSecond.into(),
        millis: t.wMilliseconds.into(),
    }
}

/// Now, in UTC: the app only runs on Windows, and elsewhere the checks need a time, not the right time zone.
#[cfg(not(windows))]
pub fn now() -> Stamp {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let (days, secs) = (since.as_secs() / 86_400, since.as_secs() % 86_400);
    // Days since 1970 to a date: the usual era arithmetic (a 400-year cycle starting on 1 March).
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    Stamp {
        year: (yoe + era * 400 + u64::from(month <= 2)) as u32,
        month: month as u32,
        day: (doy - (153 * mp + 2) / 5 + 1) as u32,
        hour: (secs / 3600) as u32,
        minute: (secs % 3600 / 60) as u32,
        second: (secs % 60) as u32,
        millis: since.subsec_millis(),
    }
}
