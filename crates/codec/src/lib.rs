//! A2DP codec abstraction.
//!
//! Public build: SBC (pure Rust, Bluedroid port) and LDAC (libldac wrapper
//! in the CLI crate for now). Private builds add the vendor codecs behind
//! Cargo features; the media pipeline only sees [`Encoder`].

#[cfg(feature = "aac")]
pub mod aac;
#[cfg(feature = "aptx")]
pub mod aptx;
#[cfg(feature = "aptx-adaptive")]
pub mod aptx_adaptive;
#[cfg(feature = "lhdcv5")]
pub mod lhdcv5;
pub mod sbc;

#[cfg(feature = "aac")]
pub use aac::AacEncoder;
#[cfg(feature = "aptx")]
pub use aptx::AptxEncoder;
#[cfg(feature = "aptx-adaptive")]
pub use aptx_adaptive::AptxAdaptiveEncoder;
#[cfg(feature = "lhdcv5")]
pub use lhdcv5::LhdcV5Encoder;

use std::fmt;

/// A2DP codecs this workspace knows about. Only the ones built into a
/// particular binary are usable; the enum stays stable so the private
/// features can share the same types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CodecKind {
    Sbc,
    Aac,
    Aptx,
    AptxHd,
    AptxLl,
    AptxAdaptive,
    Ldac,
    LhdcV5,
}

impl CodecKind {
    pub fn name(self) -> &'static str {
        match self {
            CodecKind::Sbc => "SBC",
            CodecKind::Aac => "AAC",
            CodecKind::Aptx => "aptX",
            CodecKind::AptxHd => "aptX HD",
            CodecKind::AptxLl => "aptX LL",
            CodecKind::AptxAdaptive => "aptX Adaptive",
            CodecKind::Ldac => "LDAC",
            CodecKind::LhdcV5 => "LHDC V5",
        }
    }
}

impl fmt::Display for CodecKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum EncoderError {
    #[error("{0} is not built into this version")]
    NotAvailable(CodecKind),
    #[error("{codec}: unsupported configuration: {what}")]
    Unsupported { codec: CodecKind, what: String },
    #[error("{codec}: encoder initialization failed: {what}")]
    Init { codec: CodecKind, what: String },
    #[error("{codec}: encoding failed: {what}")]
    Encode { codec: CodecKind, what: String },
    #[error("output buffer too small ({have} < {need} bytes)")]
    OutputTooSmall { have: usize, need: usize },
    #[error("expected {expected} samples, got {got}")]
    InputLength { expected: usize, got: usize },
}

/// What one encoder call produced.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Encoded {
    /// Bytes written to the output buffer
    pub bytes: usize,
    /// Codec frames in those bytes (RTP timestamp advances by
    /// `frames * pcm_frames_per_codec_frame`)
    pub frames: u32,
}

/// An A2DP encoder.
pub trait Encoder: Send {
    fn kind(&self) -> CodecKind;
    /// PCM frames (samples per channel) one `encode` call consumes.
    fn pcm_frames_per_encode(&self) -> usize;
    /// PCM frames one codec frame represents.
    fn pcm_frames_per_codec_frame(&self) -> usize {
        self.pcm_frames_per_encode()
    }
    /// Largest output one call can produce.
    fn max_output_bytes(&self) -> usize;
    /// Encode interleaved i16 PCM into `out`.
    fn encode(&mut self, pcm: &[i16], out: &mut [u8]) -> Result<Encoded, EncoderError>;
    /// Bit rate in kbps, best effort.
    fn bitrate_kbps(&self) -> u32;
    /// Media payload header for a packet with `frames` codec frames. SBC
    /// and LDAC use one byte with the frame count in the low 4 bits.
    fn media_header(&self, frames: u32) -> Vec<u8> {
        vec![(frames & 0x0F) as u8]
    }

    /// aptX and aptX LL are sent as raw codec payloads without an RTP header.
    fn uses_rtp(&self) -> bool {
        true
    }

    /// LDAC-only: 0 = HQ, 1 = SQ, 2 = MQ. Other codecs ignore it.
    fn set_ldac_quality(&mut self, _level: u8) {}
}

/// Convenience wrapper over the Bluedroid SBC encoder (16 blocks,
/// 8 subbands, loudness allocation, joint stereo for stereo input, bitpool
/// 53 by default = A2DP SBC High).
pub struct SbcEncoder {
    inner: sbc::SbcFrameEncoder,
    channels: usize,
    sample_rate: u32,
    /// SBC frames packed into one A2DP media packet (up to 15 allowed)
    frames_per_packet: usize,
}

impl SbcEncoder {
    pub fn new(sample_rate: u32, channels: usize, bitpool: u8) -> Result<Self, EncoderError> {
        let channel_mode = if channels == 1 {
            sbc::ChannelMode::Mono
        } else {
            sbc::ChannelMode::JointStereo
        };
        let config = sbc::SbcConfig {
            sample_rate,
            channel_mode,
            blocks: 16,
            subbands: 8,
            allocation: sbc::Allocation::Loudness,
            bitpool,
        };
        let inner = sbc::SbcFrameEncoder::new(config)?;
        Ok(Self {
            inner,
            channels,
            sample_rate,
            frames_per_packet: 8,
        })
    }
}

impl Encoder for SbcEncoder {
    fn kind(&self) -> CodecKind {
        CodecKind::Sbc
    }

    fn pcm_frames_per_encode(&self) -> usize {
        self.inner.pcm_samples() / self.channels * self.frames_per_packet
    }

    fn pcm_frames_per_codec_frame(&self) -> usize {
        self.inner.pcm_samples() / self.channels
    }

