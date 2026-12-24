//! pedalboard's native effects, re-implemented from the published algorithms, plus the custom effects.

pub mod custom;
pub mod dynamics;
pub mod filters;
pub mod lofi;
pub mod modulation;
pub mod reverb;
pub mod robot;

use serde_json::{Map, Value};

pub type Params = Map<String, Value>;

pub const CUSTOM_EFFECTS: [&str; 5] = ["CombFilter", "Tremolo", "WhiteNoiseMix", "FormantShift", "Subharmonic"];

pub const ROBOT_EFFECTS: [&str; 3] = ["Robotize", "RingModulator", "Downsample"];

pub const NATIVE_EFFECTS: [&str; 20] = [
    "HighpassFilter",
    "LowpassFilter",
    "Compressor",
    "Gain",
    "Distortion",
    "Chorus",
    "Phaser",
    "Delay",
    "Reverb",
    "Limiter",
    "NoiseGate",
    "PeakFilter",
    "LadderFilter",
    "PitchShift",
    "HighShelfFilter",
    "LowShelfFilter",
    "Clipping",
    "Bitcrush",
    "MP3Compressor",
    "GSMFullRateCompressor",
];

/// A parameter as f64, or the effect's default when it is missing or not a number.
pub fn param(params: &Params, key: &str, default: f64) -> f64 {
    match params.get(key) {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(default),
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        _ => default,
    }
}

pub fn db_to_gain(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

/// Apply one effect in place. `Err` means the type is unknown (it is logged and skipped).
pub fn apply(effect_type: &str, params: &Params, audio: &mut Vec<f32>, sample_rate: u32) -> Result<(), String> {
    let sr = f64::from(sample_rate);
    let p = |k: &str, d: f64| param(params, k, d);
    match effect_type {
        "HighpassFilter" => filters::first_order(audio, sr, p("cutoff_frequency_hz", 50.0), true),
        "LowpassFilter" => filters::first_order(audio, sr, p("cutoff_frequency_hz", 50.0), false),
        "PeakFilter" => filters::Biquad::peak(sr, p("cutoff_frequency_hz", 440.0), p("q", 0.707_106_769), p("gain_db", 0.0)).run(audio),
        "LowShelfFilter" => filters::Biquad::low_shelf(sr, p("cutoff_frequency_hz", 440.0), p("q", 0.707_106_769), p("gain_db", 0.0)).run(audio),
        "HighShelfFilter" => filters::Biquad::high_shelf(sr, p("cutoff_frequency_hz", 440.0), p("q", 0.707_106_769), p("gain_db", 0.0)).run(audio),
        "LadderFilter" => filters::ladder_lpf12(audio, sr, p("cutoff_hz", 200.0), p("resonance", 0.0), p("drive", 1.0)),
        "Compressor" => dynamics::compressor(audio, sr, p("threshold_db", 0.0), p("ratio", 1.0), p("attack_ms", 1.0), p("release_ms", 100.0)),
        "Limiter" => dynamics::limiter(audio, sr, p("threshold_db", -10.0), p("release_ms", 100.0)),
        "NoiseGate" => dynamics::noise_gate(audio, sr, p("threshold_db", -100.0), p("ratio", 10.0), p("attack_ms", 1.0), p("release_ms", 100.0)),
        "Gain" => lofi::gain(audio, p("gain_db", 1.0)),
        "Distortion" => lofi::distortion(audio, p("drive_db", 25.0)),
        "Clipping" => lofi::clipping(audio, p("threshold_db", -6.0)),
        "Bitcrush" => lofi::bitcrush(audio, p("bit_depth", 8.0)),
        "Delay" => modulation::delay(audio, sr, p("delay_seconds", 0.5), p("feedback", 0.0), p("mix", 0.5)),
        "Chorus" => modulation::chorus(audio, sr, p("rate_hz", 1.0), p("depth", 0.25), p("centre_delay_ms", 7.0), p("feedback", 0.0), p("mix", 0.5)),
        "Phaser" => modulation::phaser(audio, sr, p("rate_hz", 1.0), p("depth", 0.5), p("centre_frequency_hz", 1300.0), p("feedback", 0.0), p("mix", 0.5)),
        "Reverb" => reverb::reverb(
            audio,
            sample_rate,
            reverb::ReverbParams {
                room_size: p("room_size", 0.5) as f32,
                damping: p("damping", 0.5) as f32,
                wet_level: p("wet_level", 0.33) as f32,
                dry_level: p("dry_level", 0.4) as f32,
                width: p("width", 1.0) as f32,
                freeze_mode: p("freeze_mode", 0.0) as f32,
            },
        ),
        "PitchShift" => {
            // audio_native's vocoder divides its edge frames by near-zero window weights; padding with
            // silence keeps the spikes outside the clip.
            const PAD: usize = 2048;
            let semitones = p("semitones", 0.0) as f32;
            let mut padded = vec![0.0f32; PAD];
            padded.extend_from_slice(audio);
            padded.extend(std::iter::repeat_n(0.0, PAD));
            let shifted = audio_native::pitch_shift::pitch_shift(ndarray::ArrayView1::from(&padded[..]), semitones);
            let len = audio.len();
            *audio = shifted.to_vec()[PAD..PAD + len].to_vec();
        }
        "MP3Compressor" => lofi::codec_round_trip(audio, sample_rate, lofi::Codec::Mp3 { vbr_quality: p("vbr_quality", 2.0) })?,
        "GSMFullRateCompressor" => lofi::codec_round_trip(audio, sample_rate, lofi::Codec::Gsm)?,
        "CombFilter" => custom::comb_filter(audio, sr, p("delay_seconds", 0.015), p("decay", 0.6), p("feedback", 0.0)),
        "Tremolo" => custom::tremolo(audio, sr, p("frequency_hz", 50.0), p("wet_level", 0.45)),
        "WhiteNoiseMix" => custom::white_noise_mix(audio, p("amplitude", 0.05), &mut rand::thread_rng()),
        "FormantShift" => custom::formant_shift(audio, p("formant_ratio", 0.85)),
        "Subharmonic" => custom::subharmonic(audio, sr, p("mix", 0.4), p("cutoff_hz", 300.0)),
        "Robotize" => robot::robotize(
            audio,
            sr,
            &robot::RobotizeParams {
                pitch_hz: p("pitch_hz", 100.0),
                intonation: p("intonation", 0.0),
                quantize_st: p("quantize_st", 0.0),
                noise: p("noise", 0.1),
                formant_ratio: p("formant_ratio", 1.0),
                mix: p("mix", 1.0),
            },
        ),
        "RingModulator" => robot::ring_modulator(audio, sr, p("carrier_hz", 30.0), p("mix", 1.0)),
        "Downsample" => robot::downsample(audio, sr, p("target_rate_hz", 11025.0)),
        other => return Err(format!("Unknown effect type: {other:?}")),
    }
    Ok(())
}
