//! The clock and dates in the person's own words and order (their locale's `LC_TIME`, which
//! Plasma sets from its Region & Language page).

use std::ffi::{CStr, CString};

/// glibc's names for two facts `langinfo.h` has no portable name for.
const FIRST_WEEKDAY: libc::nl_item = 0x2_0068;
const WEEK_FIRST_DAY: libc::nl_item = 0x2_0066;

/// Takes the session's own language and formats. Once, before any other thread starts.
pub fn start() {
    // SAFETY: called first thing in `main`, while this is the only thread.
    unsafe {
        libc::setlocale(libc::LC_TIME, c"".as_ptr());
    }
}

fn now() -> libc::tm {
    // SAFETY: both calls only fill our own locals.
    unsafe {
        let at = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&at, &mut tm);
        tm
    }
}

fn format(f: &str, tm: &libc::tm) -> String {
    let Ok(f) = CString::new(f) else { return String::new() };
    let mut buf = [0u8; 192];
    // SAFETY: strftime writes at most `buf.len()` bytes and says how many.
    let n = unsafe { libc::strftime(buf.as_mut_ptr().cast(), buf.len(), f.as_ptr(), tm) };
    String::from_utf8_lossy(&buf[..n]).trim().to_owned()
}

fn langinfo(item: libc::nl_item) -> String {
    // SAFETY: a string of the C library, copied at once.
    unsafe {
        let p = libc::nl_langinfo(item);
        if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
    }
}

/// A locale's time format without its seconds: "%H:%M", or "%-I:%M %p" on 12-hour clocks.
fn without_seconds(f: &str) -> String {
    let f = f.replace("%r", "%I:%M:%S %p").replace("%T", "%H:%M:%S").replace(":%S", "").replace(".%S", "").replace("%I", "%-I").replace("%l", "%-I");
    if f.contains("%M") || f.contains("%R") { f } else { "%H:%M".into() }
}

/// The time without seconds, and the short date.
pub fn time_and_date() -> (String, String) {
    let t = now();
    (format(&without_seconds(&langinfo(libc::T_FMT)), &t), format("%x", &t))
}

/// Whether dates here name the month before the day ("12/15/2026").
fn month_first() -> bool {
    let f = langinfo(libc::D_FMT);
    f.contains("%D") || matches!((f.find("%m"), f.find("%d").or(f.find("%e"))), (Some(m), Some(d)) if m < d && !f.starts_with("%Y") && !f.starts_with("%F"))
}

/// Today in full ("Tuesday, December 15, 2026", or with the day first where that is the custom).
pub fn long_date() -> String {
    format(if month_first() { "%A, %B %-d, %Y" } else { "%A, %-d %B %Y" }, &now())
}

/// Today, as (year, month 1-12, day).
pub fn today() -> (i32, u32, u32) {
    let t = now();
    (t.tm_year + 1900, t.tm_mon as u32 + 1, t.tm_mday as u32)
}

/// The first day of the week here, 0 for Sunday … 6 for Saturday.
pub fn first_weekday() -> u32 {
    // SAFETY: the first is a string of at least one byte, the second a number the C library
    // hands over in the pointer's place.
    let (day, origin) = unsafe {
        let p = libc::nl_langinfo(FIRST_WEEKDAY);
        let first = if p.is_null() { 1 } else { u32::from(*p.cast::<u8>()) };
        (first, libc::nl_langinfo(WEEK_FIRST_DAY) as usize as u32)
    };
    // Days count from 1 at the week's origin: a Sunday (30 November 1997) or the Monday after.
    let monday = u32::from(origin == 19_971_201);
    if (1..=7).contains(&day) { (day - 1 + monday) % 7 } else { 1 }
}

/// A date in the person's words: `format` as Windows writes it ("MMMM yyyy", "ddd", …).
pub fn date_text(y: i32, m: u32, d: u32, f: &str) -> String {
    // SAFETY: a plain struct of numbers; all zero is a valid value.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    (tm.tm_year, tm.tm_mon, tm.tm_mday) = (y - 1900, m as i32 - 1, d as i32);
    tm.tm_wday = crate::panels::weekday(y, m, d) as i32;
    let f = match f {
        // (%OB: the month's name on its own, where that differs from its name in a date.)
        "MMMM yyyy" => "%OB %Y",
        "ddd" => "%a",
        _ if month_first() => "%A, %B %-d, %Y",
        _ => "%A, %-d %B %Y",
    };
    format(f, &tm)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_lose_their_seconds() {
        assert_eq!(without_seconds("%H:%M:%S"), "%H:%M");
        assert_eq!(without_seconds("%r"), "%-I:%M %p");
        assert_eq!(without_seconds("%I:%M:%S %p"), "%-I:%M %p");
        assert_eq!(without_seconds("%T"), "%H:%M");
        assert_eq!(without_seconds("%H.%M.%S"), "%H.%M");
        assert_eq!(without_seconds(""), "%H:%M");
        assert_eq!(time_and_date().0.matches(':').count(), 1);
    }

    #[test]
    fn dates_are_written_out() {
        // (Tests run in the C locale: English, the month first, weeks from Sunday.)
        assert_eq!(date_text(2026, 12, 15, "dddd, MMMM d, yyyy"), "Tuesday, December 15, 2026");
        assert_eq!(date_text(2026, 12, 15, "MMMM yyyy"), "December 2026");
        assert_eq!(date_text(2026, 12, 15, "ddd"), "Tue");
        assert_eq!(first_weekday(), 0);
        let (y, m, d) = today();
        assert!(y >= 2026 && (1..=12).contains(&m) && (1..=31).contains(&d));
    }
}
