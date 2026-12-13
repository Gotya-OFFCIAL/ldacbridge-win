//! WASAPI loopback capture of the default render device, converted to
//! 96 kHz interleaved stereo i16 for the LDAC encoder.
//!
//! This is deliberately simple for M5: linear resampling, first two
//! channels only. A proper ASRC and clock-drift control replace the linear
//! stage later; the interface (`read_available` returning 96 kHz stereo
//! i16) stays the same.

use std::collections::VecDeque;

use anyhow::Result;
use wasapi::{
    initialize_mta, AudioCaptureClient, AudioClient, Device, DeviceEnumerator, Direction, Handle,
    SampleType, StreamMode, WaveFormat,
};

#[derive(Debug, Clone)]
pub struct CaptureInfo {
    pub device_name: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub is_float: bool,
    pub block_align: usize,
}

pub struct LoopbackCapture {
    _device: Device,
    audio_client: AudioClient,
    capture: AudioCaptureClient,
    event: Handle,
    info: CaptureInfo,
    resampler: Resampler,
    started: bool,
}

impl LoopbackCapture {
    /// Open the default playback device in loopback mode, resampling to
    /// 96 kHz (the LDAC rate).
    pub fn open() -> Result<Self> {
        Self::open_with_rate(96_000)
    }

    /// Open the default playback device in loopback mode and resample to
    /// `output_rate` (48 kHz for SBC/AAC/aptX, 96 kHz for LDAC).
    pub fn open_with_rate(output_rate: u32) -> Result<Self> {
        let _ = initialize_mta();
        let enumerator = DeviceEnumerator::new().map_err(|e| anyhow::anyhow!("WASAPI enumerator: {e}"))?;
        let device = enumerator
            .get_default_device(Direction::Render)
            .map_err(|e| anyhow::anyhow!("no default render device: {e}"))?;
        let device_name = device.get_friendlyname().unwrap_or_else(|_| "default output".into());
        let mut audio_client = device
            .get_iaudioclient()
            .map_err(|e| anyhow::anyhow!("IAudioClient: {e}"))?;
        let format = audio_client
            .get_mixformat()
            .map_err(|e| anyhow::anyhow!("device mix format: {e}"))?;
        let info = format_info(&format, device_name);
        let (_default_period, min_period) = audio_client
            .get_device_period()
            .map_err(|e| anyhow::anyhow!("device period: {e}"))?;
        let mode = StreamMode::EventsShared {
            autoconvert: true,
            buffer_duration_hns: min_period,
        };
        audio_client
            .initialize_client(&format, Direction::Capture, mode, None)
            .map_err(|e| anyhow::anyhow!("loopback initialize: {e}"))?;
        let event = audio_client
            .set_get_eventhandle()
            .map_err(|e| anyhow::anyhow!("capture event: {e}"))?;
        let capture = audio_client
            .get_audiocaptureclient()
            .map_err(|e| anyhow::anyhow!("capture client: {e}"))?;
        audio_client
            .start_stream()
            .map_err(|e| anyhow::anyhow!("start loopback: {e}"))?;
        let resampler = Resampler::new(info.sample_rate, output_rate);
        Ok(Self {
            _device: device,
            audio_client,
            capture,
            event,
            info,
            resampler,
            started: true,
        })
    }

    pub fn info(&self) -> &CaptureInfo {
        &self.info
    }

    /// Wait for the next WASAPI event. Returns false on timeout.
    pub fn wait(&self, timeout_ms: u32) -> Result<bool> {
        match self.event.wait_for_event(timeout_ms) {
            Ok(()) => Ok(true),
            Err(wasapi::WasapiError::EventTimeout) => Ok(false),
            Err(e) => Err(anyhow::anyhow!("capture event wait: {e}")),
        }
    }

    /// Drain all packets queued since the last call and return interleaved
    /// stereo i16 samples at the configured output rate.
    pub fn read_available(&mut self) -> Result<Vec<i16>> {
        let mut bytes = Vec::new();
        loop {
            let frames = self
                .capture
                .get_next_packet_size()
                .map_err(|e| anyhow::anyhow!("GetNextPacketSize: {e}"))?
                .unwrap_or(0) as usize;
            if frames == 0 {
                break;
            }
            let mut packet = vec![0u8; frames * self.info.block_align];
            let (read, _flags) = self
                .capture
                .read_from_device(&mut packet)
                .map_err(|e| anyhow::anyhow!("capture read: {e}"))?;
            if read == 0 {
                break;
            }
            bytes.extend_from_slice(&packet[..read as usize * self.info.block_align]);
        }
        Ok(self.resampler.push(&bytes, &self.info))
    }

    pub fn stop(&mut self) -> Result<()> {
        if self.started {
            self.audio_client
                .stop_stream()
                .map_err(|e| anyhow::anyhow!("stop loopback: {e}"))?;
            self.started = false;
        }
        Ok(())
    }
}

impl Drop for LoopbackCapture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn format_info(format: &WaveFormat, device_name: String) -> CaptureInfo {
    CaptureInfo {
        device_name,
        sample_rate: format.get_samplespersec(),
        channels: format.get_nchannels(),
        bits_per_sample: format.get_bitspersample(),
        is_float: matches!(format.get_subformat(), Ok(SampleType::Float)),
        block_align: format.get_blockalign() as usize,
    }
}

/// Linear stereo resampler to 96 kHz.
struct Resampler {
    input: VecDeque<[f32; 2]>,
    phase: f64,
    step: f64,
    output: Vec<i16>,
}

impl Resampler {
    fn new(input_rate: u32, output_rate: u32) -> Self {
        Self {
            input: VecDeque::new(),
            phase: 0.0,
            step: input_rate as f64 / output_rate as f64,
            output: Vec::new(),
        }
    }

    fn push(&mut self, bytes: &[u8], info: &CaptureInfo) -> Vec<i16> {
        self.output.clear();
        if info.block_align == 0 {
            return Vec::new();
        }
        for frame in bytes.chunks_exact(info.block_align) {
            let mut channels = [0.0f32; 2];
            let sample_width = (info.bits_per_sample / 8) as usize;
            for ch in 0..info.channels.min(2) as usize {
                let at = ch * sample_width;
                let sample = if info.is_float && sample_width == 4 {
                    f32::from_le_bytes([frame[at], frame[at + 1], frame[at + 2], frame[at + 3]])
                } else if sample_width == 2 {
                    i16::from_le_bytes([frame[at], frame[at + 1]]) as f32 / 32768.0
                } else if sample_width == 4 {
                    i32::from_le_bytes([frame[at], frame[at + 1], frame[at + 2], frame[at + 3]])
                        as f32
                        / 2147483648.0
                } else {
                    0.0
                };
                channels[ch] = sample;
            }
            if info.channels == 1 {
                channels[1] = channels[0];
            }
            self.input.push_back(channels);
        }

        while self.phase + 1.0 < self.input.len() as f64 {
            let index = self.phase.floor() as usize;
            let frac = (self.phase - index as f64) as f32;
            let a = self.input[index];
            let b = self.input[index + 1];
            let left = a[0] + (b[0] - a[0]) * frac;
            let right = a[1] + (b[1] - a[1]) * frac;
            self.output.push((left.clamp(-1.0, 1.0) * 32767.0) as i16);
            self.output.push((right.clamp(-1.0, 1.0) * 32767.0) as i16);
            self.phase += self.step;
        }
        let drop = self.phase.floor() as usize;
        if drop > 0 {
            self.input.drain(..drop.min(self.input.len()));
            self.phase -= drop as f64;
        }
        std::mem::take(&mut self.output)
    }
}
