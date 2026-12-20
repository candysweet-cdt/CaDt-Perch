//! 本机时间格式化：只把 SystemTime 转成本地可见文本，供适配器的额度/重置说明使用。
//! 界面层仍用自己的 `view::when`；此处不依赖 Windows 之外的任何东西。

use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    Storage::FileSystem::{FileTimeToLocalFileTime, LocalFileTimeToFileTime},
    System::Time::{FileTimeToSystemTime, SystemTimeToFileTime},
};

/// 本机日历时间拆解（本地时区）。`weekday`：周一=0 … 周日=6。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct LocalDateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

pub(crate) fn is_leap_year(year: u16) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

pub(crate) fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// 纯算法求公历星期几（周一=0 … 周日=6）；不合法日期返回 None。
pub(crate) fn weekday_from_ymd(year: u16, month: u8, day: u8) -> Option<u8> {
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    let mut y = i32::from(year);
    let m = i32::from(month);
    if m < 3 {
        y -= 1;
    }
    // Sakamoto 算法：返回 0=周日 .. 6=周六，再转成 0=周一 .. 6=周日。
    let t = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let dow_sun0 = (y + y / 4 - y / 100 + y / 400 + t[(m - 1) as usize] + i32::from(day)) % 7;
    Some(((dow_sun0 + 6) % 7) as u8)
}

fn system_time_from_unix(secs: u64) -> Option<SYSTEMTIME> {
    let ticks = secs
        .checked_mul(10_000_000)?
        .checked_add(116_444_736_000_000_000)?;
    let ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut st = SYSTEMTIME::default();
    // SAFETY: 输入输出都是栈上有效结构，不保留指针。
    let ok = unsafe { FileTimeToSystemTime(&ft, &mut st) };
    (ok != 0).then_some(st)
}

fn unix_secs_from_system_time(st: &SYSTEMTIME) -> Option<u64> {
    let mut ft = FILETIME::default();
    // SAFETY: 输入输出都是栈上有效结构，不保留指针。
    let ok = unsafe { SystemTimeToFileTime(st, &mut ft) };
    if ok == 0 {
        return None;
    }
    let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
    ticks
        .checked_sub(116_444_736_000_000_000)
        .map(|diff| diff / 10_000_000)
}

fn from_local_st(st: SYSTEMTIME) -> LocalDateTime {
    LocalDateTime {
        year: st.wYear,
        month: st.wMonth as u8,
        day: st.wDay as u8,
        // SYSTEMTIME.wDayOfWeek：0=周日。
        weekday: ((st.wDayOfWeek + 6) % 7) as u8,
        hour: st.wHour as u8,
        minute: st.wMinute as u8,
        second: st.wSecond as u8,
    }
}

fn to_local_st(dt: LocalDateTime) -> Option<SYSTEMTIME> {
    if !(1..=12).contains(&dt.month)
        || dt.day < 1
        || dt.day > days_in_month(dt.year, dt.month)
        || dt.hour > 23
        || dt.minute > 59
        || dt.second > 59
    {
        return None;
    }
    let weekday = weekday_from_ymd(dt.year, dt.month, dt.day)?;
    Some(SYSTEMTIME {
        wYear: dt.year,
        wMonth: u16::from(dt.month),
        wDayOfWeek: u16::from((weekday + 1) % 7),
        wDay: u16::from(dt.day),
        wHour: u16::from(dt.hour),
        wMinute: u16::from(dt.minute),
        wSecond: u16::from(dt.second),
        wMilliseconds: 0,
    })
}

/// 将 `SystemTime` 拆解为本机完整日历时间。
pub(crate) fn local_parts(at: SystemTime) -> Option<LocalDateTime> {
    local(at).map(from_local_st)
}

/// 将 Unix 秒拆解为本机完整日历时间。
pub(crate) fn unix_to_local_parts(secs: u64) -> Option<LocalDateTime> {
    from_unix_secs(secs).and_then(local_parts)
}

