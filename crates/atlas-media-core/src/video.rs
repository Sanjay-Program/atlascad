//! Real video encoding and loudness measurement through the `ffmpeg` toolchain.
//!
//! Nothing here invents a result. When `ffmpeg` is missing the call returns
//! [`MediaError::Unavailable`] and the caller refuses; when it runs, the file is checked with
//! `ffprobe` before its dimensions, frame count and duration are reported.
//!
//! Frames are RGB8 buffers from the renderer. They are written as binary PPM files (a format
//! `ffmpeg` reads without another dependency) into a private temporary directory that is removed
//! before returning, so a failed encode leaves no partial deliverable behind.

use crate::MediaError;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A video file that `ffprobe` has confirmed is readable.
#[derive(Debug, Clone, PartialEq)]
pub struct EncodedVideo {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    pub fps: u32,
    pub codec: String,
    pub duration_s: f64,
    pub bytes: u64,
}

/// Is `ffmpeg` on `PATH`?
pub fn ffmpeg_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false)
}

/// Is `ffprobe` on `PATH`?
pub fn ffprobe_available() -> bool {
    Command::new("ffprobe")
        .arg("-version")
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false)
}

/// Encode RGB frames as H.264 in an MP4 container and verify the result with `ffprobe`.
///
/// `frames` must each be exactly `width * height * 3` bytes. The returned measurements come from
/// `ffprobe` reading the file that was written, not from the arguments.
pub fn encode_h264(
    frames: &[Vec<u8>],
    width: u32,
    height: u32,
    fps: u32,
    out: &Path,
) -> Result<EncodedVideo, MediaError> {
    if frames.is_empty() {
        return Err(MediaError::InvalidVideo("no frames to encode".into()));
    }
    if width == 0 || height == 0 || fps == 0 {
        return Err(MediaError::InvalidVideo(
            "width, height and fps must be non-zero".into(),
        ));
    }
    let expected = width as usize * height as usize * 3;
    if let Some((index, frame)) = frames.iter().enumerate().find(|(_, f)| f.len() != expected) {
        return Err(MediaError::InvalidVideo(format!(
            "frame {index} has {} bytes, expected {expected} for {width}x{height} RGB",
            frame.len()
        )));
    }
    if !ffmpeg_available() {
        return Err(MediaError::Unavailable(
            "ffmpeg is not installed, so no video was encoded".into(),
        ));
    }

    let dir = std::env::temp_dir().join(format!(
        "atlascad-media-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).map_err(|e| MediaError::Io(e.to_string()))?;
    let result = encode_in(frames, width, height, fps, out, &dir);
    let _ = std::fs::remove_dir_all(&dir);
    result
}

fn encode_in(
    frames: &[Vec<u8>],
    width: u32,
    height: u32,
    fps: u32,
    out: &Path,
    dir: &Path,
) -> Result<EncodedVideo, MediaError> {
    for (index, frame) in frames.iter().enumerate() {
        let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
        ppm.extend_from_slice(frame);
        std::fs::write(dir.join(format!("frame_{index:04}.ppm")), ppm)
            .map_err(|e| MediaError::Io(e.to_string()))?;
    }
    if let Some(parent) = out.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| MediaError::Io(e.to_string()))?;
    }

    let output = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-framerate",
            &fps.to_string(),
            "-i",
            &dir.join("frame_%04d.ppm").to_string_lossy(),
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
            "-y",
            &out.to_string_lossy(),
        ])
        .output()
        .map_err(|e| MediaError::Tool(format!("ffmpeg could not start: {e}")))?;
    if !output.status.success() {
        return Err(MediaError::Tool(format!(
            "ffmpeg refused the encode: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }

    let bytes = std::fs::metadata(out)
        .map_err(|e| MediaError::Io(e.to_string()))?
        .len();
    if bytes == 0 {
        return Err(MediaError::Tool(
            "ffmpeg reported success but wrote an empty file".into(),
        ));
    }
    if !ffprobe_available() {
        return Err(MediaError::Unavailable(
            "ffprobe is not installed, so the encoded file could not be verified".into(),
        ));
    }
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,width,height,nb_frames",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1",
            &out.to_string_lossy(),
        ])
        .output()
        .map_err(|e| MediaError::Tool(format!("ffprobe could not start: {e}")))?;
    if !probe.status.success() {
        return Err(MediaError::Tool(format!(
            "the encoded file is not readable: {}",
            String::from_utf8_lossy(&probe.stderr).trim()
        )));
    }
    let text = String::from_utf8_lossy(&probe.stdout);
    let field = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(&format!("{name}=")))
            .map(str::trim)
            .unwrap_or("")
            .to_string()
    };
    let codec = field("codec_name");
    let probed_width = field("width").parse::<u32>().unwrap_or(0);
    let probed_height = field("height").parse::<u32>().unwrap_or(0);
    let probed_frames = field("nb_frames").parse::<u32>().unwrap_or(0);
    let duration_s = field("duration").parse::<f64>().unwrap_or(0.0);
    if codec != "h264" || probed_width != width || probed_height != height || probed_frames == 0 {
        return Err(MediaError::Tool(format!(
            "ffprobe read codec={codec} {probed_width}x{probed_height} frames={probed_frames}, \
             which does not match the requested h264 {width}x{height} x {}",
            frames.len()
        )));
    }
    Ok(EncodedVideo {
        path: out.to_path_buf(),
        width: probed_width,
        height: probed_height,
        frames: probed_frames,
        fps,
        codec,
        duration_s,
        bytes,
    })
}

