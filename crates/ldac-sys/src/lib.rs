//! Safe minimal wrapper over the AOSP libldac encoder.
//!
//! The declarations follow `inc/ldacBT.h`; only the encoding path needed by
//! LDACBridge-Win is exposed. The FFI pattern is adapted from BlueCaster's
//! `ldac-sys` crate (Apache-2.0 OR MIT); see `docs/ATTRIBUTION.md`.

use std::ffi::{c_int, c_void};
use std::ptr::NonNull;

#[allow(non_camel_case_types, non_snake_case)]
mod ffi {
    use super::*;
    use std::marker::{PhantomData, PhantomPinned};

    #[repr(C)]
    pub struct LdacBtHandle {
        _data: (),
        _marker: PhantomData<(*mut u8, PhantomPinned)>,
    }
    pub type HANDLE_LDAC_BT = *mut LdacBtHandle;
    pub type LDACBT_SMPL_FMT_T = c_int;

    pub const LDACBT_SMPL_FMT_S16: LDACBT_SMPL_FMT_T = 0x2;

    pub const LDACBT_EQMID_HQ: c_int = 0;
    pub const LDACBT_EQMID_SQ: c_int = 1;
    pub const LDACBT_EQMID_MQ: c_int = 2;

    pub const LDACBT_CHANNEL_MODE_MONO: c_int = 0x04;
    pub const LDACBT_CHANNEL_MODE_DUAL_CHANNEL: c_int = 0x02;
    pub const LDACBT_CHANNEL_MODE_STEREO: c_int = 0x01;

    pub const LDACBT_ENC_LSU: usize = 128;
    pub const LDACBT_ENC_STREAM_BUF_SZ: usize = 1024;
    pub const LDAC_FRMHDRBYTES: usize = 3;

    unsafe extern "C" {
        pub fn ldacBT_get_handle() -> HANDLE_LDAC_BT;
        pub fn ldacBT_free_handle(h: HANDLE_LDAC_BT);
        pub fn ldacBT_close_handle(h: HANDLE_LDAC_BT);
        pub fn ldacBT_get_version() -> c_int;
        pub fn ldacBT_init_handle_encode(
            h: HANDLE_LDAC_BT,
            mtu: c_int,
            eqmid: c_int,
            cm: c_int,
            fmt: LDACBT_SMPL_FMT_T,
            sf: c_int,
        ) -> c_int;
        pub fn ldacBT_encode(
            h: HANDLE_LDAC_BT,
            p_pcm: *mut c_void,
            pcm_used: *mut c_int,
            p_stream: *mut u8,
            stream_sz: *mut c_int,
            frame_num: *mut c_int,
        ) -> c_int;
        pub fn ldacBT_get_error_code(h: HANDLE_LDAC_BT) -> c_int;
        pub fn ldacBT_get_bitrate(h: HANDLE_LDAC_BT) -> c_int;
        pub fn ldacBT_set_eqmid(h: HANDLE_LDAC_BT, eqmid: c_int) -> c_int;
        pub fn ldacBT_get_eqmid(h: HANDLE_LDAC_BT) -> c_int;
    }
}

#[allow(unused_imports)]
pub use ffi::{
    LDACBT_CHANNEL_MODE_DUAL_CHANNEL, LDACBT_CHANNEL_MODE_MONO, LDACBT_CHANNEL_MODE_STEREO,
    LDACBT_ENC_LSU, LDACBT_ENC_STREAM_BUF_SZ, LDACBT_EQMID_HQ, LDACBT_EQMID_MQ, LDACBT_EQMID_SQ,
    LDAC_FRMHDRBYTES,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Alloc,
    NotInitialized,
    InputLength { expected: usize, got: usize },
    OutputTooSmall { have: usize, need: usize },
    Ldac(i32),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Error::Alloc => f.write_str("libldac: out of memory"),
            Error::NotInitialized => f.write_str("libldac: handle not initialized"),
            Error::InputLength { expected, got } => {
                write!(f, "libldac: expected {expected} samples, got {got}")
            }
            Error::OutputTooSmall { have, need } => {
                write!(f, "libldac: output {have} < {need} bytes")
            }
            Error::Ldac(code) => write!(f, "libldac error 0x{code:08X}"),
        }
    }
}
impl std::error::Error for Error {}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EncodeOutput {
    pub pcm_used: usize,
    pub bytes: usize,
    pub frames: u32,
}

