mod callback;
mod decoder;
mod engine;
mod resample;
mod worker;

pub use engine::{
    AudioEngine, Diagnostics, OutputInfo, PlayerCommand, PlayerEvent, SpectrumFrame, TrackSource,
};

type Result<T> = std::result::Result<T, String>;
type Frame = [f32; 2];

#[cfg(test)]
mod tests;