/// 将本机日历时间（精确到秒）换算为 UTC Unix 秒；使用系统本地时区规则（含夏令时）。
pub(crate) fn local_to_unix_secs(dt: LocalDateTime) -> Option<u64> {
    let local_st = to_local_st(dt)?;
    let mut local_ft = FILETIME::default();
    let mut utc_ft = FILETIME::default();
    let mut utc_st = SYSTEMTIME::default();
    // SAFETY: 所有结构均在栈上有效，Win32 按当前系统时区做本地→UTC 转换。
    let ok = unsafe {
        SystemTimeToFileTime(&local_st, &mut local_ft) != 0
            && LocalFileTimeToFileTime(&local_ft, &mut utc_ft) != 0
            && FileTimeToSystemTime(&utc_ft, &mut utc_st) != 0
    };
    if !ok {
        return None;
    }
    unix_secs_from_system_time(&utc_st)
}

/// 在本地日历上加减分钟（纯日历步进，不跨时区重新查表），返回规整后的 `LocalDateTime`。
pub(crate) fn add_local_minutes(dt: LocalDateTime, delta_minutes: i64) -> Option<LocalDateTime> {
    let days = days_from_civil(i64::from(dt.year), dt.month, dt.day)?;
    let total_minutes = i64::from(dt.hour) * 60 + i64::from(dt.minute) + delta_minutes;
    let extra_days = total_minutes.div_euclid(1440);
    let minute_of_day = total_minutes.rem_euclid(1440);
    let (year, month, day) = civil_from_days(days + extra_days);
    let year = u16::try_from(year).ok()?;
    let weekday = weekday_from_ymd(year, month, day)?;
    Some(LocalDateTime {
        year,
        month,
        day,
        weekday,
        hour: (minute_of_day / 60) as u8,
        minute: (minute_of_day % 60) as u8,
        second: dt.second,
    })
}

fn days_from_civil(year: i64, month: u8, day: u8) -> Option<i64> {
    if !(1..=12).contains(&month) || day < 1 {
        return None;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (i64::from(month) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

fn civil_from_days(days: i64) -> (i64, u8, u8) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i64::from(month <= 2);
    (year, month as u8, day as u8)
}

fn local(at: SystemTime) -> Option<SYSTEMTIME> {
    let ticks = at
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos()
        .checked_div(100)?
        .try_into()
        .ok()
        .and_then(|t: u64| t.checked_add(116_444_736_000_000_000))?;
    let ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut local = FILETIME::default();
    let mut st = SYSTEMTIME::default();
    // SAFETY: 输入输出都是本地结构，调用期间存活，不保留指针。
    unsafe {
        if FileTimeToLocalFileTime(&ft, &mut local) == 0
            || FileTimeToSystemTime(&local, &mut st) == 0
        {
            return None;
        }
    }
    Some(st)
}

/// 本机日期（年、月、日），用于领取台账按自然日判定。
pub(crate) fn local_date(at: SystemTime) -> Option<(u16, u16, u16)> {
    let st = local(at)?;
    Some((st.wYear, st.wMonth, st.wDay))
}

/// `HH:MM` 本地时间；越界时间返回 `None`。
pub(crate) fn local_hm(at: SystemTime) -> Option<String> {
    let st = local(at)?;
    Some(format!("{:02}:{:02}", st.wHour, st.wMinute))
}

/// `HH:MM:SS` 本地时间；越界时间返回 `None`。
pub(crate) fn local_hms(at: SystemTime) -> Option<String> {
    let st = local(at)?;
    Some(format!(
        "{:02}:{:02}:{:02}",
        st.wHour, st.wMinute, st.wSecond
    ))
}

/// `YYYY-MM-DD HH:MM` 本地时间；越界时间返回 `None`。
pub(crate) fn local_ymd_hm(at: SystemTime) -> Option<String> {
    let st = local(at)?;
    Some(format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute
    ))
}

/// `MM/DD HH:MM:SS` 本地时间；用于展示错峰触发等精确到秒的排期。
pub(crate) fn local_md_hms(at: SystemTime) -> Option<String> {
    let st = local(at)?;
    Some(format!(
        "{:02}/{:02} {:02}:{:02}:{:02}",
        st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    ))
}

/// `MM/DD HH:MM` 本地时间；越界时间返回 `None`。
pub(crate) fn local_datetime(at: SystemTime) -> Option<String> {
    let st = local(at)?;
    Some(format!(
        "{:02}/{:02} {:02}:{:02}",
        st.wMonth, st.wDay, st.wHour, st.wMinute
    ))
}

/// 本地时间的当天分钟数（0–1439）；供时段判定使用。
pub(crate) fn local_minute(at: SystemTime) -> Option<u32> {
    let st = local(at)?;
    Some(u32::from(st.wHour) * 60 + u32::from(st.wMinute))
}

/// 本地时间下的一周内序号（周一=0…周日=6）与小时（0–23）。
pub(crate) fn local_weekday_hour(at: SystemTime) -> Option<(u8, u8)> {
    let st = local(at)?;
    // SYSTEMTIME.wDayOfWeek：0=周日。
    let weekday = ((st.wDayOfWeek + 6) % 7) as u8;
    Some((weekday, st.wHour as u8))
}

/// 把 Unix 秒转换为 SystemTime（0 或越界时返回 None）。
pub(crate) fn from_unix_secs(secs: u64) -> Option<SystemTime> {
    if secs == 0 {
        return None;
    }
    UNIX_EPOCH.checked_add(std::time::Duration::from_secs(secs))
}

/// 当前 Unix 秒。
pub(crate) fn unix_secs(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 把 SystemTime 格式化为 UTC 的 `YYYY-MM-DDTHH:MM:SSZ`（与 Antigravity 凭据 expiry 同形）。
pub(crate) fn format_rfc3339_utc(at: SystemTime) -> Option<String> {
    let secs = at.duration_since(UNIX_EPOCH).ok()?.as_secs();
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i64::from(month <= 2);
    let (hour, minute, second) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z"
    ))
}

