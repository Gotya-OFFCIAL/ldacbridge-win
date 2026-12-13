//! HCI over USB (Bluetooth "H2" transport) through WinUSB and `nusb`.
//!
//! Windows talks to a generic USB Bluetooth controller through a class
//! driver (BTHUSB). Once the adapter is bound to WinUSB, user-mode code can
//! claim interface 0 and use the three HCI pipes directly:
//!
//! - HCI commands: class-specific control transfer, request 0
//! - HCI events: interrupt IN
//! - ACL data: bulk IN / bulk OUT (not used by M0 yet)
//!
//! The transport is synchronous for now: M0 only needs one command at a
//! time. The streaming milestone will move this to dedicated reader/writer
//! threads.

use std::time::Duration;

use anyhow::{bail, Context, Result};
use nusb::descriptors::TransferType;
use nusb::transfer::{Buffer, Bulk, ControlOut, ControlType, In, Interrupt, Out, Recipient, TransferError};
use nusb::{Device, DeviceInfo, Interface, MaybeFuture};

/// Realtek USB vendor ID.
pub const REALTEK_VID: u16 = 0x0BDA;

/// A USB device that could be a Bluetooth controller.
#[derive(Debug, Clone)]
pub struct UsbAdapterInfo {
    pub vid: u16,
    pub pid: u16,
    pub product: Option<String>,
    pub instance_id: String,
    pub driver: Option<String>,
    pub bluetooth_class: bool,
    pub known_bluetooth: bool,
}

impl UsbAdapterInfo {
    pub fn id(&self) -> String {
        format!("{:04X}:{:04X}", self.vid, self.pid)
    }

    pub fn on_winusb(&self) -> bool {
        self.driver
            .as_deref()
            .is_some_and(|d| d.eq_ignore_ascii_case("WinUSB"))
    }
}

/// Bluetooth class code E0/01/01 (wireless controller, RF, Bluetooth).
fn is_bluetooth_class(class: u8, subclass: u8, protocol: u8) -> bool {
    class == 0xE0 && subclass == 0x01 && protocol == 0x01
}

/// VID:PID pairs known to be Bluetooth controllers even when a dongle
/// reports a vendor-specific class before its driver loads.
fn is_known_bluetooth(vid: u16, pid: u16) -> bool {
    matches!(
        (vid, pid),
        // RTL8761B family (generic dongles, TP-Link UB500/UB600, ASUS...)
        (0x0BDA, 0x8771)
            | (0x0BDA, 0xA728)
            | (0x0BDA, 0xA729)
            | (0x2357, 0x0604)
            | (0x2357, 0x0607)
            | (0x37AD, 0x0600)
            | (0x0B05, 0x100E)
            | (0x0B05, 0x190E)
            // RTL8852BU family
            | (0x0BDA, 0xB85B)
            | (0x0BDA, 0xB81B)
            | (0x0BDA, 0xB85D)
            | (0x0489, 0xE123)
            | (0x0489, 0xE125)
    )
}

fn info_to_adapter(info: &DeviceInfo) -> UsbAdapterInfo {
    let bluetooth_class = is_bluetooth_class(info.class(), info.subclass(), info.protocol())
        || info
            .interfaces()
            .any(|i| i.interface_number() == 0 && is_bluetooth_class(i.class(), i.subclass(), i.protocol()));
    UsbAdapterInfo {
        vid: info.vendor_id(),
        pid: info.product_id(),
        product: info.product_string().map(str::to_owned),
        instance_id: info.instance_id().to_string_lossy().into_owned(),
        driver: info.driver().map(str::to_owned),
        bluetooth_class,
        known_bluetooth: is_known_bluetooth(info.vendor_id(), info.product_id()),
    }
}

/// List every USB device that looks like a Bluetooth controller, on any
/// driver.
pub fn list_adapters() -> Result<Vec<UsbAdapterInfo>> {
    let devices = nusb::list_devices()
        .wait()
        .context("cannot enumerate USB devices")?;
    let mut adapters: Vec<UsbAdapterInfo> = devices
        .filter(|info| {
            is_bluetooth_class(info.class(), info.subclass(), info.protocol())
                || info.interfaces().any(|i| {
                    i.interface_number() == 0
                        && is_bluetooth_class(i.class(), i.subclass(), i.protocol())
                })
                || is_known_bluetooth(info.vendor_id(), info.product_id())
        })
        .map(|info| info_to_adapter(&info))
        .collect();
    adapters.sort_by(|a, b| a.instance_id.cmp(&b.instance_id));
    Ok(adapters)
}

/// A USB Bluetooth controller opened over WinUSB.
pub struct HciUsb {
    /// Holds the device handle open; the interface must outlive endpoints.
    _device: Device,
    interface: Interface,
    event: nusb::Endpoint<Interrupt, In>,
    acl_in: nusb::Endpoint<Bulk, In>,
    acl_out: nusb::Endpoint<Bulk, Out>,
}

impl HciUsb {
    /// Open the first adapter on WinUSB matching `vid:pid`.
    pub fn open(vid: u16, pid: u16) -> Result<Self> {
        let devices = nusb::list_devices()
            .wait()
            .context("cannot enumerate USB devices")?;
        let mut saw_matching_device = false;
        let mut wrong_driver = Vec::new();
        for info in devices {
            if info.vendor_id() != vid || info.product_id() != pid {
                continue;
            }
            saw_matching_device = true;
            let driver = info.driver().unwrap_or("(none)");
            if !driver.eq_ignore_ascii_case("WinUSB") {
                wrong_driver.push(format!(
                    "{} on {}",
                    info.instance_id().to_string_lossy(),
                    driver
                ));
                continue;
            }
            return Self::open_info(info);
        }
        if saw_matching_device {
            bail!(
                "adapter {:04X}:{:04X} is not on the WinUSB driver ({}). \
                 Assign WinUSB first, then replug the adapter if Windows asks.",
                vid,
                pid,
                wrong_driver.join(", ")
            );
        }
        bail!("no USB device {:04X}:{:04X} found", vid, pid)
    }

