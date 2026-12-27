use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Default)]
pub(super) struct Clock {
    conn: Option<rusqlite::Connection>,
    sample: Option<(u64, Instant)>,
    next_sample: Option<Instant>,
}

impl Clock {
    pub(super) fn label(&mut self) -> String {
        let now = Instant::now();
        if self.next_sample.is_none_or(|next| now >= next) {
            if let Some(seconds) = local_seconds(&mut self.conn) {
                self.sample = Some((seconds, now));
            }
            self.next_sample = Some(now + Duration::from_secs(60));
        }
        let utc = || {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
        };
        let seconds = self.sample.map_or_else(utc, |(seconds, at)| {
            seconds + now.saturating_duration_since(at).as_secs()
        }) % 86_400;
        format!(
            "{:02}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    }
}

fn local_seconds(conn: &mut Option<rusqlite::Connection>) -> Option<u64> {
    if conn.is_none() {
        *conn = rusqlite::Connection::open_in_memory().ok();
    }
    let db = conn.as_ref()?;
    let text: String = db
        .query_row("SELECT strftime('%H:%M:%S', 'now', 'localtime')", [], |row| {
            row.get(0)
        })
        .ok()?;
    let mut fields = text.trim().split(':');
    let hours = fields.next()?.parse::<u64>().ok()?;
    let minutes = fields.next()?.parse::<u64>().ok()?;
    let seconds = fields.next()?.parse::<u64>().ok()?;
    Some(hours * 3600 + minutes * 60 + seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_reads_local_time_without_subprocesses() {
        let mut conn = None;
        let seconds = local_seconds(&mut conn);
        assert!(seconds.is_some_and(|s| s < 86_400));

        let mut clock = Clock::default();
        let label = clock.label();
        let bytes = label.as_bytes();
        assert_eq!(bytes.len(), 8);
        assert_eq!(bytes[2], b':');
        assert_eq!(bytes[5], b':');
    }
}
