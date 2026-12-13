//! LDACBridge-Win command-line front end.
//!
//! M0: list Bluetooth USB adapters and probe a WinUSB-bound controller.
//! M1: load the RTL8761B patch RAM and run an inquiry.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use ldacbridge_bt_core as bt;
use ldacbridge_hci_tcp::TcpH4;
use ldacbridge_hci_usb::{list_adapters, HciUsb};

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum StreamSource {
    Tone,
    System,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum LdacQualityArg {
    Auto,
    Hq,
    Sq,
    Mq,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum StreamCodec {
    Sbc,
    Aac,
    #[cfg(feature = "private-codecs")]
    Aptx,
    #[cfg(feature = "private-codecs")]
    AptxHd,
    #[cfg(feature = "private-codecs")]
    AptxLl,
    #[cfg(feature = "private-codecs")]
    AptxAdaptive,
    #[cfg(feature = "private-codecs")]
    LhdcV5,
    Ldac,
}

#[derive(Parser)]
#[command(
    name = "ldacbridge",
    version,
    about = "User-mode LDAC transmitter for Windows"
)]
struct Cli {
    /// Use an H4-over-TCP virtual controller instead of WinUSB (testing)
    #[arg(long, global = true)]
    hci_tcp: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List USB Bluetooth adapters and their drivers
    Adapters,
    /// Open the WinUSB adapter and run the M0 HCI probe
    Probe {
        /// Adapter VID:PID (hex), default 0BDA:A728
        #[arg(long, default_value = "0bda:a728")]
        vid_pid: String,
        /// Print the result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Download the Realtek RTL8761B patch RAM (M1)
    Firmware {
        /// Adapter VID:PID (hex), default 0BDA:A728
        #[arg(long, default_value = "0bda:a728")]
        vid_pid: String,
        /// Firmware file; by default the RTL8761B patch of Realtek's driver
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Load firmware (optional) and run a Bluetooth inquiry (M1)
    Inquiry {
        /// Adapter VID:PID (hex), default 0BDA:A728
        #[arg(long, default_value = "0bda:a728")]
        vid_pid: String,
        /// How many seconds to scan
        #[arg(long, default_value_t = 8)]
        seconds: u64,
        /// Load the RTL8761B firmware before scanning
        #[arg(long)]
        firmware: bool,
    },
    /// Measure WASAPI loopback levels (no Bluetooth needed)
    Capture {
        /// Seconds to capture
        #[arg(long, default_value_t = 3)]
        seconds: u64,
        /// Optional output WAV (96 kHz stereo 16-bit)
        #[arg(long)]
        out: Option<String>,
    },
    /// Query the remote SDP server for the A2DP Sink service (M2)
    Sdp {
        /// Remote Bluetooth address, e.g. 00:A2:D0:00:00:02
        address: String,
        /// Adapter VID:PID (hex), default 0BDA:A728
        #[arg(long, default_value = "0bda:a728")]
        vid_pid: String,
        /// Seconds to wait for the ACL connection
        #[arg(long, default_value_t = 15)]
        timeout: u64,
    },
    /// Stream a 440 Hz test tone over LDAC to the remote sink (M3/M4)
    Stream {
        /// Remote Bluetooth address, e.g. 01:42:AE:54:8D:CB
        address: String,
        /// A2DP codec to use
        #[arg(long, value_enum, default_value_t = StreamCodec::Ldac)]
        codec: StreamCodec,
        /// Audio source: a 440 Hz test tone or the default output's WASAPI loopback
        #[arg(long, value_enum, default_value_t = StreamSource::Tone)]
        source: StreamSource,
        /// LDAC bitrate: auto, hq 990, sq 660, mq 330 kbps
        #[arg(long, value_enum, default_value_t = LdacQualityArg::Auto)]
        ldac_quality: LdacQualityArg,
        /// Remember an explicit LDAC quality for this headset (used by auto next time)
        #[arg(long)]
        remember_quality: bool,
        /// Seconds of audio to send (0 = until Ctrl+C)
        #[arg(long, default_value_t = 5)]
        seconds: u64,
        /// Adapter VID:PID (hex), default 0BDA:A728
        #[arg(long, default_value = "0bda:a728")]
        vid_pid: String,
        /// Seconds to wait for the ACL connection
        #[arg(long, default_value_t = 15)]
        timeout: u64,
    },
    /// Discover AVDTP stream endpoints over L2CAP (M2)
    Discover {
        /// Remote Bluetooth address, e.g. 00:A2:D0:00:00:02
        address: String,
        /// Adapter VID:PID (hex), default 0BDA:A728
        #[arg(long, default_value = "0bda:a728")]
        vid_pid: String,
        /// Seconds to wait for the ACL connection
        #[arg(long, default_value_t = 15)]
        timeout: u64,
        /// Configure the LDAC endpoint and open the stream after discovery
        #[arg(long)]
        negotiate: bool,
    },
    /// Establish an ACL connection to a Bluetooth address (M2 bring-up)
    Connect {
        /// Remote Bluetooth address, e.g. 00:A2:D0:00:00:02
        address: String,
        /// Adapter VID:PID (hex), default 0BDA:A728
        #[arg(long, default_value = "0bda:a728")]
        vid_pid: String,
        /// Seconds to wait for the connection
        #[arg(long, default_value_t = 15)]
        timeout: u64,
    },
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let tcp_owned = cli.hci_tcp.clone();
    let tcp = tcp_owned.as_deref();
    match cli.command {
        Command::Adapters => adapters(),
        Command::Probe { vid_pid, json } => probe(&vid_pid, json, tcp),
        Command::Firmware { vid_pid, file } => firmware(&vid_pid, file, tcp),
        Command::Inquiry {
            vid_pid,
            seconds,
            firmware,
        } => inquiry(&vid_pid, seconds, firmware, tcp),
        Command::Connect {
            address,
            vid_pid,
            timeout,
        } => connect(&address, &vid_pid, timeout, tcp),
        Command::Discover {
            address,
            vid_pid,
            timeout,
            negotiate,
        } => discover(&address, &vid_pid, timeout, negotiate, tcp),
        Command::Capture { seconds, out } => capture_test(seconds, out.as_deref()),
        Command::Sdp {
            address,
            vid_pid,
            timeout,
        } => sdp(&address, &vid_pid, timeout, tcp),
        Command::Stream {
            address,
            codec,
            source,
            ldac_quality,
            remember_quality,
            seconds,
            vid_pid,
            timeout,
        } => stream(
            &address,
            codec,
            source,
            ldac_quality,
            remember_quality,
            seconds,
            &vid_pid,
            timeout,
            tcp,
        ),
    }
}

fn adapters() -> Result<()> {
    let adapters = list_adapters()?;
    if adapters.is_empty() {
        println!("No USB Bluetooth adapter found.");
        return Ok(());
    }
    println!(
        "{:<10} {:<10} {:<45} {:<10} {}",
        "VID:PID", "DRIVER", "PRODUCT", "BT CLASS", "INSTANCE ID"
    );
    for a in adapters {
        println!(
            "{:<10} {:<10} {:<45} {:<10} {}",
            a.id(),
            a.driver.as_deref().unwrap_or("(none)"),
            a.product.as_deref().unwrap_or("(unknown)"),
            if a.bluetooth_class {
                "yes"
            } else if a.known_bluetooth {
                "known"
            } else {
                "no"
            },
            a.instance_id
        );
    }
    Ok(())
}

fn parse_vid_pid(text: &str) -> Result<(u16, u16)> {
    let (vid, pid) = text
        .split_once(':')
        .with_context(|| format!("'{text}' is not a VID:PID pair (example: 0bda:a728)"))?;
    Ok((
        u16::from_str_radix(vid.trim(), 16).context("bad VID")?,
        u16::from_str_radix(pid.trim(), 16).context("bad PID")?,
    ))
}

/// Either the real USB adapter or the virtual H4/TCP controller used by the
/// emulator tests.
enum AnyTransport {
    Usb(HciUsb),
    Tcp(TcpH4),
}

impl bt::HciTransport for AnyTransport {
    fn send_command(&mut self, packet: &[u8], timeout: Duration) -> Result<()> {
        match self {
            AnyTransport::Usb(t) => t.send_command(packet, timeout),
            AnyTransport::Tcp(t) => t.send_command(packet, timeout),
        }
    }

    fn read_event_transfer(&mut self, timeout: Duration) -> Result<Vec<u8>> {
        match self {
            AnyTransport::Usb(t) => t.read_event_transfer(timeout),
            AnyTransport::Tcp(t) => t.read_event_transfer(timeout),
        }
    }

    fn send_acl(&mut self, packet: &[u8], timeout: Duration) -> Result<()> {
        match self {
            AnyTransport::Usb(t) => bt::HciTransport::send_acl(t, packet, timeout),
            AnyTransport::Tcp(t) => bt::HciTransport::send_acl(t, packet, timeout),
        }
    }

    fn read_acl(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>> {
        match self {
            AnyTransport::Usb(t) => bt::HciTransport::read_acl(t, timeout),
            AnyTransport::Tcp(t) => bt::HciTransport::read_acl(t, timeout),
        }
    }
}

fn open(vid_pid: &str, tcp: Option<&str>) -> Result<bt::Controller<AnyTransport>> {
    if let Some(address) = tcp {
        return Ok(bt::Controller::new(AnyTransport::Tcp(TcpH4::connect(
            address,
        )?)));
    }
    let (vid, pid) = parse_vid_pid(vid_pid)?;
    let hci = HciUsb::open(vid, pid)
        .with_context(|| format!("cannot open {vid:04X}:{pid:04X} over WinUSB"))?;
    Ok(bt::Controller::new(AnyTransport::Usb(hci)))
}

fn reset(ctrl: &mut bt::Controller<AnyTransport>) -> Result<()> {
    ctrl.command_ok(bt::OP_HCI_RESET, &[], Duration::from_secs(2))
        .context("HCI_Reset failed")?;
    Ok(())
}

fn local_version(ctrl: &mut bt::Controller<AnyTransport>) -> Result<bt::LocalVersion> {
    let complete = ctrl.command_ok(bt::OP_READ_LOCAL_VERSION, &[], Duration::from_secs(2))?;
    bt::LocalVersion::parse(&complete.ret).context("short Read_Local_Version response")
}

#[derive(serde::Serialize)]
struct ProbeReport {
    vid: u16,
    pid: u16,
    hci_reset_ok: bool,
    bd_addr: Option<String>,
    local_version: Option<LocalVersionReport>,
    buffer_size: Option<BufferSizeReport>,
}

#[derive(serde::Serialize)]
struct LocalVersionReport {
    hci_version: u8,
    hci_version_name: String,
    hci_revision: u16,
    lmp_version: u8,
    manufacturer: u16,
    manufacturer_name: String,
    lmp_subversion: u16,
    rom_code: bool,
}

#[derive(serde::Serialize)]
struct BufferSizeReport {
    acl_mtu: u16,
    sco_mtu: u8,
    acl_max_packets: u16,
    sco_max_packets: u16,
}

fn probe(vid_pid: &str, json: bool, tcp: Option<&str>) -> Result<()> {
    let (vid, pid) = parse_vid_pid(vid_pid)?;
    let mut ctrl = open(vid_pid, tcp)?;
    if !json {
        if tcp.is_some() {
            println!("Opened virtual H4 controller");
        } else {
            println!("Opened {:04X}:{:04X} on WinUSB", vid, pid);
        }
    }
    reset(&mut ctrl)?;
    let bd = ctrl.command_ok(bt::OP_READ_BD_ADDR, &[], Duration::from_secs(2))?;
    let bd_addr = bt::format_bd_addr(&bd.ret);
    let local = local_version(&mut ctrl)?;
    let buffer = ctrl.command_ok(bt::OP_READ_BUFFER_SIZE, &[], Duration::from_secs(2))?;
    let buffer_size = bt::BufferSize::parse(&buffer.ret);

    let report = ProbeReport {
        vid,
        pid,
        hci_reset_ok: true,
        bd_addr: bd_addr.clone(),
        local_version: Some(LocalVersionReport {
            hci_version: local.hci_version,
            hci_version_name: local.version_name().to_string(),
            hci_revision: local.hci_revision,
            lmp_version: local.lmp_version,
            manufacturer: local.manufacturer,
            manufacturer_name: bt::manufacturer_name(local.manufacturer).to_string(),
            lmp_subversion: local.lmp_subversion,
            rom_code: is_realtek_rom_lmp(local.lmp_subversion),
        }),
        buffer_size: buffer_size.as_ref().map(|b| BufferSizeReport {
            acl_mtu: b.acl_mtu,
            sco_mtu: b.sco_mtu,
            acl_max_packets: b.acl_max_packets,
            sco_max_packets: b.sco_max_packets,
        }),
    };

    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    println!("HCI_Reset:            OK");
    match &bd_addr {
        Some(addr) => println!("BD_ADDR:              {addr}"),
        None => println!("BD_ADDR:              FAILED"),
    }
    print_local_version(&local);
    match &buffer_size {
        Some(b) => println!(
            "Buffer size:          ACL MTU {}, SCO MTU {}, ACL packets {}, SCO packets {}",
            b.acl_mtu, b.sco_mtu, b.acl_max_packets, b.sco_max_packets
        ),
        None => println!("Buffer size:          FAILED"),
    }
    Ok(())
}

fn print_local_version(v: &bt::LocalVersion) {
    println!(
        "Local version:        Bluetooth {} (HCI 0x{:02X}), HCI revision 0x{:04X}",
        v.version_name(),
        v.hci_version,
        v.hci_revision
    );
    println!(
        "LMP:                  0x{:02X}, manufacturer 0x{:04X} ({})",
        v.lmp_version,
        v.manufacturer,
        bt::manufacturer_name(v.manufacturer)
    );
    println!(
        "LMP subversion:       0x{:04X}{}",
        v.lmp_subversion,
        if is_realtek_rom_lmp(v.lmp_subversion) {
            " (Realtek ROM code)"
        } else {
            ""
        }
    );
}

/// LMP subversions Realtek ROM code reports before the patch RAM download.
fn is_realtek_rom_lmp(lmp_subversion: u16) -> bool {
    matches!(
        lmp_subversion,
        0x1200 | 0x8723 | 0x8821 | 0x8761 | 0x8822 | 0x8851 | 0x8852
    )
}

fn firmware(vid_pid: &str, file: Option<PathBuf>, tcp: Option<&str>) -> Result<()> {
    let mut ctrl = open(vid_pid, tcp)?;
    reset(&mut ctrl)?;
    let before = local_version(&mut ctrl)?;
    println!(
        "Before: Bluetooth {}, HCI revision 0x{:04X}, LMP subversion 0x{:04X}",
        before.version_name(),
        before.hci_revision,
        before.lmp_subversion
    );
    if !is_realtek_rom_lmp(before.lmp_subversion) {
        println!(
            "Firmware already loaded (LMP subversion 0x{:04X}); nothing to do.",
            before.lmp_subversion
        );
        return Ok(());
    }
    let result = load_realtek_firmware(&mut ctrl, file)?;
    println!(
        "Firmware: {} (project {}, {} bytes patch, {} chunks)",
        result.file.display(),
        result.project_id,
        result.patch_len,
        result.chunks
    );
    println!(
        "After:  Bluetooth {}, HCI revision 0x{:04X}, LMP subversion 0x{:04X}",
        result.after.version_name(),
        result.after.hci_revision,
        result.after.lmp_subversion
    );
    Ok(())
}

struct FirmwareRun {
    file: PathBuf,
    project_id: u8,
    patch_len: usize,
    chunks: usize,
    after: bt::LocalVersion,
}

/// Realtek vendor command: read chip information (0xFC61).
const OP_RTK_READ_CARD_INFO: u16 = 0xFC61;
/// Realtek vendor command: read ROM version (0xFC6D).
const OP_RTK_READ_ROM_VERSION: u16 = 0xFC6D;
/// Realtek vendor command: download a patch chunk (0xFC20).
const OP_RTK_DOWNLOAD_FW: u16 = 0xFC20;

fn load_realtek_firmware(
    ctrl: &mut bt::Controller<AnyTransport>,
    file: Option<PathBuf>,
) -> Result<FirmwareRun> {
    // ROM version: BTstack reads return parameter [1] of 0xFC6D.
    let rom = ctrl.command_ok(OP_RTK_READ_ROM_VERSION, &[], Duration::from_secs(2))?;
    println!(
        "Read ROM version: status {}, return {:02X?}",
        rom.status, rom.ret
    );
    let rom_version = *rom
        .ret
        .get(1)
        .or_else(|| rom.ret.first())
        .context("empty Read ROM Version response")?;

    // The vendor security-project/key query precedes the download in
    // Realtek's reference flow.
    let card = ctrl.command(
        OP_RTK_READ_CARD_INFO,
        &[0x10, 0xA4, 0x0D, 0x00, 0xB0],
        Duration::from_secs(2),
    )?;
    println!(
        "Read card info:  status {}, return {:02X?}",
        card.status, card.ret
    );

    let path = file
        .or_else(bt::find_rtl8761b_firmware)
        .context("RTL8761B firmware not found (pass --file)")?;
    let data = std::fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
    let patch = bt::RealtekPatch::parse(data)
        .map_err(|e| anyhow::anyhow!("cannot parse {}: {e}", path.display()))?;
    if patch.project_id != bt::RTL8761B_PROJECT {
        bail!(
            "{} carries project {}, expected RTL8761B project {}",
            path.display(),
            patch.project_id,
            bt::RTL8761B_PROJECT
        );
    }
    let image = patch
        .image_for_rom(rom_version)
        .map_err(|e| anyhow::anyhow!("ROM version {rom_version}: {e}"))?;
    let commands = bt::download_commands(&image);
    let total = commands.len();
    for (i, params) in commands.iter().enumerate() {
        let complete = ctrl
            .command(OP_RTK_DOWNLOAD_FW, params, Duration::from_secs(5))
            .with_context(|| format!("firmware chunk {}/{total} failed", i + 1))?;
        if complete.status != 0 {
            bail!(
                "firmware chunk {}/{total} returned status 0x{:02X}",
                i + 1,
                complete.status
            );
        }
    }
    reset(ctrl)?;
    let after = local_version(ctrl)?;
    Ok(FirmwareRun {
        file: path,
        project_id: patch.project_id,
        patch_len: image.len(),
        chunks: total,
        after,
    })
}

fn parse_bd_addr(text: &str) -> Result<[u8; 6]> {
    let parts: Vec<&str> = text.split(':').collect();
    if parts.len() != 6 {
        bail!("'{text}' is not a Bluetooth address (XX:XX:XX:XX:XX:XX)");
    }
    let mut out = [0u8; 6];
    for (i, part) in parts.iter().enumerate() {
        out[5 - i] =
            u8::from_str_radix(part, 16).with_context(|| format!("bad address byte '{part}'"))?;
    }
    Ok(out)
}

fn create_acl(
    ctrl: &mut bt::Controller<AnyTransport>,
    remote: [u8; 6],
    timeout_s: u64,
) -> Result<u16> {
    let mut params = Vec::with_capacity(13);
    params.extend_from_slice(&remote);
    params.extend_from_slice(&0xCC18u16.to_le_bytes()); // packet type
    params.push(0x02); // page scan repetition mode R2
    params.push(0x00); // reserved
    params.extend_from_slice(&0u16.to_le_bytes()); // clock offset
    params.push(0x01); // allow role switch
    ctrl.send_packet(&bt::command(0x0405, &params), Duration::from_secs(2))
        .context("HCI_Create_Connection failed")?;

    let deadline = Instant::now() + Duration::from_secs(timeout_s);
    let mut handle = None;
    while handle.is_none() && Instant::now() < deadline {
        let mut events = Vec::new();
        let remaining = deadline.saturating_duration_since(Instant::now());
        ctrl.pump_events(
            remaining.min(Duration::from_millis(500)),
            |event| match event {
                bt::Event::Other { code, params } => events.push((code, params.to_vec())),
                bt::Event::CommandStatus { opcode, status } => {
                    if opcode == 0x0405 && status != 0 {
                        eprintln!("Create_Connection status 0x{status:02X}");
                    }
                }
                _ => {}
            },
        )?;
        for (code, params) in events {
            match code {
                0x03 => {
                    if params.len() >= 11 {
                        let status = params[0];
                        if status == 0 {
                            let h = u16::from_le_bytes([params[1], params[2]]);
                            let mut addr = [0u8; 6];
                            addr.copy_from_slice(&params[3..9]);
                            println!(
                                "Connection Complete: handle 0x{h:04X}, peer {}, link type {}, encryption {}",
                                bt::format_bd_addr(&addr).unwrap_or_default(),
                                params[9],
                                params[10]
                            );
                            handle = Some(h);
                        } else {
                            bail!("Connection Complete with status 0x{status:02X}");
                        }
                    }
                }
                0x2B => {
                    // IO Capability Request: reply NoInputNoOutput / Just Works
                    println!("IO Capability Request -> NoInputNoOutput");
                    let mut reply = Vec::with_capacity(9);
                    reply.extend_from_slice(&remote);
                    reply.push(0x03); // NoInputNoOutput
                    reply.push(0x00); // OOB data not present
                    reply.push(0x00); // MITM not required
                    reply.push(0x10); // max encryption key size 16
                    reply.push(0x00);
                    ctrl.command(0x042B, &reply, Duration::from_secs(2))?;
                }
                0x2D => {
                    println!("User Confirmation Request -> accept");
                    ctrl.command(0x042C, &remote, Duration::from_secs(2))?;
                }
                0x30 => println!("Simple Pairing Complete: {:02X?}", params),
                _ => {
                    if std::env::var_os("LDACBRIDGE_DEBUG_HCI").is_some() {
                        eprintln!("hci event 0x{code:02X}: {params:02X?}");
                    }
                }
            }
        }
    }
    handle.context("timed out waiting for the ACL connection")
}

fn connect(address: &str, vid_pid: &str, timeout_s: u64, tcp: Option<&str>) -> Result<()> {
    let remote = parse_bd_addr(address)?;
    let mut ctrl = open(vid_pid, tcp)?;
    reset(&mut ctrl)?;
    println!("Creating ACL connection to {address} ...");
    let handle = create_acl(&mut ctrl, remote, timeout_s)?;
    std::thread::sleep(Duration::from_millis(300));
    ctrl.send_packet(
        &bt::command(0x0406, &[handle as u8, (handle >> 8) as u8, 0x13]),
        Duration::from_secs(2),
    )?;
    println!("Disconnected handle 0x{handle:04X}");
    Ok(())
}

/// An ACL link with L2CAP framing helpers.
struct AclLink<'a> {
    ctrl: &'a mut bt::Controller<AnyTransport>,
    handle: u16,
    reassembler: bt::l2cap::AclReassembler,
}

impl<'a> AclLink<'a> {
    fn new(ctrl: &'a mut bt::Controller<AnyTransport>, handle: u16) -> Self {
        Self {
            ctrl,
            handle,
            reassembler: bt::l2cap::AclReassembler::new(),
        }
    }

    fn send_l2cap(&mut self, cid: u16, payload: &[u8]) -> Result<()> {
        let pdu = bt::l2cap::build_l2cap(cid, payload);
        let acl = bt::l2cap::build_acl(self.handle, bt::l2cap::PB_FIRST, &pdu);
        self.ctrl.send_acl(&acl, Duration::from_secs(2))
    }

    /// Drain pending HCI events while streaming, and fail if the controller
    /// reports the ACL link down.
    fn pump_events(&mut self) -> Result<()> {
        let handle = self.handle;
        let mut disconnected = false;
        self.ctrl.pump_events(Duration::from_millis(0), |event| {
            if let bt::Event::Other { code: 0x05, params } = event {
                if params.len() >= 3 && u16::from_le_bytes([params[0], params[1]]) == handle {
                    disconnected = true;
                }
            }
        })?;
        if disconnected {
            bail!("controller reported disconnection for handle 0x{handle:04X}");
        }
        Ok(())
    }

    fn recv_l2cap(&mut self, timeout: Duration) -> Result<Option<(u16, Vec<u8>)>> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let mut events = Vec::new();
            self.ctrl.pump_events(Duration::from_millis(10), |event| {
                if let bt::Event::Other { code, params } = event {
                    events.push((code, params.to_vec()));
                }
            })?;
            for (code, params) in events {
                if code == 0x05 {
                    bail!("remote disconnected: {params:02X?}");
                }
                if std::env::var_os("LDACBRIDGE_DEBUG_HCI").is_some() {
                    eprintln!("hci event 0x{code:02X}: {params:02X?}");
                }
            }
            if let Some(acl) = self.ctrl.read_acl(Duration::from_millis(10))? {
                if let Some(pdu) = self.reassembler.push(&acl) {
                    if let Some((cid, payload)) = bt::l2cap::parse_l2cap(&pdu) {
                        return Ok(Some((cid, payload.to_vec())));
                    }
                }
            }
        }
        Ok(None)
    }
}

