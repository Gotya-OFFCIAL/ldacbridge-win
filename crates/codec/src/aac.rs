//! AAC-LC encoder for A2DP (Fraunhofer FDK AAC).
//!
//! A2DP AAC carries one 1024-sample access unit per media packet as a LATM
//! AudioMuxElement with the StreamMuxConfig in-band (`TT_MP4_LATM_MCP1`,
//! `AACENC_HEADER_PERIOD=1`). There is no A2DP media payload header; the RTP
//! payload starts with the LATM element.

use crate::{CodecKind, Encoded, Encoder, EncoderError};
use ldacbridge_fdkaac_sys::{ffi, Encoder as FdkEncoder};

pub struct AacEncoder {
    enc: FdkEncoder,
    channels: usize,
    frame_length: usize,
    max_out: usize,
    bitrate: u32,
}

impl AacEncoder {
    /// 48 kHz / 44.1 kHz, mono or stereo, CBR 256 kbps.
    pub fn new(sample_rate: u32, channels: usize) -> Result<Self, EncoderError> {
        let codec = CodecKind::Aac;
        if sample_rate != 44_100 && sample_rate != 48_000 {
            return Err(EncoderError::Unsupported {
                codec,
                what: format!("sample rate {sample_rate} (44100 or 48000)"),
            });
        }
        if channels != 1 && channels != 2 {
            return Err(EncoderError::Unsupported {
                codec,
                what: format!("{channels} channels (1 or 2)"),
            });
        }
        let bitrate = 256_000;
        let channel_mode = if channels == 1 { ffi::MODE_1 } else { ffi::MODE_2 };
        let mut enc = FdkEncoder::open(0, channels as u32).map_err(|e| EncoderError::Init {
            codec,
            what: format!("aacEncOpen: {e}"),
        })?;
        let params = [
            (ffi::AACENC_BITRATEMODE, "AACENC_BITRATEMODE", 0), // CBR
            (ffi::AACENC_AOT, "AACENC_AOT", ffi::AOT_AAC_LC as u32),
            (ffi::AACENC_SAMPLERATE, "AACENC_SAMPLERATE", sample_rate),
            (ffi::AACENC_CHANNELMODE, "AACENC_CHANNELMODE", channel_mode as u32),
            (ffi::AACENC_BITRATE, "AACENC_BITRATE", bitrate),
            (ffi::AACENC_PEAK_BITRATE, "AACENC_PEAK_BITRATE", bitrate),
            (ffi::AACENC_TRANSMUX, "AACENC_TRANSMUX", ffi::TT_MP4_LATM_MCP1 as u32),
            (ffi::AACENC_HEADER_PERIOD, "AACENC_HEADER_PERIOD", 1),
            (ffi::AACENC_AUDIOMUXVER, "AACENC_AUDIOMUXVER", 2),
            (ffi::AACENC_SIGNALING_MODE, "AACENC_SIGNALING_MODE", 1),
            (ffi::AACENC_AFTERBURNER, "AACENC_AFTERBURNER", 1),
        ];
        for (param, name, value) in params {
            enc.set_param(param, value).map_err(|e| EncoderError::Init {
                codec,
                what: format!("{name}={value}: {e}"),
            })?;
        }
        enc.init().map_err(|e| EncoderError::Init { codec, what: format!("init: {e}") })?;
        let info = enc.info().map_err(|e| EncoderError::Init { codec, what: format!("aacEncInfo: {e}") })?;
        let frame_length = info.frameLength as usize;
        let max_out = (info.maxOutBufBytes as usize).max(2048);
        if frame_length != 1024 {
            return Err(EncoderError::Unsupported {
                codec,
                what: format!("unexpected frame length {frame_length}"),
            });
        }
        let effective_bitrate = enc.param(ffi::AACENC_BITRATE);
        Ok(Self { enc, channels, frame_length, max_out, bitrate: effective_bitrate })
    }
}

impl Encoder for AacEncoder {
    fn kind(&self) -> CodecKind {
        CodecKind::Aac
    }

    fn pcm_frames_per_encode(&self) -> usize {
        self.frame_length
    }

    fn max_output_bytes(&self) -> usize {
        self.max_out
    }

    fn encode(&mut self, pcm: &[i16], out: &mut [u8]) -> Result<Encoded, EncoderError> {
        let expected = self.frame_length * self.channels;
        if pcm.len() != expected {
            return Err(EncoderError::InputLength { expected, got: pcm.len() });
        }
        if out.len() < self.max_out {
            return Err(EncoderError::OutputTooSmall { have: out.len(), need: self.max_out });
        }
        let result = self.enc.encode(pcm, out).map_err(|e| EncoderError::Encode {
            codec: CodecKind::Aac,
            what: format!("aacEncEncode: {e}"),
        })?;
        if result.in_samples != expected {
            return Err(EncoderError::Encode {
                codec: CodecKind::Aac,
                what: format!("took {} of {expected} samples", result.in_samples),
            });
        }
        Ok(Encoded { bytes: result.out_bytes, frames: u32::from(result.out_bytes > 0) })
    }

    fn bitrate_kbps(&self) -> u32 {
        self.bitrate / 1000
    }

    fn media_header(&self, _frames: u32) -> Vec<u8> {
        Vec::new()
    }
}
