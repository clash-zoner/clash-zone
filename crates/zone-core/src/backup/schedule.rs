use std::time::{Duration, SystemTime};

use crate::settings::BackupSchedule;

/// Whether a scheduled backup should run now.
///
/// `last_backup` is when the newest backup was made, `None` if there is none yet. A clock that
/// went backwards past `last_backup` is not due; it catches up once the clock does.
pub fn due(last_backup: Option<SystemTime>, schedule: BackupSchedule, now: SystemTime) -> bool {
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);
    let interval = match schedule {
        BackupSchedule::Off => None,
        BackupSchedule::Daily => Some(DAY),
        BackupSchedule::Weekly => Some(7 * DAY),
    };
    match (interval, last_backup) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(interval), Some(last)) => now
            .duration_since(last)
            .is_ok_and(|elapsed| elapsed >= interval),
    }
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use super::*;

    #[test]
    fn decides_by_schedule_and_age() {
        let hours = |count: u64| UNIX_EPOCH + Duration::from_secs(count * 3600);
        let now = hours(10_000);
        let cases = [
            (None, BackupSchedule::Off),
            (None, BackupSchedule::Daily),
            (Some(hours(10_000 - 23)), BackupSchedule::Daily),
            (Some(hours(10_000 - 24)), BackupSchedule::Daily),
            (Some(hours(10_000 - 25)), BackupSchedule::Daily),
            (Some(hours(10_000 - 25)), BackupSchedule::Weekly),
            (Some(hours(10_000 - 24 * 7)), BackupSchedule::Weekly),
            (Some(hours(10_000 - 24 * 365)), BackupSchedule::Off),
            (Some(hours(10_001)), BackupSchedule::Daily),
        ];
        assert_eq!(
            cases.map(|(last, schedule)| due(last, schedule, now)),
            [false, true, false, true, true, false, true, false, false]
        );
    }
}
