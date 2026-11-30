use std::net::{SocketAddr, TcpStream};
use std::process::Command;
use std::time::Duration;

use kova_protocol::dag::PortOwnerInfo;

/// Checks whether a local TCP port is currently occupied and identifies its owning process.
pub fn check_port_owner(port: u16) -> Option<PortOwnerInfo> {
    if let Some(info) = probe_port_os(port) {
        return Some(info);
    }

    // Fallback: attempt fast localhost TCP connect to detect listeners when OS tools are absent.
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    if TcpStream::connect_timeout(&addr, Duration::from_millis(120)).is_ok() {
        return Some(PortOwnerInfo {
            port,
            pid: None,
            process_name: Some("unknown-listener".to_string()),
            container_id: None,
            command_line: None,
        });
    }

    None
}

/// Returns true if no listener currently holds `port`.
pub fn is_port_free(port: u16) -> bool {
    check_port_owner(port).is_none()
}

#[cfg(unix)]
fn probe_port_os(port: u16) -> Option<PortOwnerInfo> {
    let spec = format!("-iTCP:{port}");
    let out = Command::new("lsof")
        .args(["-nP", &spec, "-sTCP:LISTEN", "-F", "pcn"])
        .output()
        .ok()?;
    if !out.status.success() || out.stdout.is_empty() {
        return None;
    }

    let text = String::from_utf8_lossy(&out.stdout);
    let mut pid: Option<u32> = None;
    let mut process_name: Option<String> = None;

    for line in text.lines() {
        if let Some(rest) = line.strip_prefix('p') {
            if pid.is_none() {
                pid = rest.trim().parse::<u32>().ok();
            }
        } else if let Some(rest) = line.strip_prefix('c') {
            if process_name.is_none() {
                process_name = Some(rest.trim().to_string());
            }
        }
    }

    if pid.is_none() && process_name.is_none() {
        return None;
    }

    let command_line = pid.and_then(read_command_line);
    let container_id = command_line.as_deref().and_then(|cmd| {
        if cmd.contains("docker") || cmd.contains("containerd") || cmd.contains("podman") {
            Some(cmd.to_string())
        } else {
            None
        }
    });

    Some(PortOwnerInfo {
        port,
        pid,
        process_name,
        container_id,
        command_line,
    })
}

#[cfg(unix)]
fn read_command_line(pid: u32) -> Option<String> {
    let out = Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "command="])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

#[cfg(windows)]
fn probe_port_os(port: u16) -> Option<PortOwnerInfo> {
    let out = Command::new("netstat").args(["-ano"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let needle = format!(":{port}");
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 5
            && parts[0].eq_ignore_ascii_case("TCP")
            && parts[1].ends_with(&needle)
            && parts[3].eq_ignore_ascii_case("LISTENING")
        {
            let pid = parts[4].parse::<u32>().ok();
            return Some(PortOwnerInfo {
                port,
                pid,
                process_name: None,
                container_id: None,
                command_line: None,
            });
        }
    }
    None
}