/// 解析 `YYYY-MM-DDTHH:MM:SSZ` 形式的 RFC 3339 时间（忽略小数秒与 `+00:00`）。
pub(crate) fn parse_rfc3339(text: &str) -> Option<SystemTime> {
    let text = text.trim();
    let bytes = text.as_bytes();
    if bytes.len() < 19
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't' | b' ')
    {
        return None;
    }
    let year: i64 = text.get(0..4)?.parse().ok()?;
    let month: u32 = text.get(5..7)?.parse().ok()?;
    let day: u32 = text.get(8..10)?.parse().ok()?;
    let hour: u64 = text.get(11..13)?.parse().ok()?;
    let minute: u64 = text.get(14..16)?.parse().ok()?;
    let second: u64 = text.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + (hour * 3600 + minute * 60 + second) as i64;
    u64::try_from(secs).ok().and_then(from_unix_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rfc3339_and_formats_local_inputs() {
        let at = parse_rfc3339("2026-12-18T06:30:00Z").unwrap();
        assert_eq!(unix_secs(at), 1_797_575_400);
        assert!(local_hm(at).is_some());
        assert!(local_datetime(at).is_some());
        assert!(parse_rfc3339("bad").is_none());
        assert!(from_unix_secs(0).is_none());
        assert_eq!(
            format_rfc3339_utc(at).as_deref(),
            Some("2026-12-18T06:30:00Z")
        );
    }

    #[test]
    fn calendar_math_and_local_round_trip_work_across_leap_year() {
        assert!(is_leap_year(2024));
        assert!(!is_leap_year(2025));
        assert!(!is_leap_year(1900));
        assert!(is_leap_year(2000));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2025, 2), 28);
        // 2026-12-20 是周日（6），2026-12-25 是周五（4）。
        assert_eq!(weekday_from_ymd(2026, 12, 20), Some(6));
        assert_eq!(weekday_from_ymd(2026, 12, 25), Some(4));
        assert_eq!(weekday_from_ymd(2026, 2, 29), None);

        let fri = LocalDateTime {
            year: 2026,
            month: 12,
            day: 25,
            weekday: 4,
            hour: 21,
            minute: 0,
            second: 0,
        };
        let next_day = add_local_minutes(fri, 180).unwrap();
        assert_eq!(
            (
                next_day.year,
                next_day.month,
                next_day.day,
                next_day.weekday
            ),
            (2026, 12, 26, 5)
        );
        let secs = local_to_unix_secs(fri).unwrap();
        let back = unix_to_local_parts(secs).unwrap();
        assert_eq!(back, fri);
        assert!(local_ymd_hm(from_unix_secs(secs).unwrap()).is_some());
        assert!(local_md_hms(from_unix_secs(secs).unwrap()).is_some());
        assert!(local_hms(from_unix_secs(secs).unwrap()).is_some());
    }
}
