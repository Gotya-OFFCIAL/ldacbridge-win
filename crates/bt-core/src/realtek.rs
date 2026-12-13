//! Realtek firmware patch handling.
//!
//! The RTL8761B family is a ROM chip: after power-on it runs ROM code and
//! the host must download a patch RAM image before full operation. Realtek's
//! Windows driver ships the RTL8761B patch as
//! `rtl8761b_mp_chip_bt40_fw_asic_rom_patch_new` in the legacy "Realtech"
//! container format. The format is parsed here; the HCI download itself is
//! driven by the CLI/firmware layer.

use std::path::{Path, PathBuf};

const SIGNATURE_OLD: &[u8; 8] = b"Realtech";
const SIGNATURE_NEW: &[u8; 8] = b"RTBTCore";
const EXTENSION: [u8; 4] = [0x51, 0x04, 0xFD, 0x77];

/// The RTL8761B family's project ID in the legacy patch container.
pub const RTL8761B_PROJECT: u8 = 14;

#[derive(Debug, Clone, Copy)]
struct Entry {
    eco: u16,
    len: usize,
    offset: usize,
}

/// A parsed legacy ("Realtech") patch file.
#[derive(Debug, Clone)]
pub struct RealtekPatch {
    pub version: u32,
    pub project_id: u8,
    entries: Vec<Entry>,
    data: Vec<u8>,
}

impl RealtekPatch {
    /// Parse a legacy Realtech patch file. New-format ("RTBTCore") files are
    /// rejected for now; the RTL8761B driver file uses the legacy format.
    pub fn parse(data: Vec<u8>) -> Result<Self, String> {
        if data.len() < 24 {
            return Err("firmware file is too short".into());
        }
        if &data[..8] == SIGNATURE_NEW {
            return Err("RTBTCore-format firmware is not supported yet".into());
        }
        if &data[..8] != SIGNATURE_OLD {
            return Err("not a Realtech firmware patch (bad signature)".into());
        }
        if data[data.len() - 4..] != EXTENSION {
            return Err("not a Realtech firmware patch (bad extension signature)".into());
        }
        let project_id = project_id(&data).ok_or("cannot read the firmware project ID")?;
        let n = u16::from_le_bytes([data[12], data[13]]) as usize;
        let table_end = 14 + 4 * n;
        if n == 0 || table_end > data.len() {
            return Err("firmware patch table is malformed".into());
        }
        let mut entries = Vec::with_capacity(n);
        for i in 0..n {
            let eco = u16::from_le_bytes([data[14 + 2 * i], data[15 + 2 * i]]);
            let len = u16::from_le_bytes([data[14 + 2 * n + 2 * i], data[15 + 2 * n + 2 * i]]) as usize;
            let offset = u32::from_le_bytes([
                data[14 + 4 * n + 4 * i],
                data[15 + 4 * n + 4 * i],
                data[16 + 4 * n + 4 * i],
                data[17 + 4 * n + 4 * i],
            ]) as usize;
            if offset.checked_add(len).map_or(true, |end| end > data.len()) {
                return Err(format!("firmware patch {i} points outside the file"));
            }
            entries.push(Entry { eco, len, offset });
        }
        let version = u32::from_le_bytes([data[8], data[9], data[10], data[11]]);
        Ok(Self { version, project_id, entries, data })
    }

    /// Build the patch image for a controller ROM version. The container
    /// stores one patch per ECO; the ROM version selects `eco = rom + 1`.
    /// BTstack's loader replaces the last four bytes of the patch with the
    /// firmware version field.
    pub fn image_for_rom(&self, rom_version: u8) -> Result<Vec<u8>, String> {
        let wanted = rom_version as u16 + 1;
        let entry = self
            .entries
            .iter()
            .find(|e| e.eco == wanted)
            .ok_or_else(|| format!("no firmware patch for ROM version {rom_version} (ECO {wanted})"))?;
        let mut image = self.data[entry.offset..entry.offset + entry.len].to_vec();
        if image.len() < 4 {
            return Err("patch is shorter than its version field".into());
        }
        let len = image.len();
        image[len - 4..].copy_from_slice(&self.version.to_le_bytes());
        Ok(image)
    }
}

