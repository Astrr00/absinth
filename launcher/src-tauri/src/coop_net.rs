//! Pre-launch UDP reachability check and Windows Defender Firewall helper
//! for Absinth Free-Roam Co-op.
//!
//! Wire format matches `apps/larp/src/coop/protocol.rs` byte-for-byte:
//! - Magic: `*b"ABCP"` (4 bytes)
//! - Protocol version: `1u16` little-endian (`[1, 0]`, 2 bytes)
//! - Tag: `7u8` (`Ping`) / `8u8` (`Pong`) (1 byte)
//! - Token: `u32` little-endian (4 bytes)
//!
//! Total: 11 bytes.

use std::{
    io::ErrorKind,
    net::{SocketAddr, ToSocketAddrs, UdpSocket},
    sync::atomic::{AtomicU32, Ordering},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Result, ensure};
use serde::Serialize;

pub const COOP_MAGIC: [u8; 4] = *b"ABCP";
pub const COOP_PROTOCOL_VERSION: u16 = 1;
pub const COOP_TAG_PING: u8 = 7;
pub const COOP_TAG_PONG: u8 = 8;
pub const PING_PACKET_LEN: usize = 11;

pub const PING_TIMEOUT: Duration = Duration::from_millis(1500);
pub const PING_RETRY_AFTER: Duration = Duration::from_millis(500);

const TIMEOUT_ERROR_MSG: &str = "Host unreachable or timed out — check IP, port, firewall, or ensure the host game is running in Host mode.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoopPingResult {
    pub reachable: bool,
    pub rtt_ms: Option<u32>,
    pub resolved_addr: Option<String>,
    pub error: Option<String>,
    pub error_code: Option<&'static str>,
}

