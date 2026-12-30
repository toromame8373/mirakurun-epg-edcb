// mirakurun-epg-edcb: MirakurunのEPGをEDCB(EpgTimer)のEpgDataへ一括投入する。
//
// EDCBのEPGファイル (Setting/EpgData/{ONID:04X}{TSID:04X}_epg.dat) は
// 独自バイナリではなく、PAT/TOT/NIT/SDT/EIT等のSIセクションだけを
// 188バイトTSパケットで保存したものである (BonCtrl/TSOut.cpp)。
// EpgTimerSrvは起動時/再読み込み時にこれらをEpgDataCap3へ流し込んで
// 番組表DBを作る (EpgTimerSrv/EpgDBManager.cpp)。
// 本ツールはMirakurun APIのJSONから同じ形式のSIを合成して書き込む。
//
// Mirakurun APIにはTSIDが含まれないため、ONID+SID -> TSID の対応は
// EDCBのChSet5.txt (無ければ*.ChSet4.txt) から取得する。

mod detect;
mod jis_table;
#[cfg(windows)]
mod tray;

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const VERSION: &str = "1.2.0";

// ---------- ログ (コンソール + 任意でファイル) ----------
static LOG_PATH: std::sync::OnceLock<std::sync::Mutex<Option<PathBuf>>> =
    std::sync::OnceLock::new();
pub(crate) fn set_log_path(path: Option<PathBuf>) {
    let m = LOG_PATH.get_or_init(|| std::sync::Mutex::new(None));
    *m.lock().unwrap() = path;
}
pub(crate) fn log_line(msg: &str) {
    println!("{}", msg);
    if let Some(m) = LOG_PATH.get() {
        if let Some(path) = m.lock().unwrap().clone() {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let j = to_jst(now);
            let (y, mo, d) = civil_from_days(j.days);
            let line = format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02} {}\n",
                y, mo, d, j.hour, j.min, j.sec, msg
            );
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
                let _ = f.write_all(line.as_bytes());
            }
        }
    }
}
pub(crate) fn now_jst_string() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let j = to_jst(now);
    let (y, mo, d) = civil_from_days(j.days);
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", y, mo, d, j.hour, j.min, j.sec)
}

// ---------- JSON ----------
#[derive(Debug, Clone)]
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}
impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    fn as_arr(&self) -> &[Json] {
        match self {
            Json::Arr(a) => a,
            _ => &[],
        }
    }
    fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    fn as_i64(&self) -> Option<i64> {
        match self {
            Json::Num(n) => Some(*n as i64),
            _ => None,
        }
    }
    fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    b: &'a [u8],
    pos: usize,
}
impl<'a> JsonParser<'a> {
    fn parse(text: &'a str) -> Result<Json, String> {
        let mut p = JsonParser { b: text.as_bytes(), pos: 0 };
        let v = p.value()?;
        p.ws();
        if p.pos != p.b.len() {
            return Err(format!("JSON末尾に余分なデータ ({}バイト目)", p.pos));
        }
        Ok(v)
    }
    fn ws(&mut self) {
        while self.pos < self.b.len() && matches!(self.b[self.pos], b' ' | b'\t' | b'\n' | b'\r') {
            self.pos += 1;
        }
    }
    fn peek(&mut self) -> Result<u8, String> {
        self.ws();
        self.b.get(self.pos).copied().ok_or_else(|| "JSONが途中で終わっています".to_string())
    }
    fn value(&mut self) -> Result<Json, String> {
        match self.peek()? {
            b'{' => {
                self.pos += 1;
                let mut obj = Vec::new();
                if self.peek()? == b'}' {
                    self.pos += 1;
                    return Ok(Json::Obj(obj));
                }
                loop {
                    let key = match self.value()? {
                        Json::Str(s) => s,
                        _ => return Err("JSONオブジェクトのキーが文字列ではありません".into()),
                    };
                    if self.peek()? != b':' {
                        return Err("JSONに ':' がありません".into());
                    }
                    self.pos += 1;
                    let val = self.value()?;
                    obj.push((key, val));
                    match self.peek()? {
                        b',' => self.pos += 1,
                        b'}' => {
                            self.pos += 1;
                            return Ok(Json::Obj(obj));
                        }
                        c => return Err(format!("JSONオブジェクト区切りが不正: {}", c as char)),
                    }
                }
            }
            b'[' => {
                self.pos += 1;
                let mut arr = Vec::new();
                if self.peek()? == b']' {
                    self.pos += 1;
                    return Ok(Json::Arr(arr));
                }
                loop {
                    arr.push(self.value()?);
                    match self.peek()? {
                        b',' => self.pos += 1,
                        b']' => {
                            self.pos += 1;
                            return Ok(Json::Arr(arr));
                        }
                        c => return Err(format!("JSON配列区切りが不正: {}", c as char)),
                    }
                }
            }
            b'"' => Ok(Json::Str(self.string()?)),
            b't' => self.literal("true", Json::Bool(true)),
            b'f' => self.literal("false", Json::Bool(false)),
            b'n' => self.literal("null", Json::Null),
            _ => self.number(),
        }
    }
    fn literal(&mut self, lit: &str, val: Json) -> Result<Json, String> {
        if self.b[self.pos..].starts_with(lit.as_bytes()) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(format!("JSONリテラルが不正 ({}バイト目)", self.pos))
        }
    }
    fn number(&mut self) -> Result<Json, String> {
        let start = self.pos;
        while self.pos < self.b.len()
            && matches!(self.b[self.pos], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
        {
            self.pos += 1;
        }
        let s = std::str::from_utf8(&self.b[start..self.pos]).map_err(|_| "数値が不正")?;
        s.parse::<f64>().map(Json::Num).map_err(|_| format!("数値が不正: {}", s))
    }
    fn hex4(&mut self) -> Result<u32, String> {
        if self.pos + 4 > self.b.len() {
            return Err("\\u エスケープが短い".into());
        }
        let s = std::str::from_utf8(&self.b[self.pos..self.pos + 4]).map_err(|_| "\\u が不正")?;
        self.pos += 4;
        u32::from_str_radix(s, 16).map_err(|_| "\\u が不正".to_string())
    }
    fn string(&mut self) -> Result<String, String> {
        // self.b[pos] == '"'
        self.pos += 1;
        let mut out = String::new();
        loop {
            let c = *self.b.get(self.pos).ok_or("文字列が閉じていません")?;
            self.pos += 1;
            match c {
                b'"' => return Ok(out),
                b'\\' => {
                    let e = *self.b.get(self.pos).ok_or("エスケープが途中で終了")?;
                    self.pos += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000C}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let mut cp = self.hex4()?;
                            if (0xD800..0xDC00).contains(&cp) {
                                if self.b[self.pos..].starts_with(b"\\u") {
                                    self.pos += 2;
                                    let lo = self.hex4()?;
                                    if (0xDC00..0xE000).contains(&lo) {
                                        cp = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                                    } else {
                                        return Err("サロゲートペアが不正".into());
                                    }
                                } else {
                                    return Err("サロゲートペアが不正".into());
                                }
                            }
                            out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                        }
                        _ => return Err("不正なエスケープ".into()),
                    }
                }
                _ => {
                    // UTF-8の1文字分をそのまま取り込む
                    let start = self.pos - 1;
                    let mut end = self.pos;
                    while end < self.b.len() && (self.b[end] & 0xC0) == 0x80 {
                        end += 1;
                    }
                    match std::str::from_utf8(&self.b[start..end]) {
                        Ok(s) => out.push_str(s),
                        Err(_) => return Err("文字列がUTF-8ではありません".into()),
                    }
                    self.pos = end;
                }
            }
        }
    }
}

