//! Timestamp source. [`Clock`] is injectable so tests can control `created_at`
//! / `updated_at` deterministically without sleeping.

/// Abstraction over "now" so tests get deterministic timestamps.
pub trait Clock {
    /// Current time as ISO-8601 UTC (e.g. `2024-01-01T00:00:00Z`).
    fn now_iso(&self) -> String;
}

/// Real wall clock.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_iso(&self) -> String {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        iso_from_unix_epoch(secs)
    }
}

/// Howard Hinnant's `civil_from_days`: days since Unix epoch -> (year, month, day).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

fn iso_from_unix_epoch(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let (y, m, d) = civil_from_days(days);
    let rem = secs % 86_400;
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Fixed timestamps for deterministic tests (cheap to clone: interior `Arc`).
#[derive(Clone)]
pub struct TestClock(std::sync::Arc<std::sync::Mutex<String>>);

impl TestClock {
    pub fn new(initial: &str) -> Self {
        TestClock(std::sync::Arc::new(std::sync::Mutex::new(
            initial.to_string(),
        )))
    }
    /// Replace the current time (e.g. between two `add` calls in a test).
    pub fn set(&self, iso: &str) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = iso.to_string();
    }
}

impl Clock for TestClock {
    fn now_iso(&self) -> String {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_utc_iso() {
        assert_eq!(iso_from_unix_epoch(1_704_067_200), "2024-01-01T00:00:00Z");
        assert_eq!(iso_from_unix_epoch(0), "1970-01-01T00:00:00Z");
        assert_eq!(
            iso_from_unix_epoch(1_704_067_200 + 3661),
            "2024-01-01T01:01:01Z"
        );
        // leap day sanity: 2024-02-29T12:00:00Z == 1704067200 + 59d + 12h
        assert_eq!(iso_from_unix_epoch(1_709_208_000), "2024-02-29T12:00:00Z");
    }
}
