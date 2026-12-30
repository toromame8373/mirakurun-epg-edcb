// 設定の自動検出: EDCBフォルダとMirakurun URL。
// - EDCB: EpgTimerSrvプロセスの実行パス、よくある配置場所、
//   Common.ini / Setting\ChSet5.txt の存在で判定する。
// - Mirakurun: ini既存値 -> BonDriver_Mirakurunのini (SERVER_HOST/SERVER_PORT)
//   -> 127.0.0.1 -> LAN内 (/24) の40772番を短時間探し、
//   /api/version がMirakurun形式で応答するものを選ぶ。出所も返す。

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

/// Mirakurun検出結果。出所と接続可否を画面・ログに出せるようにする。
#[derive(Debug, Clone)]
pub struct MirakurunDetect {
    pub url: Option<String>,
    /// 例: "BonDriver設定から取得 (C:\\DTV\\BonDriver_Mirakurun.ini)"
    pub source: String,
    pub responded: bool,
    pub version: Option<String>,
}

/// URLの /api/version がMirakurun形式で応答するか短時間で確認する。
pub fn probe_mirakurun(url: &str, timeout: Duration) -> bool {
    probe_mirakurun_version(url, timeout).is_some()
}

/// 応答すればMirakurunのバージョン文字列を返す (接続テスト表示用)。
pub fn probe_mirakurun_version(url: &str, timeout: Duration) -> Option<String> {
    let (host, port) = parse_host_port(url)?;
    let addrs: Vec<SocketAddr> = match (host.as_str(), port).to_socket_addrs() {
        Ok(a) => a.collect(),
        Err(_) => return None,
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
        if text.contains("200") {
            if let Some(v) = extract_json_string(&text, "current") {
                return Some(v);
            }
        }
    }
    None
}

