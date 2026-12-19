//! 本机时间格式化：只把 SystemTime 转成本地可见文本，供适配器的额度/重置说明使用。
//! 界面层仍用自己的 `view::when`；此处不依赖 Windows 之外的任何东西。

use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    Storage::FileSystem::FileTimeToLocalFileTime,
    System::Time::FileTimeToSystemTime,
};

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
}