/// Open an L2CAP channel to a PSM and return (remote CID, local CID).
fn open_l2cap_channel(link: &mut AclLink<'_>, psm: u16, local_cid: u16) -> Result<(u16, u16)> {
    let id = 1;
    let mut data = Vec::with_capacity(4);
    data.extend_from_slice(&psm.to_le_bytes());
    data.extend_from_slice(&local_cid.to_le_bytes());
    link.send_l2cap(
        bt::l2cap::CID_SIGNALING,
        &bt::l2cap::build_signal(bt::l2cap::SIGNAL_CONNECTION_REQUEST, id, &data),
    )?;

    let mut remote_cid = None;
    let mut config_sent = false;
    let mut our_config_done = false;
    let mut their_config_done = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    while (remote_cid.is_none() || !our_config_done || !their_config_done)
        && Instant::now() < deadline
    {
        let Some((cid, payload)) = link.recv_l2cap(Duration::from_millis(500))? else {
            continue;
        };
        if cid != bt::l2cap::CID_SIGNALING {
            eprintln!("note: non-signaling L2CAP packet before channel open: CID 0x{cid:04X}");
            continue;
        }
        for signal in bt::l2cap::parse_signals(&payload) {
            match signal.code {
                bt::l2cap::SIGNAL_CONNECTION_RESPONSE if signal.id == id => {
                    if let Some((dcid, scid, result, status)) =
                        bt::l2cap::parse_connection_response(&signal.data)
                    {
                        println!("L2CAP Connection Response: DCID 0x{dcid:04X}, SCID 0x{scid:04X}, result {result}, status {status}");
                        if result == bt::l2cap::CONNECTION_SUCCESS {
                            remote_cid = Some(dcid);
                        } else if result != bt::l2cap::CONNECTION_PENDING {
                            bail!("L2CAP connection refused (result {result})");
                        }
                    }
                }
                bt::l2cap::SIGNAL_CONFIGURATION_REQUEST => {
                    if signal.data.len() >= 4 {
                        // The response's source CID is the remote channel's
                        // own CID (the one it sent in its connection request),
                        // not the destination CID of this request.
                        let remote = remote_cid
                            .context("configuration request before connection response")?;
                        let mut response = Vec::with_capacity(6);
                        response.extend_from_slice(&remote.to_le_bytes());
                        response.extend_from_slice(&0u16.to_le_bytes()); // flags
                        response.extend_from_slice(&0u16.to_le_bytes()); // success
                        link.send_l2cap(
                            bt::l2cap::CID_SIGNALING,
                            &bt::l2cap::build_signal(
                                bt::l2cap::SIGNAL_CONFIGURATION_RESPONSE,
                                signal.id,
                                &response,
                            ),
                        )?;
                        their_config_done = true;
                        println!("L2CAP Configuration Request accepted");
                    }
                }
                bt::l2cap::SIGNAL_CONFIGURATION_RESPONSE => {
                    if signal.data.len() >= 6 {
                        let result = u16::from_le_bytes([signal.data[4], signal.data[5]]);
                        println!("L2CAP Configuration Response: result {result}");
                        if result == 0 {
                            our_config_done = true;
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(remote) = remote_cid {
            if !config_sent {
                let mut data = Vec::with_capacity(10);
                data.extend_from_slice(&remote.to_le_bytes());
                data.extend_from_slice(&0u16.to_le_bytes()); // flags
                data.extend_from_slice(&bt::l2cap::mtu_option(1024));
                link.send_l2cap(
                    bt::l2cap::CID_SIGNALING,
                    &bt::l2cap::build_signal(bt::l2cap::SIGNAL_CONFIGURATION_REQUEST, 2, &data),
                )?;
                config_sent = true;
            }
        }
    }
    let remote = remote_cid.context("timed out waiting for the L2CAP connection response")?;
    if !our_config_done || !their_config_done {
        bail!("L2CAP channel did not finish configuration (ours {our_config_done}, theirs {their_config_done})");
    }
    Ok((remote, local_cid))
}

fn wait_avdtp_response(
    link: &mut AclLink<'_>,
    local_cid: u16,
    signal_id: u8,
    timeout: Duration,
) -> Result<Vec<u8>> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some((cid, payload)) = link.recv_l2cap(Duration::from_millis(500))? {
            if cid != local_cid || payload.len() < 2 {
                continue;
            }
            let (_label, message_type, _packet_type) = bt::avdtp::parse_signal_header(payload[0]);
            if payload[1] == signal_id && message_type == bt::avdtp::MSG_ACCEPT {
                return Ok(payload[2..].to_vec());
            }
            if message_type == bt::avdtp::MSG_REJECT && payload[1] == signal_id {
                let code = payload.get(2).copied().unwrap_or(0);
                bail!("AVDTP signal 0x{signal_id:02X} rejected (error 0x{code:02X})");
            }
        }
    }
    bail!("timed out waiting for AVDTP signal 0x{signal_id:02X} response")
}

fn quality_profile_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .map(|p| p.join("LDACBridge").join("devices.json"))
}

fn load_quality_profile(address: &str) -> Option<u8> {
    let path = quality_profile_path()?;
    let text = std::fs::read_to_string(path).ok()?;
    let map: BTreeMap<String, String> = serde_json::from_str(&text).ok()?;
    match map.get(address).map(String::as_str) {
        Some("hq") => Some(0),
        Some("sq") => Some(1),
        Some("mq") => Some(2),
        _ => None,
    }
}

fn save_quality_profile(address: &str, level: u8) {
    let Some(path) = quality_profile_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut map: BTreeMap<String, String> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    map.insert(
        address.to_string(),
        match level {
            0 => "hq",
            1 => "sq",
            _ => "mq",
        }
        .to_string(),
    );
    if let Ok(text) = serde_json::to_string_pretty(&map) {
        let _ = std::fs::write(path, text);
    }
}

fn discover_codec(
    link: &mut AclLink<'_>,
    remote_cid: u16,
    local_cid: u16,
    want: ldacbridge_codec::CodecKind,
) -> Result<(u8, bt::avdtp::MediaCodec)> {
    link.send_l2cap(remote_cid, &bt::avdtp::discover_command(1))?;
    let body = wait_avdtp_response(
        link,
        local_cid,
        bt::avdtp::SIGNAL_DISCOVER,
        Duration::from_secs(5),
    )?;
    let seps = bt::avdtp::parse_discover(&body);
    println!("AVDTP: {} sink endpoint(s)", seps.len());
    for sep in seps.iter().filter(|s| !s.in_use) {
        let label = (sep.seid & 0x0F) + 2;
        link.send_l2cap(
            remote_cid,
            &bt::avdtp::get_capabilities_command(label, sep.seid),
        )?;
        let caps = wait_avdtp_response(
            link,
            local_cid,
            bt::avdtp::SIGNAL_GET_CAPABILITIES,
            Duration::from_secs(5),
        )?;
        for cap in bt::avdtp::parse_capabilities(&caps) {
            if cap.category != 0x07 {
                continue;
            }
            let Some(codec) = bt::avdtp::parse_media_codec(&cap.data) else {
                continue;
            };
            let matches = match (&codec, want) {
                (bt::avdtp::MediaCodec::Sbc(_), ldacbridge_codec::CodecKind::Sbc) => true,
                (bt::avdtp::MediaCodec::Aac(_), ldacbridge_codec::CodecKind::Aac) => true,
                (bt::avdtp::MediaCodec::Ldac(_), ldacbridge_codec::CodecKind::Ldac) => true,
                #[cfg(feature = "private-codecs")]
                (
                    bt::avdtp::MediaCodec::Vendor {
                        vendor_id,
                        codec_id,
                        ..
                    },
                    ldacbridge_codec::CodecKind::Aptx,
                ) => *vendor_id == 0x0000_004F && *codec_id == 0x0001,
                #[cfg(feature = "private-codecs")]
                (
                    bt::avdtp::MediaCodec::Vendor {
                        vendor_id,
                        codec_id,
                        ..
                    },
                    ldacbridge_codec::CodecKind::AptxHd,
                ) => *vendor_id == 0x0000_00D7 && *codec_id == 0x0024,
                #[cfg(feature = "private-codecs")]
                (
                    bt::avdtp::MediaCodec::Vendor {
                        vendor_id,
                        codec_id,
                        ..
                    },
                    ldacbridge_codec::CodecKind::AptxLl,
                ) => {
                    (*vendor_id == 0x0000_000A || *vendor_id == 0x0000_00D7) && *codec_id == 0x0002
                }
                #[cfg(feature = "private-codecs")]
                (
                    bt::avdtp::MediaCodec::Vendor {
                        vendor_id,
                        codec_id,
                        ..
                    },
                    ldacbridge_codec::CodecKind::LhdcV5,
                ) => *vendor_id == 0x0000_053A && *codec_id == 0x4C35,
                #[cfg(feature = "private-codecs")]
                (
                    bt::avdtp::MediaCodec::Vendor {
                        vendor_id,
                        codec_id,
                        ..
                    },
                    ldacbridge_codec::CodecKind::AptxAdaptive,
                ) => *vendor_id == 0x0000_00D7 && *codec_id == 0x00AD,
                _ => false,
            };
            if matches {
                match &codec {
                    bt::avdtp::MediaCodec::Sbc(info) => {
                        println!(
                            "AVDTP: SBC endpoint SEID {} capabilities {:02X?}",
                            sep.seid, info
                        )
                    }
                    bt::avdtp::MediaCodec::Aac(info) => {
                        println!(
                            "AVDTP: AAC endpoint SEID {} capabilities {:02X?}",
                            sep.seid, info
                        )
                    }
                    bt::avdtp::MediaCodec::Ldac(info) => {
                        println!(
                            "AVDTP: LDAC endpoint SEID {} capabilities {:02X?}",
                            sep.seid, info
                        )
                    }
                    bt::avdtp::MediaCodec::Vendor {
                        vendor_id,
                        codec_id,
                        info,
                    } => {
                        println!(
                            "AVDTP: vendor endpoint SEID {} vendor 0x{vendor_id:08X} codec 0x{codec_id:04X} info {:02X?}",
                            sep.seid, info
                        )
                    }
                    _ => {}
                }
                return Ok((sep.seid, codec));
            }
        }
    }
    bail!("remote has no {} sink endpoint", want.name())
}

fn stream(
    address: &str,
    codec: StreamCodec,
    source: StreamSource,
    ldac_quality: LdacQualityArg,
    remember_quality: bool,
    seconds: u64,
    vid_pid: &str,
    timeout_s: u64,
    tcp: Option<&str>,
) -> Result<()> {
    use ldacbridge_codec::{AacEncoder, Encoder, SbcEncoder};
    #[cfg(feature = "private-codecs")]
    use ldacbridge_codec::{AptxAdaptiveEncoder, AptxEncoder, LhdcV5Encoder};
    use ldacbridge_ldac_sys::{LdacEncoder, LdacQuality};
    use std::f32::consts::PI;

    let remote_addr = parse_bd_addr(address)?;
    let mut ctrl = open(vid_pid, tcp)?;
    reset(&mut ctrl)?;
    println!("Connecting to {address} ...");
    let handle = create_acl(&mut ctrl, remote_addr, timeout_s)?;
    {
        let mut link = AclLink::new(&mut ctrl, handle);
        let (remote_cid, local_cid) = open_l2cap_channel(&mut link, bt::l2cap::PSM_AVDTP, 0x0080)?;
        println!("AVDTP signaling channel: local 0x{local_cid:04X}, remote 0x{remote_cid:04X}");

        let profile_level = if matches!(ldac_quality, LdacQualityArg::Auto) {
            load_quality_profile(address)
        } else {
            None
        };
        let effective_quality = match ldac_quality {
            LdacQualityArg::Auto => profile_level.unwrap_or(0),
            LdacQualityArg::Hq => 0,
            LdacQualityArg::Sq => 1,
            LdacQualityArg::Mq => 2,
        };
        let (want, media_type, codec_type, codec_info, sample_rate, mut encoder): (
            ldacbridge_codec::CodecKind,
            u8,
            u8,
            Vec<u8>,
            u32,
            Box<dyn Encoder>,
        ) = match codec {
            StreamCodec::Sbc => (
                ldacbridge_codec::CodecKind::Sbc,
                0x00,
                0x00,
                vec![0x11, 0x15, 0x02, 0x35],
                48_000,
                Box::new(
                    SbcEncoder::new(48_000, 2, 53).map_err(|e| anyhow::anyhow!("SBC init: {e}"))?,
                ),
            ),
            #[cfg(feature = "private-codecs")]
            StreamCodec::Aptx => (
                ldacbridge_codec::CodecKind::Aptx,
                0x00,
                0xFF,
                vec![0x4F, 0x00, 0x00, 0x00, 0x01, 0x00, 0x12],
                48_000,
                Box::new(
                    AptxEncoder::new(ldacbridge_codec::CodecKind::Aptx, 48_000, 2)
                        .map_err(|e| anyhow::anyhow!("aptX init: {e}"))?,
                ),
            ),
            #[cfg(feature = "private-codecs")]
            StreamCodec::AptxHd => (
                ldacbridge_codec::CodecKind::AptxHd,
                0x00,
                0xFF,
                vec![0xD7, 0x00, 0x00, 0x00, 0x24, 0x00, 0x12, 0, 0, 0, 0],
                48_000,
                Box::new(
                    AptxEncoder::new(ldacbridge_codec::CodecKind::AptxHd, 48_000, 2)
                        .map_err(|e| anyhow::anyhow!("aptX HD init: {e}"))?,
                ),
            ),
            #[cfg(feature = "private-codecs")]
            StreamCodec::AptxLl => (
                ldacbridge_codec::CodecKind::AptxLl,
                0x00,
                0xFF,
                vec![0x0A, 0x00, 0x00, 0x00, 0x02, 0x00, 0x12, 0x00],
                48_000,
                Box::new(
                    AptxEncoder::new(ldacbridge_codec::CodecKind::AptxLl, 48_000, 2)
                        .map_err(|e| anyhow::anyhow!("aptX LL init: {e}"))?,
                ),
            ),
            StreamCodec::Aac => (
                ldacbridge_codec::CodecKind::Aac,
                0x00,
                0x02,
                vec![0x80, 0x01, 0x04, 0x03, 0xE8, 0x00],
                48_000,
                Box::new(AacEncoder::new(48_000, 2).map_err(|e| anyhow::anyhow!("AAC init: {e}"))?),
            ),
            #[cfg(feature = "private-codecs")]
            StreamCodec::AptxAdaptive => (
                ldacbridge_codec::CodecKind::AptxAdaptive,
                0x00,
                0xFF,
                vec![
                    0xD7, 0x00, 0x00, 0x00, 0xAD, 0x00, 0x12, 0x02, 0x50, 0x64, 0x64, 0x64, 0xFF,
                    0xFF, 0x00, 0x00, 0xAA, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                    0, 0, 0, 0, 0, 0,
                ],
                48_000,
                Box::new(
                    AptxAdaptiveEncoder::new(1021)
                        .map_err(|e| anyhow::anyhow!("aptX Adaptive init: {e}"))?,
                ),
            ),
            #[cfg(feature = "private-codecs")]
            StreamCodec::LhdcV5 => (
                ldacbridge_codec::CodecKind::LhdcV5,
                0x00,
                0xFF,
                vec![
                    0x3A, 0x05, 0x00, 0x00, 0x35, 0x4C, 0x10, 0x02, 0x11, 0x00, 0x00,
                ],
                48_000,
                Box::new(
                    LhdcV5Encoder::new(48_000, 2, 1021, 7)
                        .map_err(|e| anyhow::anyhow!("LHDC V5 init: {e}"))?,
                ),
            ),
            StreamCodec::Ldac => (
                ldacbridge_codec::CodecKind::Ldac,
                0x00,
                0xFF,
                vec![0x2D, 0x01, 0x00, 0x00, 0xAA, 0x00, 0x04, 0x01],
                96_000,
                Box::new(
                    LdacEncoder::new_with_quality(
                        96_000,
                        2,
                        1024,
                        match effective_quality {
                            0 => LdacQuality::Hq,
                            1 => LdacQuality::Sq,
                            _ => LdacQuality::Mq,
                        },
                    )
                    .map_err(|e| anyhow::anyhow!("LDAC init: {e}"))?,
                ),
            ),
        };
        if matches!(codec, StreamCodec::Ldac) {
            encoder.set_ldac_quality(effective_quality);
            if matches!(ldac_quality, LdacQualityArg::Auto) {
                if let Some(level) = profile_level {
                    println!(
                        "LDAC auto: saved profile {}",
                        match level {
                            0 => "HQ 990 kbps",
                            1 => "SQ 660 kbps",
                            _ => "MQ 330 kbps",
                        }
                    );
                }
            } else if remember_quality {
                save_quality_profile(address, effective_quality);
                println!("LDAC: saved quality profile for {address}");
            }
        }
        let mut capture = match source {
            StreamSource::Tone => None,
            StreamSource::System => {
                let cap = ldacbridge_audio_capture::LoopbackCapture::open_with_rate(sample_rate)
                    .context("WASAPI loopback capture")?;
                let info = cap.info().clone();
                println!(
                    "WASAPI loopback: {} ({} Hz, {} ch, {} bit, {})",
                    info.device_name,
                    info.sample_rate,
                    info.channels,
                    info.bits_per_sample,
                    if info.is_float { "float" } else { "int" }
                );
                Some(cap)
            }
        };

        let (seid, _caps) = discover_codec(&mut link, remote_cid, local_cid, want)?;

        link.send_l2cap(
            remote_cid,
            &bt::avdtp::set_configuration_command(3, seid, 1, media_type, codec_type, &codec_info),
        )?;
        wait_avdtp_response(
            &mut link,
            local_cid,
            bt::avdtp::SIGNAL_SET_CONFIGURATION,
            Duration::from_secs(5),
        )?;
        println!(
            "SetConfiguration: {} {} kHz / stereo accepted",
            want.name(),
            sample_rate / 1000
        );

        link.send_l2cap(remote_cid, &bt::avdtp::open_command(4, seid))?;
        wait_avdtp_response(
            &mut link,
            local_cid,
            bt::avdtp::SIGNAL_OPEN,
            Duration::from_secs(5),
        )?;
        println!("AVDTP Open accepted");

        let (media_remote, media_local) =
            open_l2cap_channel(&mut link, bt::l2cap::PSM_AVDTP, 0x0081)?;
        println!("AVDTP media channel: local 0x{media_local:04X}, remote 0x{media_remote:04X}");

        link.send_l2cap(remote_cid, &bt::avdtp::start_command(5, &[seid]))?;
        wait_avdtp_response(
            &mut link,
            local_cid,
            bt::avdtp::SIGNAL_START,
            Duration::from_secs(5),
        )?;
        println!(
            "AVDTP Start accepted; {} for {seconds}s at {} kbps ...",
            if matches!(source, StreamSource::System) {
                "streaming system audio"
            } else {
                "streaming 440 Hz"
            },
            encoder.bitrate_kbps()
        );

        let frames_per_encode = encoder.pcm_frames_per_encode();
        let mut out = vec![0u8; encoder.max_output_bytes()];
        let mut pcm = vec![0i16; frames_per_encode * 2];
        let mut pending: VecDeque<i16> = VecDeque::new();
        let mut seq = 0u16;
        let mut timestamp = 0u32;
        let mut packets = 0u64;
        let mut encoded_bytes = 0u64;
        let stats_enabled = std::env::var_os("LDACBRIDGE_STATS").is_some();
        let mut stats_at = Instant::now();
        let mut stats_packets = 0u64;
        let mut produced_frames = 0u64;
        let total_frames = if seconds == 0 {
            u64::MAX
        } else {
            seconds.saturating_mul(sample_rate as u64)
        };
        let stream_started = Instant::now();
        let block_duration = Duration::from_secs_f64(frames_per_encode as f64 / sample_rate as f64);
        let mut next = Instant::now();
        let mut next_send = Instant::now();
        while produced_frames < total_frames {
            if let Some(cap) = capture.as_mut() {
                if seconds > 0 && stream_started.elapsed() >= Duration::from_secs(seconds) {
                    break;
                }
                // Read what WASAPI has, but send on our own clock: one media
                // packet per codec block. Bursts from a 10 ms capture chunk
                // make the sink stutter.
                let _ = cap.wait(0)?;
                let samples = cap.read_available().context("reading WASAPI loopback")?;
                pending.extend(samples);
                let now = Instant::now();
                if now < next_send {
                    let wait = next_send - now;
                    if wait > Duration::from_micros(500) {
                        std::thread::sleep(wait - Duration::from_micros(500));
                    }
                    while Instant::now() < next_send {
                        std::hint::spin_loop();
                    }
                }
                if pending.len() >= frames_per_encode * 2 {
                    for value in pcm.iter_mut() {
                        *value = pending.pop_front().unwrap_or(0);
                    }
                } else {
                    // Silence keeps the A2DP link alive when nothing plays.
                    for value in pcm.iter_mut() {
                        *value = 0;
                    }
                }
                next_send += block_duration;
                if next_send < Instant::now() {
                    next_send = Instant::now() + block_duration;
                }
            } else {
                for i in 0..frames_per_encode as u64 {
                    let t = (produced_frames + i) as f32 / sample_rate as f32;
                    let sample = (0.12 * (2.0 * PI * 440.0 * t).sin() * i16::MAX as f32) as i16;
                    pcm[2 * i as usize] = sample;
                    pcm[2 * i as usize + 1] = sample;
                }
            }
            let encoded = encoder
                .encode(&pcm, &mut out)
                .map_err(|e| anyhow::anyhow!("encoder: {e}"))?;
            produced_frames += frames_per_encode as u64;
            if encoded.bytes > 0 {
                let mut media = encoder.media_header(encoded.frames);
                media.extend_from_slice(&out[..encoded.bytes]);
                let mut packet = Vec::with_capacity(12 + media.len());
                if encoder.uses_rtp() {
                    packet.push(0x80);
                    packet.push(0x60); // RTP payload type 96, no marker
                    packet.extend_from_slice(&seq.to_be_bytes());
                    packet.extend_from_slice(&timestamp.to_be_bytes());
                    packet.extend_from_slice(&0x4C44_4143u32.to_be_bytes());
                }
                packet.extend_from_slice(&media);
                link.send_l2cap(media_remote, &packet)?;
                link.pump_events()?;
                seq = seq.wrapping_add(1);
                timestamp = timestamp.wrapping_add(
                    encoded.frames.max(1) * encoder.pcm_frames_per_codec_frame() as u32,
                );
                packets += 1;
                encoded_bytes += encoded.bytes as u64;
                stats_packets += 1;
            }
            if stats_enabled && stats_at.elapsed() >= Duration::from_secs(1) {
                eprintln!(
                    "stats: {} pkt/s, {} pending samples, {} produced frames",
                    stats_packets,
                    pending.len(),
                    produced_frames
                );
                stats_at = Instant::now();
                stats_packets = 0;
            }
            if capture.is_none() {
                next += Duration::from_secs_f64(frames_per_encode as f64 / sample_rate as f64);
                let now = Instant::now();
                if next > now {
                    let d = next - now;
                    if d > Duration::from_millis(1) {
                        std::thread::sleep(d - Duration::from_millis(1));
                    }
                    while Instant::now() < next {
                        std::hint::spin_loop();
                    }
                }
            }
        }
        println!(
            "Sent {packets} {} media packets ({encoded_bytes} bytes)",
            want.name()
        );

        link.send_l2cap(remote_cid, &bt::avdtp::suspend_command(6, &[seid]))?;
        wait_avdtp_response(
            &mut link,
            local_cid,
            bt::avdtp::SIGNAL_SUSPEND,
            Duration::from_secs(5),
        )?;
        link.send_l2cap(remote_cid, &bt::avdtp::close_command(7, seid))?;
        wait_avdtp_response(
            &mut link,
            local_cid,
            bt::avdtp::SIGNAL_CLOSE,
            Duration::from_secs(5),
        )?;
        println!("Stream suspended and closed");
    }
    ctrl.send_packet(
        &bt::command(0x0406, &[handle as u8, (handle >> 8) as u8, 0x13]),
        Duration::from_secs(2),
    )?;
    println!("Disconnected handle 0x{handle:04X}");
    Ok(())
}

fn capture_test(seconds: u64, out: Option<&str>) -> Result<()> {
    let mut capture =
        ldacbridge_audio_capture::LoopbackCapture::open().context("WASAPI loopback capture")?;
    let info = capture.info().clone();
    println!(
        "WASAPI loopback: {} ({} Hz, {} ch, {} bit, {})",
        info.device_name,
        info.sample_rate,
        info.channels,
        info.bits_per_sample,
        if info.is_float { "float" } else { "int" }
    );
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut total = 0u64;
    let mut peak = 0i16;
    let mut recorded = Vec::new();
    while Instant::now() < deadline {
        let _ = capture.wait(200)?;
        let samples = capture.read_available()?;
        total += samples.len() as u64;
        for &s in &samples {
            peak = peak.max(s.abs());
        }
        if out.is_some() {
            recorded.extend_from_slice(&samples);
        }
    }
    println!("Captured {} samples at 96 kHz stereo; peak {}", total, peak);
    if let Some(path) = out {
        write_wav_96k_stereo(path, &recorded)?;
        println!("Wrote {}", path);
    }
    Ok(())
}

fn write_wav_96k_stereo(path: &str, samples: &[i16]) -> Result<()> {
    use std::io::Write;
    let data_len = (samples.len() * 2) as u32;
    let mut file = std::fs::File::create(path).with_context(|| format!("create {path}"))?;
    file.write_all(b"RIFF")?;
    file.write_all(&(36 + data_len).to_le_bytes())?;
    file.write_all(b"WAVEfmt ")?;
    file.write_all(&16u32.to_le_bytes())?;
    file.write_all(&1u16.to_le_bytes())?; // PCM
    file.write_all(&2u16.to_le_bytes())?; // channels
    file.write_all(&96_000u32.to_le_bytes())?;
    file.write_all(&(96_000u32 * 4).to_le_bytes())?; // byte rate
    file.write_all(&4u16.to_le_bytes())?; // block align
    file.write_all(&16u16.to_le_bytes())?; // bits
    file.write_all(b"data")?;
    file.write_all(&data_len.to_le_bytes())?;
    for sample in samples {
        file.write_all(&sample.to_le_bytes())?;
    }
    Ok(())
}

fn sdp(address: &str, vid_pid: &str, timeout_s: u64, tcp: Option<&str>) -> Result<()> {
    let remote_addr = parse_bd_addr(address)?;
    let mut ctrl = open(vid_pid, tcp)?;
    reset(&mut ctrl)?;
    println!("Connecting to {address} ...");
    let handle = create_acl(&mut ctrl, remote_addr, timeout_s)?;
    {
        let mut link = AclLink::new(&mut ctrl, handle);
        let (remote_cid, local_cid) = open_l2cap_channel(&mut link, bt::sdp::SDP_PSM, 0x0090)?;
        println!("SDP channel open: local CID 0x{local_cid:04X}, remote CID 0x{remote_cid:04X}");
        link.send_l2cap(
            remote_cid,
            &bt::sdp::service_search_request(1, bt::sdp::UUID_A2DP_SINK, 1),
        )?;
        let mut response = None;
        let deadline = Instant::now() + Duration::from_secs(10);
        while response.is_none() && Instant::now() < deadline {
            if let Some((cid, payload)) = link.recv_l2cap(Duration::from_millis(500))? {
                if cid != local_cid {
                    continue;
                }
                if let Some(parsed) = bt::sdp::parse_service_search_response(&payload) {
                    response = Some(parsed);
                }
            }
        }
        let response = response.context("timed out waiting for the SDP Service Search response")?;
        println!(
            "SDP Service Search (A2DP Sink 0x110B): {} record(s), handles {:08X?}",
            response.total_records, response.handles
        );
        if response.total_records == 0 {
            bail!("remote does not advertise the A2DP Sink service");
        }
    }
    ctrl.send_packet(
        &bt::command(0x0406, &[handle as u8, (handle >> 8) as u8, 0x13]),
        Duration::from_secs(2),
    )?;
    println!("Disconnected handle 0x{handle:04X}");
    Ok(())
}

fn discover(
    address: &str,
    vid_pid: &str,
    timeout_s: u64,
    negotiate: bool,
    tcp: Option<&str>,
) -> Result<()> {
    let remote_addr = parse_bd_addr(address)?;
    let mut ctrl = open(vid_pid, tcp)?;
    reset(&mut ctrl)?;
    println!("Connecting to {address} ...");
    let handle = create_acl(&mut ctrl, remote_addr, timeout_s)?;
    {
        let mut link = AclLink::new(&mut ctrl, handle);
        let (remote_cid, local_cid) = open_l2cap_channel(&mut link, bt::l2cap::PSM_AVDTP, 0x0080)?;
        println!("AVDTP channel open: local CID 0x{local_cid:04X}, remote CID 0x{remote_cid:04X}");

        link.send_l2cap(remote_cid, &bt::avdtp::discover_command(1))?;
        let mut response = None;
        let deadline = Instant::now() + Duration::from_secs(10);
        while response.is_none() && Instant::now() < deadline {
            if let Some((cid, payload)) = link.recv_l2cap(Duration::from_millis(500))? {
                if cid != local_cid {
                    eprintln!("note: L2CAP packet on CID 0x{cid:04X} while waiting for AVDTP");
                    continue;
                }
                if payload.len() >= 2 {
                    let (label, msg_type, _packet_type) =
                        bt::avdtp::parse_signal_header(payload[0]);
                    println!("AVDTP response: label {label}, message type {msg_type}");
                    if payload[1] == bt::avdtp::SIGNAL_DISCOVER && msg_type == bt::avdtp::MSG_ACCEPT
                    {
                        response = Some(payload[2..].to_vec());
                    }
                }
            }
        }
        let body = response.context("timed out waiting for the AVDTP Discover response")?;
        let seps = bt::avdtp::parse_discover(&body);
        println!("{:<6} {:<8} {:<10} {}", "SEID", "IN USE", "TYPE", "MEDIA");
        for sep in &seps {
            println!(
                "{:<6} {:<8} {:<10} {}",
                sep.seid,
                sep.in_use,
                sep.kind(),
                sep.media_type
            );
        }

        // Ask every free sink endpoint what it can do; the Media Codec
        // capability tells us whether this is the LDAC SEP.
        let mut ldac_seid = None;
        for sep in seps.iter().filter(|s| !s.in_use) {
            let label = (sep.seid & 0x0F) + 2;
            link.send_l2cap(
                remote_cid,
                &bt::avdtp::get_capabilities_command(label, sep.seid),
            )?;
            let caps = wait_avdtp_response(
                &mut link,
                local_cid,
                bt::avdtp::SIGNAL_GET_CAPABILITIES,
                Duration::from_secs(5),
            )?;
            println!("SEID {} capabilities:", sep.seid);
            for cap in bt::avdtp::parse_capabilities(&caps) {
                if cap.category == 0x07 {
                    match bt::avdtp::parse_media_codec(&cap.data) {
                        Some(bt::avdtp::MediaCodec::Sbc(info)) => {
                            println!("  Media Codec: SBC, info {:02X?}", info)
                        }
                        Some(bt::avdtp::MediaCodec::Aac(info)) => {
                            println!("  Media Codec: AAC, info {:02X?}", info)
                        }
                        Some(bt::avdtp::MediaCodec::Ldac(info)) => {
                            println!("  Media Codec: LDAC, capabilities {:02X?}", info);
                            ldac_seid = Some(sep.seid);
                        }
                        Some(bt::avdtp::MediaCodec::Vendor { vendor_id, codec_id, info }) => println!(
                            "  Media Codec: vendor 0x{vendor_id:08X} codec 0x{codec_id:04X}, info {:02X?}",
                            info
                        ),
                        Some(bt::avdtp::MediaCodec::Unknown { codec_type, data }) => println!(
                            "  Media Codec: type 0x{codec_type:02X}, info {:02X?}",
                            data
                        ),
                        None => println!("  Media Codec: malformed"),
                    }
                } else {
                    println!(
                        "  {}: {} bytes",
                        bt::avdtp::category_name(cap.category),
                        cap.data.len()
                    );
                }
            }
        }

        if negotiate {
            let seid = ldac_seid.context("no LDAC-capable sink endpoint found")?;
            // LDAC: vendor 0x0000012D, codec 0x00AA, 96 kHz + stereo.
            let codec_info = [0x2D, 0x01, 0x00, 0x00, 0xAA, 0x00, 0x04, 0x01];
            link.send_l2cap(
                remote_cid,
                &bt::avdtp::set_configuration_command(3, seid, 1, 0x00, 0xFF, &codec_info),
            )?;
            wait_avdtp_response(
                &mut link,
                local_cid,
                bt::avdtp::SIGNAL_SET_CONFIGURATION,
                Duration::from_secs(5),
            )
            .context("SetConfiguration")?;
            println!("SetConfiguration accepted for LDAC SEID {seid} (96 kHz / stereo)");

            link.send_l2cap(remote_cid, &bt::avdtp::open_command(4, seid))?;
            wait_avdtp_response(
                &mut link,
                local_cid,
                bt::avdtp::SIGNAL_OPEN,
                Duration::from_secs(5),
            )
            .context("Open")?;
            println!("AVDTP Open accepted for SEID {seid}");
        }
    }
    ctrl.send_packet(
        &bt::command(0x0406, &[handle as u8, (handle >> 8) as u8, 0x13]),
        Duration::from_secs(2),
    )?;
    println!("Disconnected handle 0x{handle:04X}");
    Ok(())
}

#[derive(Debug, Clone)]
struct FoundDevice {
    addr: String,
    class: u32,
    rssi: i8,
    name: Option<String>,
}

fn inquiry(vid_pid: &str, seconds: u64, with_firmware: bool, tcp: Option<&str>) -> Result<()> {
    let mut ctrl = open(vid_pid, tcp)?;
    reset(&mut ctrl)?;
    if with_firmware {
        let before = local_version(&mut ctrl)?;
        println!("Before: LMP subversion 0x{:04X}", before.lmp_subversion);
        if is_realtek_rom_lmp(before.lmp_subversion) {
            let run = load_realtek_firmware(&mut ctrl, None)?;
            println!(
                "Firmware loaded: {} bytes; after LMP subversion 0x{:04X}",
                run.patch_len, run.after.lmp_subversion
            );
        } else {
            println!("Firmware already loaded; nothing to do.");
        }
    }

    // All events on, so Inquiry Result / EIR arrive regardless of the
    // controller's default mask.
    ctrl.command_ok(0x0C01, &[0xFF; 8], Duration::from_secs(2))
        .context("Set_Event_Mask failed")?;

    // GIAC 0x9E8B33, little-endian on the wire.
    let mut params = vec![0x33, 0x8B, 0x9E];
    let length = (seconds.clamp(1, 48) as f32 / 1.28).ceil() as u8;
    params.push(length);
    params.push(0); // unlimited responses
    let inquiry = bt::command(0x0401, &params);
    ctrl.send_packet(&inquiry, Duration::from_secs(2))
        .context("HCI_Inquiry failed")?;

    let mut devices: BTreeMap<[u8; 6], FoundDevice> = BTreeMap::new();
    let mut complete = false;
    let deadline = Instant::now() + Duration::from_secs(seconds + 5);
    while !complete && Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        ctrl.pump_events(remaining.min(Duration::from_millis(500)), |event| {
            if std::env::var_os("LDACBRIDGE_DEBUG_HCI").is_some() {
                eprintln!("hci event: {event:?}");
            }
            if let bt::Event::Other { code, params } = event {
                match code {
                    0x01 => complete = true, // Inquiry Complete
                    0x02 => {
                        // Inquiry Result: num(1), then 14 bytes per device
                        let n = params.first().copied().unwrap_or(0) as usize;
                        for i in 0..n {
                            let base = 1 + i * 14;
                            if params.len() < base + 14 {
                                break;
                            }
                            let mut addr = [0u8; 6];
                            addr.copy_from_slice(&params[base..base + 6]);
                            let class = u32::from_le_bytes([
                                params[base + 8],
                                params[base + 9],
                                params[base + 10],
                                0,
                            ]);
                            let rssi = params[base + 13] as i8;
                            let addr_text = bt::format_bd_addr(&addr).unwrap_or_default();
                            devices
                                .entry(addr)
                                .and_modify(|d| {
                                    d.class = class;
                                    d.rssi = rssi;
                                })
                                .or_insert(FoundDevice {
                                    addr: addr_text,
                                    class,
                                    rssi,
                                    name: None,
                                });
                        }
                    }
                    0x2F => {
                        // Extended Inquiry Response: num(1), addr(6), EIR data
                        let n = params.first().copied().unwrap_or(0) as usize;
                        let mut pos = 1;
                        for _ in 0..n {
                            if params.len() < pos + 6 {
                                break;
                            }
                            let mut addr = [0u8; 6];
                            addr.copy_from_slice(&params[pos..pos + 6]);
                            pos += 6;
                            let data_len = params.len().saturating_sub(pos);
                            let mut p = pos;
                            let end = pos + data_len;
                            while p < end {
                                let len = params[p] as usize;
                                if len == 0 || p + 1 + len > end {
                                    break;
                                }
                                let ad_type = params[p + 1];
                                if ad_type == 0x08 || ad_type == 0x09 {
                                    let name = String::from_utf8_lossy(&params[p + 2..p + 1 + len])
                                        .to_string();
                                    if let Some(d) = devices.get_mut(&addr) {
                                        d.name = Some(name);
                                    }
                                }
                                p += 1 + len;
                            }
                            pos += data_len;
                        }
                    }
                    _ => {}
                }
            }
        })?;
    }

    if devices.is_empty() {
        println!("No devices found in {seconds}s.");
        return Ok(());
    }
    println!("{:<18} {:<8} {:<10} NAME", "ADDRESS", "RSSI", "CLASS");
    for d in devices.values() {
        println!(
            "{:<18} {:<8} 0x{:06X}   {}",
            d.addr,
            d.rssi,
            d.class,
            d.name.as_deref().unwrap_or("")
        );
    }
    Ok(())
}