// ---------- HTTP (httpのみ、MirakurunはLAN内http前提) ----------
fn http_get(url: &str) -> Result<String, String> {
    let mut current = url.to_string();
    for _ in 0..4 {
        let rest = current
            .strip_prefix("http://")
            .ok_or_else(|| format!("http:// のURLだけ対応しています: {}", current))?;
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => {
                (h.to_string(), p.parse::<u16>().map_err(|_| "ポート番号が不正")?)
            }
            _ => (authority.to_string(), 80),
        };
        if host.is_empty() {
            return Err(format!("URLのホストが空です: {}", current));
        }
        let mut stream = TcpStream::connect((host.as_str(), port))
            .map_err(|e| format!("{}:{} へ接続できません: {}", host, port, e))?;
        stream.set_read_timeout(Some(Duration::from_secs(60))).ok();
        stream.set_write_timeout(Some(Duration::from_secs(10))).ok();
        let req = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\nConnection: close\r\nUser-Agent: mirakurun-epg-edcb/{}\r\n\r\n",
            path, authority, VERSION
        );
        stream.write_all(req.as_bytes()).map_err(|e| format!("送信失敗: {}", e))?;
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).map_err(|e| format!("受信失敗: {}", e))?;
        let split = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or("HTTP応答ヘッダが見つかりません")?;
        let head = String::from_utf8_lossy(&raw[..split]).to_string();
        let mut lines = head.lines();
        let status_line = lines.next().unwrap_or("");
        let status: u32 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| format!("HTTPステータス行が不正: {}", status_line))?;
        let mut location = None;
        let mut chunked = false;
        let mut content_length: Option<usize> = None;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
                match k.as_str() {
                    "location" => location = Some(v.to_string()),
                    "transfer-encoding" => chunked = v.to_ascii_lowercase().contains("chunked"),
                    "content-length" => content_length = v.parse().ok(),
                    _ => {}
                }
            }
        }
        if (300..400).contains(&status) {
            if let Some(loc) = location {
                current = if loc.starts_with("http://") {
                    loc
                } else if loc.starts_with('/') {
                    format!("http://{}{}", authority, loc)
                } else {
                    return Err(format!("リダイレクト先に対応していません: {}", loc));
                };
                continue;
            }
        }
        if status != 200 {
            return Err(format!("{} がHTTP {} を返しました", current, status));
        }
        let body = &raw[split + 4..];
        let body: Vec<u8> = if chunked {
            decode_chunked(body)?
        } else if let Some(n) = content_length {
            body[..n.min(body.len())].to_vec()
        } else {
            body.to_vec()
        };
        return String::from_utf8(body).map_err(|_| "応答がUTF-8ではありません".to_string());
    }
    Err("リダイレクトが多すぎます".into())
}

fn decode_chunked(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut pos = 0;
    loop {
        let line_end = data[pos..]
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or("chunked応答が壊れています")?
            + pos;
        let size_str = String::from_utf8_lossy(&data[pos..line_end]).to_string();
        let size = usize::from_str_radix(size_str.trim().split(';').next().unwrap_or(""), 16)
            .map_err(|_| "chunkサイズが不正")?;
        pos = line_end + 2;
        if size == 0 {
            break;
        }
        if pos + size > data.len() {
            return Err("chunked応答が途中で終わっています".into());
        }
        out.extend_from_slice(&data[pos..pos + size]);
        pos += size + 2; // CRLF
    }
    Ok(out)
}

// ---------- 設定ini ----------
#[derive(Debug, Clone)]
pub(crate) struct Config {
    pub(crate) mirakurun_url: String,
    pub(crate) edcb_folder: String,
    pub(crate) setting_folder: String,
    pub(crate) reload_epg: bool,
    pub(crate) edcb_host: String,
    pub(crate) edcb_port: u16,
    pub(crate) backup: bool,
    pub(crate) interval_hours: f64,
    pub(crate) fetch_on_start: bool,
    pub(crate) retry_minutes: u32,
    /// セットアップウィザード完了済みか (未完了なら常駐開始時に表示)
    pub(crate) setup_done: bool,
    pub(crate) tsid_override: HashMap<(u16, u16), u16>,
}
impl Default for Config {
    fn default() -> Self {
        Config {
            mirakurun_url: "http://127.0.0.1:40772".into(),
            edcb_folder: String::new(),
            setting_folder: String::new(),
            reload_epg: true,
            edcb_host: "127.0.0.1".into(),
            edcb_port: 4510,
            backup: true,
            interval_hours: 6.0,
            fetch_on_start: true,
            retry_minutes: 10,
            setup_done: false,
            tsid_override: HashMap::new(),
        }
    }
}

fn parse_ini(text: &str) -> Vec<(String, String, String)> {
    // (section, key, value)
    let mut section = String::new();
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            out.push((section.clone(), k.trim().to_string(), v.trim().to_string()));
        }
    }
    out
}

pub(crate) fn load_config(path: &Path) -> Result<Config, String> {
    let mut cfg = Config::default();
    if !path.exists() {
        return Ok(cfg);
    }
    let text = read_text_file(path)?;
    for (section, key, value) in parse_ini(&text) {
        if section == "tsid" {
            // キー: ONID_SID (10進 or 0x16進), 値: TSID
            let parse_num = |s: &str| -> Option<u16> {
                let s = s.trim();
                if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                    u16::from_str_radix(hex, 16).ok()
                } else {
                    s.parse().ok()
                }
            };
            if let Some((onid, sid)) = key.split_once('_') {
                if let (Some(onid), Some(sid), Some(tsid)) =
                    (parse_num(onid), parse_num(sid), parse_num(&value))
                {
                    cfg.tsid_override.insert((onid, sid), tsid);
                }
            }
            continue;
        }
        match key.to_ascii_lowercase().as_str() {
            "mirakurunurl" => cfg.mirakurun_url = value.trim_end_matches('/').to_string(),
            "edcbfolder" => cfg.edcb_folder = value,
            "settingfolder" => cfg.setting_folder = value,
            "reloadepg" => cfg.reload_epg = value != "0",
            "edcbhost" => cfg.edcb_host = value,
            "edcbport" => cfg.edcb_port = value.parse().unwrap_or(4510),
            "backup" => cfg.backup = value != "0",
            "intervalhours" => {
                cfg.interval_hours = value.parse::<f64>().unwrap_or(6.0).clamp(0.1, 168.0)
            }
            "fetchonstart" => cfg.fetch_on_start = value != "0",
            "retryminutes" => cfg.retry_minutes = value.parse().unwrap_or(10).clamp(1, 1440),
            "setupdone" => cfg.setup_done = value != "0",
            _ => {}
        }
    }
    Ok(cfg)
}


/// 設定をiniへ保存する。既存ファイルのコメントや[TSID]等は保持し、
/// [SET]の該当キーだけ書き換える (無ければ[SET]へ追加、[SET]自体が無ければ作る)。
pub(crate) fn save_config(path: &Path, cfg: &Config) -> Result<(), String> {
    let updates: Vec<(&str, String)> = vec![
        ("MirakurunUrl", cfg.mirakurun_url.clone()),
        ("EdcbFolder", cfg.edcb_folder.clone()),
        ("SettingFolder", cfg.setting_folder.clone()),
        ("ReloadEpg", if cfg.reload_epg { "1".into() } else { "0".into() }),
        ("EdcbHost", cfg.edcb_host.clone()),
        ("EdcbPort", cfg.edcb_port.to_string()),
        ("Backup", if cfg.backup { "1".into() } else { "0".into() }),
        ("IntervalHours", format!("{}", cfg.interval_hours)),
        ("FetchOnStart", if cfg.fetch_on_start { "1".into() } else { "0".into() }),
        ("RetryMinutes", cfg.retry_minutes.to_string()),
        ("SetupDone", if cfg.setup_done { "1".into() } else { "0".into() }),
    ];
    let existing = if path.exists() {
        read_text_file(path).unwrap_or_default()
    } else {
        String::new()
    };
    let mut done: Vec<bool> = vec![false; updates.len()];
    let mut out: Vec<String> = Vec::new();
    let mut section = String::new();
    let mut set_section_end: Option<usize> = None;
    for line in existing.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            if section == "set" && set_section_end.is_none() {
                set_section_end = Some(out.len());
            }
            section = t[1..t.len() - 1].trim().to_ascii_lowercase();
            out.push(line.to_string());
            continue;
        }
        if section == "set" || section.is_empty() {
            if let Some((k, _)) = t.split_once('=') {
                let k = k.trim();
                if let Some(i) = updates.iter().position(|(uk, _)| uk.eq_ignore_ascii_case(k)) {
                    if !done[i] {
                        out.push(format!("{}={}", updates[i].0, updates[i].1));
                        done[i] = true;
                        continue;
                    }
                }
            }
        }
        out.push(line.to_string());
    }
    if section == "set" && set_section_end.is_none() {
        set_section_end = Some(out.len());
    }
    let missing: Vec<String> = updates
        .iter()
        .zip(done.iter())
        .filter(|(_, d)| !**d)
        .map(|((k, v), _)| format!("{}={}", k, v))
        .collect();
    if !missing.is_empty() {
        match set_section_end {
            Some(pos) => {
                for (i, line) in missing.into_iter().enumerate() {
                    out.insert(pos + i, line);
                }
            }
            None => {
                if !out.is_empty() {
                    out.push(String::new());
                }
                out.push("[SET]".to_string());
                out.extend(missing);
            }
        }
    }
    let mut text = out.join("\r\n");
    text.push_str("\r\n");
    std::fs::write(path, text).map_err(|e| format!("{} へ書けません: {}", path.display(), e))
}

