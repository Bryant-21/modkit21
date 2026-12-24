//! WAV I/O: reads the first channel (int or float PCM), writes 16-bit PCM.

use std::path::Path;

pub fn read_first_channel(path: &Path) -> Result<(Vec<f32>, u32), String> {
    let mut reader = hound::WavReader::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let spec = reader.spec();
    if spec.sample_rate == 0 {
        return Err(format!("{}: WAV declares a sample rate of 0 Hz", path.display()));
    }
    let channels = usize::from(spec.channels.max(1));
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>().map_err(|e| e.to_string())?,
        hound::SampleFormat::Int => {
            let scale = 2f32.powi(i32::from(spec.bits_per_sample) - 1);
            reader.samples::<i32>().map(|s| s.map(|v| v as f32 / scale)).collect::<Result<_, _>>().map_err(|e| e.to_string())?
        }
    };
    Ok((samples.into_iter().step_by(channels).collect(), spec.sample_rate))
}

pub fn duration(path: &Path) -> Option<f64> {
    let reader = hound::WavReader::open(path).ok()?;
    let spec = reader.spec();
    Some(f64::from(reader.duration()) / f64::from(spec.sample_rate))
}

pub fn write_pcm16(path: &Path, audio: &[f32], sample_rate: u32) -> Result<(), String> {
    let spec = hound::WavSpec { channels: 1, sample_rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).map_err(|e| format!("{}: {e}", path.display()))?;
    for s in audio {
        // soundfile clips and scales by 32767
        w.write_sample((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).map_err(|e| e.to_string())?;
    }
    w.finalize().map_err(|e| e.to_string())
}

pub fn write_f32(path: &Path, audio: &[f32], sample_rate: u32) -> Result<(), String> {
    let spec = hound::WavSpec { channels: 1, sample_rate, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut w = hound::WavWriter::create(path, spec).map_err(|e| format!("{}: {e}", path.display()))?;
    for s in audio {
        w.write_sample(*s).map_err(|e| e.to_string())?;
    }
    w.finalize().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_channel_zero_of_stereo_float() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.wav");
        let spec = hound::WavSpec { channels: 2, sample_rate: 22050, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        for v in [0.5f32, -1.0, 0.25, -1.0] {
            w.write_sample(v).unwrap();
        }
        w.finalize().unwrap();
        assert_eq!(read_first_channel(&path).unwrap(), (vec![0.5, 0.25], 22050));
        assert_eq!(duration(&path), Some(2.0 / 22050.0));
    }

    #[test]
    fn rejects_zero_sample_rate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("z.wav");
        write_pcm16(&path, &[0.0, 0.5], 44100).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[24..32].fill(0); // sample rate and byte rate, which hound cross-checks
        std::fs::write(&path, bytes).unwrap();
        let err = read_first_channel(&path).unwrap_err();
        assert!(err.contains("0 Hz"), "{err}");
    }

    #[test]
    fn pcm16_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.wav");
        write_pcm16(&path, &[0.0, 0.5, -1.0, 2.0], 44100).unwrap();
        let (data, sr) = read_first_channel(&path).unwrap();
        assert_eq!(sr, 44100);
        assert!((data[1] - 0.5).abs() < 1e-4 && data[2] < -0.99 && data[3] > 0.99);
    }
}