fn extract_json_string(text: &str, key: &str) -> Option<String> {
    let pat = format!("\"{}\"", key);
    let start = text.find(&pat)? + pat.len();
    let rest = text[start..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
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

/// URL入力の正規化: スキーム省略・末尾スラッシュ・全角コロン等を吸収する。
pub fn normalize_url(input: &str) -> String {
    let mut s = input.trim().replace('：', ":").replace('／', "/");
    if s.is_empty() {
        return s;
    }
    if !s.contains("://") {
        s = format!("http://{}", s);
    }
    s.trim_end_matches('/').to_string()
}

fn is_localhost_url(url: &str) -> bool {
    matches!(
        parse_host_port(url).map(|(h, _)| h),
        Some(h) if h == "127.0.0.1" || h.eq_ignore_ascii_case("localhost") || h == "::1"
    )
}

/// Mirakurun URLを自動検出する。出所・接続可否・バージョン付き。
/// 順序: 現在の設定 (応答すれば) -> BonDriver_Mirakurun ini -> 127.0.0.1 -> LAN内スキャン。
/// どれも応答しなくても、BonDriver設定や現在のカスタム設定があれば候補として返す
/// (一時的に落ちているだけの可能性があり、画面で確認・変更できるため)。
pub fn detect_mirakurun(existing: &str, edcb_folder: Option<&Path>) -> MirakurunDetect {
    let existing = existing.trim().trim_end_matches('/');
    if !existing.is_empty() && !is_localhost_url(existing) {
        if let Some(v) = probe_mirakurun_version(existing, Duration::from_millis(1200)) {
            log_line(&format!("自動検出: 現在の設定 {} が応答しました (Mirakurun {})", existing, v));
            return MirakurunDetect {
                url: Some(existing.to_string()),
                source: "現在の設定".into(),
                responded: true,
                version: Some(v),
            };
        }
        log_line(&format!("自動検出: 現在の設定 {} は応答しません。他の候補を探します", existing));
    }
    let candidates = bondriver_candidates(edcb_folder);
    for (url, source) in &candidates {
        if let Some(v) = probe_mirakurun_version(url, Duration::from_millis(1500)) {
            log_line(&format!("自動検出: {} が応答しました (Mirakurun {})", url, v));
            return MirakurunDetect {
                url: Some(url.clone()),
                source: source.clone(),
                responded: true,
                version: Some(v),
            };
        }
        log_line(&format!("自動検出: BonDriver設定の {} は応答しません", url));
    }
    let local = "http://127.0.0.1:40772";
    if let Some(v) = probe_mirakurun_version(local, Duration::from_millis(600)) {
        log_line(&format!("自動検出: このPCのMirakurun {} が応答しました ({})", local, v));
        return MirakurunDetect {
            url: Some(local.to_string()),
            source: "このPC (127.0.0.1) で検出".into(),
            responded: true,
            version: Some(v),
        };
    }
    if let Some(url) = scan_lan_mirakurun() {
        let version = probe_mirakurun_version(&url, Duration::from_millis(1200));
        return MirakurunDetect {
            url: Some(url),
            source: "LAN内スキャンで検出".into(),
            responded: true,
            version,
        };
    }
    // 応答なし。候補だけでも返す。現在のカスタム設定があればそちらを優先し、
    // BonDriver候補はログに残す (勝手に書き換えない)。
    if !existing.is_empty() && !is_localhost_url(existing) {
        if let Some((url, source)) = candidates.first() {
            log_line(&format!("自動検出: BonDriver候補 {} ({}) も応答しません。現在の設定を提示します", url, source));
        }
        return MirakurunDetect {
            url: Some(existing.to_string()),
            source: "現在の設定 (応答なし)".into(),
            responded: false,
            version: None,
        };
    }
    if let Some((url, source)) = candidates.into_iter().next() {
        log_line(&format!("自動検出: 応答するMirakurunは見つかりませんでした。候補 {} ({}) を提示します", url, source));
        return MirakurunDetect { url: Some(url), source, responded: false, version: None };
    }
    log_line("自動検出: Mirakurunが見つかりませんでした");
    MirakurunDetect { url: None, source: "見つかりませんでした".into(), responded: false, version: None }
}


// ---------- BonDriver_Mirakurun ini ----------
/// BonDriver_Mirakurun.ini の中身からMirakurun URLを作る。
/// 形式: SERVER_HOST="192.168.1.10" / SERVER_PORT=40772 (引用符あり/なし両対応)。
pub fn parse_bondriver_ini(text: &str) -> Option<String> {
    let mut host: Option<String> = None;
    let mut port: Option<u16> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let key = k.trim().to_ascii_uppercase();
        // 行末コメントは引用符の外の ; 以降だけ落とす (単純化: 値に;は入らない前提)
        let mut val = v.trim().to_string();
        if !val.starts_with('"') {
            if let Some(i) = val.find(';') {
                val.truncate(i);
                val = val.trim().to_string();
            }
        }
        let val = val.trim_matches('"').trim().trim_matches('\'').trim().to_string();
        match key.as_str() {
            "SERVER_HOST" | "MIRAKURUN_HOST" | "HOST" | "SERVER" | "SERVER_ADDRESS" | "ADDRESS" => {
                if host.is_none() && !val.is_empty() {
                    host = Some(val);
                }
            }
            "SERVER_PORT" | "MIRAKURUN_PORT" | "PORT" => {
                if port.is_none() {
                    port = val.parse().ok();
                }
            }
            _ => {}
        }
    }
    let host = host?;
    // hostにスキームやパスやポートが混ざっていても拾う
    let host = host
        .strip_prefix("http://")
        .or_else(|| host.strip_prefix("https://"))
        .unwrap_or(&host)
        .split('/')
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    if host.is_empty() {
        return None;
    }
    if let Some((h, p)) = host.rsplit_once(':') {
        if !h.is_empty() && p.chars().all(|c| c.is_ascii_digit()) {
            return Some(format!("http://{}:{}", h, p));
        }
    }
    Some(format!("http://{}:{}", host, port.unwrap_or(40772)))
}

fn read_ini_text(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    // UTF-8 / CP932混在でもASCIIのキー・値は読める (lossyで十分)
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// BonDriver_Mirakurun*.ini を探すフォルダ候補。
/// EDCBフォルダ周辺、exe周辺、TVTest実行フォルダ、よくある配置場所。
fn bondriver_search_dirs(edcb_folder: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut push = |d: PathBuf| {
        if d.is_dir() && !dirs.contains(&d) {
            dirs.push(d);
        }
    };
    let mut push_with_subs = |base: PathBuf| {
        push(base.clone());
        push(base.join("BonDriver"));
        push(base.join("TVTest"));
        push(base.join("EDCB"));
        if let Some(parent) = base.parent() {
            push(parent.to_path_buf());
            push(parent.join("BonDriver"));
            push(parent.join("TVTest"));
        }
    };
    if let Some(edcb) = edcb_folder {
        if !edcb.as_os_str().is_empty() {
            push_with_subs(edcb.to_path_buf());
        }
    }
    for f in detect_edcb_folders() {
        push_with_subs(f);
    }
    push_with_subs(exe_dir());
    for p in tvtest_folders() {
        push_with_subs(p);
    }
    for base in [
        "C:\\DTV", "C:\\DTV\\TVTest", "C:\\TVTest", "C:\\EDCB",
        "D:\\DTV", "D:\\DTV\\TVTest", "D:\\TVTest", "E:\\DTV", "E:\\TVTest",
    ] {
        push(PathBuf::from(base));
        push(PathBuf::from(base).join("BonDriver"));
    }
    if let Ok(home) = std::env::var("USERPROFILE") {
        push(PathBuf::from(&home).join("DTV"));
        push(PathBuf::from(&home).join("TVTest"));
    }
    dirs
}

#[cfg(windows)]
fn tvtest_folders() -> Vec<PathBuf> {
    crate::tray::process_image_folders(&["TVTest.exe"])
}
#[cfg(not(windows))]
fn tvtest_folders() -> Vec<PathBuf> {
    Vec::new()
}

/// BonDriver_Mirakurunのiniから得た候補 (URL, 出所表示) を優先順に返す。
pub fn bondriver_candidates(edcb_folder: Option<&Path>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for dir in bondriver_search_dirs(edcb_folder) {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut names: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .map(|n| {
                        let n = n.to_string_lossy().to_ascii_lowercase();
                        n.starts_with("bondriver_mirakurun") && n.ends_with(".ini")
                    })
                    .unwrap_or(false)
            })
            .collect();
        names.sort();
        for path in names {
            let Some(text) = read_ini_text(&path) else { continue };
            let Some(url) = parse_bondriver_ini(&text) else {
                log_line(&format!(
                    "自動検出: {} にSERVER_HOSTが無いため候補にしません",
                    path.display()
                ));
                continue;
            };
            if out.iter().any(|(u, _)| u == &url) {
                continue;
            }
            log_line(&format!(
                "自動検出: BonDriver設定 {} から {} を取得",
                path.display(),
                url
            ));
            out.push((
                url,
                format!("BonDriver設定から取得 ({})", path.display()),
            ));
        }
    }
    out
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
    fn bondriver_ini_parse() {
        assert_eq!(
            parse_bondriver_ini("[SET]\nSERVER_HOST=\"192.168.1.10\"\nSERVER_PORT=40772\n"),
            Some("http://192.168.1.10:40772".into())
        );
        assert_eq!(
            parse_bondriver_ini("SERVER_HOST=mirakurun.example.local ; comment\n"),
            Some("http://mirakurun.example.local:40772".into())
        );
        assert_eq!(
            parse_bondriver_ini("SERVER_HOST=\"http://192.168.1.10:1234/\"\nSERVER_PORT=40772\n"),
            Some("http://192.168.1.10:1234".into())
        );
        assert_eq!(parse_bondriver_ini("DECODE_B25=1\n"), None);
    }

    #[test]
    fn url_normalize() {
        assert_eq!(normalize_url("192.168.1.10:40772"), "http://192.168.1.10:40772");
        assert_eq!(normalize_url("http://mirakurun.example.local:40772/"), "http://mirakurun.example.local:40772");
        assert_eq!(normalize_url("  "), "");
    }

    #[test]
    fn bondriver_candidates_from_edcb_folder() {
        let dir = std::env::temp_dir().join(format!("bondriver-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("EpgTimerSrv.exe"), b"").unwrap();
        std::fs::write(
            dir.join("BonDriver_Mirakurun.ini"),
            "[SET]\nSERVER_HOST=\"192.168.1.10\"\nSERVER_PORT=40772\n",
        )
        .unwrap();
        let cands = bondriver_candidates(Some(&dir));
        assert!(cands.iter().any(|(u, src)| u == "http://192.168.1.10:40772"
            && src.contains("BonDriver設定から取得")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn private_ranges() {
        assert!(is_private(Ipv4Addr::new(192, 168, 1, 5)));
        assert!(is_private(Ipv4Addr::new(10, 0, 0, 5)));
        assert!(!is_private(Ipv4Addr::new(8, 8, 8, 8)));
    }
}