/// UTF-8 / UTF-16LE(BOM) / CP932のうち、数値フィールドが読める形で読む。
/// CP932の日本語部分は文字化けするが、タブ区切りの数値解析には影響しない。
fn read_text_file(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{} を読めません: {}", path.display(), e))?;
    Ok(decode_text_bytes(&bytes))
}
fn decode_text_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(&bytes[3..]).into_owned()
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

// ---------- 時刻 (JST固定) ----------
const JST_OFFSET_SEC: i64 = 9 * 3600;

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    // Howard Hinnant days_from_civil の逆
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

struct Jst {
    days: i64, // JST日付のUnix日数
    hour: u32,
    min: u32,
    sec: u32,
}
fn to_jst(unix_sec: i64) -> Jst {
    let t = unix_sec + JST_OFFSET_SEC;
    let days = t.div_euclid(86400);
    let sod = t.rem_euclid(86400);
    Jst { days, hour: (sod / 3600) as u32, min: ((sod % 3600) / 60) as u32, sec: (sod % 60) as u32 }
}
fn bcd2(v: u32) -> u8 {
    (((v / 10) % 10) << 4 | (v % 10)) as u8
}
/// MJD(2) + BCD時分秒(3)
fn mjd_bcd(unix_sec: i64) -> [u8; 5] {
    let j = to_jst(unix_sec);
    let mjd = (j.days + 40587) as u16;
    [ (mjd >> 8) as u8, mjd as u8, bcd2(j.hour), bcd2(j.min), bcd2(j.sec) ]
}
fn duration_bcd(sec: i64) -> [u8; 3] {
    let sec = sec.clamp(0, 99 * 3600 + 59 * 60 + 59);
    [bcd2((sec / 3600) as u32), bcd2(((sec % 3600) / 60) as u32), bcd2((sec % 60) as u32)]
}

// ---------- ARIB 8単位符号への変換 ----------
// 初期状態 (ARIB STD-B10 PSI/SI): GL=G0(JIS互換漢字1面, 2バイト),
// G1=英数, G2=平仮名, G3=片仮名, GR=G2。
// 漢字等はJIS X 0208の区点そのまま、英数はLS1(0x0E)/LS0(0x0F)で切り替える。
fn normalize_char(c: char) -> Option<String> {
    // Mirakurunが返す囲み文字・絵文字を放送表記へ寄せる
    let mapped = match c {
        '\u{1F21F}' => Some("[新]"), // 🈟
        '\u{1F262}' => Some("[再]"), // 🈢
        '\u{1F21E}' => Some("[終]"), // 🈞
        '\u{1F21D}' => Some("[手]"), // 🈝
        '\u{1F21C}' => Some("[字]"), // 🈜
        '\u{1F21B}' => Some("[双]"), // 🈛
        '\u{1F21A}' => Some("[無]"), // 🈚
        '\u{1F169}' => Some("[S]"),
        '\u{1F17F}' => Some("[P]"),
        '\u{1F17E}' => Some("[O]"),
        '\u{1F170}' => Some("[A]"),
        '\u{1F171}' => Some("[B]"),
        '\u{1F18E}' => Some("[AB]"),
        '\u{1F191}' => Some("[CL]"),
        '\u{1F192}' => Some("[COOL]"),
        '\u{1F193}' => Some("[FREE]"),
        '\u{1F194}' => Some("[ID]"),
        '\u{1F195}' => Some("[NEW]"),
        '\u{1F196}' => Some("[NG]"),
        '\u{1F197}' => Some("[OK]"),
        '\u{1F198}' => Some("[SOS]"),
        '\u{1F199}' => Some("[UP]"),
        '\u{1F19A}' => Some("[VS]"),
        '\u{1F201}' => Some("[ココ]"),
        '\u{1F202}' => Some("[サ]"),
        '\u{1F232}' => Some("[禁]"),
        '\u{1F233}' => Some("[空]"),
        '\u{1F234}' => Some("[合]"),
        '\u{1F235}' => Some("[満]"),
        '\u{1F236}' => Some("[有]"),
        '\u{1F237}' => Some("[月]"),
        '\u{1F238}' => Some("[申]"),
        '\u{1F239}' => Some("[割]"),
        '\u{1F23A}' => Some("[営]"),
        '\u{1F250}' => Some("[得]"),
        '\u{1F251}' => Some("[可]"),
        '\u{1F23B}' => Some("[配]"),
        _ => None,
    };
    if let Some(s) = mapped {
        return Some(s.to_string());
    }
    // 半角カナ -> 全角カナ
    if ('\u{FF61}'..='\u{FF9F}').contains(&c) {
        const HALF: &str = "。「」、・ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン";
        let idx = c as usize - 0xFF61;
        if idx < HALF.chars().count() {
            return Some(HALF.chars().nth(idx).unwrap().to_string());
        }
        if c == '\u{FF9E}' {
            return Some("゛".into());
        }
        if c == '\u{FF9F}' {
            return Some("゜".into());
        }
    }
    None
}

fn jis_code(c: char) -> Option<(u8, u8)> {
    let cp = c as u32;
    let table = jis_table::JIS_TABLE;
    match table.binary_search_by_key(&cp, |e| e.0) {
        Ok(i) => {
            let v = table[i].1;
            Some(((v / 100) as u8 + 0x20, (v % 100) as u8 + 0x20))
        }
        Err(_) => None,
    }
}

/// 文字列をARIB 8単位符号へ。max_bytesを超える分は文字単位で切り捨てる。
fn arib_encode(text: &str, max_bytes: usize) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut ascii_mode = false;
    let limit = max_bytes;
    let push_char = |out: &mut Vec<u8>, ascii_mode: &mut bool, c: char| -> bool {
        if c == '\n' || c == '\r' {
            if out.len() + 1 > limit {
                return false;
            }
            out.push(0x0D); // APR
            return true;
        }
        let c = if c == '\t' { ' ' } else { c };
        if (' '..='~').contains(&c) {
            // 末尾のLS0+NSZ (2バイト) の余地も含める
            let need = if *ascii_mode { 3 } else { 5 }; // (MSZ+LS1+)char+LS0+NSZ
            if out.len() + need > limit {
                return false;
            }
            if !*ascii_mode {
                out.push(0x89); // MSZ 半角
                out.push(0x0E); // LS1
                *ascii_mode = true;
            }
            out.push(c as u8);
            return true;
        }
        if let Some((ku, ten)) = jis_code(c) {
            let need = if *ascii_mode { 4 } else { 2 }; // LS0+NSZ+2
            if out.len() + need > limit {
                return false;
            }
            if *ascii_mode {
                out.push(0x0F); // LS0
                out.push(0x8A); // NSZ 全角
                *ascii_mode = false;
            }
            out.push(ku);
            out.push(ten);
            return true;
        }
        // 表現できない文字は落とす
        true
    };
    for c in text.chars() {
        if let Some(repl) = normalize_char(c) {
            let mut ok = true;
            for rc in repl.chars() {
                if !push_char(&mut out, &mut ascii_mode, rc) {
                    ok = false;
                    break;
                }
            }
            if !ok {
                break;
            }
        } else if !push_char(&mut out, &mut ascii_mode, c) {
            break;
        }
    }
    if ascii_mode {
        out.push(0x0F);
        out.push(0x8A);
    }
    out.truncate(max_bytes);
    out
}

// ---------- SIセクション生成 ----------
fn crc32_mpeg(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= (b as u32) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 { (crc << 1) ^ 0x04C1_1DB7 } else { crc << 1 };
        }
    }
    crc
}

/// section_syntax_indicator=1 のセクションを組み立てる (CRC付き)
fn section(table_id: u8, body_after_length: &[u8]) -> Vec<u8> {
    let section_length = body_after_length.len() + 4;
    assert!(section_length <= 4093, "section too long");
    let mut s = vec![
        table_id,
        0xB0 | ((section_length >> 8) as u8 & 0x0F),
        section_length as u8,
    ];
    s.extend_from_slice(body_after_length);
    let crc = crc32_mpeg(&s);
    s.extend_from_slice(&crc.to_be_bytes());
    s
}
/// section_syntax_indicator=0 (TDT/TOT) 用
fn section_no_syntax(table_id: u8, body_after_length: &[u8], with_crc: bool) -> Vec<u8> {
    let section_length = body_after_length.len() + if with_crc { 4 } else { 0 };
    let mut s = vec![
        table_id,
        0x30 | ((section_length >> 8) as u8 & 0x0F),
        section_length as u8,
    ];
    s.extend_from_slice(body_after_length);
    if with_crc {
        let crc = crc32_mpeg(&s);
        s.extend_from_slice(&crc.to_be_bytes());
    }
    s
}

