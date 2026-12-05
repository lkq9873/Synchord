use jiff::{Timestamp, tz::TimeZone};
use synchord_protocol::{ScheduledRecurrence, ScheduledTiming};

const MAX_TIME: u64 = 253_402_300_799_999;

pub(super) fn validate(timing: &ScheduledTiming) -> Result<(), String> {
    if timing.time_zone.is_empty() || timing.time_zone.len() > 128 {
        return Err("Choose an IANA time zone".into());
    }
    TimeZone::get(&timing.time_zone).map_err(|e| format!("Time zone unavailable: {e}"))?;
    match &timing.recurrence {
        ScheduledRecurrence::Once { at_unix_ms } if *at_unix_ms == 0 || *at_unix_ms > MAX_TIME => {
            return Err("Invalid scheduled instant".into());
        }
        ScheduledRecurrence::Interval {
            anchor_unix_ms,
            every_seconds,
        } if *anchor_unix_ms > MAX_TIME || !(60..=31_536_000).contains(every_seconds) => {
            return Err("Interval must be 60–31,536,000 seconds with a valid anchor".into());
        }
        ScheduledRecurrence::Daily { hour, minute }
        | ScheduledRecurrence::Weekly { hour, minute, .. }
            if *hour > 23 || *minute > 59 =>
        {
            return Err("Invalid local hour or minute".into());
        }
        _ => {}
    }
    if let ScheduledRecurrence::Weekly { weekdays, .. } = &timing.recurrence
        && (weekdays.is_empty()
            || weekdays.len() > 7
            || weekdays.iter().any(|d| !(1..=7).contains(d))
            || (1..=7).any(|d| weekdays.iter().filter(|v| **v == d).count() > 1))
    {
        return Err("Choose distinct ISO weekdays from 1 (Monday) to 7 (Sunday)".into());
    }
    Ok(())
}

/// Strictly after this instant. Calendar recurrence is local wall time; gaps
/// are skipped and the earlier occurrence of a fold is used exactly once.
pub(super) fn next(timing: &ScheduledTiming, after: u64) -> Result<Option<u64>, String> {
    validate(timing)?;
    match &timing.recurrence {
        ScheduledRecurrence::Once { at_unix_ms } => {
            Ok((*at_unix_ms > after).then_some(*at_unix_ms))
        }
        ScheduledRecurrence::Interval {
            anchor_unix_ms: anchor,
            every_seconds,
        } => {
            let step = u64::from(*every_seconds) * 1000;
            if step == 0 {
                return Err("Interval cannot be zero".into());
            }
            let candidate = if *anchor > after {
                Some(*anchor)
            } else {
                ((after - anchor) / step)
                    .checked_add(1)
                    .and_then(|n| n.checked_mul(step))
                    .and_then(|n| anchor.checked_add(n))
            };
            Ok(candidate.filter(|n| *n <= MAX_TIME))
        }
        ScheduledRecurrence::Daily { hour, minute }
        | ScheduledRecurrence::Weekly { hour, minute, .. } => {
            let zone = TimeZone::get(&timing.time_zone).map_err(|e| e.to_string())?;
            let timestamp =
                Timestamp::from_millisecond(i64::try_from(after).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
            let mut date = timestamp.to_zoned(zone.clone()).date();
            for _ in 0..16 {
                let eligible = match &timing.recurrence {
                    ScheduledRecurrence::Weekly { weekdays, .. } => {
                        weekdays.contains(&(date.weekday().to_monday_one_offset() as u8))
                    }
                    _ => true,
                };
                if eligible {
                    let local = date.at(*hour as i8, *minute as i8, 0, 0);
                    let instant = zone
                        .to_ambiguous_timestamp(local)
                        .earlier()
                        .map_err(|e| e.to_string())?;
                    // Earlier shifts a nonexistent time backwards. That is not
                    // the requested local time, so the spring gap is omitted.
                    let millis = instant.as_millisecond();
                    if millis >= 0
                        && millis as u64 > after
                        && instant.to_zoned(zone.clone()).datetime() == local
                    {
                        return Ok(Some(millis as u64));
                    }
                }
                date = match date.tomorrow() {
                    Ok(date) => date,
                    Err(_) => return Ok(None),
                };
            }
            Err("No future occurrence in the supported calendar window".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ms(text: &str) -> u64 {
        text.parse::<Timestamp>().unwrap().as_millisecond() as u64
    }
    fn daily(zone: &str, hour: u8, minute: u8) -> ScheduledTiming {
        ScheduledTiming {
            time_zone: zone.into(),
            recurrence: ScheduledRecurrence::Daily { hour, minute },
        }
    }
    #[test]
    fn local_zones_gaps_and_folds_do_not_shift_or_duplicate_wakeups() {
        assert_eq!(
            next(&daily("Asia/Tokyo", 9, 0), ms("2026-10-17T00:00:00Z")).unwrap(),
            Some(ms("2026-10-18T00:00:00Z"))
        );
        assert_eq!(
            next(
                &daily("America/New_York", 2, 30),
                ms("2026-03-08T00:00:00Z")
            )
            .unwrap(),
            Some(ms("2026-03-09T06:30:00Z"))
        );
        let folded = daily("America/New_York", 1, 30);
        assert_eq!(
            next(&folded, ms("2026-11-01T00:00:00Z")).unwrap(),
            Some(ms("2026-11-01T05:30:00Z"))
        );
        assert_eq!(
            next(&folded, ms("2026-11-01T05:30:00Z")).unwrap(),
            Some(ms("2026-11-02T06:30:00Z"))
        );
    }
    #[test]
    fn anchored_intervals_and_iso_weekdays_skip_to_the_future() {
        let mut t = ScheduledTiming {
            time_zone: "UTC".into(),
            recurrence: ScheduledRecurrence::Interval {
                anchor_unix_ms: 1000,
                every_seconds: 60,
            },
        };
        assert_eq!(next(&t, 181000).unwrap(), Some(241000));
        t.recurrence = ScheduledRecurrence::Weekly {
            weekdays: vec![1],
            hour: 9,
            minute: 0,
        };
        assert_eq!(
            next(&t, ms("2026-10-17T00:00:00Z")).unwrap(),
            Some(ms("2026-10-19T09:00:00Z"))
        );
        t.time_zone = "not/a/zone".into();
        assert!(validate(&t).is_err());
    }
}