/// Integrated loudness in LUFS of interleaved stereo samples, measured by `ffmpeg`'s EBU R128
/// filter.
pub fn measure_lufs(channels: &[&[f32]], sample_rate: u32) -> Result<f64, MediaError> {
    if channels.is_empty() || channels[0].is_empty() {
        return Err(MediaError::InvalidVideo(
            "no audio samples to measure".into(),
        ));
    }
    let frames = channels.iter().map(|c| c.len()).min().unwrap_or(0);
    if frames == 0 {
        return Err(MediaError::InvalidVideo(
            "no audio samples to measure".into(),
        ));
    }
    if !ffmpeg_available() {
        return Err(MediaError::Unavailable(
            "ffmpeg is not installed, so loudness was not measured".into(),
        ));
    }

    let mut wav = Vec::with_capacity(44 + frames * channels.len() * 2);
    let data_bytes = (frames * channels.len() * 2) as u32;
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&(channels.len() as u16).to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * channels.len() as u32 * 2).to_le_bytes());
    wav.extend_from_slice(&(channels.len() as u16 * 2).to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    for frame in 0..frames {
        for channel in channels {
            let sample = (channel[frame].clamp(-1.0, 1.0) * 32767.0).round() as i16;
            wav.extend_from_slice(&sample.to_le_bytes());
        }
    }

    let path = std::env::temp_dir().join(format!(
        "atlascad-loudness-{}-{}.wav",
        std::process::id(),
        frames
    ));
    std::fs::write(&path, &wav).map_err(|e| MediaError::Io(e.to_string()))?;
    let output = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-nostats",
            "-i",
            &path.to_string_lossy(),
            "-filter_complex",
            "ebur128",
            "-f",
            "null",
            "-",
        ])
        .output()
        .map_err(|e| MediaError::Tool(format!("ffmpeg could not start: {e}")));
    let _ = std::fs::remove_file(&path);
    let output = output?;
    let stderr = String::from_utf8_lossy(&output.stderr);

    // The summary table ends with a line like `    I:         -23.0 LUFS`.
    let lufs = stderr
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let rest = line.strip_prefix("I:")?.trim();
            rest.split_whitespace().next()?.parse::<f64>().ok()
        })
        .next_back()
        .ok_or_else(|| {
            MediaError::Tool(format!(
                "ffmpeg printed no integrated loudness: {}",
                stderr.trim()
            ))
        })?;
    if !lufs.is_finite() {
        return Err(MediaError::Tool(format!(
            "ffmpeg reported a non-finite loudness ({lufs})"
        )));
    }
    Ok(lufs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The encode is verified by `ffprobe`, so this test asserts a file a player can open, not the
    /// arguments we passed to ffmpeg.
    #[test]
    fn encodes_frames_that_ffprobe_can_read() -> Result<(), MediaError> {
        let (width, height) = (32u32, 16u32);
        let frames: Vec<Vec<u8>> = (0..3)
            .map(|i| {
                let mut frame = Vec::with_capacity((width * height * 3) as usize);
                for y in 0..height {
                    for x in 0..width {
                        frame.push((x * 8 + i * 40) as u8);
                        frame.push((y * 16) as u8);
                        frame.push((i * 80) as u8);
                    }
                }
                frame
            })
            .collect();
        let out = std::env::temp_dir().join(format!("atlascad-test-{}.mp4", std::process::id()));
        if !ffmpeg_available() || !ffprobe_available() {
            // Without the tools the contract is a refusal that says so, not a fake file and not a
            // silently skipped test.
            match encode_h264(&frames, width, height, 24, &out) {
                Err(MediaError::Unavailable(message)) => {
                    assert!(message.contains("ffmpeg"), "{message}");
                    assert!(!out.exists(), "a refusal must not leave a file behind");
                    return Ok(());
                }
                other => {
                    return Err(MediaError::Tool(format!(
                        "expected an unavailable refusal without ffmpeg, got {other:?}"
                    )));
                }
            }
        }
        let encoded = encode_h264(&frames, width, height, 24, &out)?;
        assert_eq!(encoded.codec, "h264");
        assert_eq!((encoded.width, encoded.height), (width, height));
        assert_eq!(encoded.frames, 3);
        assert!(encoded.bytes > 0);
        assert!(encoded.duration_s > 0.05, "duration {}", encoded.duration_s);
        assert!(out.exists());
        let _ = std::fs::remove_file(&out);
        Ok(())
    }

    /// A frame with the wrong buffer length is refused before ffmpeg runs.
    #[test]
    fn refuses_a_malformed_frame() {
        let result = encode_h264(
            &[vec![0u8; 10]],
            4,
            4,
            24,
            &std::env::temp_dir().join("never-written.mp4"),
        );
        assert!(matches!(result, Err(MediaError::InvalidVideo(_))));
    }

    /// A 1 kHz sine at -23 dBFS on both channels measures -23 LUFS through EBU R128.
    #[test]
    fn measures_ebu_r128_loudness() -> Result<(), MediaError> {
        let rate = 48_000u32;
        let amplitude = 10f32.powf(-23.0 / 20.0);
        let samples: Vec<f32> = (0..rate)
            .map(|i| {
                let t = i as f32 / rate as f32;
                amplitude * (2.0 * std::f32::consts::PI * 1000.0 * t).sin()
            })
            .collect();
        if !ffmpeg_available() {
            match measure_lufs(&[&samples, &samples], rate) {
                Err(MediaError::Unavailable(message)) => {
                    assert!(message.contains("ffmpeg"), "{message}");
                    return Ok(());
                }
                other => {
                    return Err(MediaError::Tool(format!(
                        "expected an unavailable refusal without ffmpeg, got {other:?}"
                    )));
                }
            }
        }
        let lufs = measure_lufs(&[&samples, &samples], rate)?;
        assert!(
            (lufs + 23.0).abs() < 0.5,
            "expected about -23 LUFS, measured {lufs}"
        );
        Ok(())
    }
}