    fn open_info(info: DeviceInfo) -> Result<Self> {
        let instance = info.instance_id().to_string_lossy().into_owned();
        let device = info
            .open()
            .wait()
            .with_context(|| format!("cannot open {instance}"))?;
        let interface = device
            .claim_interface(0)
            .wait()
            .with_context(|| format!("cannot claim interface 0 of {instance}"))?;
        let descriptor = interface
            .descriptor()
            .context("interface 0 has no descriptor")?;
        let mut event_addr = None;
        let mut acl_in_addr = None;
        let mut acl_out_addr = None;
        for ep in descriptor.endpoints() {
            let addr = ep.address();
            if addr & 0x80 != 0 {
                match ep.transfer_type() {
                    TransferType::Interrupt => {
                        event_addr = event_addr.or(Some(addr));
                    }
                    TransferType::Bulk => {
                        acl_in_addr = acl_in_addr.or(Some(addr));
                    }
                    _ => {}
                }
            } else if ep.transfer_type() == TransferType::Bulk {
                acl_out_addr = acl_out_addr.or(Some(addr));
            }
        }
        let (Some(event_addr), Some(acl_in_addr), Some(acl_out_addr)) =
            (event_addr, acl_in_addr, acl_out_addr)
        else {
            bail!("{instance} lacks the HCI event / ACL endpoints");
        };
        let mut event = interface
            .endpoint::<Interrupt, In>(event_addr)
            .context("cannot open HCI event endpoint")?;
        let mut acl_in = interface
            .endpoint::<Bulk, In>(acl_in_addr)
            .context("cannot open ACL IN endpoint")?;
        let mut acl_out = interface
            .endpoint::<Bulk, Out>(acl_out_addr)
            .context("cannot open ACL OUT endpoint")?;
        // Leftover data toggle / halted pipe from a previous owner keeps the
        // controller from answering HCI Reset.
        for (name, result) in [
            ("event", event.clear_halt().wait()),
            ("ACL in", acl_in.clear_halt().wait()),
            ("ACL out", acl_out.clear_halt().wait()),
        ] {
            if let Err(e) = result {
                eprintln!("warning: clearing the {name} pipe failed: {e}");
            }
        }
        Ok(Self {
            _device: device,
            interface,
            event,
            acl_in,
            acl_out,
        })
    }

    /// Send an HCI command packet on the control pipe.
    pub fn send_command(&self, packet: &[u8], timeout: Duration) -> Result<()> {
        self.interface
            .control_out(
                ControlOut {
                    control_type: ControlType::Class,
                    recipient: Recipient::Device,
                    request: 0,
                    value: 0,
                    index: 0,
                    data: packet,
                },
                timeout,
            )
            .wait()
            .context("HCI command control transfer failed")
    }

    /// Read one interrupt-IN transfer (raw HCI event bytes).
    pub fn read_event_transfer(&mut self, timeout: Duration) -> Result<Vec<u8>> {
        let completion = self.event.transfer_blocking(Buffer::new(512), timeout);
        match completion.status {
            Ok(()) => Ok(completion.buffer[..completion.actual_len].to_vec()),
            // The blocking helper cancels the transfer on timeout; that is
            // the normal "no event arrived" case for our polling loops.
            Err(TransferError::Cancelled) => Ok(Vec::new()),
            Err(e) => Err(anyhow::anyhow!("HCI event read failed: {e}")),
        }
    }

    /// Send one ACL data packet on the bulk OUT pipe.
    pub fn send_acl(&mut self, packet: &[u8], timeout: Duration) -> Result<()> {
        let completion = self.acl_out.transfer_blocking(Buffer::from(packet.to_vec()), timeout);
        completion
            .status
            .map_err(|e| anyhow::anyhow!("ACL OUT transfer failed: {e}"))
    }

    /// Read one ACL data packet from the bulk IN pipe.
    pub fn read_acl(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>> {
        let completion = self.acl_in.transfer_blocking(Buffer::new(4096), timeout);
        match completion.status {
            Ok(()) => Ok(Some(completion.buffer[..completion.actual_len].to_vec())),
            Err(TransferError::Cancelled) => Ok(None),
            Err(e) => Err(anyhow::anyhow!("ACL IN transfer failed: {e}")),
        }
    }

    /// Drain events queued before a command (best effort, short timeout).
    pub fn drain_pending_events(&mut self) {
        let mut scratch = ldacbridge_bt_core::EventReassembler::new();
        for _ in 0..8 {
            match self.read_event_transfer(Duration::from_millis(30)) {
                Ok(data) => {
                    // Parse through the reassembler to keep its state sane;
                    // nothing is delivered.
                    scratch.push(&data, |_| {});
                }
                Err(_) => break,
            }
        }
    }
}

impl ldacbridge_bt_core::HciTransport for HciUsb {
    fn send_command(&mut self, packet: &[u8], timeout: Duration) -> Result<()> {
        HciUsb::send_command(self, packet, timeout)
    }

    fn read_event_transfer(&mut self, timeout: Duration) -> Result<Vec<u8>> {
        HciUsb::read_event_transfer(self, timeout)
    }

    fn send_acl(&mut self, packet: &[u8], timeout: Duration) -> Result<()> {
        HciUsb::send_acl(self, packet, timeout)
    }

    fn read_acl(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>> {
        HciUsb::read_acl(self, timeout)
    }
}