fn descriptor(tag: u8, body: &[u8]) -> Vec<u8> {
    assert!(body.len() <= 255);
    let mut d = vec![tag, body.len() as u8];
    d.extend_from_slice(body);
    d
}

#[derive(Debug, Clone)]
struct Service {
    onid: u16,
    tsid: u16,
    sid: u16,
    name: String,
    service_type: u8,
    remote_control_key_id: Option<u8>,
    network_name: String,
    partial: bool,
}

#[derive(Debug, Clone)]
struct Program {
    event_id: u16,
    start_at_ms: i64,
    duration_ms: i64,
    is_free: bool,
    name: String,
    description: String,
    genres: Vec<(u8, u8, u8, u8)>,
    video: Option<(u8, u8)>, // stream_content, component_type
    audios: Vec<Audio>,
    extended: Vec<(String, String)>,
}
#[derive(Debug, Clone)]
struct Audio {
    component_type: u8,
    component_tag: u8,
    is_main: bool,
    sampling_rate: i64,
    langs: Vec<String>,
}

fn short_event_descriptor(name: &str, text: &str) -> Vec<u8> {
    let name_b = arib_encode(name, 255 - 5);
    let text_b = arib_encode(text, 255 - 5 - name_b.len());
    let mut body = b"jpn".to_vec();
    body.push(name_b.len() as u8);
    body.extend_from_slice(&name_b);
    body.push(text_b.len() as u8);
    body.extend_from_slice(&text_b);
    descriptor(0x4D, &body)
}

fn extended_event_descriptors(items: &[(String, String)]) -> Vec<Vec<u8>> {
    // 項目を (項目名, 項目記述) の断片列へ。1記述子あたり255バイト以内。
    #[derive(Clone)]
    struct Frag {
        desc: Vec<u8>,
        item: Vec<u8>,
    }
    let mut frags: Vec<Frag> = Vec::new();
    for (desc, item) in items {
        // 項目記述は複数断片に分ける。2断片目以降は項目名を空にする
        // (EDCBのAddExtEventは同種の断片を連結してから復号する)。
        let mut rest = item.as_str();
        let mut first = true;
        loop {
            let desc_b = if first { arib_encode(desc, 200) } else { Vec::new() };
            let cap = 240usize.saturating_sub(desc_b.len());
            let chunk = arib_encode(rest, cap);
            // 消費した文字数を概算する: エンコード結果から逆算できないため、
            // 文字を少しずつ食わせて同じバイト列になる範囲を探す。
            let consumed = consumed_chars(rest, &chunk);
            frags.push(Frag { desc: desc_b, item: chunk });
            first = false;
            if consumed >= rest.chars().count() {
                break;
            }
            rest = &rest[rest.char_indices().nth(consumed).map(|(i, _)| i).unwrap_or(rest.len())..];
            if rest.is_empty() {
                break;
            }
        }
    }
    // 断片を記述子へ詰める
    let mut descs: Vec<Vec<u8>> = Vec::new();
    let mut cur_items: Vec<u8> = Vec::new();
    for frag in frags {
        let frag_len = 2 + frag.desc.len() + frag.item.len();
        // 記述子本体: 番号1+言語3+length_of_items1+items+text_length1 <= 255
        if !cur_items.is_empty() && cur_items.len() + frag_len > 255 - 6 {
            descs.push(std::mem::take(&mut cur_items));
        }
        cur_items.push(frag.desc.len() as u8);
        cur_items.extend_from_slice(&frag.desc);
        cur_items.push(frag.item.len() as u8);
        cur_items.extend_from_slice(&frag.item);
    }
    if !cur_items.is_empty() {
        descs.push(cur_items);
    }
    let last = descs.len().saturating_sub(1).min(15) as u8;
    descs
        .into_iter()
        .take(16)
        .enumerate()
        .map(|(i, items)| {
            let mut body = vec![((i as u8) << 4) | last];
            body.extend_from_slice(b"jpn");
            body.push(items.len() as u8);
            body.extend_from_slice(&items);
            body.push(0); // text_length
            descriptor(0x4E, &body)
        })
        .collect()
}

/// arib_encode(text, cap) が消費した文字数 (切り捨て位置) を求める
fn consumed_chars(text: &str, encoded: &[u8]) -> usize {
    // 文字を1つずつ増やしてエンコードし、目標バイト列と一致する最大を探す。
    // 末尾のLS0/NSZは比較から除く。
    let target: &[u8] = if encoded.ends_with(&[0x0F, 0x8A]) {
        &encoded[..encoded.len() - 2]
    } else {
        encoded
    };
    let total = text.chars().count();
    let mut best = 0;
    for n in 1..=total {
        let prefix: String = text.chars().take(n).collect();
        let enc = arib_encode(&prefix, usize::MAX / 2);
        let enc_cmp: &[u8] = if enc.ends_with(&[0x0F, 0x8A]) { &enc[..enc.len() - 2] } else { &enc };
        if enc_cmp.len() > target.len() {
            break;
        }
        if target.starts_with(enc_cmp) {
            best = n;
        } else {
            break;
        }
    }
    if best == 0 && total > 0 {
        // 先頭文字が表現不能等で進まない場合は1文字進める
        1
    } else {
        best
    }
}

fn content_descriptor(genres: &[(u8, u8, u8, u8)]) -> Option<Vec<u8>> {
    if genres.is_empty() {
        return None;
    }
    let mut body = Vec::new();
    for (lv1, lv2, un1, un2) in genres.iter().take(32) {
        body.push((lv1 << 4) | (lv2 & 0x0F));
        body.push((un1 << 4) | (un2 & 0x0F));
    }
    Some(descriptor(0x54, &body))
}

fn component_descriptor(video: (u8, u8)) -> Vec<u8> {
    let mut body = vec![0xF0 | (video.0 & 0x0F), video.1, 0x00];
    body.extend_from_slice(b"jpn");
    descriptor(0x50, &body)
}

fn audio_component_descriptor(audio: &Audio) -> Vec<u8> {
    let sampling = match audio.sampling_rate {
        16000 => 1,
        22050 => 2,
        24000 => 3,
        32000 => 5,
        44100 => 6,
        48000 => 7,
        _ => 7,
    };
    let multi = audio.langs.len() >= 2;
    let mut body = vec![
        0xF2, // reserved + stream_content=2 (音声)
        audio.component_type,
        audio.component_tag,
        0x0F, // stream_type: AAC
        0xFF, // simulcast_group_tag
        ((multi as u8) << 7)
            | ((audio.is_main as u8) << 6)
            | (2 << 4) // quality_indicator
            | (sampling << 1)
            | 1,
    ];
    let lang0 = audio.langs.first().map(|s| s.as_str()).unwrap_or("jpn");
    body.extend_from_slice(lang_bytes(lang0).as_slice());
    if multi {
        body.extend_from_slice(lang_bytes(&audio.langs[1]).as_slice());
    }
    descriptor(0xC4, &body)
}
fn lang_bytes(lang: &str) -> [u8; 3] {
    let b = lang.as_bytes();
    [
        *b.first().unwrap_or(&b'j'),
        *b.get(1).unwrap_or(&b'p'),
        *b.get(2).unwrap_or(&b'n'),
    ]
}

fn event_entry(p: &Program, descriptors: &[u8]) -> Vec<u8> {
    let mut e = Vec::new();
    e.extend_from_slice(&p.event_id.to_be_bytes());
    e.extend_from_slice(&mjd_bcd(p.start_at_ms / 1000));
    e.extend_from_slice(&duration_bcd(p.duration_ms / 1000));
    let desc_len = descriptors.len();
    e.push((desc_len >> 8) as u8 & 0x0F | if p.is_free { 0 } else { 0x10 });
    e.push(desc_len as u8);
    e.extend_from_slice(descriptors);
    e
}

fn basic_descriptors(p: &Program) -> Vec<u8> {
    let mut d = short_event_descriptor(&p.name, &p.description);
    if let Some(c) = content_descriptor(&p.genres) {
        d.extend_from_slice(&c);
    }
    if let Some(v) = p.video {
        d.extend_from_slice(&component_descriptor(v));
    }
    for a in &p.audios {
        d.extend_from_slice(&audio_component_descriptor(a));
    }
    d
}
fn extended_descriptors(p: &Program) -> Vec<u8> {
    let mut d = Vec::new();
    for desc in extended_event_descriptors(&p.extended) {
        d.extend_from_slice(&desc);
    }
    d
}

