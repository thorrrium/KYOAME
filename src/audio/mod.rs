mod callback;
mod decoder;
mod dsp;
mod engine;
mod inspect;
mod queue_order;
mod resample;
mod spectrum;
mod tap;
mod worker;

pub use dsp::equalizer::{EqPreset, EqState, FREQUENCIES as EQ_FREQUENCIES};
pub use engine::{
    AudioEngine, Diagnostics, OutputInfo, PlayerCommand, PlayerEvent, RepeatMode, SpectrumFrame,
    TrackSource,
};
pub use queue_order::{shuffled_queue, shuffled_round};
pub use spectrum::SpectrumSettings;

type Result<T> = std::result::Result<T, String>;
type Frame = [f32; 2];

#[cfg(test)]
mod tests;

#[cfg(test)]
mod tap_tests;
