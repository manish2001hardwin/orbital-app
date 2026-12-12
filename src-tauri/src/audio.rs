//! Audio capture (system output via WASAPI loopback, or the microphone), utterance
//! segmentation with a small adaptive voice-activity detector, and WAV encoding.

use std::collections::VecDeque;

/// Splits a continuous mono stream into utterances (speech followed by a pause).
pub struct Segmenter {
    frame: usize,
    carry: Vec<f32>,
    preroll: VecDeque<Vec<f32>>,
    preroll_max: usize,
    speech: Vec<f32>,
    in_speech: bool,
    quiet_frames: usize,
    voiced_frames: usize,
    hang_frames: usize,
    min_speech_frames: usize,
    max_frames: usize,
    noise: f32,
    abs_floor: f32,
}

impl Segmenter {
    pub fn new(sample_rate: u32) -> Self {
        let frame = (sample_rate as usize / 50).max(1); // 20 ms
        Self {
            frame,
            carry: Vec::new(),
            preroll: VecDeque::new(),
            preroll_max: 10,        // 200 ms of lead-in so first syllables aren't clipped
            speech: Vec::new(),
            in_speech: false,
            quiet_frames: 0,
            voiced_frames: 0,
            hang_frames: 30,        // 600 ms of silence ends an utterance
            min_speech_frames: 10,  // ignore blips shorter than ~200 ms of actual speech
            max_frames: 50 * 25,    // hard cap: 25 s per utterance
            noise: 0.002,
            abs_floor: 0.006,
        }
    }

    fn threshold(&self) -> f32 {
        (self.noise * 3.0).max(self.abs_floor)
    }

    /// Feed mono samples; returns zero or more completed utterances.
    pub fn push(&mut self, samples: &[f32]) -> Vec<Vec<f32>> {
        self.carry.extend_from_slice(samples);
        let mut out = Vec::new();
        while self.carry.len() >= self.frame {
            let frame: Vec<f32> = self.carry.drain(..self.frame).collect();
            let level = rms(&frame);
            let voiced = level > self.threshold();

            if !self.in_speech {
                if voiced {
                    self.in_speech = true;
                    self.quiet_frames = 0;
                    self.voiced_frames = 1;
                    self.speech.clear();
                    for f in self.preroll.drain(..) {
                        self.speech.extend_from_slice(&f);
                    }
                    self.speech.extend_from_slice(&frame);
                } else {
                    self.noise = 0.95 * self.noise + 0.05 * level;
                    self.preroll.push_back(frame);
                    while self.preroll.len() > self.preroll_max {
                        self.preroll.pop_front();
                    }
                }
            } else {
                self.speech.extend_from_slice(&frame);
                if voiced {
                    self.quiet_frames = 0;
                    self.voiced_frames += 1;
                } else {
                    self.quiet_frames += 1;
                }
                let total_frames = self.speech.len() / self.frame;
                let finished = self.quiet_frames >= self.hang_frames || total_frames >= self.max_frames;
                if finished {
                    let utterance = std::mem::take(&mut self.speech);
                    self.in_speech = false;
                    self.quiet_frames = 0;
                    if self.voiced_frames >= self.min_speech_frames {
                        out.push(utterance);
                    }
                }
            }
        }
        out
    }
}

/// Stateful linear resampler to 16 kHz mono. Works on arbitrary chunk sizes and keeps
/// continuity across chunk boundaries, so it can run inside the audio callback.
pub struct StreamResampler {
    step: f64,
    pos: f64,
    prev: f32,
    primed: bool,
}

impl StreamResampler {
    pub fn new(in_rate: u32) -> Self {
        Self { step: in_rate.max(1) as f64 / 16_000.0, pos: 0.0, prev: 0.0, primed: false }
    }

    pub fn process(&mut self, input: &[f32]) -> Vec<f32> {
        if input.is_empty() {
            return Vec::new();
        }
        if (self.step - 1.0).abs() < 1e-9 {
            return input.to_vec();
        }
        if !self.primed {
            self.prev = input[0];
            self.primed = true;
        }
        let n = input.len() as f64;
        let mut out = Vec::with_capacity((n / self.step) as usize + 2);
        // Virtual index -1 is the last sample of the previous chunk.
        while self.pos < n - 1.0 {
            let i = self.pos.floor() as isize;
            let frac = (self.pos - i as f64) as f32;
            let a = if i < 0 { self.prev } else { input[i as usize] };
            let b = input[(i + 1) as usize];
            out.push(a + (b - a) * frac);
            self.pos += self.step;
        }
        self.pos -= n;
        self.prev = input[input.len() - 1];
        out
    }
}