/// Project ID of a legacy patch: a small record chain at the end of the file.
fn project_id(data: &[u8]) -> Option<u8> {
    let mut p = data.len().checked_sub(5)?;
    loop {
        let opcode = *data.get(p)?;
        let len = *data.get(p.checked_sub(1)?)? as usize;
        if opcode == 0x00 && len == 1 {
            return data.get(p.checked_sub(2)?).copied();
        }
        p = p.checked_sub(len + 2)?;
        if *data.get(p)? == 0xFF {
            return None;
        }
    }
}

/// Split a patch image into parameter blocks for HCI 0xFC20 download
/// commands.
///
/// Each block carries one index byte and up to 252 bytes of payload. The
/// last block sets bit 7 in the index. The index sequence used by BTstack's
/// Realtek download is 0, 1, ..., 0x7F, 1, 2, ...
pub fn download_commands(image: &[u8]) -> Vec<Vec<u8>> {
    const CHUNK: usize = 252;
    let mut commands = Vec::new();
    let mut offset = 0;
    let mut index: u8 = 0;
    while offset < image.len() {
        let len = (image.len() - offset).min(CHUNK);
        let last = offset + len == image.len();
        let mut params = Vec::with_capacity(len + 1);
        params.push(if last { index | 0x80 } else { index });
        params.extend_from_slice(&image[offset..offset + len]);
        commands.push(params);
        offset += len;
        if !last {
            index = if index > 0x7F { (index & 0x7F) + 1 } else { index + 1 };
            if index > 0x7F {
                index = 1;
            }
        }
    }
    commands
}

/// Find the RTL8761B patch shipped with Realtek's Windows driver.
///
/// Search order:
/// 1. a local `firmware/rtl8761bu_fw.bin` in the current directory,
/// 2. `%SystemRoot%\rtl8761b_mp_chip_bt40_fw_asic_rom_patch_new[.dat]`,
/// 3. the same file in a DriverStore `rtkfilter.inf_*` package.
pub fn find_rtl8761b_firmware() -> Option<PathBuf> {
    let local = Path::new("firmware").join("rtl8761bu_fw.bin");
    if local.is_file() {
        return Some(local);
    }
    let windows = std::env::var_os("SystemRoot").map(PathBuf::from)?;
    for name in [
        "rtl8761b_mp_chip_bt40_fw_asic_rom_patch_new",
        "rtl8761b_mp_chip_bt40_fw_asic_rom_patch_new.dat",
    ] {
        let path = windows.join(name);
        if path.is_file() {
            return Some(path);
        }
    }
    let store = windows.join("System32").join("DriverStore").join("FileRepository");
    let entries = std::fs::read_dir(store).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().to_ascii_lowercase().starts_with("rtkfilter.inf_") {
            for file in [
                "rtl8761b_mp_chip_bt40_fw_asic_rom_patch_new",
                "rtl8761b_mp_chip_bt40_fw_asic_rom_patch_new.dat",
            ] {
                let path = entry.path().join(file);
                if path.is_file() {
                    return Some(path);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_short_and_bad_files() {
        assert!(RealtekPatch::parse(vec![0; 10]).is_err());
        assert!(RealtekPatch::parse(vec![0; 64]).is_err());
    }

    #[test]
    fn parses_the_rtl8761b_driver_file_if_present() {
        if let Some(path) = find_rtl8761b_firmware() {
            let data = std::fs::read(path).unwrap();
            let patch = RealtekPatch::parse(data).unwrap();
            assert_eq!(patch.project_id, RTL8761B_PROJECT);
            assert!(patch.entries.len() >= 2);
            let image = patch.image_for_rom(1).unwrap();
            assert!(image.len() > 1000);
        }
    }

    #[test]
    fn download_index_sequence() {
        let image = vec![0xAA; 252 * 130 + 5];
        let commands = download_commands(&image);
        assert_eq!(commands.len(), 131);
        assert_eq!(commands[0][0], 0x00);
        assert_eq!(commands[127][0], 0x7F);
        assert_eq!(commands[128][0], 0x01);
        assert_eq!(commands[130][0] & 0x80, 0x80);
    }
}
