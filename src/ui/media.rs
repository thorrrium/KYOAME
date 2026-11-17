use std::{sync::mpsc, time::Duration};

use eframe::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
};

pub struct Media {
    controls: MediaControls,
    events: mpsc::Receiver<MediaControlEvent>,
    metadata: Option<(usize, Duration)>,
    playback: MediaPlayback,
}

impl Media {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Result<Self, String> {
        let handle = cc.window_handle().map_err(|error| error.to_string())?;
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return Err("не получено окно Windows".into());
        };
        let mut controls = MediaControls::new(PlatformConfig {
            dbus_name: "pslsvt_snd",
            display_name: "PSLSVT // SND",
            hwnd: Some(handle.hwnd.get() as *mut std::ffi::c_void),
        })
        .map_err(|error| error.to_string())?;
        let (tx, events) = mpsc::channel();
        let ctx = cc.egui_ctx.clone();
        controls
            .attach(move |event| {
                if tx.send(event).is_ok() {
                    ctx.request_repaint();
                }
            })
            .map_err(|error| error.to_string())?;
        controls
            .set_playback(MediaPlayback::Stopped)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            controls,
            events,
            metadata: None,
            playback: MediaPlayback::Stopped,
        })
    }

    pub fn events(&self) -> impl Iterator<Item = MediaControlEvent> + '_ {
        self.events.try_iter()
    }

    pub fn refresh(
        &mut self,
        track: Option<(usize, &str)>,
        total: f64,
        seconds: f64,
        playing: bool,
    ) -> Result<(), souvlaki::Error> {
        let duration = Duration::try_from_secs_f64(total).unwrap_or_default();
        if let Some((index, title)) = track
            && self.metadata != Some((index, duration))
        {
            self.controls.set_metadata(MediaMetadata {
                title: Some(title),
                duration: Some(duration),
                ..Default::default()
            })?;
            self.metadata = Some((index, duration));
        }
        let progress = Some(MediaPosition(Duration::from_secs(seconds as u64)));
        let playback = match (track, playing) {
            (None, _) => MediaPlayback::Stopped,
            (Some(_), true) => MediaPlayback::Playing { progress },
            (Some(_), false) => MediaPlayback::Paused { progress },
        };
        if playback != self.playback {
            self.controls.set_playback(playback.clone())?;
            self.playback = playback;
        }
        Ok(())
    }
}
