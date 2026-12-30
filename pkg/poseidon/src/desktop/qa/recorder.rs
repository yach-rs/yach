//! Streams headless QA RGBA frames into `ffmpeg` with a composited pointer and click ring.

use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};

use hades::utils::error::{QaError, YachError};
use image::{Rgba, RgbaImage};

/// Total pulse frames shown after a mouse click.
pub(super) const CLICK_PULSE_FRAMES: u32 = 10;

/// Yach's accent color (`#ff9a3c`) used for click rings.
const ACCENT: [u8; 3] = [0xff, 0x9a, 0x3c];
const CURSOR_ROWS: usize = 18;

/// Active `ffmpeg` encoder receiving raw RGBA frames of fixed dimensions.
pub(super) struct Recorder {
    path: PathBuf,
    width: u32,
    height: u32,
    fps: u32,
    frames: u64,
    stdin: Option<BufWriter<ChildStdin>>,
    child: Child,
}

impl Recorder {
    /// Spawns `ffmpeg` to encode `width`×`height` RGBA frames at `fps` into `path`.
    pub(super) fn start(path: PathBuf, width: u32, height: u32, fps: u32) -> Result<Self, YachError> {
        if !(1..=60).contains(&fps) {
            return Err(QaError::Session(format!("recording fps must be 1..=60, got {fps}")).into());
        }
        let size = format!("{width}x{height}");
        let rate = fps.to_string();
        let mut child = Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error"])
            .args(["-f", "rawvideo", "-pixel_format", "rgba"])
            .args(["-video_size", &size, "-framerate", &rate, "-i", "pipe:0"])
            .args(["-vf", "scale=trunc(iw/2)*2:trunc(ih/2)*2"])
            .args([
                "-c:v", "libx264", "-preset", "fast", "-crf", "20", "-pix_fmt", "yuv420p",
            ])
            .args(["-movflags", "+faststart"])
            .arg(&path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| QaError::Session(format!("failed to spawn ffmpeg: {error}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| QaError::Session("ffmpeg stdin pipe unavailable".to_owned()))?;
        Ok(Self {
            path,
            width,
            height,
            fps,
            frames: 0,
            stdin: Some(BufWriter::new(stdin)),
            child,
        })
    }

    /// Configured frames per second.
    pub(super) fn fps(&self) -> u32 {
        self.fps
    }

    /// Composites the pointer and optional click ring onto `frame`, then writes it to `ffmpeg`.
    pub(super) fn write_frame(
        &mut self,
        mut frame: RgbaImage,
        cursor_px: Option<(f32, f32)>,
        scale: f32,
        pulse_remaining: u32,
    ) -> Result<(), YachError> {
        if frame.width() != self.width || frame.height() != self.height {
            return Err(QaError::Session(format!(
                "frame size changed during recording: expected {}x{}, got {}x{}",
                self.width,
                self.height,
                frame.width(),
                frame.height()
            ))
            .into());
        }
        if let Some((cx, cy)) = cursor_px {
            if pulse_remaining > 0 {
                draw_click_ring(&mut frame, cx, cy, scale, pulse_remaining);
            }
            draw_cursor(&mut frame, cx, cy, scale);
        }
        let writer = self
            .stdin
            .as_mut()
            .ok_or_else(|| QaError::Session("recorder stdin already closed".to_owned()))?;
        writer
            .write_all(frame.as_raw())
            .map_err(|error| QaError::Session(format!("failed writing frame to ffmpeg: {error}")))?;
        self.frames += 1;
        Ok(())
    }

    /// Closes the frame stream and waits for `ffmpeg` to finalize the output container.
    pub(super) fn finish(mut self) -> Result<(PathBuf, u64), YachError> {
        if let Some(mut stdin) = self.stdin.take() {
            stdin
                .flush()
                .map_err(|error| QaError::Session(format!("failed flushing ffmpeg stream: {error}")))?;
        }
        let output = self
            .child
            .wait_with_output()
            .map_err(|error| QaError::Session(format!("failed waiting for ffmpeg: {error}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(QaError::Session(format!("ffmpeg exited with {}: {}", output.status, stderr.trim())).into());
        }
        Ok((self.path, self.frames))
    }

    /// Best-effort shutdown when a QA session stops with an unclosed recording.
    pub(super) fn abort(&mut self) {
        self.stdin.take();
        let _ = self.child.wait();
    }
}

/// Composites an expanding `#ff9a3c` click ring around `(cx, cy)`.
fn draw_click_ring(frame: &mut RgbaImage, cx: f32, cy: f32, scale: f32, pulse_remaining: u32) {
    let progress = 1.0 - (pulse_remaining.saturating_sub(1) as f32 / CLICK_PULSE_FRAMES as f32);
    let radius = (10.0 + progress * 22.0) * scale;
    let thickness = (2.5 * scale).max(1.5);
    let alpha = ((1.0 - progress * 0.75) * 215.0).clamp(0.0, 255.0) as u8;
    let min_x = ((cx - radius - thickness).floor() as i32).max(0);
    let max_x = ((cx + radius + thickness).ceil() as i32).min(frame.width() as i32 - 1);
    let min_y = ((cy - radius - thickness).floor() as i32).max(0);
    let max_y = ((cy + radius + thickness).ceil() as i32).min(frame.height() as i32 - 1);

    for py in min_y..=max_y {
        for px in min_x..=max_x {
            let dx = px as f32 - cx;
            let dy = py as f32 - cy;
            let distance = (dx * dx + dy * dy).sqrt();
            let edge = (distance - radius).abs();
            if edge <= thickness {
                let falloff = 1.0 - (edge / thickness);
                let pixel_alpha = (f32::from(alpha) * falloff) as u8;
                blend_pixel(frame, px as u32, py as u32, ACCENT, pixel_alpha);
            }
        }
    }
}

/// Composites a high-contrast arrow cursor with a dark border at `(cx, cy)`.
fn draw_cursor(frame: &mut RgbaImage, cx: f32, cy: f32, scale: f32) {
    let scale = scale.max(1.0).round() as i32;
    let origin_x = cx.round() as i32;
    let origin_y = cy.round() as i32;
    for row in 0..CURSOR_ROWS {
        let span = cursor_span(row);
        for col in 0..=span {
            let border = row == 0 || col == 0 || col == span || row + 1 == CURSOR_ROWS;
            let color = if border { [0x10, 0x10, 0x12] } else { [0xf7, 0xf7, 0xf5] };
            for dy in 0..scale {
                for dx in 0..scale {
                    let px = origin_x + (col as i32) * scale + dx;
                    let py = origin_y + (row as i32) * scale + dy;
                    if px >= 0 && py >= 0 && (px as u32) < frame.width() && (py as u32) < frame.height() {
                        frame.put_pixel(px as u32, py as u32, Rgba([color[0], color[1], color[2], 0xff]));
                    }
                }
            }
        }
    }
}

fn cursor_span(row: usize) -> usize {
    if row < 13 {
        row
    } else {
        (17usize.saturating_sub(row) * 2).min(12)
    }
}

fn blend_pixel(frame: &mut RgbaImage, x: u32, y: u32, rgb: [u8; 3], alpha: u8) {
    if alpha == 0 {
        return;
    }
    let existing = frame.get_pixel(x, y).0;
    let weight = u16::from(alpha);
    let inv = 255 - weight;
    let r = ((u16::from(rgb[0]) * weight + u16::from(existing[0]) * inv) / 255) as u8;
    let g = ((u16::from(rgb[1]) * weight + u16::from(existing[1]) * inv) / 255) as u8;
    let b = ((u16::from(rgb[2]) * weight + u16::from(existing[2]) * inv) / 255) as u8;
    frame.put_pixel(x, y, Rgba([r, g, b, 0xff]));
}

#[cfg(test)]
mod tests {
    use image::{Rgba, RgbaImage};

    use super::{CLICK_PULSE_FRAMES, Recorder, draw_click_ring, draw_cursor};

    #[test]
    fn cursor_and_click_ring_clip_safely_at_frame_edges() {
        let mut frame = RgbaImage::from_pixel(64, 64, Rgba([0x12, 0x12, 0x12, 0xff]));
        draw_click_ring(&mut frame, 0.0, 0.0, 2.0, CLICK_PULSE_FRAMES);
        draw_cursor(&mut frame, 0.0, 0.0, 2.0);
        draw_click_ring(&mut frame, 63.0, 63.0, 2.0, 1);
        draw_cursor(&mut frame, 63.0, 63.0, 2.0);

        // Top-left tip gets the dark cursor outline; interior pixel shifts from background.
        assert_eq!(frame.get_pixel(0, 0).0, [0x10, 0x10, 0x12, 0xff]);
        assert_eq!(frame.get_pixel(4, 8).0, [0xf7, 0xf7, 0xf5, 0xff]);
    }

    #[test]
    fn invalid_fps_is_rejected_before_spawning_encoder() {
        let temp = tempfile::tempdir().expect("tempdir");
        let output = temp.path().join("bad.mp4");
        assert!(Recorder::start(output, 128, 128, 0).is_err());
    }
}
