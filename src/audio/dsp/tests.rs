use super::{
    equalizer::{EqParameters, EqPreset, Equalizer},
    validation,
};

#[test]
fn sine_grid_matches_requested_response_within_half_db() -> Result<(), String> {
    let report = validation::response_report()?;
    println!("{report}");
    Ok(())
}

#[test]
fn bass_and_twelve_db_do_not_clip_before_the_final_clamp() -> Result<(), String> {
    let report = validation::clipping_report()?;
    println!("{report}");
    Ok(())
}

#[test]
fn parameters_update_only_every_32_frames_then_stop_recalculating() -> Result<(), String> {
    let parameters = EqParameters::new(48_000);
    parameters.set_band(2, 12.0)?;
    let mut eq = Equalizer::new(48_000);
    assert_no_alloc::assert_no_alloc(|| {
        eq.advance(&parameters);
        let first = eq.current_db[2];
        let updates = eq.updates;
        for _ in 0..31 {
            eq.advance(&parameters);
        }
        assert_eq!(eq.current_db[2], first);
        assert_eq!(eq.updates, updates);
        eq.advance(&parameters);
        assert!(eq.current_db[2] > first);
        for _ in 0..48_000 {
            eq.advance(&parameters);
            eq.process([0.1, -0.1]);
        }
        assert_eq!(eq.current_db[2], 12.0);
        let count = eq.updates;
        for _ in 0..4800 {
            eq.advance(&parameters);
        }
        assert_eq!(eq.updates, count);
    });
    Ok(())
}

#[test]
fn bypass_preserves_settings_and_returns_to_unity_then_restores_eq() {
    let parameters = EqParameters::new(48_000);
    parameters.preset(EqPreset::Bass);
    let mut eq = Equalizer::new(48_000);
    for _ in 0..24_000 {
        eq.advance(&parameters);
        eq.process([0.2, -0.1]);
    }
    parameters.enable(false);
    for _ in 0..96_000 {
        eq.advance(&parameters);
        eq.process([0.2, -0.1]);
    }
    assert_eq!(
        parameters.snapshot().map(|s| s.gains_db),
        Some(EqPreset::Bass.gains())
    );
    for _ in 0..1024 {
        eq.advance(&parameters);
        let output = eq.process([0.2, -0.1]);
        assert!((output[0] - 0.2_f32 as f64).abs() < 1e-10);
        assert!((output[1] + 0.1_f32 as f64).abs() < 1e-10);
    }
    parameters.enable(true);
    for _ in 0..24_000 {
        eq.advance(&parameters);
        eq.process([0.0; 2]);
    }
    assert_eq!(eq.current_db, EqPreset::Bass.gains().map(f64::from));
}

#[test]
fn rapid_gain_changes_and_bypass_stay_finite_smooth_and_unclipped() -> Result<(), String> {
    let parameters = std::array::from_fn::<_, 5, _>(|_| EqParameters::new(48_000));
    parameters[0].preset(EqPreset::Bass);
    for index in 0..10 {
        parameters[1].set_band(index, 12.0)?;
        parameters[2].set_band(index, -12.0)?;
    }
    parameters[3].preset(EqPreset::Poslesvet);
    parameters[4].enable(false);
    let mut eq = Equalizer::new(48_000);
    let mut peak = 0.0_f64;
    let mut max_dc_step = 0.0_f64;
    let mut previous = 0.0;
    assert_no_alloc::assert_no_alloc(|| {
        for frame in 0..96_000 {
            eq.advance(&parameters[(frame / 2400) % parameters.len()]);
            let output = eq.process([1.0, -1.0]);
            peak = peak.max(output[0].abs()).max(output[1].abs());
            if frame > 0 {
                max_dc_step = max_dc_step.max((output[0] - previous).abs());
            }
            previous = output[0];
        }
    });
    println!("Rapid changes: peak={peak}, maximum per-frame DC step={max_dc_step}");
    assert!(peak.is_finite() && peak <= 1.0);
    assert!(max_dc_step < 0.02, "step {max_dc_step}");
    Ok(())
}

#[test]
fn live_tone_and_square_wave_changes_do_not_clip() -> Result<(), String> {
    let parameters = std::array::from_fn::<_, 6, _>(|_| EqParameters::new(48_000));
    parameters[0].preset(EqPreset::Bass);
    for band in 0..10 {
        parameters[1].set_band(band, 12.0)?;
        parameters[2].set_band(band, -12.0)?;
    }
    parameters[3].preset(EqPreset::Poslesvet);
    parameters[4].enable(false);
    let mut worst = 0.0_f64;
    for frequency in [31.0, 60.0, 125.0, 1000.0, 16000.0] {
        for square in [false, true] {
            let mut eq = Equalizer::new(48_000);
            let (step_sin, step_cos) = (std::f64::consts::TAU * frequency / 48_000.0).sin_cos();
            let (mut sine, mut cosine) = (0.0_f64, 1.0_f64);
            assert_no_alloc::assert_no_alloc(|| {
                for frame in 0..96_000 {
                    eq.advance(&parameters[(frame / 2400) % parameters.len()]);
                    let input = if square {
                        if sine >= 0.0 { 1.0 } else { -1.0 }
                    } else {
                        sine as f32
                    };
                    for output in eq.process([input, -input]) {
                        worst = worst.max(output.abs());
                    }
                    (sine, cosine) = (
                        sine * step_cos + cosine * step_sin,
                        cosine * step_cos - sine * step_sin,
                    );
                }
            });
        }
    }
    println!("Live full-scale sine/square changes: peak before clamp {worst}");
    assert!(worst.is_finite() && worst <= 1.0, "peak {worst}");
    Ok(())
}

#[test]
fn channels_are_independent_and_clear_removes_old_signal() {
    let parameters = EqParameters::new(48_000);
    parameters.preset(EqPreset::Bass);
    let mut eq = Equalizer::new(48_000);
    for _ in 0..24_000 {
        eq.advance(&parameters);
        eq.process([0.0; 2]);
    }
    eq.process([1.0, 0.0]);
    for _ in 0..64 {
        eq.advance(&parameters);
        assert_eq!(eq.process([0.0; 2])[1], 0.0);
    }
    eq.clear();
    for _ in 0..1024 {
        eq.advance(&parameters);
        assert_eq!(eq.process([0.0; 2]), [0.0; 2]);
    }
}

#[test]
fn invalid_bands_and_gains_do_not_change_settings() {
    let parameters = EqParameters::new(48_000);
    for (band, gain) in [
        (10, 0.0),
        (0, 12.1),
        (0, -12.1),
        (2, f32::NAN),
        (2, f32::INFINITY),
    ] {
        assert!(parameters.set_band(band, gain).is_err());
    }
    assert_eq!(parameters.snapshot().map(|s| s.gains_db), Some([0.0; 10]));
}

#[test]
fn bands_at_or_above_nyquist_are_inactive() -> Result<(), String> {
    let parameters = EqParameters::new(16_000);
    parameters.set_band(8, 12.0)?;
    parameters.set_band(9, 12.0)?;
    let mut eq = Equalizer::new(16_000);
    for _ in 0..16_000 {
        eq.advance(&parameters);
    }
    assert_eq!(eq.process([0.5, -0.5]), [0.5, -0.5]);
    Ok(())
}