impl CoopPingResult {
    pub fn internal_error(detail: String) -> Self {
        Self {
            reachable: false,
            rtt_ms: None,
            resolved_addr: None,
            error: Some(detail),
            error_code: Some("internal"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoopFirewallResult {
    pub allowed: bool,
    pub cancelled: bool,
    pub rule_name: String,
    pub port: u16,
    pub error: Option<String>,
}

pub fn encode_ping(token: u32) -> [u8; PING_PACKET_LEN] {
    encode_token_packet(COOP_TAG_PING, token)
}

pub fn decode_pong(bytes: &[u8]) -> Option<u32> {
    decode_token_packet(bytes, COOP_TAG_PONG)
}

#[cfg(test)]
pub fn encode_pong(token: u32) -> [u8; PING_PACKET_LEN] {
    encode_token_packet(COOP_TAG_PONG, token)
}

#[cfg(test)]
pub fn decode_ping(bytes: &[u8]) -> Option<u32> {
    decode_token_packet(bytes, COOP_TAG_PING)
}

fn encode_token_packet(tag: u8, token: u32) -> [u8; PING_PACKET_LEN] {
    let ver = COOP_PROTOCOL_VERSION.to_le_bytes();
    let tok = token.to_le_bytes();
    [
        COOP_MAGIC[0],
        COOP_MAGIC[1],
        COOP_MAGIC[2],
        COOP_MAGIC[3],
        ver[0],
        ver[1],
        tag,
        tok[0],
        tok[1],
        tok[2],
        tok[3],
    ]
}

fn decode_token_packet(bytes: &[u8], expected_tag: u8) -> Option<u32> {
    if bytes.len() != PING_PACKET_LEN {
        return None;
    }
    if bytes[0..4] != COOP_MAGIC {
        return None;
    }
    if u16::from_le_bytes([bytes[4], bytes[5]]) != COOP_PROTOCOL_VERSION {
        return None;
    }
    if bytes[6] != expected_tag {
        return None;
    }
    Some(u32::from_le_bytes([bytes[7], bytes[8], bytes[9], bytes[10]]))
}

fn fresh_ping_token() -> u32 {
    static COUNTER: AtomicU32 = AtomicU32::new(1);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let mixed = seq.wrapping_mul(0x9E37_79B1) ^ nanos ^ pid.rotate_left(13);
    if mixed == 0 { 1 } else { mixed }
}

fn resolve_target(addr: &str, port: u16) -> std::result::Result<SocketAddr, (&'static str, String)> {
    let trimmed = addr.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err((
            "invalid_address",
            "Enter a valid host IP address or hostname.".to_owned(),
        ));
    }
    if port == 0 {
        return Err((
            "invalid_port",
            "UDP port must be between 1 and 65535.".to_owned(),
        ));
    }
    let host = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    let mut addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|_| {
            (
                "dns_failed",
                "Could not resolve host address. Check the IP or hostname.".to_owned(),
            )
        })?
        .collect();
    if addrs.is_empty() {
        return Err((
            "dns_failed",
            "Could not resolve host address. Check the IP or hostname.".to_owned(),
        ));
    }
    // Prefer IPv4 because the Absinth Co-op host binds `0.0.0.0:<port>`.
    if let Some(v4) = addrs.iter().copied().find(SocketAddr::is_ipv4) {
        Ok(v4)
    } else {
        Ok(addrs.remove(0))
    }
}

/// Resolves `addr:port`, sends a valid Absinth Co-op UDP `Ping`, retries once
/// after 500 ms, and waits up to 1500 ms total for the matching `Pong`.
pub fn ping_host(addr: &str, port: u16) -> CoopPingResult {
    let target = match resolve_target(addr, port) {
        Ok(target) => target,
        Err((code, msg)) => {
            return CoopPingResult {
                reachable: false,
                rtt_ms: None,
                resolved_addr: None,
                error: Some(msg),
                error_code: Some(code),
            };
        }
    };
    ping_socket_addr_with_timeouts(target, PING_TIMEOUT, PING_RETRY_AFTER)
}

fn ping_socket_addr_with_timeouts(
    target: SocketAddr,
    total_timeout: Duration,
    retry_after: Duration,
) -> CoopPingResult {
    let bind_addr = if target.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let Ok(sock) = UdpSocket::bind(bind_addr) else {
        return CoopPingResult {
            reachable: false,
            rtt_ms: None,
            resolved_addr: Some(target.to_string()),
            error: Some("Could not open a local UDP socket for the connection test.".to_owned()),
            error_code: Some("socket_error"),
        };
    };

    let token = fresh_ping_token();
    let wire = encode_ping(token);
    let start = Instant::now();
    let deadline = start + total_timeout;
    let retry_at = start + retry_after;
    let mut retried = false;
    let mut last_sent = start;

    if sock.send_to(&wire, target).is_err() {
        return CoopPingResult {
            reachable: false,
            rtt_ms: None,
            resolved_addr: Some(target.to_string()),
            error: Some(TIMEOUT_ERROR_MSG.to_owned()),
            error_code: Some("timeout"),
        };
    }

    let mut buf = [0u8; 64];
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        if !retried && now >= retry_at {
            retried = true;
            last_sent = now;
            let _ = sock.send_to(&wire, target);
        }

        let next_wakeup = if !retried {
            retry_at.min(deadline)
        } else {
            deadline
        };
        let remaining = next_wakeup.saturating_duration_since(now);
        if remaining.is_zero() {
            if !retried {
                continue;
            }
            break;
        }

        let slice = remaining.min(Duration::from_millis(100));
        let _ = sock.set_read_timeout(Some(slice.max(Duration::from_millis(1))));
        match sock.recv_from(&mut buf) {
            Ok((n, src)) => {
                if src == target && decode_pong(&buf[..n]) == Some(token) {
                    let rtt_ms = Instant::now()
                        .duration_since(last_sent)
                        .as_millis()
                        .min(u32::MAX as u128) as u32;
                    return CoopPingResult {
                        reachable: true,
                        rtt_ms: Some(rtt_ms),
                        resolved_addr: Some(target.to_string()),
                        error: None,
                        error_code: None,
                    };
                }
            }
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(error) if error.kind() == ErrorKind::ConnectionReset => {
                // On Windows, an unbound localhost UDP port immediately returns
                // WSAECONNRESET (ICMP Port Unreachable). Back off briefly so we
                // never busy-spin before retrying / timing out cleanly.
                thread::sleep(slice.min(Duration::from_millis(25)));
            }
            Err(_) => break,
        }
    }

    CoopPingResult {
        reachable: false,
        rtt_ms: None,
        resolved_addr: Some(target.to_string()),
        error: Some(TIMEOUT_ERROR_MSG.to_owned()),
        error_code: Some("timeout"),
    }
}

pub fn firewall_rule_name(port: u16) -> Result<String> {
    ensure!(port >= 1, "Co-op UDP port must be between 1 and 65535.");
    Ok(format!("Absinth Co-op UDP {port}"))
}

/// Inner PowerShell script executed under Administrator privileges.
/// Only the validated `u16` port is formatted — zero user strings are ever
/// interpolated into PowerShell.
pub fn build_firewall_inner_command(port: u16) -> Result<String> {
    let rule = firewall_rule_name(port)?;
    Ok(format!(
        "try {{ $n='{rule}'; Remove-NetFirewallRule -DisplayName $n -ErrorAction SilentlyContinue; New-NetFirewallRule -DisplayName $n -Direction Inbound -Action Allow -Protocol UDP -LocalPort {port} -Profile Any -Enabled True -Description 'Allow Absinth Free-Roam Co-op direct UDP traffic.' -ErrorAction Stop | Out-Null; exit 0 }} catch {{ exit 1 }}"
    ))
}

/// Complete `powershell.exe` argument vector that elevates via `Start-Process -Verb RunAs`
/// and propagates exit code `1223` (`ERROR_CANCELLED`) when UAC is declined.
pub fn build_firewall_command_args(port: u16) -> Result<Vec<String>> {
    let inner = build_firewall_inner_command(port)?;
    let inner_escaped = inner.replace('\'', "''");
    let outer = format!(
        "$inner = '{inner_escaped}'; try {{ $p = Start-Process -FilePath 'powershell.exe' -ArgumentList @('-NoProfile', '-NonInteractive', '-WindowStyle', 'Hidden', '-Command', ('\"' + $inner + '\"')) -Verb RunAs -WindowStyle Hidden -Wait -PassThru -ErrorAction Stop }} catch {{ $code = $null; if ($_.Exception.NativeErrorCode) {{ $code = $_.Exception.NativeErrorCode }} elseif ($_.Exception.InnerException -and $_.Exception.InnerException.NativeErrorCode) {{ $code = $_.Exception.InnerException.NativeErrorCode }}; if ($code -and $code -ne 1223) {{ exit 1 }}; exit 1223 }}; if (-not $p) {{ exit 1223 }}; exit $p.ExitCode"
    );
    Ok(vec![
        "-NoProfile".to_owned(),
        "-NonInteractive".to_owned(),
        "-WindowStyle".to_owned(),
        "Hidden".to_owned(),
        "-Command".to_owned(),
        outer,
    ])
}

pub fn classify_firewall_exit(exit_code: Option<i32>, port: u16) -> Result<CoopFirewallResult> {
    let rule_name = firewall_rule_name(port)?;
    match exit_code {
        Some(0) => Ok(CoopFirewallResult {
            allowed: true,
            cancelled: false,
            rule_name,
            port,
            error: None,
        }),
        Some(1223) => Ok(CoopFirewallResult {
            allowed: false,
            cancelled: true,
            rule_name,
            port,
            error: Some("Firewall approval was canceled.".to_owned()),
        }),
        _ => Ok(CoopFirewallResult {
            allowed: false,
            cancelled: false,
            rule_name,
            port,
            error: Some(format!(
                "Could not add Windows Firewall rule for UDP {port}."
            )),
        }),
    }
}

/// Adds or replaces the inbound Windows Defender Firewall rule
/// `Absinth Co-op UDP <port>` allowing UDP `<port>`.
#[cfg(windows)]
pub fn add_firewall_rule(port: u16) -> Result<CoopFirewallResult> {
    let args = build_firewall_command_args(port)?;
    let status = crate::process::command("powershell.exe")
        .args(&args)
        .status()
        .map_err(|error| anyhow::anyhow!("Could not launch PowerShell for Windows Firewall: {error}"))?;
    classify_firewall_exit(status.code(), port)
}

#[cfg(not(windows))]
pub fn add_firewall_rule(port: u16) -> Result<CoopFirewallResult> {
    let rule_name = firewall_rule_name(port)?;
    Ok(CoopFirewallResult {
        allowed: false,
        cancelled: false,
        rule_name,
        port,
        error: Some("Windows Defender Firewall helper is only available on Windows.".to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coop_ping_and_pong_wire_format_matches_runtime_protocol() {
        let token = 0xDEAD_BEEF;
        let ping = encode_ping(token);
        assert_eq!(ping.len(), 11);
        assert_eq!(&ping[0..4], b"ABCP");
        assert_eq!(&ping[4..6], &[1, 0]);
        assert_eq!(ping[6], 7);
        assert_eq!(&ping[7..11], &token.to_le_bytes());
        assert_eq!(decode_ping(&ping), Some(token));
        assert_eq!(decode_pong(&ping), None);

        let pong = encode_pong(token);
        assert_eq!(pong.len(), 11);
        assert_eq!(&pong[0..4], b"ABCP");
        assert_eq!(&pong[4..6], &[1, 0]);
        assert_eq!(pong[6], 8);
        assert_eq!(&pong[7..11], &token.to_le_bytes());
        assert_eq!(decode_pong(&pong), Some(token));
        assert_eq!(decode_ping(&pong), None);

        // Reject corrupt magic, version, tag, and lengths.
        assert_eq!(decode_pong(b""), None);
        assert_eq!(decode_pong(b"ABCO\x01\x00\x08\x01\x00\x00\x00"), None);
        assert_eq!(decode_pong(b"ABCP\x02\x00\x08\x01\x00\x00\x00"), None);
        assert_eq!(decode_pong(b"ABCP\x01\x00\x06\x01\x00\x00\x00"), None);
        assert_eq!(decode_pong(b"ABCP\x01\x00\x08\x01\x00\x00"), None);
    }

    #[test]
    fn coop_ping_measures_real_localhost_udp_rtt_and_ignores_wrong_tokens() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();

        let handle = thread::spawn(move || {
            let mut buf = [0u8; 64];
            let (n, src) = server.recv_from(&mut buf).unwrap();
            let token = decode_ping(&buf[..n]).expect("valid ABCP v1 Ping packet");
            // Send garbage and a mismatched-token Pong first; client must ignore both.
            let _ = server.send_to(b"NOT_ABCP", src);
            let _ = server.send_to(&encode_pong(token.wrapping_add(1)), src);
            thread::sleep(Duration::from_millis(12));
            let _ = server.send_to(&encode_pong(token), src);
        });

        let result = ping_host("127.0.0.1", addr.port());
        handle.join().unwrap();

        assert!(result.reachable, "expected reachable: {result:?}");
        assert!(result.rtt_ms.is_some());
        assert!(result.rtt_ms.unwrap() >= 8 && result.rtt_ms.unwrap() < 1000);
        assert_eq!(result.resolved_addr.as_deref(), Some(addr.to_string().as_str()));
        assert_eq!(result.error, None);
        assert_eq!(result.error_code, None);
    }

    #[test]
    fn coop_ping_retries_once_and_succeeds_on_second_packet() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();

        let handle = thread::spawn(move || {
            let mut buf = [0u8; 64];
            let (n1, _) = server.recv_from(&mut buf).unwrap();
            let tok1 = decode_ping(&buf[..n1]).expect("first ping");
            // Drop first Ping intentionally; answer only the retry.
            let (n2, src) = server.recv_from(&mut buf).unwrap();
            let tok2 = decode_ping(&buf[..n2]).expect("retry ping");
            assert_eq!(tok1, tok2);
            let _ = server.send_to(&encode_pong(tok2), src);
        });

        let result = ping_socket_addr_with_timeouts(
            addr,
            Duration::from_millis(600),
            Duration::from_millis(120),
        );
        handle.join().unwrap();

        assert!(result.reachable, "expected retry to succeed: {result:?}");
        assert!(result.rtt_ms.is_some());
        assert_eq!(result.error, None);
    }

    #[test]
    fn coop_ping_handles_timeout_and_invalid_inputs_cleanly() {
        // Silent bound socket: never replies -> exercises true timeout path.
        let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
        let silent_addr = silent.local_addr().unwrap();
        let timed_out = ping_socket_addr_with_timeouts(
            silent_addr,
            Duration::from_millis(220),
            Duration::from_millis(80),
        );
        assert!(!timed_out.reachable);
        assert_eq!(timed_out.rtt_ms, None);
        assert_eq!(
            timed_out.resolved_addr.as_deref(),
            Some(silent_addr.to_string().as_str())
        );
        assert_eq!(timed_out.error_code, Some("timeout"));
        assert!(
            timed_out
                .error
                .as_deref()
                .is_some_and(|e| e.contains("timed out") && e.contains("Host mode"))
        );

        let empty = ping_host("   ", 27060);
        assert!(!empty.reachable);
        assert_eq!(empty.error_code, Some("invalid_address"));

        let bad_port = ping_host("127.0.0.1", 0);
        assert!(!bad_port.reachable);
        assert_eq!(bad_port.error_code, Some("invalid_port"));
    }

    #[test]
    fn coop_firewall_command_validates_port_and_builds_safe_elevated_args() {
        assert!(firewall_rule_name(0).is_err());
        assert!(build_firewall_inner_command(0).is_err());
        assert!(build_firewall_command_args(0).is_err());

        assert_eq!(firewall_rule_name(27060).unwrap(), "Absinth Co-op UDP 27060");
        assert_eq!(firewall_rule_name(1).unwrap(), "Absinth Co-op UDP 1");
        assert_eq!(firewall_rule_name(65535).unwrap(), "Absinth Co-op UDP 65535");

        let inner = build_firewall_inner_command(27060).unwrap();
        assert!(!inner.contains('"'), "inner script must not contain double quotes");
        assert!(inner.contains("Absinth Co-op UDP 27060"));
        assert!(inner.contains("-Direction Inbound"));
        assert!(inner.contains("-Action Allow"));
        assert!(inner.contains("-Protocol UDP"));
        assert!(inner.contains("-LocalPort 27060"));

        let args = build_firewall_command_args(27060).unwrap();
        assert_eq!(&args[..5], &["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command"]);
        let outer = &args[5];
        assert!(outer.contains("-Verb RunAs"));
        assert!(outer.contains("1223"));
        assert!(outer.contains("Absinth Co-op UDP 27060"));
        assert!(outer.contains("-LocalPort 27060"));

        let ok = classify_firewall_exit(Some(0), 27060).unwrap();
        assert!(ok.allowed && !ok.cancelled && ok.error.is_none());
        let cancelled = classify_firewall_exit(Some(1223), 27060).unwrap();
        assert!(!cancelled.allowed && cancelled.cancelled && cancelled.error.is_some());
        let failed = classify_firewall_exit(Some(1), 27060).unwrap();
        assert!(!failed.allowed && !failed.cancelled && failed.error.is_some());
    }
}