    fn max_output_bytes(&self) -> usize {
        self.inner.max_frame_len() * self.frames_per_packet
    }

    fn encode(&mut self, pcm: &[i16], out: &mut [u8]) -> Result<Encoded, EncoderError> {
        let frame_samples = self.inner.pcm_samples();
        let frame_bytes = self.inner.max_frame_len();
        let needed = self.pcm_frames_per_encode() * self.channels;
        if pcm.len() != needed {
            return Err(EncoderError::InputLength {
                expected: needed,
                got: pcm.len(),
            });
        }
        if out.len() < frame_bytes * self.frames_per_packet {
            return Err(EncoderError::OutputTooSmall {
                have: out.len(),
                need: frame_bytes * self.frames_per_packet,
            });
        }
        for frame in 0..self.frames_per_packet {
            let pcm_at = frame * frame_samples;
            let out_at = frame * frame_bytes;
            let written = self.inner.encode(
                &pcm[pcm_at..pcm_at + frame_samples],
                &mut out[out_at..out_at + frame_bytes],
            )?;
            if written != frame_bytes {
                return Err(EncoderError::Encode {
                    codec: CodecKind::Sbc,
                    what: format!("frame {frame} wrote {written} of {frame_bytes} bytes"),
                });
            }
        }
        Ok(Encoded {
            bytes: frame_bytes * self.frames_per_packet,
            frames: self.frames_per_packet as u32,
        })
    }

    fn bitrate_kbps(&self) -> u32 {
        let frame_len = self.inner.config().frame_len() as u64;
        let frames = self.inner.pcm_samples() as u64 / self.channels as u64;
        (8 * frame_len * self.sample_rate as u64 / frames.max(1) / 1000) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sbc_round_trip_silence() {
        let mut enc = SbcEncoder::new(48000, 2, 53).unwrap();
        let mut out = vec![0u8; enc.max_output_bytes()];
        let pcm = vec![0i16; enc.pcm_frames_per_encode() * 2];
        let encoded = enc.encode(&pcm, &mut out).unwrap();
        assert!(encoded.bytes > 0);
        assert_eq!(encoded.frames, 8);
        // Bluedroid SBC sync word
        assert_eq!(out[0], 0x9C);
    }

    #[cfg(feature = "aac")]
    #[test]
    fn aac_encodes_one_access_unit() {
        let mut enc = AacEncoder::new(48000, 2).unwrap();
        assert_eq!(enc.pcm_frames_per_encode(), 1024);
        assert!(enc.media_header(1).is_empty());
        let mut out = vec![0u8; enc.max_output_bytes()];
        let pcm = vec![0i16; 1024 * 2];
        let encoded = enc.encode(&pcm, &mut out).unwrap();
        assert!(encoded.bytes > 0);
        assert_eq!(encoded.frames, 1);
        // LATM AudioMuxElement begins with the 0x80/0x40 sync-like bits;
        // just ensure the encoder wrote sane non-zero data.
        assert!(out[..encoded.bytes].iter().any(|&b| b != 0));
    }

    #[cfg(feature = "aptx")]
    #[test]
    fn aptx_family_encodes_groups() {
        for (kind, expect) in [
            (CodecKind::Aptx, 128),
            (CodecKind::AptxHd, 192),
            (CodecKind::AptxLl, 128),
        ] {
            let mut enc = AptxEncoder::new(kind, 48_000, 2).unwrap();
            assert!(enc.uses_rtp() == (kind == CodecKind::AptxHd));
            let pcm = vec![0i16; enc.pcm_frames_per_encode() * 2];
            let mut out = vec![0u8; enc.max_output_bytes()];
            let encoded = enc.encode(&pcm, &mut out).unwrap();
            assert_eq!(encoded.bytes, expect, "{kind}");
            assert_eq!(encoded.frames, 32);
            assert_eq!(enc.pcm_frames_per_codec_frame(), 4);
        }
    }

    #[cfg(feature = "lhdcv5")]
    #[test]
    fn lhdcv5_emits_packets_with_media_header() {
        let mut enc = LhdcV5Encoder::new(48_000, 2, 1021, 7).unwrap();
        assert_eq!(enc.pcm_frames_per_encode(), 240);
        let pcm = vec![0i16; 240 * 2];
        let mut out = vec![0u8; enc.max_output_bytes()];
        let mut packets = 0;
        let mut frames = 0;
        for _ in 0..40 {
            let encoded = enc.encode(&pcm, &mut out).unwrap();
            if encoded.bytes > 0 {
                packets += 1;
                frames += encoded.frames;
                assert!(encoded.bytes > 2);
                assert_eq!(out[0] & 0x03, 0, "frame count shifted left by two");
            }
        }
        assert!(packets > 0);
        assert!(frames >= packets, "each packet has at least one frame");
    }

    #[cfg(feature = "aptx-adaptive")]
    #[test]
    fn aptx_adaptive_writes_rtp_packets() {
        let mut enc = AptxAdaptiveEncoder::new(1021).unwrap();
        let pcm = vec![0i16; enc.pcm_frames_per_encode() * 2];
        let mut out = vec![0u8; enc.max_output_bytes()];
        let mut packets = 0;
        for _ in 0..32 {
            let encoded = enc.encode(&pcm, &mut out).unwrap();
            if encoded.bytes > 0 {
                assert!(encoded.bytes >= 12);
                assert_eq!(out[0], 0x80);
                assert_eq!(out[1], 0x60);
                packets += 1;
            }
        }
        assert!(packets > 0);
    }
}
