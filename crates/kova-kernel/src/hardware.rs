use chrono::Utc;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serialport::{DataBits, Parity, SerialPort, SerialPortType, StopBits};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::error::{KernelError, KernelResult};
use crate::events::{EventBus, KernelEvent};
use crate::exec::{ExecRequest, ExecutionEngine};
use crate::platform;

const MAX_SERIAL_BUFFER_BYTES: usize = 4 * 1024 * 1024; // 4 MiB
const SERIAL_FLUSH_MS: u64 = 50;
const FLASH_REENUMERATE_TIMEOUT_MS: u64 = 8_000;

fn default_baud() -> u32 {
    115_200
}
fn default_data_bits() -> u8 {
    8
}
fn default_parity() -> String {
    "none".into()
}
fn default_stop_bits() -> u8 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SerialPortInfo {
    pub port_name: String,
    pub port_type: String, // "usb" | "bluetooth" | "pci" | "unknown"
    pub vid: Option<u16>,
    pub pid: Option<u16>,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
    pub serial_number: Option<String>,
    pub is_open: bool,
    pub leased_for_flash: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SerialOpenConfig {
    pub port_name: String,
    #[serde(default = "default_baud")]
    pub baud_rate: u32,
    #[serde(default = "default_data_bits")]
    pub data_bits: u8,
    #[serde(default = "default_parity")]
    pub parity: String,
    #[serde(default = "default_stop_bits")]
    pub stop_bits: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveformSample {
    pub channel: String,
    pub value: f64,
    pub timestamp_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SerialLogChunk {
    pub timestamp: String,
    pub text: String,
    pub hex: String,
    pub byte_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareToolchainInfo {
    pub id: String,
    pub name: String,
    pub category: String, // "framework" | "flasher" | "compiler" | "debugger"
    pub available: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub supported_os: Vec<String>,
    pub install_hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlashLeaseRequest {
    #[serde(default)]
    pub port_name: Option<String>,
    #[serde(default = "default_flash_tool")]
    pub tool: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub firmware_path: Option<String>,
    #[serde(default)]
    pub chip: Option<String>,
    #[serde(default)]
    pub baud_rate: Option<u32>,
    #[serde(default)]
    pub flash_offset: Option<String>,
    #[serde(default)]
    pub capture_after_ms: u64,
}

fn default_flash_tool() -> String {
    "auto".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlashLeaseResult {
    pub flash_ok: bool,
    pub monitor_was_active: bool,
    pub monitor_restored: bool,
    pub restore_error: Option<String>,
    pub tool_used: String,
    pub command_display: String,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
    pub boot_log_tail: String,
}

struct SerialRingBuffer {
    chunks: VecDeque<SerialLogChunk>,
    total_bytes: usize,
}

impl SerialRingBuffer {
    fn new() -> Self {
        Self {
            chunks: VecDeque::with_capacity(256),
            total_bytes: 0,
        }
    }

    fn push(&mut self, chunk: SerialLogChunk) {
        self.total_bytes += chunk.byte_count;
        self.chunks.push_back(chunk);
        while self.total_bytes > MAX_SERIAL_BUFFER_BYTES {
            if let Some(old) = self.chunks.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(old.byte_count);
            } else {
                break;
            }
        }
    }
}

struct ActiveSerialSession {
    config: SerialOpenConfig,
    writer: Mutex<Box<dyn SerialPort>>,
    stop_flag: Arc<AtomicBool>,
    buffer: Arc<Mutex<SerialRingBuffer>>,
    reader_thread: Mutex<Option<JoinHandle<()>>>,
}

impl ActiveSerialSession {
    fn stop_and_release(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.reader_thread.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
    }
}

pub struct HardwareManager {
    events: EventBus,
    executor: Arc<ExecutionEngine>,
    sessions: Mutex<HashMap<String, Arc<ActiveSerialSession>>>,
    leases: Arc<Mutex<HashSet<String>>>,
}

struct FlashLeaseGuard {
    port_name: String,
    leases: Arc<Mutex<HashSet<String>>>,
}

impl Drop for FlashLeaseGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.leases.lock() {
            guard.remove(&self.port_name);
        }
    }
}

impl HardwareManager {
    pub fn new(events: EventBus, executor: Arc<ExecutionEngine>) -> Self {
        Self {
            events,
            executor,
            sessions: Mutex::new(HashMap::new()),
            leases: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Cross-platform serial port enumeration. Never panics even on headless systems without serial buses.
    pub fn list_serial_ports(&self) -> Vec<SerialPortInfo> {
        let open_set: HashSet<String> = self
            .sessions
            .lock()
            .map(|g| g.keys().cloned().collect())
            .unwrap_or_default();
        let lease_set: HashSet<String> = self
            .leases
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();

        let Ok(raw_ports) = serialport::available_ports() else {
            return Vec::new();
        };

        let mut list: Vec<SerialPortInfo> = raw_ports
            .into_iter()
            .map(|p| {
                let (port_type, vid, pid, manufacturer, product, serial_number) =
                    match p.port_type {
                        SerialPortType::UsbPort(u) => (
                            "usb".to_string(),
                            Some(u.vid),
                            Some(u.pid),
                            u.manufacturer,
                            u.product,
                            u.serial_number,
                        ),
                        SerialPortType::BluetoothPort => {
                            ("bluetooth".to_string(), None, None, None, None, None)
                        }
                        SerialPortType::PciPort => {
                            ("pci".to_string(), None, None, None, None, None)
                        }
                        SerialPortType::Unknown => {
                            ("unknown".to_string(), None, None, None, None, None)
                        }
                    };
                let is_open = open_set.contains(&p.port_name);
                let leased_for_flash = lease_set.contains(&p.port_name);
                SerialPortInfo {
                    port_name: p.port_name,
                    port_type,
                    vid,
                    pid,
                    manufacturer,
                    product,
                    serial_number,
                    is_open,
                    leased_for_flash,
                }
            })
            .collect();

        // Sort USB devices first, and on macOS prefer /dev/cu.* over /dev/tty.*
        list.sort_by(|a, b| {
            let a_usb = a.port_type == "usb";
            let b_usb = b.port_type == "usb";
            let a_cu = a.port_name.starts_with("/dev/cu.");
            let b_cu = b.port_name.starts_with("/dev/cu.");
            b_usb
                .cmp(&a_usb)
                .then_with(|| b_cu.cmp(&a_cu))
                .then_with(|| a.port_name.cmp(&b.port_name))
        });

        list
    }

    pub fn detect_hardware_toolchains(&self) -> Vec<HardwareToolchainInfo> {
        detect_hardware_toolchains()
    }

    pub fn serial_list_open(&self) -> Vec<SerialOpenConfig> {
        self.sessions
            .lock()
            .map(|g| g.values().map(|s| s.config.clone()).collect())
            .unwrap_or_default()
    }

    pub fn serial_open(&self, config: SerialOpenConfig) -> KernelResult<SerialOpenConfig> {
        let port_name = config.port_name.trim().to_string();
        if port_name.is_empty() {
            return Err(KernelError::InvalidInput("串口名称不能为空".into()));
        }
        if let Ok(leases) = self.leases.lock() {
            if leases.contains(&port_name) {
                return Err(KernelError::Execution(format!(
                    "串口 '{port_name}' 正处于烧录独占租约中，请等待烧录完成"
                )));
            }
        }
        self.serial_open_internal(SerialOpenConfig {
            port_name,
            ..config
        })
    }

    fn serial_open_internal(&self, config: SerialOpenConfig) -> KernelResult<SerialOpenConfig> {
        // Close existing session on the same port first so OS handle is cleanly released
        let _ = self.serial_close_internal(&config.port_name, false);

        let data_bits = match config.data_bits {
            5 => DataBits::Five,
            6 => DataBits::Six,
            7 => DataBits::Seven,
            _ => DataBits::Eight,
        };
        let parity = match config.parity.to_lowercase().as_str() {
            "odd" => Parity::Odd,
            "even" => Parity::Even,
            _ => Parity::None,
        };
        let stop_bits = match config.stop_bits {
            2 => StopBits::Two,
            _ => StopBits::One,
        };

        let port = serialport::new(&config.port_name, config.baud_rate)
            .data_bits(data_bits)
            .parity(parity)
            .stop_bits(stop_bits)
            .timeout(Duration::from_millis(25))
            .open()
            .map_err(|e| {
                KernelError::Execution(format!("无法打开串口 '{}': {e}", config.port_name))
            })?;

        let mut reader = port.try_clone().map_err(|e| {
            KernelError::Execution(format!("无法克隆串口读取句柄 '{}': {e}", config.port_name))
        })?;

        let stop_flag = Arc::new(AtomicBool::new(false));
        let buffer = Arc::new(Mutex::new(SerialRingBuffer::new()));

        let stop_for_thread = Arc::clone(&stop_flag);
        let buf_for_thread = Arc::clone(&buffer);
        let events = self.events.clone();
        let port_for_thread = config.port_name.clone();

        let reader_thread = std::thread::spawn(move || {
            let mut raw_buf = [0u8; 2048];
            let mut batch: Vec<u8> = Vec::with_capacity(4096);
            let mut line_accum = String::new();
            let mut last_flush = Instant::now();

            let flush_batch = |batch: &mut Vec<u8>, line_accum: &mut String| {
                if batch.is_empty() {
                    return;
                }
                let text = String::from_utf8_lossy(batch).into_owned();
                let hex = format_hex_bytes(batch);
                let byte_count = batch.len();
                batch.clear();

                let now = Utc::now();
                let ts = now.to_rfc3339();
                let ts_ms = now.timestamp_millis();

                line_accum.push_str(&text);
                let mut samples = Vec::new();
                while let Some(nl_idx) = line_accum.find('\n') {
                    let line: String = line_accum.drain(..=nl_idx).collect();
                    samples.extend(parse_waveform_line(&line, ts_ms));
                }
                if line_accum.len() > 4096 {
                    line_accum.clear();
                }

                if let Ok(mut guard) = buf_for_thread.lock() {
                    guard.push(SerialLogChunk {
                        timestamp: ts.clone(),
                        text: text.clone(),
                        hex: hex.clone(),
                        byte_count,
                    });
                }

                events.emit(KernelEvent::SerialData {
                    port: port_for_thread.clone(),
                    timestamp: ts,
                    text,
                    hex,
                    byte_count,
                    samples,
                });
            };

            while !stop_for_thread.load(Ordering::SeqCst) {
                match reader.read(&mut raw_buf) {
                    Ok(0) => {}
                    Ok(n) => {
                        batch.extend_from_slice(&raw_buf[..n]);
                        if batch.len() >= 4096
                            || batch.contains(&b'\n')
                            || last_flush.elapsed() >= Duration::from_millis(SERIAL_FLUSH_MS)
                        {
                            flush_batch(&mut batch, &mut line_accum);
                            last_flush = Instant::now();
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
                        if !batch.is_empty()
                            && last_flush.elapsed() >= Duration::from_millis(SERIAL_FLUSH_MS)
                        {
                            flush_batch(&mut batch, &mut line_accum);
                            last_flush = Instant::now();
                        }
                    }
                    Err(e) => {
                        flush_batch(&mut batch, &mut line_accum);
                        if !stop_for_thread.load(Ordering::SeqCst) {
                            events.emit(KernelEvent::SerialStatusChanged {
                                port: port_for_thread.clone(),
                                status: "disconnected".into(),
                                message: Some(format!("串口读取中断：{e}")),
                            });
                        }
                        break;
                    }
                }
            }
            flush_batch(&mut batch, &mut line_accum);
        });

        let session = Arc::new(ActiveSerialSession {
            config: config.clone(),
            writer: Mutex::new(port),
            stop_flag,
            buffer,
            reader_thread: Mutex::new(Some(reader_thread)),
        });

        {
            let mut guard = self
                .sessions
                .lock()
                .map_err(|_| KernelError::Internal("serial sessions lock poisoned".into()))?;
            guard.insert(config.port_name.clone(), session);
        }

        self.events.emit(KernelEvent::SerialStatusChanged {
            port: config.port_name.clone(),
            status: "open".into(),
            message: Some(format!("已连接 {} @ {} bps", config.port_name, config.baud_rate)),
        });

        Ok(config)
    }

    pub fn serial_close(&self, port_name: &str) -> KernelResult<bool> {
        self.serial_close_internal(port_name.trim(), true)
    }

    fn serial_close_internal(&self, port_name: &str, emit_event: bool) -> KernelResult<bool> {
        let removed = {
            let mut guard = self
                .sessions
                .lock()
                .map_err(|_| KernelError::Internal("serial sessions lock poisoned".into()))?;
            guard.remove(port_name)
        };
        if let Some(session) = removed {
            session.stop_and_release();
            drop(session);
            if emit_event {
                self.events.emit(KernelEvent::SerialStatusChanged {
                    port: port_name.to_string(),
                    status: "closed".into(),
                    message: Some("已关闭串口监视".into()),
                });
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn serial_write(&self, port_name: &str, data: &str, hex_mode: bool) -> KernelResult<usize> {
        let session = {
            let guard = self
                .sessions
                .lock()
                .map_err(|_| KernelError::Internal("serial sessions lock poisoned".into()))?;
            guard
                .get(port_name.trim())
                .cloned()
                .ok_or_else(|| KernelError::NotFound(format!("串口未打开：{port_name}")))?
        };

        let bytes = if hex_mode {
            parse_hex_input(data)?
        } else {
            data.as_bytes().to_vec()
        };

        let mut writer = session
            .writer
            .lock()
            .map_err(|_| KernelError::Internal("serial writer lock poisoned".into()))?;
        writer
            .write_all(&bytes)
            .map_err(|e| KernelError::Execution(format!("写入串口失败：{e}")))?;
        let _ = writer.flush();
        Ok(bytes.len())
    }

    pub fn serial_read_tail(
        &self,
        port_name: &str,
        max_chunks: usize,
    ) -> KernelResult<Vec<SerialLogChunk>> {
        let session = {
            let guard = self
                .sessions
                .lock()
                .map_err(|_| KernelError::Internal("serial sessions lock poisoned".into()))?;
            guard
                .get(port_name.trim())
                .cloned()
                .ok_or_else(|| KernelError::NotFound(format!("串口未打开：{port_name}")))?
        };
        let buf = session
            .buffer
            .lock()
            .map_err(|_| KernelError::Internal("serial buffer lock poisoned".into()))?;
        let cap = if max_chunks == 0 { 200 } else { max_chunks.min(4000) };
        let start = buf.chunks.len().saturating_sub(cap);
        Ok(buf.chunks.iter().skip(start).cloned().collect())
    }

    pub fn serial_read_text_tail(&self, port_name: &str, max_lines: usize) -> KernelResult<String> {
        let chunks = self.serial_read_tail(port_name, 1000)?;
        let combined: String = chunks.iter().map(|c| c.text.as_str()).collect();
        let cap = if max_lines == 0 { 100 } else { max_lines.min(5000) };
        let lines: Vec<&str> = combined.lines().collect();
        let start = lines.len().saturating_sub(cap);
        Ok(lines[start..].join("\n"))
    }

    /// Exclusive flash lease transaction:
    /// 1. Acquires logical lease on target serial port (if specified), blocking concurrent opens;
    /// 2. If serial monitor is active on that port, saves its config, stops reader, and releases OS handle;
    /// 3. Runs OS-resolved flash command via `ExecutionEngine` (`Command::new(exe).args(vec)`);
    /// 4. Waits up to 8s for USB serial device re-enumeration and restores monitor;
    /// 5. Reports `flash_ok` and `monitor_restored` independently (never misreporting restore timeout as flash failure).
    pub fn flash_with_lease(&self, req: FlashLeaseRequest) -> KernelResult<FlashLeaseResult> {
        let target_port = req
            .port_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let mut _lease_guard: Option<FlashLeaseGuard> = None;
        let mut saved_monitor_cfg: Option<SerialOpenConfig> = None;

        if let Some(ref port_name) = target_port {
            {
                let mut leases = self
                    .leases
                    .lock()
                    .map_err(|_| KernelError::Internal("flash lease lock poisoned".into()))?;
                if !leases.insert(port_name.clone()) {
                    return Err(KernelError::Execution(format!(
                        "串口 '{port_name}' 已有正在进行的烧录租约任务"
                    )));
                }
            }
            _lease_guard = Some(FlashLeaseGuard {
                port_name: port_name.clone(),
                leases: Arc::clone(&self.leases),
            });

            // Save & release active monitor on this port before launching flasher
            let existing_cfg = self
                .sessions
                .lock()
                .ok()
                .and_then(|g| g.get(port_name).map(|s| s.config.clone()));
            if let Some(cfg) = existing_cfg {
                saved_monitor_cfg = Some(cfg);
                let _ = self.serial_close_internal(port_name, false);
                self.events.emit(KernelEvent::SerialStatusChanged {
                    port: port_name.clone(),
                    status: "leased".into(),
                    message: Some("已暂停串口监视并释放端口句柄用于独占烧录".into()),
                });
                std::thread::sleep(Duration::from_millis(150));
            }
        }

        let monitor_was_active = saved_monitor_cfg.is_some();

        // Resolve flasher executable + argument vector
        let cwd_path = req
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let (tool_used, exe, args) = resolve_flash_command(&req, cwd_path.as_deref())?;

        // Run flasher through ExecutionEngine (streaming + Activity history + Diagnostics)
        let exec_out = self.executor.run(ExecRequest {
            command: exe,
            args,
            cwd: cwd_path,
            env: HashMap::new(),
            stdin: None,
            timeout_ms: Some(5 * 60 * 1000),
            project_id: req.project_id.clone(),
            module_id: Some("kova-hw-tools".into()),
            action_id: Some("flash".into()),
            title: Some(format!("固件烧录 ({tool_used})")),
            stream: true,
            record_activity: true,
        })?;

        // Release logical lease before attempting monitor restore so UI/users can resume
        drop(_lease_guard);

        let mut monitor_restored = false;
        let mut restore_error: Option<String> = None;
        let mut boot_log_tail = String::new();

        if let Some(cfg) = saved_monitor_cfg {
            let deadline = Instant::now() + Duration::from_millis(FLASH_REENUMERATE_TIMEOUT_MS);
            let mut last_err = String::new();
            while Instant::now() < deadline {
                let port_present = serialport::available_ports()
                    .map(|ps| ps.iter().any(|p| p.port_name == cfg.port_name))
                    .unwrap_or(true);
                if port_present {
                    match self.serial_open_internal(cfg.clone()) {
                        Ok(_) => {
                            monitor_restored = true;
                            break;
                        }
                        Err(e) => {
                            last_err = e.to_string();
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(250));
            }

            if !monitor_restored {
                let msg = if last_err.is_empty() {
                    format!(
                        "等待设备 '{}' 重新枚举超时 ({}s)，请检查连接后手动重连",
                        cfg.port_name,
                        FLASH_REENUMERATE_TIMEOUT_MS / 1000
                    )
                } else {
                    format!("烧录后自动恢复串口失败：{last_err}")
                };
                restore_error = Some(msg.clone());
                self.events.emit(KernelEvent::SerialStatusChanged {
                    port: cfg.port_name.clone(),
                    status: "disconnected".into(),
                    message: Some(msg),
                });
            } else if req.capture_after_ms > 0 {
                let wait_ms = req.capture_after_ms.min(10_000);
                std::thread::sleep(Duration::from_millis(wait_ms));
                boot_log_tail = self
                    .serial_read_text_tail(&cfg.port_name, 120)
                    .unwrap_or_default();
            }
        } else if req.capture_after_ms > 0 {
            if let Some(ref port_name) = target_port {
                let temp_cfg = SerialOpenConfig {
                    port_name: port_name.clone(),
                    baud_rate: req.baud_rate.unwrap_or(115_200),
                    data_bits: 8,
                    parity: "none".into(),
                    stop_bits: 1,
                };
                if self.serial_open_internal(temp_cfg).is_ok() {
                    let wait_ms = req.capture_after_ms.min(10_000);
                    std::thread::sleep(Duration::from_millis(wait_ms));
                    boot_log_tail = self.serial_read_text_tail(port_name, 120).unwrap_or_default();
                    let _ = self.serial_close_internal(port_name, true);
                }
            }
        }

        Ok(FlashLeaseResult {
            flash_ok: exec_out.ok,
            monitor_was_active,
            monitor_restored,
            restore_error,
            tool_used,
            command_display: exec_out.command_display,
            exit_code: exec_out.exit_code,
            stdout: exec_out.stdout,
            stderr: exec_out.stderr,
            duration_ms: exec_out.duration_ms,
            boot_log_tail,
        })
    }

    pub fn shutdown(&self) {
        let all: Vec<Arc<ActiveSerialSession>> = {
            let Ok(mut guard) = self.sessions.lock() else {
                return;
            };
            guard.drain().map(|(_, s)| s).collect()
        };
        for session in all {
            session.stop_and_release();
        }
    }
}

// ============================================================================
// Waveform Parser & HEX Utilities
// ============================================================================

/// Extracts multi-channel numeric waveform samples from a serial output line.
/// Supports:
///   - `key:value` or `key=value` pairs (e.g. `ch1:12.3,ch2:45.6` or `temp=25.4 hum=61.2`)
///   - Pure comma / whitespace / tab separated numeric streams (e.g. `12.3, 45.6, -7.8`)
pub fn parse_waveform_line(line: &str, timestamp_ms: i64) -> Vec<WaveformSample> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.len() > 1024 {
        return Vec::new();
    }

    static KV_RE: OnceLock<Regex> = OnceLock::new();
    let kv_re = KV_RE.get_or_init(|| {
        Regex::new(r"\b([A-Za-z_][A-Za-z0-9_.-]{0,23})\s*[:=]\s*([-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?)")
            .unwrap()
    });

    let mut samples = Vec::new();
    for caps in kv_re.captures_iter(trimmed) {
        let key = caps[1].to_string();
        if let Ok(val) = caps[2].parse::<f64>() {
            if val.is_finite() {
                samples.push(WaveformSample {
                    channel: key,
                    value: val,
                    timestamp_ms,
                });
            }
        }
    }
    if !samples.is_empty() {
        return samples;
    }

    // Fallback: pure numeric delimited sequence (`12.3, 45.6, 78.9`)
    let tokens: Vec<&str> = trimmed
        .split(|c: char| c == ',' || c == ';' || c == '\t' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.is_empty() || tokens.len() > 16 {
        return Vec::new();
    }
    let mut nums = Vec::with_capacity(tokens.len());
    for tok in &tokens {
        match tok.parse::<f64>() {
            Ok(v) if v.is_finite() => nums.push(v),
            _ => return Vec::new(),
        }
    }
    nums.into_iter()
        .enumerate()
        .map(|(idx, val)| WaveformSample {
            channel: format!("ch{}", idx + 1),
            value: val,
            timestamp_ms,
        })
        .collect()
}

fn format_hex_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 3);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02X}");
    }
    out
}

fn parse_hex_input(raw: &str) -> KernelResult<Vec<u8>> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != ',' && *c != '-')
        .collect();
    let stripped = cleaned.replace("0x", "").replace("0X", "");
    if stripped.is_empty() || !stripped.len().is_multiple_of(2) {
        return Err(KernelError::InvalidInput(
            "HEX 输入必须为偶数位十六进制字符（例如 AA 55 01 FF）".into(),
        ));
    }
    let mut out = Vec::with_capacity(stripped.len() / 2);
    for i in (0..stripped.len()).step_by(2) {
        let byte = u8::from_str_radix(&stripped[i..i + 2], 16)
            .map_err(|_| KernelError::InvalidInput(format!("非法 HEX 字节：{}", &stripped[i..i + 2])))?;
        out.push(byte);
    }
    Ok(out)
}

// ============================================================================
// Flash Tool Resolution & OS-Aware Hardware Toolchain Detection
// ============================================================================

fn resolve_flash_command(
    req: &FlashLeaseRequest,
    cwd: Option<&Path>,
) -> KernelResult<(String, String, Vec<String>)> {
    let requested = req.tool.trim().to_lowercase();
    let tool = if requested.is_empty() || requested == "auto" {
        if cwd.is_some_and(|d| d.join("platformio.ini").is_file()) {
            "pio".to_string()
        } else if cwd.is_some_and(|d| d.join("sdkconfig").is_file() || d.join("CMakeLists.txt").is_file() && d.join("main").is_dir()) {
            "idf.py".to_string()
        } else if cwd.is_some_and(|d| d.join("Embed.toml").is_file() || d.join("Cargo.toml").is_file()) {
            "probe-rs".to_string()
        } else if req
            .firmware_path
            .as_deref()
            .is_some_and(|p| p.to_lowercase().ends_with(".bin"))
        {
            if platform::find_executable_in_path("esptool").is_some()
                || platform::find_executable_in_path("esptool.py").is_some()
            {
                "esptool".to_string()
            } else {
                "st-flash".to_string()
            }
        } else {
            "pio".to_string()
        }
    } else {
        requested
    };

    // If caller supplied explicit args, respect them directly with the resolved executable
    let find_bin = |bins: &[&str]| -> KernelResult<String> {
        bins.iter()
            .find_map(|b| platform::find_executable_in_path(b))
            .map(|p| p.to_string_lossy().into_owned())
            .ok_or_else(|| {
                KernelError::NotFound(format!(
                    "当前系统未检测到烧录工具 '{}'，请查看硬件工具链安装引导",
                    bins[0]
                ))
            })
    };

    match tool.as_str() {
        "pio" | "platformio" => {
            let exe = find_bin(&["pio", "platformio"])?;
            let args = if !req.args.is_empty() {
                req.args.clone()
            } else {
                let mut a = vec!["run".into(), "-t".into(), "upload".into()];
                if let Some(ref port) = req.port_name {
                    if !port.trim().is_empty() {
                        a.push("--upload-port".into());
                        a.push(port.trim().to_string());
                    }
                }
                a
            };
            Ok(("pio".into(), exe, args))
        }
        "esptool" | "esptool.py" => {
            let exe = find_bin(&["esptool", "esptool.py"])?;
            let args = if !req.args.is_empty() {
                req.args.clone()
            } else {
                let fw = req
                    .firmware_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| KernelError::InvalidInput("esptool 烧录需要指定固件文件路径".into()))?;
                let mut a = Vec::new();
                if let Some(ref chip) = req.chip {
                    if !chip.trim().is_empty() {
                        a.push("--chip".into());
                        a.push(chip.trim().to_string());
                    }
                }
                if let Some(ref port) = req.port_name {
                    if !port.trim().is_empty() {
                        a.push("--port".into());
                        a.push(port.trim().to_string());
                    }
                }
                if let Some(baud) = req.baud_rate {
                    a.push("--baud".into());
                    a.push(baud.to_string());
                }
                a.push("write_flash".into());
                a.push(
                    req.flash_offset
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("0x0")
                        .to_string(),
                );
                a.push(fw.to_string());
                a
            };
            Ok(("esptool".into(), exe, args))
        }
        "probe-rs" => {
            let exe = find_bin(&["probe-rs"])?;
            let args = if !req.args.is_empty() {
                req.args.clone()
            } else {
                let fw = req
                    .firmware_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| KernelError::InvalidInput("probe-rs 烧录需要指定 ELF/HEX 固件路径".into()))?;
                let mut a = vec!["download".into()];
                if let Some(ref chip) = req.chip {
                    if !chip.trim().is_empty() {
                        a.push("--chip".into());
                        a.push(chip.trim().to_string());
                    }
                }
                a.push(fw.to_string());
                a
            };
            Ok(("probe-rs".into(), exe, args))
        }
        "st-flash" => {
            let exe = find_bin(&["st-flash"])?;
            let args = if !req.args.is_empty() {
                req.args.clone()
            } else {
                let fw = req
                    .firmware_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| KernelError::InvalidInput("st-flash 烧录需要指定 .bin 固件路径".into()))?;
                let offset = req
                    .flash_offset
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("0x08000000");
                vec!["write".into(), fw.to_string(), offset.to_string()]
            };
            Ok(("st-flash".into(), exe, args))
        }
        "openocd" => {
            let exe = find_bin(&["openocd"])?;
            if req.args.is_empty() {
                return Err(KernelError::InvalidInput(
                    "openocd 烧录需要提供参数（例如 -f interface/stlink.cfg -f target/stm32f4x.cfg -c \"program firmware.elf verify reset exit\"）".into(),
                ));
            }
            Ok(("openocd".into(), exe, req.args.clone()))
        }
        "idf.py" => {
            let exe = find_bin(&["idf.py"])?;
            let args = if !req.args.is_empty() {
                req.args.clone()
            } else {
                let mut a = Vec::new();
                if let Some(ref port) = req.port_name {
                    if !port.trim().is_empty() {
                        a.push("-p".into());
                        a.push(port.trim().to_string());
                    }
                }
                a.push("flash".into());
                a
            };
            Ok(("idf.py".into(), exe, args))
        }
        "avrdude" | "wchisp" | "arduino-cli" | "pyocd" => {
            let exe = find_bin(&[tool.as_str()])?;
            Ok((tool, exe, req.args.clone()))
        }
        "stm32-cli" | "stm32_programmer_cli" | "stm32_programmer_cli.exe" => {
            let exe = find_hw_executable(
                &["STM32_Programmer_CLI.exe", "STM32_Programmer_CLI"],
                STM32_CLI_EXTRA_PATHS,
            )
            .map(|p| p.to_string_lossy().into_owned())
            .ok_or_else(|| {
                KernelError::NotFound(
                    "当前系统未检测到 STM32_Programmer_CLI，请安装 STM32CubeProgrammer 或加入 PATH".into(),
                )
            })?;
            Ok(("stm32-cli".into(), exe, req.args.clone()))
        }
        "keil-uv4" | "uv4" | "uv4.exe" => {
            let exe = find_hw_executable(&["UV4.exe"], KEIL_UV4_EXTRA_PATHS)
                .map(|p| p.to_string_lossy().into_owned())
                .ok_or_else(|| {
                    KernelError::NotFound(
                        "当前系统未检测到 Keil UV4.exe，请安装 Keil MDK-ARM 或将 UV4 目录加入 PATH".into(),
                    )
                })?;
            Ok(("keil-uv4".into(), exe, req.args.clone()))
        }
        "jlink" | "jlink.exe" | "jlinkexe" => {
            let exe = find_hw_executable(&["JLink.exe", "JLinkExe"], JLINK_EXTRA_PATHS)
                .map(|p| p.to_string_lossy().into_owned())
                .ok_or_else(|| {
                    KernelError::NotFound(
                        "当前系统未检测到 SEGGER J-Link CLI，请安装 SEGGER J-Link Software Pack".into(),
                    )
                })?;
            Ok(("jlink".into(), exe, req.args.clone()))
        }
        other => {
            let exe = find_bin(&[other])?;
            Ok((other.to_string(), exe, req.args.clone()))
        }
    }
}

const STM32_CLI_EXTRA_PATHS: &[&str] = &[
    r"C:\Program Files\STMicroelectronics\STM32Cube\STM32CubeProgrammer\bin\STM32_Programmer_CLI.exe",
    r"C:\Program Files (x86)\STMicroelectronics\STM32Cube\STM32CubeProgrammer\bin\STM32_Programmer_CLI.exe",
    "/Applications/STMicroelectronics/STM32Cube/STM32CubeProgrammer/STM32CubeProgrammer.app/Contents/MacOs/bin/STM32_Programmer_CLI",
];

const KEIL_UV4_EXTRA_PATHS: &[&str] = &[
    r"C:\Keil_v5\UV4\UV4.exe",
    r"C:\Keil\UV4\UV4.exe",
];

const JLINK_EXTRA_PATHS: &[&str] = &[
    r"C:\Program Files\SEGGER\JLink\JLink.exe",
    r"C:\Program Files (x86)\SEGGER\JLink\JLink.exe",
    "/Applications/SEGGER/JLink/JLinkExe",
];

fn find_hw_executable(bins: &[&str], extra_paths: &[&str]) -> Option<PathBuf> {
    bins.iter()
        .find_map(|b| platform::find_executable_in_path(b))
        .or_else(|| {
            extra_paths
                .iter()
                .map(PathBuf::from)
                .find(|p| p.is_file())
        })
}

pub fn detect_hardware_toolchains() -> Vec<HardwareToolchainInfo> {
    let os = platform::current_os();
    let mut list = Vec::new();

    let all_os = &["macos", "linux", "windows"];

    list.push(probe_hw_tool(
        "pio",
        "PlatformIO CLI",
        "framework",
        &["pio", "platformio"],
        &["--version"],
        all_os,
        os_hint(os, "brew install platformio", "pip install -U platformio", "pip install -U platformio"),
    ));
    list.push(probe_hw_tool(
        "idf.py",
        "ESP-IDF (idf.py)",
        "framework",
        &["idf.py"],
        &["--version"],
        all_os,
        "参考 Espressif ESP-IDF 官方安装脚本并执行 export.sh / export.ps1",
    ));
    list.push(probe_hw_tool(
        "esptool",
        "esptool (ESP32/8266 烧录)",
        "flasher",
        &["esptool", "esptool.py"],
        &["version"],
        all_os,
        "pip install esptool",
    ));
    list.push(probe_hw_tool(
        "probe-rs",
        "probe-rs (Rust 嵌入式调试烧录)",
        "debugger",
        &["probe-rs"],
        &["--version"],
        all_os,
        "cargo install probe-rs-tools --locked",
    ));
    list.push(probe_hw_tool(
        "openocd",
        "OpenOCD",
        "debugger",
        &["openocd"],
        &["--version"],
        all_os,
        os_hint(os, "brew install open-ocd", "scoop install openocd", "sudo apt install openocd"),
    ));
    list.push(probe_hw_tool(
        "pyocd",
        "pyOCD",
        "debugger",
        &["pyocd"],
        &["--version"],
        all_os,
        "pip install pyocd",
    ));
    list.push(probe_hw_tool(
        "st-flash",
        "stlink (st-flash)",
        "flasher",
        &["st-flash"],
        &["--version"],
        all_os,
        os_hint(os, "brew install stlink", "scoop install stlink", "sudo apt install stlink-tools"),
    ));
    list.push(probe_hw_tool(
        "avrdude",
        "AVRDUDE",
        "flasher",
        &["avrdude"],
        &["-?"],
        all_os,
        os_hint(os, "brew install avrdude", "scoop install avrdude", "sudo apt install avrdude"),
    ));
    list.push(probe_hw_tool(
        "arm-none-eabi-gcc",
        "ARM GCC (arm-none-eabi-gcc)",
        "compiler",
        &["arm-none-eabi-gcc"],
        &["--version"],
        all_os,
        os_hint(
            os,
            "brew install --cask gcc-arm-embedded",
            "winget install Arm.GnuArmEmbeddedToolchain",
            "sudo apt install gcc-arm-none-eabi",
        ),
    ));
    list.push(probe_hw_tool(
        "arm-none-eabi-size",
        "ARM Size (arm-none-eabi-size)",
        "compiler",
        &["arm-none-eabi-size"],
        &["--version"],
        all_os,
        "随 arm-none-eabi 工具链附带安装",
    ));
    list.push(probe_hw_tool(
        "arm-none-eabi-objcopy",
        "ARM Objcopy (ELF→BIN/HEX)",
        "compiler",
        &["arm-none-eabi-objcopy"],
        &["--version"],
        all_os,
        "随 arm-none-eabi 工具链附带安装",
    ));
    list.push(probe_hw_tool(
        "riscv64-unknown-elf-gcc",
        "RISC-V GCC",
        "compiler",
        &["riscv64-unknown-elf-gcc", "riscv32-unknown-elf-gcc"],
        &["--version"],
        all_os,
        os_hint(
            os,
            "brew install riscv-gnu-toolchain",
            "下载 xPack riscv-none-elf-gcc 并加入 PATH",
            "sudo apt install gcc-riscv64-unknown-elf",
        ),
    ));
    list.push(probe_hw_tool(
        "wchisp",
        "WCH ISP (CH32/CH58x 烧录)",
        "flasher",
        &["wchisp"],
        &["--version"],
        all_os,
        "cargo install wchisp --git https://github.com/ch32-rs/wchisp",
    ));
    list.push(probe_hw_tool(
        "arduino-cli",
        "Arduino CLI",
        "framework",
        &["arduino-cli"],
        &["version"],
        all_os,
        os_hint(os, "brew install arduino-cli", "winget install ArduinoSA.CLI", "curl -fsSL https://raw.githubusercontent.com/arduino/arduino-cli/master/install.sh | sh"),
    ));

    // Windows-specific vendor CLI toolchains (probes PATH + standard vendor install dirs)
    if os == "windows" {
        list.push(probe_hw_tool_with_paths(
            "stm32-cli",
            "STM32CubeProgrammer CLI",
            "flasher",
            &["STM32_Programmer_CLI.exe"],
            STM32_CLI_EXTRA_PATHS,
            &["--version"],
            &["windows"],
            "安装 ST 官方 STM32CubeProgrammer（默认路径 C:\\Program Files\\STMicroelectronics\\... 或加入 PATH）",
        ));
        list.push(probe_hw_tool_with_paths(
            "keil-uv4",
            "Keil uVision CLI (UV4)",
            "framework",
            &["UV4.exe"],
            KEIL_UV4_EXTRA_PATHS,
            &[],
            &["windows"],
            "安装 Keil MDK-ARM（默认路径 C:\\Keil_v5\\UV4\\UV4.exe 或加入 PATH）",
        ));
        list.push(probe_hw_tool_with_paths(
            "jlink",
            "SEGGER J-Link CLI",
            "debugger",
            &["JLink.exe"],
            JLINK_EXTRA_PATHS,
            &[],
            &["windows"],
            "安装 SEGGER J-Link Software Pack（默认路径 C:\\Program Files\\SEGGER\\JLink\\ 或加入 PATH）",
        ));
    }

    list
}

fn probe_hw_tool(
    id: &str,
    name: &str,
    category: &str,
    bins: &[&str],
    version_args: &[&str],
    supported_os: &[&str],
    install_hint: &str,
) -> HardwareToolchainInfo {
    probe_hw_tool_with_paths(id, name, category, bins, &[], version_args, supported_os, install_hint)
}

#[allow(clippy::too_many_arguments)]
fn probe_hw_tool_with_paths(
    id: &str,
    name: &str,
    category: &str,
    bins: &[&str],
    extra_paths: &[&str],
    version_args: &[&str],
    supported_os: &[&str],
    install_hint: &str,
) -> HardwareToolchainInfo {
    let found = find_hw_executable(bins, extra_paths);
    let version = if !version_args.is_empty() {
        found
            .as_ref()
            .and_then(|p| read_tool_version_timeout(p, version_args, 1000))
    } else {
        None
    };

    HardwareToolchainInfo {
        id: id.into(),
        name: name.into(),
        category: category.into(),
        available: found.is_some(),
        path: found.map(|p| p.to_string_lossy().into_owned()),
        version,
        supported_os: supported_os.iter().map(|s| s.to_string()).collect(),
        install_hint: install_hint.into(),
    }
}

fn read_tool_version_timeout(bin: &Path, args: &[&str], timeout_ms: u64) -> Option<String> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .env("PATH", platform::resolved_user_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    platform::configure_command_for_process_tree(&mut cmd);
    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                let mut stdout = String::new();
                let mut stderr = String::new();
                if let Some(mut o) = child.stdout.take() {
                    let _ = o.read_to_string(&mut stdout);
                }
                if let Some(mut e) = child.stderr.take() {
                    let _ = e.read_to_string(&mut stderr);
                }
                let src = if !stdout.trim().is_empty() {
                    stdout.as_str()
                } else {
                    stderr.as_str()
                };
                return src
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .map(|l| l.chars().take(90).collect());
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn os_hint<'a>(os: &str, mac: &'a str, win: &'a str, linux: &'a str) -> &'a str {
    match os {
        "macos" => mac,
        "windows" => win,
        _ => linux,
    }
}
