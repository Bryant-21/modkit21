//! The codec effects (MP3 through LAME, GSM 06.10) are encode/decode round trips.

use super::db_to_gain;

pub fn gain(audio: &mut [f32], gain_db: f64) {
    let g = db_to_gain(gain_db) as f32;
    audio.iter_mut().for_each(|s| *s *= g);
}

pub fn distortion(audio: &mut [f32], drive_db: f64) {
    let g = db_to_gain(drive_db) as f32;
    audio.iter_mut().for_each(|s| *s = (*s * g).tanh());
}

pub fn clipping(audio: &mut [f32], threshold_db: f64) {
    let t = db_to_gain(threshold_db) as f32;
    audio.iter_mut().for_each(|s| *s = s.clamp(-t, t));
}

pub fn bitcrush(audio: &mut [f32], bit_depth: f64) {
    let scale = 2f64.powf(bit_depth);
    audio.iter_mut().for_each(|s| *s = ((f64::from(*s) * scale).round() / scale) as f32);
}

pub enum Codec {
    Mp3 { vbr_quality: f64 },
    Gsm,
}

/// Encode and decode in memory; on any failure the audio is left as it was and the error returned.
pub fn codec_round_trip(audio: &mut Vec<f32>, sample_rate: u32, codec: Codec) -> Result<(), String> {
    let mut decoded = match codec {
        Codec::Mp3 { vbr_quality } => mp3_round_trip(audio, sample_rate, vbr_quality)?,
        Codec::Gsm => gsm_round_trip(audio, sample_rate),
    };
    decoded.resize(audio.len(), 0.0);
    *audio = decoded;
    Ok(())
}

fn mp3_round_trip(audio: &[f32], sample_rate: u32, vbr_quality: f64) -> Result<Vec<f32>, String> {
    use mp3lame_encoder::{Builder, FlushGap, MonoPcm, Quality};
    let quality = match vbr_quality.clamp(0.0, 9.0).round() as u8 {
        0 => Quality::Best,
        1 => Quality::SecondBest,
        2 => Quality::NearBest,
        3 => Quality::VeryNice,
        4 => Quality::Nice,
        5 => Quality::Good,
        6 => Quality::Decent,
        7 => Quality::Ok,
        8 => Quality::SecondWorst,
        _ => Quality::Worst,
    };
    let error = |e: &dyn std::fmt::Debug| format!("MP3 encode: {e:?}");
    let mut builder = Builder::new().ok_or("LAME could not be initialised")?;
    builder.set_num_channels(1).map_err(|e| error(&e))?;
    builder.set_sample_rate(sample_rate).map_err(|e| error(&e))?;
    builder.set_vbr_mode(mp3lame_encoder::VbrMode::Mtrh).map_err(|e| error(&e))?;
    builder.set_vbr_quality(quality).map_err(|e| error(&e))?;
    // The LAME tag records the encoder delay and padding, so the decode below comes back sample-aligned.
    builder.set_to_write_vbr_tag(true).map_err(|e| error(&e))?;
    let mut encoder = builder.build().map_err(|e| error(&e))?;
    let mut mp3 = Vec::with_capacity(mp3lame_encoder::max_required_buffer_size(audio.len()));
    encoder.encode_to_vec(MonoPcm(audio), &mut mp3).map_err(|e| error(&e))?;
    mp3.reserve(7200);
    encoder.flush_to_vec::<FlushGap>(&mut mp3).map_err(|e| error(&e))?;
    let mut tag = Vec::with_capacity(encoder.lame_tag_size());
    if encoder.lame_tag_encode_to_vec(&mut tag).is_some() {
        mp3[..tag.len()].copy_from_slice(&tag);
    }
    let decoded = audio_native::decode::decode_audio_bytes(mp3, "mp3", true)?;
    Ok(audio_native::dsp::resample(&decoded.mono(), decoded.sample_rate, sample_rate))
}

/// GSM 06.10 full rate: 8 kHz mono, 160-sample frames.
fn gsm_round_trip(audio: &[f32], sample_rate: u32) -> Vec<f32> {
    const FRAME: usize = oxideav_gsm::FRAME_SAMPLES;
    let narrow = audio_native::dsp::resample(audio, sample_rate, 8000);
    let (mut encoder, mut decoder) = (oxideav_gsm::EncoderState::new(), oxideav_gsm::DecoderState::new());
    let mut out = Vec::with_capacity(narrow.len() + FRAME);
    for chunk in narrow.chunks(FRAME) {
        let mut frame = [0i16; FRAME];
        for (pcm, &sample) in frame.iter_mut().zip(chunk) {
            *pcm = (sample * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
        }
        out.extend(decoder.decode_frame(&encoder.encode_frame(&frame)).iter().map(|&s| f32::from(s) / 32768.0));
    }
    out.truncate(narrow.len());
    audio_native::dsp::resample(&out, 8000, sample_rate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitcrush_quantizes_to_power_of_two_steps() {
        let mut a = vec![0.06f32, 0.2, 0.03];
        bitcrush(&mut a, 4.0);
        assert_eq!(a, vec![0.0625, 0.1875, 0.0]);
    }

    #[test]
    fn clipping_limits_to_threshold() {
        let mut a = vec![-1.0f32, 0.25, 1.0];
        clipping(&mut a, -6.0);
        assert!((a[0] + 0.501_187).abs() < 1e-5 && a[1] == 0.25);
    }

    /// A 200 -> 1000 Hz sweep: a shifted copy no longer correlates, unlike a steady tone.
    fn tone(rate: u32) -> Vec<f32> {
        (0..rate as usize / 2).map(|i| { let t = i as f32 / rate as f32; ((200.0 * t + 800.0 * t * t) * std::f32::consts::TAU).sin() * 0.5 }).collect()
    }

    /// Correlation with the dry tone: a lossy round trip keeps the waveform aligned and close.
    fn similarity(a: &[f32], b: &[f32]) -> f32 {
        let dot = |x: &[f32], y: &[f32]| x.iter().zip(y).map(|(p, q)| p * q).sum::<f32>();
        dot(a, b) / (dot(a, a) * dot(b, b)).sqrt()
    }

    #[test]
    fn mp3_round_trip_keeps_length_and_alignment() {
        let dry = tone(44_100);
        let mut wet = dry.clone();
        codec_round_trip(&mut wet, 44_100, Codec::Mp3 { vbr_quality: 2.0 }).unwrap();
        assert_eq!(wet.len(), dry.len());
        assert!(similarity(&dry, &wet) > 0.95, "{}", similarity(&dry, &wet));
    }

    #[test]
    fn gsm_round_trip_keeps_length_and_band_limits() {
        let dry = tone(44_100);
        let mut wet = dry.clone();
        codec_round_trip(&mut wet, 44_100, Codec::Gsm).unwrap();
        assert_eq!(wet.len(), dry.len());
        assert!(wet != dry && similarity(&dry, &wet) > 0.5, "{}", similarity(&dry, &wet));
    }
}
