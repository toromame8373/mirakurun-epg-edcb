// 設定の自動検出: EDCBフォルダとMirakurun URL。
// - EDCB: EpgTimerSrvプロセスの実行パス、よくある配置場所、
//   Common.ini / Setting\ChSet5.txt の存在で判定する。
// - Mirakurun: ini既存値 -> 127.0.0.1 -> LAN内 (/24) の40772番を短時間探し、
//   /api/version がMirakurun形式で応答するものを選ぶ。

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::{exe_dir, log_line};

/// EDCBフォルダらしいか (EpgTimerSrv.exe / Common.ini / ChSet5.txt のいずれか)。
pub fn valid_edcb_folder(p: &Path) -> bool {
    p.is_dir()
        && (p.join("EpgTimerSrv.exe").exists()
            || p.join("Common.ini").exists()
            || p.join("Setting").join("ChSet5.txt").exists()
            || p.join("ChSet5.txt").exists())
}

fn push_candidate(list: &mut Vec<PathBuf>, p: PathBuf) {
    if valid_edcb_folder(&p) && !list.iter().any(|x| x == &p) {
        list.push(p);
    }
}

/// EDCBフォルダ候補を優先順に返す (プロセス実行パスが最優先)。
pub fn detect_edcb_folders() -> Vec<PathBuf> {
    let mut list: Vec<PathBuf> = Vec::new();
    for p in process_edcb_folders() {
        push_candidate(&mut list, p);
    }
    let dir = exe_dir();
    push_candidate(&mut list, dir.clone());
    push_candidate(&mut list, dir.join("EDCB"));
    if let Some(parent) = dir.parent() {
        push_candidate(&mut list, parent.to_path_buf());
        push_candidate(&mut list, parent.join("EDCB"));
    }
    for base in [
        "C:\\DTV\\EDCB",
        "C:\\EDCB",
        "C:\\Program Files\\EDCB",
        "C:\\Program Files (x86)\\EDCB",
        "D:\\DTV\\EDCB",
        "D:\\EDCB",
        "E:\\DTV\\EDCB",
        "E:\\EDCB",
    ] {
        push_candidate(&mut list, PathBuf::from(base));
    }
    if let Ok(home) = std::env::var("USERPROFILE") {
        push_candidate(&mut list, PathBuf::from(&home).join("EDCB"));
        push_candidate(&mut list, PathBuf::from(&home).join("DTV").join("EDCB"));
    }
    list
}

/// 実行中のEpgTimerSrv.exe / EpgTimer.exe のフォルダ (Windowsのみ)。
#[cfg(windows)]
fn process_edcb_folders() -> Vec<PathBuf> {
    crate::tray::process_image_folders(&["EpgTimerSrv.exe", "EpgTimer.exe"])
}
#[cfg(not(windows))]
fn process_edcb_folders() -> Vec<PathBuf> {
    Vec::new()
}

/// URLの /api/version がMirakurun形式で応答するか短時間で確認する。
pub fn probe_mirakurun(url: &str, timeout: Duration) -> bool {
    let Some((host, port)) = parse_host_port(url) else {
        return false;
    };
    let addrs: Vec<SocketAddr> = match (host.as_str(), port).to_socket_addrs() {
        Ok(a) => a.collect(),
        Err(_) => return false,
    };
    for addr in addrs {
        let Ok(mut stream) = TcpStream::connect_timeout(&addr, timeout) else {
            continue;
        };
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));
        let req = format!(
            "GET /api/version HTTP/1.1\r\nHost: {}:{}\r\nAccept: application/json\r\nConnection: close\r\n\r\n",
            host, port
        );
        if stream.write_all(req.as_bytes()).is_err() {
            continue;
        }
        let mut buf = [0u8; 4096];
        let mut raw = Vec::new();
        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    raw.extend_from_slice(&buf[..n]);
                    if raw.len() > 8192 {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let text = String::from_utf8_lossy(&raw);
        // Mirakurun /api/version は {"current":"x.y.z","latest":...} を返す
        if text.contains("200") && text.contains("\"current\"") {
            return true;
        }
    }
    false
}

fn parse_host_port(url: &str) -> Option<(String, u16)> {
    let rest = url.strip_prefix("http://")?;
    let authority = rest.split('/').next()?;
    match authority.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => {
            Some((h.to_string(), p.parse().ok()?))
        }
        _ if !authority.is_empty() => Some((authority.to_string(), 80)),
        _ => None,
    }
}

fn is_localhost_url(url: &str) -> bool {
    matches!(
        parse_host_port(url).map(|(h, _)| h),
        Some(h) if h == "127.0.0.1" || h.eq_ignore_ascii_case("localhost") || h == "::1"
    )
}

/// Mirakurun URLを自動検出する。
/// iniにカスタム値があればそれを尊重する (一時的に落ちていても書き換えない)。
/// 既定のlocalhost値で応答が無ければLAN内を探す。
pub fn detect_mirakurun_url(existing: &str) -> Option<String> {
    let existing = existing.trim().trim_end_matches('/');
    if !existing.is_empty() {
        if probe_mirakurun(existing, Duration::from_millis(1200)) {
            return Some(existing.to_string());
        }
        if !is_localhost_url(existing) {
            log_line(&format!(
                "自動検出: iniのMirakurun URL {} は応答しませんが、設定値を尊重します",
                existing
            ));
            return Some(existing.to_string());
        }
    }
    let local = "http://127.0.0.1:40772";
    if probe_mirakurun(local, Duration::from_millis(600)) {
        return Some(local.to_string());
    }
    scan_lan_mirakurun()
}

fn local_ipv4() -> Option<Ipv4Addr> {
    // UDP connectはパケットを送らずに経路上の自IPを決める
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(v4) => Some(v4),
        _ => None,
    }
}

fn is_private(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168)
}

/// 同一 /24 の40772番を並列に短時間探す。
fn scan_lan_mirakurun() -> Option<String> {
    let me = local_ipv4()?;
    if !is_private(me) {
        return None;
    }
    let o = me.octets();
    log_line(&format!(
        "自動検出: LAN内 {}.{}.{}.0/24 のMirakurun (40772) を探しています...",
        o[0], o[1], o[2]
    ));
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let mut handles = Vec::new();
    for host in 1u8..=254 {
        if host == o[3] {
            continue;
        }
        let ip = Ipv4Addr::new(o[0], o[1], o[2], host);
        let tx = tx.clone();
        handles.push(std::thread::spawn(move || {
            let url = format!("http://{}:40772", ip);
            if probe_mirakurun(&url, Duration::from_millis(500)) {
                let _ = tx.send(url);
            }
        }));
    }
    drop(tx);
    let found = rx.recv_timeout(Duration::from_secs(4)).ok();
    for h in handles {
        let _ = h.join();
    }
    if let Some(url) = &found {
        log_line(&format!("自動検出: Mirakurun {} が見つかりました", url));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_port_parse() {
        assert_eq!(
            parse_host_port("http://192.168.1.10:40772"),
            Some(("192.168.1.10".into(), 40772))
        );
        assert_eq!(parse_host_port("http://example"), Some(("example".into(), 80)));
        assert_eq!(parse_host_port("https://x:1"), None);
        assert!(is_localhost_url("http://127.0.0.1:40772"));
        assert!(!is_localhost_url("http://192.168.1.10:40772"));
    }

    #[test]
    fn private_ranges() {
        assert!(is_private(Ipv4Addr::new(192, 168, 1, 5)));
        assert!(is_private(Ipv4Addr::new(10, 0, 0, 5)));
        assert!(!is_private(Ipv4Addr::new(8, 8, 8, 8)));
    }
}