pub fn rms(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, ms: usize, amp: f32) -> Vec<f32> {
        let n = rate as usize * ms / 1000;
        (0..n).map(|i| amp * (2.0 * std::f32::consts::PI * 220.0 * i as f32 / rate as f32).sin()).collect()
    }

    fn silence(rate: u32, ms: usize) -> Vec<f32> {
        vec![0.0; rate as usize * ms / 1000]
    }

    #[test]
    fn segments_speech_followed_by_pause() {
        let rate = 16_000;
        let mut seg = Segmenter::new(rate);
        let mut got = Vec::new();
        got.extend(seg.push(&silence(rate, 500)));
        got.extend(seg.push(&tone(rate, 1500, 0.3)));
        assert!(got.is_empty(), "no output before the pause");
        got.extend(seg.push(&silence(rate, 1200)));
        assert_eq!(got.len(), 1);
        let secs = got[0].len() as f32 / rate as f32;
        assert!(secs > 1.4 && secs < 3.2, "utterance length {secs}");
    }

    #[test]
    fn ignores_short_blips_and_silence() {
        let rate = 16_000;
        let mut seg = Segmenter::new(rate);
        let mut got = Vec::new();
        got.extend(seg.push(&silence(rate, 2000)));
        got.extend(seg.push(&tone(rate, 80, 0.3)));
        got.extend(seg.push(&silence(rate, 1500)));
        assert!(got.is_empty());
    }

    #[test]
    fn two_utterances_are_separated() {
        let rate = 16_000;
        let mut seg = Segmenter::new(rate);
        let mut got = Vec::new();
        for _ in 0..2 {
            got.extend(seg.push(&tone(rate, 1000, 0.3)));
            got.extend(seg.push(&silence(rate, 1200)));
        }
        assert_eq!(got.len(), 2);
    }

    #[test]
    fn handles_odd_sized_chunks() {
        let rate = 48_000;
        let mut seg = Segmenter::new(rate);
        let mut data = silence(rate, 300);
        data.extend(tone(rate, 1200, 0.3));
        data.extend(silence(rate, 1200));
        let mut got = Vec::new();
        for chunk in data.chunks(777) {
            got.extend(seg.push(chunk));
        }
        assert_eq!(got.len(), 1);
    }

    #[test]
    fn long_speech_is_force_split() {
        let rate = 16_000;
        let mut seg = Segmenter::new(rate);
        let got = seg.push(&tone(rate, 30_000, 0.3));
        assert_eq!(got.len(), 1, "25 s cap should emit one utterance");
    }

    #[test]
    fn resampler_matches_one_shot_across_odd_chunks() {
        let x = tone(48_000, 700, 0.5);
        let whole = StreamResampler::new(48_000).process(&x);
        assert!((whole.len() as i64 - 11_200).abs() <= 2, "len {}", whole.len());
        let mut rs = StreamResampler::new(48_000);
        let mut parts = Vec::new();
        let mut i = 0;
        for size in [1usize, 7, 333, 2, 4_000, 1_023, 11].iter().cycle() {
            if i >= x.len() {
                break;
            }
            let end = (i + size).min(x.len());
            parts.extend(rs.process(&x[i..end]));
            i = end;
        }
        assert_eq!(parts.len(), whole.len());
        for (a, b) in parts.iter().zip(&whole) {
            assert!((a - b).abs() < 1e-4);
        }
    }

    #[test]
    fn resampler_handles_44100_and_passthrough() {
        let y = StreamResampler::new(44_100).process(&tone(44_100, 1000, 0.5));
        assert!((y.len() as i64 - 16_000).abs() <= 2);
        let z = StreamResampler::new(16_000).process(&[0.1, 0.2, 0.3]);
        assert_eq!(z, vec![0.1, 0.2, 0.3]);
        assert!(StreamResampler::new(48_000).process(&[]).is_empty());
    }
}
