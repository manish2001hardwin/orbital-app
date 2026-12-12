//! Capture of what the speakers play (the interviewer's voice) via WASAPI loopback.
//! cpal builds an *input* stream on the default *output* device to do this.
//! The capture thread follows the default device (headphones plugged in, Bluetooth
//! connected...) and re-opens the stream by itself. Audio leaves here as 16 kHz mono.

use crate::audio::{rms, StreamResampler};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Listening(String),
    Error(String),
}

pub type StatusFn = Arc<dyn Fn(Status) + Send + Sync>;

fn default_output_name() -> Option<String> {
    cpal::default_host().default_output_device().and_then(|d| d.name().ok())
}

/// Start capturing. Returns the stream of 16 kHz mono chunks. Runs until `stop` is set.
pub fn start(stop: Arc<AtomicBool>, level: Arc<AtomicU32>, on_status: StatusFn) -> UnboundedReceiver<Vec<f32>> {
    let (tx, rx) = unbounded_channel::<Vec<f32>>();
    std::thread::Builder::new()
        .name("orbital-capture".into())
        .spawn(move || {
            let mut last_error = String::new();
            while !stop.load(Ordering::Relaxed) {
                let broken = Arc::new(AtomicBool::new(false));
                match open(tx.clone(), level.clone(), broken.clone()) {
                    Ok((stream, name)) => {
                        last_error.clear();
                        on_status(Status::Listening(name.clone()));
                        let mut ticks = 0u32;
                        while !stop.load(Ordering::Relaxed) && !broken.load(Ordering::Relaxed) {
                            std::thread::sleep(Duration::from_millis(200));
                            ticks += 1;
                            // Follow the default output device when the user switches it.
                            if ticks % 10 == 0 && default_output_name().as_deref() != Some(name.as_str()) {
                                break;
                            }
                        }
                        drop(stream);
                    }
                    Err(e) => {
                        if e != last_error {
                            on_status(Status::Error(e.clone()));
                            last_error = e;
                        }
                        for _ in 0..15 {
                            if stop.load(Ordering::Relaxed) {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(200));
                        }
                    }
                }
            }
            // Dropping `tx` here ends the pipeline.
        })
        .ok();
    rx
}

fn open(tx: UnboundedSender<Vec<f32>>, level: Arc<AtomicU32>, broken: Arc<AtomicBool>) -> Result<(cpal::Stream, String), String> {
    if !cfg!(windows) {
        return Err("Listening to the interviewer works on Windows only.".into());
    }
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or("No audio output device found.")?;
    let name = device.name().unwrap_or_else(|_| "Speakers".into());
    let config = device.default_output_config().map_err(|e| format!("Audio device error: {e}"))?;

    let format = config.sample_format();
    let channels = config.channels() as usize;
    let rate = config.sample_rate().0;
    let stream_config: cpal::StreamConfig = config.into();

    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, &stream_config, channels, rate, tx, level, broken),
        SampleFormat::I16 => build::<i16>(&device, &stream_config, channels, rate, tx, level, broken),
        SampleFormat::I32 => build::<i32>(&device, &stream_config, channels, rate, tx, level, broken),
        SampleFormat::U16 => build::<u16>(&device, &stream_config, channels, rate, tx, level, broken),
        other => return Err(format!("Unsupported audio format: {other:?}")),
    }
    .map_err(|e| format!("Could not open the audio stream: {e}"))?;

    stream.play().map_err(|e| format!("Could not start the audio stream: {e}"))?;
    Ok((stream, name))
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    channels: usize,
    rate: u32,
    tx: UnboundedSender<Vec<f32>>,
    level: Arc<AtomicU32>,
    broken: Arc<AtomicBool>,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = channels.max(1);
    let mut resampler = StreamResampler::new(rate);
    device.build_input_stream(
        config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            let mono: Vec<f32> = data
                .chunks(channels)
                .map(|frame| frame.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / channels as f32)
                .collect();
            let out = resampler.process(&mono);
            level.store(rms(&out).to_bits(), Ordering::Relaxed);
            if !out.is_empty() {
                let _ = tx.send(out);
            }
        },
        move |err| {
            eprintln!("audio stream error: {err}");
            broken.store(true, Ordering::Relaxed);
        },
        None,
    )
}