// ---------- TS合成 ----------
struct Packetizer {
    out: Vec<u8>,
    cc: HashMap<u16, u8>,
}
impl Packetizer {
    fn new() -> Self {
        Packetizer { out: Vec::new(), cc: HashMap::new() }
    }
    fn push_section(&mut self, pid: u16, section: &[u8]) {
        let mut offset = 0;
        let mut first = true;
        while first || offset < section.len() {
            let cc = {
                let e = self.cc.entry(pid).or_insert(0);
                let v = *e;
                *e = (*e + 1) & 0x0F;
                v
            };
            let mut pkt = [0xFFu8; 188];
            pkt[0] = 0x47;
            pkt[1] = ((if first { 0x40 } else { 0 }) | ((pid >> 8) as u8 & 0x1F)) as u8;
            pkt[2] = pid as u8;
            pkt[3] = 0x10 | cc;
            let mut pos = 4;
            if first {
                pkt[pos] = 0; // pointer_field
                pos += 1;
            }
            let n = (188 - pos).min(section.len() - offset);
            pkt[pos..pos + n].copy_from_slice(&section[offset..offset + n]);
            offset += n;
            first = false;
            self.out.extend_from_slice(&pkt);
        }
    }
}

fn pat_section(tsid: u16, services: &[&Service]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&tsid.to_be_bytes());
    body.push(0xC1); // version 0, current_next=1
    body.push(0); // section_number
    body.push(0); // last_section_number
    // NIT
    body.extend_from_slice(&0u16.to_be_bytes());
    body.extend_from_slice(&[0xE0, 0x10]);
    for (i, s) in services.iter().enumerate() {
        body.extend_from_slice(&s.sid.to_be_bytes());
        let pmt_pid = 0x0100 + i as u16;
        body.push(0xE0 | ((pmt_pid >> 8) as u8 & 0x1F));
        body.push(pmt_pid as u8);
    }
    section(0x00, &body)
}

fn tot_section(now_sec: i64) -> Vec<u8> {
    let mut body = mjd_bcd(now_sec).to_vec();
    body.extend_from_slice(&[0xF0, 0x00]); // descriptors_loop_length=0
    section_no_syntax(0x73, &body, true)
}

fn nit_section(onid: u16, tsid: u16, services: &[&Service]) -> Vec<u8> {
    let mut network_descs = Vec::new();
    if let Some(name) = services.iter().map(|s| s.network_name.as_str()).find(|n| !n.is_empty()) {
        network_descs.extend_from_slice(&descriptor(0x40, &arib_encode(name, 255)));
    }
    let mut ts_descs = Vec::new();
    // service_list_descriptor
    let mut list_body = Vec::new();
    for s in services {
        list_body.extend_from_slice(&s.sid.to_be_bytes());
        list_body.push(s.service_type);
    }
    for chunk in list_body.chunks(255 - 2) {
        // 3バイト単位を崩さない
        let n = chunk.len() / 3 * 3;
        if n > 0 {
            ts_descs.extend_from_slice(&descriptor(0x41, &chunk[..n]));
        }
    }
    // ts_information_descriptor (リモコンキーID)
    if let Some(rc) = services.iter().filter_map(|s| s.remote_control_key_id).next() {
        let ts_name = services.first().map(|s| s.name.as_str()).unwrap_or("");
        let name_b = arib_encode(ts_name, 63);
        let mut body = vec![rc, ((name_b.len() as u8) << 2)];
        body.extend_from_slice(&name_b);
        ts_descs.extend_from_slice(&descriptor(0xCD, &body));
    }
    // partial_reception_descriptor
    let partial: Vec<u16> = services.iter().filter(|s| s.partial).map(|s| s.sid).collect();
    if !partial.is_empty() {
        let mut body = Vec::new();
        for sid in partial {
            body.extend_from_slice(&sid.to_be_bytes());
        }
        ts_descs.extend_from_slice(&descriptor(0xFB, &body));
    }

    let mut body = Vec::new();
    body.extend_from_slice(&onid.to_be_bytes()); // network_id (近似)
    body.push(0xC1);
    body.push(0);
    body.push(0);
    body.push(0xF0 | ((network_descs.len() >> 8) as u8 & 0x0F));
    body.push(network_descs.len() as u8);
    body.extend_from_slice(&network_descs);
    let ts_loop_len = 6 + ts_descs.len();
    body.push(0xF0 | ((ts_loop_len >> 8) as u8 & 0x0F));
    body.push(ts_loop_len as u8);
    body.extend_from_slice(&tsid.to_be_bytes());
    body.extend_from_slice(&onid.to_be_bytes());
    body.push(0xF0 | ((ts_descs.len() >> 8) as u8 & 0x0F));
    body.push(ts_descs.len() as u8);
    body.extend_from_slice(&ts_descs);
    section(0x40, &body)
}

fn sdt_section(onid: u16, tsid: u16, services: &[&Service]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&tsid.to_be_bytes());
    body.push(0xC1);
    body.push(0);
    body.push(0);
    body.extend_from_slice(&onid.to_be_bytes());
    body.push(0xFF);
    for s in services {
        body.extend_from_slice(&s.sid.to_be_bytes());
        let name_b = arib_encode(&s.name, 200);
        let mut desc_body = vec![s.service_type, 0];
        desc_body.push(name_b.len() as u8);
        desc_body.extend_from_slice(&name_b);
        let desc = descriptor(0x48, &desc_body);
        body.push(0xFC); // EIT schedule/p-f あり
        body.push(0x80 | ((desc.len() >> 8) as u8 & 0x0F)); // running_status=4
        body.push(desc.len() as u8);
        body.extend_from_slice(&desc);
    }
    section(0x42, &body)
}

struct EitStats {
    dropped_events: usize,
}

/// EIT[schedule] (基本 0x50+day / 拡張 0x58+day) と EIT[p/f] 0x4E を生成する
fn eit_sections(
    svc: &Service,
    programs: &[Program],
    now_sec: i64,
    stats: &mut EitStats,
) -> Vec<Vec<u8>> {
    let today_days = to_jst(now_sec).days;
    // (day_offset, segment) -> Vec<event entry bytes>
    let mut basic: BTreeMap<(i64, u32), Vec<Vec<u8>>> = BTreeMap::new();
    let mut extended: BTreeMap<(i64, u32), Vec<Vec<u8>>> = BTreeMap::new();
    let mut max_day: i64 = -1;
    let mut max_day_ext: i64 = -1;
    for p in programs {
        let start_sec = p.start_at_ms / 1000;
        let j = to_jst(start_sec);
        let day = j.days - today_days;
        if day < 0 || day > 7 {
            stats.dropped_events += 1;
            continue;
        }
        if start_sec + p.duration_ms / 1000 <= now_sec - 3600 {
            stats.dropped_events += 1;
            continue;
        }
        let segment = j.hour / 3;
        basic.entry((day, segment)).or_default().push(event_entry(p, &basic_descriptors(p)));
        max_day = max_day.max(day);
        if !p.extended.is_empty() {
            extended
                .entry((day, segment))
                .or_default()
                .push(event_entry(p, &extended_descriptors(p)));
            max_day_ext = max_day_ext.max(day);
        }
    }

    let mut sections = Vec::new();
    let build = |table_base: u8,
                 max_day: i64,
                 map: &BTreeMap<(i64, u32), Vec<Vec<u8>>>,
                 sections: &mut Vec<Vec<u8>>,
                 stats: &mut EitStats| {
        if max_day < 0 {
            return;
        }
        let last_table_id = table_base + max_day as u8;
        for day in 0..=max_day {
            let table_id = table_base + day as u8;
            // セグメントごとにセクションへ詰める
            let mut day_sections: Vec<(u8, Vec<u8>)> = Vec::new(); // (section_number, body events)
            let mut segment_last: [u8; 8] = [0; 8];
            for segment in 0..8u32 {
                let entries = map.get(&(day, segment)).cloned().unwrap_or_default();
                let mut packed: Vec<Vec<u8>> = Vec::new();
                let mut cur: Vec<u8> = Vec::new();
                for e in entries {
                    // セクション全体 <= 4096。ヘッダ14+CRC4
                    if !cur.is_empty() && cur.len() + e.len() > 4096 - 18 {
                        packed.push(std::mem::take(&mut cur));
                    }
                    if e.len() > 4096 - 18 {
                        stats.dropped_events += 1;
                        continue;
                    }
                    cur.extend_from_slice(&e);
                }
                if !cur.is_empty() || packed.is_empty() {
                    packed.push(cur);
                }
                if packed.len() > 8 {
                    // セグメントあたり8セクションまで
                    stats.dropped_events += packed.len() - 8;
                    packed.truncate(8);
                }
                segment_last[segment as usize] = (segment as u8) * 8 + (packed.len() as u8 - 1);
                for (i, events) in packed.into_iter().enumerate() {
                    day_sections.push(((segment as u8) * 8 + i as u8, events));
                }
            }
            let last_section_number = day_sections.last().map(|(n, _)| *n).unwrap_or(0);
            for (section_number, events) in day_sections {
                let mut body = Vec::new();
                body.extend_from_slice(&svc.sid.to_be_bytes());
                body.push(0xC1);
                body.push(section_number);
                body.push(last_section_number);
                body.extend_from_slice(&svc.tsid.to_be_bytes());
                body.extend_from_slice(&svc.onid.to_be_bytes());
                body.push(segment_last[(section_number / 8) as usize]);
                body.push(last_table_id);
                body.extend_from_slice(&events);
                sections.push(section(table_id, &body));
            }
        }
    };
    build(0x50, max_day, &basic, &mut sections, stats);
    build(0x58, max_day_ext, &extended, &mut sections, stats);

    // EIT[p/f actual] 現在/次
    let now_ms = now_sec * 1000;
    let mut sorted: Vec<&Program> = programs.iter().collect();
    sorted.sort_by_key(|p| p.start_at_ms);
    let present = sorted
        .iter()
        .find(|p| p.start_at_ms <= now_ms && now_ms < p.start_at_ms + p.duration_ms)
        .copied();
    let following = sorted.iter().find(|p| p.start_at_ms > now_ms).copied();
    for (idx, prog) in [present, following].iter().enumerate() {
        let mut body = Vec::new();
        body.extend_from_slice(&svc.sid.to_be_bytes());
        body.push(0xC1);
        body.push(idx as u8);
        body.push(1);
        body.extend_from_slice(&svc.tsid.to_be_bytes());
        body.extend_from_slice(&svc.onid.to_be_bytes());
        body.push(1); // segment_last_section_number
        body.push(0x4E); // last_table_id
        if let Some(p) = prog {
            let mut descs = basic_descriptors(p);
            descs.extend_from_slice(&extended_descriptors(p));
            if descs.len() <= 4095 {
                body.extend_from_slice(&event_entry(p, &descs));
            }
        }
        sections.push(section(0x4E, &body));
    }
    sections
}