/// An encoder handle, closed and freed on drop.
pub struct LdacBt {
    handle: NonNull<ffi::LdacBtHandle>,
    initialized: bool,
}

// The handle is plain heap memory with no thread affinity; &mut self keeps
// libldac's non-thread-safe calls serialized.
unsafe impl Send for LdacBt {}

impl LdacBt {
    pub fn new() -> Result<Self, Error> {
        let raw = unsafe { ffi::ldacBT_get_handle() };
        NonNull::new(raw)
            .map(|handle| Self {
                handle,
                initialized: false,
            })
            .ok_or(Error::Alloc)
    }

    /// `mtu` is the L2CAP transport MTU (>= 679). One of LDACBT_EQMID_*.
    pub fn init_encode(
        &mut self,
        mtu: i32,
        eqmid: i32,
        channel_mode: i32,
        sample_rate: i32,
    ) -> Result<(), Error> {
        self.initialized = false;
        let ret = unsafe {
            ffi::ldacBT_init_handle_encode(
                self.handle.as_ptr(),
                mtu,
                eqmid,
                channel_mode,
                ffi::LDACBT_SMPL_FMT_S16,
                sample_rate,
            )
        };
        if ret != 0 {
            return Err(Error::Ldac(self.error_code()));
        }
        self.initialized = true;
        Ok(())
    }

    /// Encode 128 stereo frames of interleaved i16 PCM. Output must be at
    /// least 1024 bytes.
    pub fn encode_i16(&mut self, pcm: &[i16], out: &mut [u8]) -> Result<EncodeOutput, Error> {
        if !self.initialized {
            return Err(Error::NotInitialized);
        }
        if pcm.len() != ffi::LDACBT_ENC_LSU * 2 {
            return Err(Error::InputLength {
                expected: ffi::LDACBT_ENC_LSU * 2,
                got: pcm.len(),
            });
        }
        if out.len() < ffi::LDACBT_ENC_STREAM_BUF_SZ {
            return Err(Error::OutputTooSmall {
                have: out.len(),
                need: ffi::LDACBT_ENC_STREAM_BUF_SZ,
            });
        }
        let (mut used, mut written, mut frames) = (0, 0, 0);
        let ret = unsafe {
            ffi::ldacBT_encode(
                self.handle.as_ptr(),
                pcm.as_ptr().cast_mut().cast(),
                &mut used,
                out.as_mut_ptr(),
                &mut written,
                &mut frames,
            )
        };
        if ret < 0 {
            return Err(Error::Ldac(self.error_code()));
        }
        Ok(EncodeOutput {
            pcm_used: used.max(0) as usize,
            bytes: (written.max(0) as usize).min(out.len()),
            frames: frames.max(0) as u32,
        })
    }

    pub fn bitrate(&self) -> i32 {
        unsafe { ffi::ldacBT_get_bitrate(self.handle.as_ptr()) }
    }

    pub fn error_code(&self) -> i32 {
        unsafe { ffi::ldacBT_get_error_code(self.handle.as_ptr()) }
    }

    /// Change the encoder quality mode at the next frame boundary.
    pub fn set_eqmid(&mut self, eqmid: i32) -> Result<(), Error> {
        let ret = unsafe { ffi::ldacBT_set_eqmid(self.handle.as_ptr(), eqmid) };
        if ret == 0 {
            Ok(())
        } else {
            Err(Error::Ldac(ret))
        }
    }

    pub fn eqmid(&self) -> i32 {
        unsafe { ffi::ldacBT_get_eqmid(self.handle.as_ptr()) }
    }
}

impl Drop for LdacBt {
    fn drop(&mut self) {
        unsafe {
            ffi::ldacBT_close_handle(self.handle.as_ptr());
            ffi::ldacBT_free_handle(self.handle.as_ptr());
        }
    }
}

