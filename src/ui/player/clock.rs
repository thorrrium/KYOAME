use std::{
    process::Command,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Default)]
pub(super) struct Clock {
    sample: Option<(u64, Instant)>,
    pending: Option<Receiver<Option<(u64, Instant)>>>,
    next_sample: Option<Instant>,
}

impl Clock {
    pub(super) fn label(&mut self) -> String {
        let now = Instant::now();
        if let Some(receiver) = &self.pending {
            match receiver.try_recv() {
                Ok(sample) => {
                    self.sample = sample;
                    self.pending = None;
                }
                Err(TryRecvError::Disconnected) => self.pending = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.pending.is_none() && self.next_sample.is_none_or(|next| now >= next) {
            let (sender, receiver) = mpsc::channel();
            std::thread::spawn(move || {
                let sample = local_seconds().map(|seconds| (seconds, Instant::now()));
                let _ = sender.send(sample);
            });
            self.pending = Some(receiver);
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

fn local_seconds() -> Option<u64> {
    // Read local time off the UI thread without adding a calendar dependency.
    #[cfg(windows)]
    let result = {
        use std::os::windows::process::CommandExt;
        Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Get-Date -Format HH:mm:ss",
            ])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .output()
    };
    #[cfg(not(windows))]
    let result = Command::new("date").arg("+%H:%M:%S").output();
    let Ok(output) = result else {
        return None;
    };
    if !output.status.success() {
        return None;
    }
    let mut fields = std::str::from_utf8(&output.stdout).ok()?.trim().split(':');
    let hours = fields.next()?.parse::<u64>().ok()?;
    let minutes = fields.next()?.parse::<u64>().ok()?;
    let seconds = fields.next()?.parse::<u64>().ok()?;
    Some(hours * 3600 + minutes * 60 + seconds)
}