fn build_ts(
    onid: u16,
    tsid: u16,
    services: &[&Service],
    programs_by_sid: &HashMap<u16, Vec<Program>>,
    now_sec: i64,
    stats: &mut EitStats,
) -> Vec<u8> {
    let mut pk = Packetizer::new();
    pk.push_section(0x0000, &pat_section(tsid, services));
    pk.push_section(0x0014, &tot_section(now_sec));
    pk.push_section(0x0010, &nit_section(onid, tsid, services));
    pk.push_section(0x0011, &sdt_section(onid, tsid, services));
    for svc in services {
        let empty = Vec::new();
        let programs = programs_by_sid.get(&svc.sid).unwrap_or(&empty);
        for sec in eit_sections(svc, programs, now_sec, stats) {
            pk.push_section(0x0012, &sec);
        }
    }
    // 末尾にもPAT/TOTを置く (読み取り側の時刻確定を助ける)
    pk.push_section(0x0000, &pat_section(tsid, services));
    pk.push_section(0x0014, &tot_section(now_sec));
    pk.out
}

// ---------- Mirakurun JSON取り込み ----------
struct MirakurunService {
    onid: u16,
    sid: u16,
    name: String,
    service_type: u8,
    remote_control_key_id: Option<u8>,
}
fn parse_services(json: &Json) -> Vec<MirakurunService> {
    let mut out = Vec::new();
    for s in json.as_arr() {
        let (Some(onid), Some(sid)) = (
            s.get("networkId").and_then(|v| v.as_i64()),
            s.get("serviceId").and_then(|v| v.as_i64()),
        ) else {
            continue;
        };
        out.push(MirakurunService {
            onid: onid as u16,
            sid: sid as u16,
            name: s.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            service_type: s.get("type").and_then(|v| v.as_i64()).unwrap_or(1) as u8,
            remote_control_key_id: s
                .get("remoteControlKeyId")
                .and_then(|v| v.as_i64())
                .map(|v| v as u8),
        });
    }
    out
}

