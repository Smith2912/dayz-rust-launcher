//! Opt-in `dayz://connect/<ip>[:<port>][/<query_port>]` custom URL protocol handler.
//! Strict validation: never accepts passwords, flags, query strings, or arbitrary args.
//! Registration writes strictly under HKCU (zero UAC) and only when clicked by the user.
use std::{net::Ipv4Addr, num::NonZeroU16};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectUri {
    pub ip: String,
    pub port: u16,
    pub query_port: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistrationStatus {
    RegisteredCurrent,
    RegisteredOther(String),
    NotRegistered,
}

#[inline]
pub fn is_dayz_uri(arg: &str) -> bool {
    let trimmed = arg.trim();
    trimmed.len() >= 7 && trimmed.as_bytes()[..7].eq_ignore_ascii_case(b"dayz://")
}

pub fn parse_connect_uri(raw: &str) -> Option<ConnectUri> {
    if raw
        .bytes()
        .any(|b| b.is_ascii_control() || b == b'\t')
    {
        return None;
    }
    let s = raw.trim_matches(' ');
    if s.is_empty()
        || s.bytes().any(|b| b.is_ascii_whitespace())
        || s.contains(['?', '#', '@', '\\'])
    {
        return None;
    }
    if !is_dayz_uri(s) {
        return None;
    }
    let rest = &s[7..];
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let (action, target) = rest.split_once('/')?;
    if !action.eq_ignore_ascii_case("connect") || target.is_empty() {
        return None;
    }
    let (host_port, query_port) = match target.split_once('/') {
        Some((hp, q)) => {
            if q.contains('/') || q.is_empty() {
                return None;
            }
            let qp = q.parse::<NonZeroU16>().ok()?.get();
            (hp, Some(qp))
        }
        None => (target, None),
    };
    let (ip_str, port) = match host_port.split_once(':') {
        Some((ip, p)) => {
            if p.contains(':') || p.is_empty() {
                return None;
            }
            (ip, p.parse::<NonZeroU16>().ok()?.get())
        }
        None => (host_port, 2302),
    };
    let ip: Ipv4Addr = ip_str.parse().ok()?;
    if ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast() {
        return None;
    }
    Some(ConnectUri {
        ip: ip.to_string(),
        port,
        query_port,
    })
}

fn expected_command() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\" \"%1\"", exe.display()))
}

fn normalize_cmd(s: &str) -> String {
    s.trim().to_ascii_lowercase()
}

pub fn status() -> RegistrationStatus {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(cmd_key) = hkcu.open_subkey(r"Software\Classes\dayz\shell\open\command") else {
        return RegistrationStatus::NotRegistered;
    };
    let Ok(val) = cmd_key.get_value::<String, _>("") else {
        return RegistrationStatus::NotRegistered;
    };
    if let Some(expected) = expected_command() {
        if normalize_cmd(&val) == normalize_cmd(&expected) {
            return RegistrationStatus::RegisteredCurrent;
        }
    }
    RegistrationStatus::RegisteredOther(val)
}

pub fn register() -> anyhow::Result<()> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let exe = std::env::current_exe()?;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (root, _) = hkcu.create_subkey(r"Software\Classes\dayz")?;
    root.set_value("", &"URL:DayZ Launcher Protocol")?;
    root.set_value("URL Protocol", &"")?;
    let (icon, _) = root.create_subkey("DefaultIcon")?;
    icon.set_value("", &format!("\"{}\",0", exe.display()))?;
    let (cmd, _) = root.create_subkey(r"shell\open\command")?;
    cmd.set_value("", &format!("\"{}\" \"%1\"", exe.display()))?;
    Ok(())
}

pub fn unregister() -> anyhow::Result<()> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    match hkcu.delete_subkey_all(r"Software\Classes\dayz") {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_connect_uris() {
        assert_eq!(
            parse_connect_uri("dayz://connect/192.0.2.10:2302"),
            Some(ConnectUri {
                ip: "192.0.2.10".into(),
                port: 2302,
                query_port: None,
            })
        );
        assert_eq!(
            parse_connect_uri("DAYZ://CONNECT/192.0.2.10:2402/27017/"),
            Some(ConnectUri {
                ip: "192.0.2.10".into(),
                port: 2402,
                query_port: Some(27017),
            })
        );
        assert_eq!(
            parse_connect_uri("dayz://connect/198.51.100.5"),
            Some(ConnectUri {
                ip: "198.51.100.5".into(),
                port: 2302,
                query_port: None,
            })
        );
    }

    #[test]
    fn rejects_unsafe_or_malformed_uris() {
        for bad in [
            "dayz://connect/192.0.2.10:2302?password=secret",
            "dayz://connect/192.0.2.10:2302#frag",
            "dayz://connect/user:pass@192.0.2.10:2302",
            "dayz://connect/192.0.2.10:2302 -mod=evil",
            "dayz://connect/192.0.2.10:2302/27016/extra",
            "dayz://connect/192.0.2.10:2302:27016",
            "dayz://connect/0.0.0.0:2302",
            "dayz://connect/224.0.0.1:2302",
            "dayz://connect/255.255.255.255:2302",
            "dayz://connect/192.0.2.10:0",
            "dayz://connect/192.0.2.10:2302/0",
            "dayz://connect/192.0.2.10:65536",
            "dayz://launch/-mod=foo",
            "dayz://connect/192.0.2.10:2302\r\n",
            "dayz://connect/192.0.2.10\\27016",
            "https://example.com",
        ] {
            assert!(parse_connect_uri(bad).is_none(), "expected reject for {bad}");
        }
        assert!(is_dayz_uri("DAYZ://connect/192.0.2.1:2302"));
        assert!(!is_dayz_uri("-connect=192.0.2.1:2302"));
    }
}