pub fn version() -> i32 {
    unsafe { ffi::ldacBT_get_version() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_present() {
        assert!(version() > 0);
    }

    #[test]
    fn encodes_silence() {
        let mut enc = LdacBt::new().unwrap();
        enc.init_encode(679, LDACBT_EQMID_HQ, LDACBT_CHANNEL_MODE_STEREO, 96000)
            .unwrap();
        let mut out = [0u8; LDACBT_ENC_STREAM_BUF_SZ];
        let mut bytes = 0;
        for _ in 0..16 {
            let r = enc.encode_i16(&[0i16; 256], &mut out).unwrap();
            bytes += r.bytes;
        }
        assert!(bytes > 0);
        assert_eq!(out[0], 0xAA);
    }
}

/// LDAC quality / bitrate mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LdacQuality {
    /// 990 kbps
    Hq,
    /// 660 kbps
    Sq,
    /// 330 kbps
    Mq,
}

impl LdacQuality {
    fn eqmid(self) -> i32 {
        match self {
            LdacQuality::Hq => LDACBT_EQMID_HQ,
            LdacQuality::Sq => LDACBT_EQMID_SQ,
            LdacQuality::Mq => LDACBT_EQMID_MQ,
        }
    }
}

/// [`LdacBt`] behind the shared [`ldacbridge_codec::Encoder`] trait.
pub struct LdacEncoder {
    inner: LdacBt,
}

impl LdacEncoder {
    /// 96 kHz stereo, LDAC High quality.
    pub fn new(
        sample_rate: u32,
        channels: usize,
        mtu: u16,
    ) -> Result<Self, ldacbridge_codec::EncoderError> {
        Self::new_with_quality(sample_rate, channels, mtu, LdacQuality::Hq)
    }

    pub fn new_with_quality(
        sample_rate: u32,
        channels: usize,
        mtu: u16,
        quality: LdacQuality,
    ) -> Result<Self, ldacbridge_codec::EncoderError> {
        let mut inner = LdacBt::new().map_err(|e| ldacbridge_codec::EncoderError::Init {
            codec: ldacbridge_codec::CodecKind::Ldac,
            what: e.to_string(),
        })?;
        let channel_mode = if channels == 1 {
            LDACBT_CHANNEL_MODE_MONO
        } else {
            LDACBT_CHANNEL_MODE_STEREO
        };
        inner
            .init_encode(
                mtu.max(679) as i32,
                quality.eqmid(),
                channel_mode,
                sample_rate as i32,
            )
            .map_err(|e| ldacbridge_codec::EncoderError::Init {
                codec: ldacbridge_codec::CodecKind::Ldac,
                what: e.to_string(),
            })?;
        Ok(Self { inner })
    }
}

impl ldacbridge_codec::Encoder for LdacEncoder {
    fn kind(&self) -> ldacbridge_codec::CodecKind {
        ldacbridge_codec::CodecKind::Ldac
    }

    fn pcm_frames_per_encode(&self) -> usize {
        LDACBT_ENC_LSU
    }

    fn max_output_bytes(&self) -> usize {
        LDACBT_ENC_STREAM_BUF_SZ
    }

    fn encode(
        &mut self,
        pcm: &[i16],
        out: &mut [u8],
    ) -> Result<ldacbridge_codec::Encoded, ldacbridge_codec::EncoderError> {
        let result = self.inner.encode_i16(pcm, out).map_err(|e| {
            ldacbridge_codec::EncoderError::Encode {
                codec: ldacbridge_codec::CodecKind::Ldac,
                what: e.to_string(),
            }
        })?;
        Ok(ldacbridge_codec::Encoded {
            bytes: result.bytes,
            frames: result.frames,
        })
    }

    fn bitrate_kbps(&self) -> u32 {
        self.inner.bitrate().max(0) as u32
    }

    fn set_ldac_quality(&mut self, level: u8) {
        let eqmid = match level {
            0 => LDACBT_EQMID_HQ,
            1 => LDACBT_EQMID_SQ,
            _ => LDACBT_EQMID_MQ,
        };
        let _ = self.inner.set_eqmid(eqmid);
    }
}