fn parse_programs(json: &Json) -> HashMap<(u16, u16), Vec<Program>> {
    let mut out: HashMap<(u16, u16), Vec<Program>> = HashMap::new();
    for p in json.as_arr() {
        let (Some(onid), Some(sid), Some(event_id), Some(start_at), Some(duration)) = (
            p.get("networkId").and_then(|v| v.as_i64()),
            p.get("serviceId").and_then(|v| v.as_i64()),
            p.get("eventId").and_then(|v| v.as_i64()),
            p.get("startAt").and_then(|v| v.as_i64()),
            p.get("duration").and_then(|v| v.as_i64()),
        ) else {
            continue;
        };
        if duration <= 0 {
            continue;
        }
        let genres = p
            .get("genres")
            .map(|g| {
                g.as_arr()
                    .iter()
                    .map(|g| {
                        (
                            g.get("lv1").and_then(|v| v.as_i64()).unwrap_or(0) as u8,
                            g.get("lv2").and_then(|v| v.as_i64()).unwrap_or(0) as u8,
                            g.get("un1").and_then(|v| v.as_i64()).unwrap_or(0) as u8,
                            g.get("un2").and_then(|v| v.as_i64()).unwrap_or(0) as u8,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let video = p.get("video").and_then(|v| {
            let sc = v.get("streamContent").and_then(|x| x.as_i64())?;
            let ct = v.get("componentType").and_then(|x| x.as_i64())?;
            Some((sc as u8, ct as u8))
        });
        let audios = p
            .get("audios")
            .map(|a| {
                a.as_arr()
                    .iter()
                    .map(|a| Audio {
                        component_type: a
                            .get("componentType")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(3) as u8,
                        component_tag: a
                            .get("componentTag")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0x10) as u8,
                        is_main: a.get("isMain").and_then(|v| v.as_bool()).unwrap_or(true),
                        sampling_rate: a
                            .get("samplingRate")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(48000),
                        langs: a
                            .get("langs")
                            .map(|l| {
                                l.as_arr()
                                    .iter()
                                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut extended: Vec<(String, String)> = Vec::new();
        if let Some(Json::Obj(map)) = p.get("extended") {
            for (k, v) in map {
                if let Some(text) = v.as_str() {
                    extended.push((k.clone(), text.to_string()));
                }
            }
        }
        out.entry((onid as u16, sid as u16)).or_default().push(Program {
            event_id: event_id as u16,
            start_at_ms: start_at,
            duration_ms: duration,
            is_free: p.get("isFree").and_then(|v| v.as_bool()).unwrap_or(true),
            name: p.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            description: p
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            genres,
            video,
            audios,
            extended,
        });
    }
    for list in out.values_mut() {
        list.sort_by_key(|p| (p.start_at_ms, p.event_id));
        // 同一event_idの重複は後のものを残す (EDCB側はevent_idで管理する)
        let mut seen: HashMap<u16, usize> = HashMap::new();
        let mut dedup: Vec<Program> = Vec::new();
        for p in list.drain(..) {
            if let Some(&i) = seen.get(&p.event_id) {
                dedup[i] = p;
            } else {
                seen.insert(p.event_id, dedup.len());
                dedup.push(p);
            }
        }
        dedup.sort_by_key(|p| (p.start_at_ms, p.event_id));
        *list = dedup;
    }
    out
}

// ---------- ChSet5/ChSet4 ----------
#[derive(Debug, Clone)]
struct ChSetEntry {
    onid: u16,
    tsid: u16,
    sid: u16,
    service_type: u8,
    partial: bool,
    network_name: String,
    service_name: String,
}
fn parse_chset5(text: &str) -> Vec<ChSetEntry> {
    let mut out = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 8 {
            continue;
        }
        let num = |i: usize| f.get(i).and_then(|s| s.trim().parse::<i64>().ok());
        if let (Some(onid), Some(tsid), Some(sid)) = (num(2), num(3), num(4)) {
            out.push(ChSetEntry {
                onid: onid as u16,
                tsid: tsid as u16,
                sid: sid as u16,
                service_type: num(5).unwrap_or(1) as u8,
                partial: num(6).unwrap_or(0) != 0,
                network_name: f[1].to_string(),
                service_name: f[0].to_string(),
            });
        }
    }
    out
}
fn parse_chset4(text: &str) -> Vec<ChSetEntry> {
    let mut out = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 11 {
            continue;
        }
        let num = |i: usize| f.get(i).and_then(|s| s.trim().parse::<i64>().ok());
        if let (Some(onid), Some(tsid), Some(sid)) = (num(5), num(6), num(7)) {
            out.push(ChSetEntry {
                onid: onid as u16,
                tsid: tsid as u16,
                sid: sid as u16,
                service_type: num(8).unwrap_or(1) as u8,
                partial: num(9).unwrap_or(0) != 0,
                network_name: f[2].to_string(),
                service_name: f[1].to_string(),
            });
        }
    }
    out
}
fn load_chset(setting_folder: &Path) -> Vec<ChSetEntry> {
    let mut entries = Vec::new();
    let chset5 = setting_folder.join("ChSet5.txt");
    if let Ok(text) = read_text_file(&chset5) {
        entries.extend(parse_chset5(&text));
    }
    if entries.is_empty() {
        if let Ok(dir) = std::fs::read_dir(setting_folder) {
            for e in dir.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.ends_with(".ChSet4.txt") {
                    if let Ok(text) = read_text_file(&e.path()) {
                        entries.extend(parse_chset4(&text));
                    }
                }
            }
        }
    }
    entries
}

fn resolve_setting_folder(cfg: &Config) -> Result<PathBuf, String> {
    if !cfg.setting_folder.is_empty() {
        return Ok(PathBuf::from(&cfg.setting_folder));
    }
    if cfg.edcb_folder.is_empty() {
        return Err(
            "iniのEdcbFolder (EpgTimerSrv.exeのあるフォルダ) が未設定です".into(),
        );
    }
    let edcb = PathBuf::from(&cfg.edcb_folder);
    // Common.ini の DataSavePath を尊重する
    let common_ini = edcb.join("Common.ini");
    if let Ok(text) = read_text_file(&common_ini) {
        for (section, key, value) in parse_ini(&text) {
            if section == "set" && key.eq_ignore_ascii_case("DataSavePath") && !value.is_empty() {
                return Ok(PathBuf::from(value));
            }
        }
    }
    Ok(edcb.join("Setting"))
}

// ---------- EDCB CtrlCmd: EPG再読み込み ----------
fn send_reload_epg(host: &str, port: u16) -> Result<(), String> {
    let mut stream = TcpStream::connect((host, port))
        .map_err(|e| format!("EpgTimerSrv ({}:{}) へ接続できません: {}", host, port, e))?;
    stream.set_read_timeout(Some(Duration::from_secs(30))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(10))).ok();
    // CMD2_EPG_SRV_RELOAD_EPG = 2, ヘッダは param DWORD + data size DWORD (LE)
    let mut req = Vec::new();
    req.extend_from_slice(&2u32.to_le_bytes());
    req.extend_from_slice(&0u32.to_le_bytes());
    stream.write_all(&req).map_err(|e| format!("送信失敗: {}", e))?;
    let mut head = [0u8; 8];
    stream
        .read_exact(&mut head)
        .map_err(|e| format!("応答受信失敗: {}", e))?;
    let param = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    let data_size = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
    if data_size > 0 && data_size < 16 * 1024 * 1024 {
        let mut rest = vec![0u8; data_size];
        let _ = stream.read_exact(&mut rest);
    }
    if param == 1 {
        // CMD_SUCCESS
        Ok(())
    } else {
        Err(format!("EpgTimerSrvがエラーを返しました (code={})", param))
    }
}

// ---------- メイン ----------
#[derive(Clone)]
pub(crate) struct Args {
    pub(crate) tray: bool,
    pub(crate) setup: bool,
    pub(crate) config: Option<PathBuf>,
    pub(crate) dry_run: bool,
    pub(crate) from_files: Option<PathBuf>,
    pub(crate) out_dir: Option<PathBuf>,
    pub(crate) chset_dir: Option<PathBuf>,
    pub(crate) now_sec: Option<i64>,
    pub(crate) no_reload: bool,
}
fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        tray: false,
        setup: false,
        config: None,
        dry_run: false,
        from_files: None,
        out_dir: None,
        chset_dir: None,
        now_sec: None,
        no_reload: false,
    };
    let raw: Vec<String> = std::env::args().skip(1).collect();
    // 引数なし = タスクトレイ常駐。CLI系オプションがあれば1回だけ実行。
    if raw.is_empty() {
        args.tray = true;
    }
    let mut it = raw.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--tray" => args.tray = true,
            "--setup" => {
                args.tray = true;
                args.setup = true;
            }
            "--once" => args.tray = false,
            "--config" => args.config = it.next().map(PathBuf::from),
            "--dry-run" => args.dry_run = true,
            "--from-files" => args.from_files = it.next().map(PathBuf::from),
            "--out-dir" => args.out_dir = it.next().map(PathBuf::from),
            "--chset-dir" => args.chset_dir = it.next().map(PathBuf::from),
            "--now" => {
                args.now_sec = it.next().and_then(|s| s.parse().ok());
            }
            "--no-reload" => args.no_reload = true,
            "--help" | "-h" => {
                println!(
                    "mirakurun-epg-edcb v{}\n\
                     MirakurunのEPGをEDCB(EpgTimer)の番組表へ一括投入します。\n\n\
                     使い方:\n\
                     \x20 mirakurun-epg-edcb.exe            タスクトレイに常駐 (右クリックで設定・取得)\n\
                     \x20 mirakurun-epg-edcb.exe --setup    セットアップウィザードを表示して常駐\n\
                     \x20 mirakurun-epg-edcb.exe --once     1回だけ取得して終了\n\
                     \x20 mirakurun-epg-edcb.exe --dry-run  取得と生成だけして書き込まない\n\
                     設定はトレイメニューの「設定」か、exeと同じフォルダの mirakurun-epg-edcb.ini で行えます。",
                    VERSION
                );
                std::process::exit(0);
            }
            other => return Err(format!("不明な引数: {}", other)),
        }
    }
    Ok(args)
}

pub(crate) fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub(crate) fn run_once(args: &Args) -> Result<String, String> {
    let config_path = args
        .config
        .clone()
        .unwrap_or_else(|| exe_dir().join("mirakurun-epg-edcb.ini"));
    let cfg = load_config(&config_path)?;
    let now_sec = args.now_sec.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    });

    // 1. Mirakurunから取得
    let (services_json, programs_json) = if let Some(dir) = &args.from_files {
        (
            read_text_file(&dir.join("services.json"))?,
            read_text_file(&dir.join("programs.json"))?,
        )
    } else {
        log_line(&format!("Mirakurun {} から取得中...", cfg.mirakurun_url));
        (
            http_get(&format!("{}/api/services", cfg.mirakurun_url))?,
            http_get(&format!("{}/api/programs", cfg.mirakurun_url))?,
        )
    };
    let mira_services = parse_services(&JsonParser::parse(&services_json)?);
    let programs_map = parse_programs(&JsonParser::parse(&programs_json)?);
    let total_programs: usize = programs_map.values().map(|v| v.len()).sum();
    log_line(&format!(
        "Mirakurun: サービス{}件, 番組{}件",
        mira_services.len(),
        total_programs
    ));

    // 2. TSID対応付け
    let setting_folder = if let Some(dir) = &args.chset_dir {
        dir.clone()
    } else {
        resolve_setting_folder(&cfg)?
    };
    let chset = load_chset(&setting_folder);
    if chset.is_empty() && cfg.tsid_override.is_empty() {
        return Err(format!(
            "{} にChSet5.txtが見つかりません。EDCBでチャンネルスキャン済みか、iniのEdcbFolder/SettingFolderを確認してください",
            setting_folder.display()
        ));
    }
    let chset_map: HashMap<(u16, u16), &ChSetEntry> =
        chset.iter().map(|e| ((e.onid, e.sid), e)).collect();

    // サービス一覧を確定 (Mirakurun ∪ 番組のあるサービス)
    let mut service_keys: Vec<(u16, u16)> = mira_services.iter().map(|s| (s.onid, s.sid)).collect();
    for key in programs_map.keys() {
        if !service_keys.contains(key) {
            service_keys.push(*key);
        }
    }
    service_keys.sort();
    service_keys.dedup();

    let mira_map: HashMap<(u16, u16), &MirakurunService> =
        mira_services.iter().map(|s| ((s.onid, s.sid), s)).collect();

    let mut services: Vec<Service> = Vec::new();
    let mut unmatched: Vec<String> = Vec::new();
    for (onid, sid) in service_keys {
        let mira = mira_map.get(&(onid, sid)).copied();
        let ch = chset_map.get(&(onid, sid)).copied();
        let tsid = cfg
            .tsid_override
            .get(&(onid, sid))
            .copied()
            .or_else(|| ch.map(|c| c.tsid));
        let Some(tsid) = tsid else {
            unmatched.push(format!(
                "ONID={} SID={} {}",
                onid,
                sid,
                mira.map(|m| m.name.as_str()).unwrap_or("")
            ));
            continue;
        };
        let name = mira
            .map(|m| m.name.clone())
            .filter(|n| !n.is_empty())
            .or_else(|| ch.map(|c| c.service_name.clone()))
            .unwrap_or_default();
        services.push(Service {
            onid,
            tsid,
            sid,
            name,
            service_type: mira
                .map(|m| m.service_type)
                .or_else(|| ch.map(|c| c.service_type))
                .unwrap_or(1),
            remote_control_key_id: mira.and_then(|m| m.remote_control_key_id),
            network_name: ch.map(|c| c.network_name.clone()).unwrap_or_default(),
            partial: ch.map(|c| c.partial).unwrap_or(false),
        });
    }
    if !unmatched.is_empty() {
        log_line(&format!(
            "警告: ChSet5に無いためTSID不明で除外したサービス{}件 (EDCB側でチャンネルスキャンするか、iniの[TSID]で指定してください)",
            unmatched.len()
        ));
        for u in unmatched.iter().take(20) {
            log_line(&format!("  {}", u));
        }
    }
    if services.is_empty() {
        return Err("投入できるサービスがありません".into());
    }

    // 3. TSごとに合成
    let mut by_ts: BTreeMap<(u16, u16), Vec<&Service>> = BTreeMap::new();
    for s in &services {
        by_ts.entry((s.onid, s.tsid)).or_default().push(s);
    }
    let epg_data_dir = args
        .out_dir
        .clone()
        .unwrap_or_else(|| setting_folder.join("EpgData"));

    let mut files: Vec<(String, Vec<u8>, usize)> = Vec::new();
    let mut stats = EitStats { dropped_events: 0 };
    for ((onid, tsid), svcs) in &by_ts {
        let mut programs_by_sid: HashMap<u16, Vec<Program>> = HashMap::new();
        let mut count = 0;
        for s in svcs {
            if let Some(list) = programs_map.get(&(s.onid, s.sid)) {
                count += list.len();
                programs_by_sid.insert(s.sid, list.clone());
            }
        }
        let ts = build_ts(*onid, *tsid, svcs, &programs_by_sid, now_sec, &mut stats);
        files.push((format!("{:04X}{:04X}_epg.dat", onid, tsid), ts, count));
    }
    log_line(&format!(
        "生成: {}ファイル (サービス{}件), 期間外等で除外した番組{}件",
        files.len(),
        services.len(),
        stats.dropped_events
    ));
    for (name, data, count) in &files {
        log_line(&format!("  {} ({}バイト, 番組{}件)", name, data.len(), count));
    }

    if args.dry_run {
        log_line("--dry-run のため書き込みません");
        return Ok(format!(
            "dry-run: サービス{}件 番組{}件 {}ファイル生成",
            services.len(),
            total_programs,
            files.len()
        ));
    }

    // 4. バックアップして書き込み
    std::fs::create_dir_all(&epg_data_dir)
        .map_err(|e| format!("{} を作れません: {}", epg_data_dir.display(), e))?;
    if cfg.backup {
        let j = to_jst(now_sec);
        let (y, m, d) = civil_from_days(j.days);
        let backup_dir = epg_data_dir.join(format!(
            "backup-{:04}{:02}{:02}-{:02}{:02}{:02}",
            y, m, d, j.hour, j.min, j.sec
        ));
        let mut backed = 0;
        for (name, _, _) in &files {
            let src = epg_data_dir.join(name);
            if src.exists() {
                std::fs::create_dir_all(&backup_dir)
                    .map_err(|e| format!("バックアップフォルダを作れません: {}", e))?;
                std::fs::copy(&src, backup_dir.join(name))
                    .map_err(|e| format!("バックアップ失敗 {}: {}", name, e))?;
                backed += 1;
            }
        }
        if backed > 0 {
            log_line(&format!("既存EPGファイル{}件を {} へバックアップしました", backed, backup_dir.display()));
        }
    }
    let mut written = 0;
    for (name, data, _) in &files {
        let dest = epg_data_dir.join(name);
        // EDCBのEPG取得中は {name}.tmp が存在し、完了時に上書きされる。
        // その場合は競合を避けてこのTSを飛ばす。
        let edcb_tmp = epg_data_dir.join(format!("{}.tmp", name));
        if edcb_tmp.exists() {
            log_line(&format!(
                "警告: {} はEDCBのEPG取得中のようなので飛ばします",
                name
            ));
            continue;
        }
        let tmp = epg_data_dir.join(format!("{}.mirakurun.tmp", name));
        std::fs::write(&tmp, data).map_err(|e| format!("{} へ書けません: {}", tmp.display(), e))?;
        // 同一フォルダ内renameで置き換える (読み取り側が中途半端な内容を見ない)
        std::fs::rename(&tmp, &dest)
            .map_err(|e| format!("{} への置き換え失敗: {}", dest.display(), e))?;
        written += 1;
    }
    log_line(&format!("{} へ{}ファイル書き込みました", epg_data_dir.display(), written));

    // 5. EpgTimerSrvへ再読み込み通知
    if cfg.reload_epg && !args.no_reload && args.out_dir.is_none() {
        match send_reload_epg(&cfg.edcb_host, cfg.edcb_port) {
            Ok(()) => log_line(&format!("EpgTimerSrvへEPG再読み込みを通知しました")),
            Err(e) => log_line(&format!(
                "警告: {} (ファイルは書き込み済みです。EpgTimerで「EPG再読み込み」を押すか、EpgTimerSrv再起動で反映されます)",
                e
            )),
        }
    }
    Ok(format!(
        "成功: サービス{}件 番組{}件 {}ファイル書き込み",
        services.len(),
        total_programs,
        written
    ))
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("エラー: {}", e);
            std::process::exit(1);
        }
    };
    if args.tray {
        #[cfg(windows)]
        {
            if let Err(e) = tray::run_tray(args) {
                eprintln!("エラー: {}", e);
                std::process::exit(1);
            }
            return;
        }
        #[cfg(not(windows))]
        {
            eprintln!("タスクトレイ常駐はWindows版のみです。--once で1回だけ実行してください");
            std::process::exit(1);
        }
    }
    println!("mirakurun-epg-edcb v{}", VERSION);
    match run_once(&args) {
        Ok(summary) => println!("{}", summary),
        Err(e) => {
            eprintln!("エラー: {}", e);
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_parse() {
        let v = JsonParser::parse(r#"[{"a":1,"b":"x\u30c6\ud83d\ude00","c":[true,null]}]"#).unwrap();
        assert_eq!(v.as_arr()[0].get("a").unwrap().as_i64(), Some(1));
        assert_eq!(v.as_arr()[0].get("b").unwrap().as_str(), Some("xテ😀"));
    }

    #[test]
    fn arib_roundtrip_kanji_ascii() {
        // 「漢」= JIS 20-34 (0x34,0x41), ASCIIはLS1/LS0で挟む
        let enc = arib_encode("漢A", 100);
        assert_eq!(enc, vec![0x34, 0x41, 0x89, 0x0E, b'A', 0x0F, 0x8A]);
        // 切り捨てで2バイト文字を割らない
        let enc = arib_encode("漢字漢字", 5);
        assert_eq!(enc.len(), 4);
    }

    #[test]
    fn crc_and_section() {
        let s = section(0x42, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
        assert_eq!(crc32_mpeg(&s), 0);
    }

    #[test]
    fn mjd_known_date() {
        // 2026-12-30 08:00 JST = 1798585200, MJD 61404
        let b = mjd_bcd(1798585200);
        assert_eq!(u16::from_be_bytes([b[0], b[1]]), 61404);
        assert_eq!(&b[2..], &[0x08, 0x00, 0x00]);
    }

    #[test]
    fn chset5_parse() {
        let e = parse_chset5("局名\tネット名\t32724\t32724\t1024\t1\t0\t1\t1\n");
        assert_eq!(e.len(), 1);
        assert_eq!((e[0].onid, e[0].tsid, e[0].sid), (32724, 32724, 1024));
    }

    #[test]
    fn chunked_decode() {
        assert_eq!(decode_chunked(b"4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n").unwrap(), b"Wikipedia");
    }
}
