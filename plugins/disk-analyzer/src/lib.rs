//! Disk & Space Analyzer Trailmix plugin (`no_std`, zero dependencies).
//!
//! Exports:
//! * `alloc(len) -> ptr`: room for incoming JSON messages from the host.
//! * `on_command(ptr, len) -> i64`: returns `(reply_ptr << 32) | reply_len` JSON actions.
//! * `on_columns(ptr, len) -> i64`: returns `{"values":[...]}` for the `Space Share` column.
//! * `on_theme(ptr, len)`: logs theme updates via `host.log`.
//!
//! Imports `host.log(ptr, len)` and `host.stat_size(ptr, len) -> i64` (requires `fs_stats`).
#![no_std]

use core::panic::PanicInfo;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

#[link(wasm_import_module = "host")]
unsafe extern "C" {
    #[link_name = "log"]
    fn host_log(ptr: *const u8, len: i32);
    #[link_name = "stat_size"]
    fn host_stat_size(ptr: *const u8, len: i32) -> i64;
}

const HEAP: usize = 256 * 1024;
const MAX_PATH: usize = 4096;
const MAX_COLUMN_PATHS: usize = 200;

static mut HEAP_BUF: [u8; HEAP] = [0; HEAP];
static mut HEAP_AT: usize = 0;
static mut REPLY: [u8; 32 * 1024] = [0; 32 * 1024];
static mut PATH_BUF: [u8; MAX_PATH] = [0; MAX_PATH];
static mut SIZES: [i64; MAX_COLUMN_PATHS] = [0; MAX_COLUMN_PATHS];

#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: i32) -> i32 {
    let len = len.max(0) as usize;
    if len > HEAP {
        return -1;
    }
    unsafe {
        if HEAP_AT.saturating_add(len) > HEAP {
            HEAP_AT = 0;
        }
        let p = core::ptr::addr_of_mut!(HEAP_BUF).cast::<u8>().add(HEAP_AT);
        HEAP_AT += len;
        p as i32
    }
}

fn input<'a>(ptr: i32, len: i32) -> &'a [u8] {
    unsafe { core::slice::from_raw_parts(ptr as *const u8, len.max(0) as usize) }
}

/// Extracts the raw value of `"key":"..."` (preserving JSON escapes).
fn field<'a>(json: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let mut pat = [0u8; 32];
    let k = key.as_bytes();
    pat[0] = b'"';
    pat[1..=k.len()].copy_from_slice(k);
    pat[k.len() + 1] = b'"';
    pat[k.len() + 2] = b':';
    pat[k.len() + 3] = b'"';
    let pat = &pat[..k.len() + 4];
    let start = json.windows(pat.len()).position(|w| w == pat)? + pat.len();
    let mut end = start;
    while end < json.len() && json[end] != b'"' {
        end += if json[end] == b'\\' { 2 } else { 1 };
    }
    json.get(start..end)
}

/// Finds the slice inside `"key":[...]`.
fn array_slice<'a>(json: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let mut pat = [0u8; 32];
    let k = key.as_bytes();
    pat[0] = b'"';
    pat[1..=k.len()].copy_from_slice(k);
    pat[k.len() + 1] = b'"';
    pat[k.len() + 2] = b':';
    pat[k.len() + 3] = b'[';
    let pat = &pat[..k.len() + 4];
    let start = json.windows(pat.len()).position(|w| w == pat)? + pat.len();
    let mut i = start;
    let mut in_str = false;
    while i < json.len() {
        let b = json[i];
        if in_str {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
        } else if b == b'"' {
            in_str = true;
        } else if b == b']' {
            return Some(&json[start..i]);
        }
        i += 1;
    }
    None
}

/// Iterates over raw JSON string elements in an array slice.
fn for_each_string<'a>(arr: &'a [u8], mut f: impl FnMut(&'a [u8])) {
    let mut i = 0;
    while i < arr.len() {
        while i < arr.len() && arr[i] != b'"' {
            i += 1;
        }
        if i >= arr.len() {
            break;
        }
        let start = i + 1;
        i = start;
        while i < arr.len() && arr[i] != b'"' {
            i += if arr[i] == b'\\' { 2 } else { 1 };
        }
        if i <= arr.len() {
            f(&arr[start..i]);
        }
        i += 1;
    }
}

fn hex_nibble(b: u8) -> Option<u32> {
    match b {
        b'0'..=b'9' => Some((b - b'0') as u32),
        b'a'..=b'f' => Some((b - b'a' + 10) as u32),
        b'A'..=b'F' => Some((b - b'A' + 10) as u32),
        _ => None,
    }
}

/// Unescapes standard JSON string escapes (`\\`, `\"`, `\/`, `\b`, `\f`, `\n`, `\r`, `\t`,
/// and `\uXXXX`) into `out`, returning the written length.
fn unescape(raw: &[u8], out: &mut [u8]) -> usize {
    let mut r = 0;
    let mut w = 0;
    while r < raw.len() && w < out.len() {
        if raw[r] == b'\\' && r + 1 < raw.len() {
            match raw[r + 1] {
                b'\\' | b'"' | b'/' => {
                    out[w] = raw[r + 1];
                    r += 2;
                    w += 1;
                    continue;
                }
                b'b' => {
                    out[w] = 0x08;
                    r += 2;
                    w += 1;
                    continue;
                }
                b'f' => {
                    out[w] = 0x0C;
                    r += 2;
                    w += 1;
                    continue;
                }
                b'n' => {
                    out[w] = b'\n';
                    r += 2;
                    w += 1;
                    continue;
                }
                b'r' => {
                    out[w] = b'\r';
                    r += 2;
                    w += 1;
                    continue;
                }
                b't' => {
                    out[w] = b'\t';
                    r += 2;
                    w += 1;
                    continue;
                }
                b'u' if r + 5 < raw.len() => {
                    if let (Some(h0), Some(h1), Some(h2), Some(h3)) = (
                        hex_nibble(raw[r + 2]),
                        hex_nibble(raw[r + 3]),
                        hex_nibble(raw[r + 4]),
                        hex_nibble(raw[r + 5]),
                    ) {
                        let cp = (h0 << 12) | (h1 << 8) | (h2 << 4) | h3;
                        if let Some(ch) = char::from_u32(cp) {
                            let mut tmp = [0u8; 4];
                            let s = ch.encode_utf8(&mut tmp).as_bytes();
                            if w + s.len() <= out.len() {
                                out[w..w + s.len()].copy_from_slice(s);
                                w += s.len();
                            }
                            r += 6;
                            continue;
                        }
                    }
                }
                _ => {}
            }
        }
        out[w] = raw[r];
        r += 1;
        w += 1;
    }
    w
}

fn stat_raw(raw_json_str: &[u8]) -> i64 {
    unsafe {
        let buf = &mut *core::ptr::addr_of_mut!(PATH_BUF);
        let len = unescape(raw_json_str, buf);
        if len == 0 {
            return -1;
        }
        host_stat_size(buf.as_ptr(), len as i32)
    }
}

struct Out {
    at: usize,
    overflow: bool,
}

impl Out {
    fn put(&mut self, bytes: &[u8]) {
        unsafe {
            let buf = &mut *core::ptr::addr_of_mut!(REPLY);
            let avail = buf.len().saturating_sub(self.at);
            if bytes.len() > avail {
                self.overflow = true;
                return;
            }
            buf[self.at..self.at + bytes.len()].copy_from_slice(bytes);
            self.at += bytes.len();
        }
    }

    fn put_u64(&mut self, mut n: u64) {
        if n == 0 {
            self.put(b"0");
            return;
        }
        let mut tmp = [0u8; 20];
        let mut i = 0;
        while n > 0 {
            tmp[i] = b'0' + (n % 10) as u8;
            n /= 10;
            i += 1;
        }
        while i > 0 {
            i -= 1;
            self.put(&tmp[i..i + 1]);
        }
    }

    fn put_size(&mut self, bytes: u64) {
        const UNITS: [&[u8]; 4] = [b" KiB", b" MiB", b" GiB", b" TiB"];
        if bytes < 1024 {
            self.put_u64(bytes);
            self.put(b" B");
            return;
        }
        let mut unit = 0usize;
        let mut scaled = bytes * 10 / 1024;
        while scaled >= 10240 && unit + 1 < UNITS.len() {
            scaled /= 1024;
            unit += 1;
        }
        self.put_u64(scaled / 10);
        self.put(b".");
        self.put_u64(scaled % 10);
        self.put(UNITS[unit]);
    }

    fn put_percent(&mut self, part: u64, total: u64) {
        if total == 0 {
            self.put(b"0.0%");
            return;
        }
        let tenths = part.saturating_mul(1000) / total;
        self.put_u64(tenths / 10);
        self.put(b".");
        self.put_u64(tenths % 10);
        self.put(b"%");
    }

    fn finish(self) -> i64 {
        if self.overflow {
            const ERR: &[u8] =
                br#"{"actions":[{"type":"notify","text":"Output too large to display"}]}"#;
            unsafe {
                let buf = &mut *core::ptr::addr_of_mut!(REPLY);
                buf[..ERR.len()].copy_from_slice(ERR);
            }
            let ptr = core::ptr::addr_of!(REPLY) as usize as i64;
            return (ptr << 32) | ERR.len() as i64;
        }
        let ptr = core::ptr::addr_of!(REPLY) as usize as i64;
        (ptr << 32) | self.at as i64
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn on_command(ptr: i32, len: i32) -> i64 {
    let req = input(ptr, len);
    match field(req, "command") {
        Some(b"disk-analyzer.analyze_folder") => {
            let cwd = field(req, "cwd").unwrap_or(b"");
            let mut o = Out {
                at: 0,
                overflow: false,
            };
            o.put(b"{\"actions\":[{\"type\":\"open_disk_analyzer\",\"path\":\"");
            o.put(cwd);
            o.put(b"\"}]}");
            o.finish()
        }
        Some(b"disk-analyzer.analyze_selection") => {
            let cwd = field(req, "cwd").unwrap_or(b"");
            let mut count: usize = 0;
            let mut total: u64 = 0;
            if let Some(arr) = array_slice(req, "selection") {
                for_each_string(arr, |item| {
                    if count < MAX_COLUMN_PATHS {
                        let s = stat_raw(item);
                        let sz = if s > 0 { s as u64 } else { 0 };
                        unsafe {
                            SIZES[count] = sz as i64;
                        }
                        total = total.saturating_add(sz);
                        count += 1;
                    }
                });
            }
            let mut o = Out {
                at: 0,
                overflow: false,
            };
            o.put(b"{\"actions\":[{\"type\":\"open_ui\",\"title\":\"Selection Space Breakdown\",\"subtitle\":\"");
            o.put(cwd);
            o.put(b"\",\"body\":[{\"kind\":\"row\",\"gap\":8,\"children\":[{\"kind\":\"text\",\"text\":\"");
            o.put_u64(count as u64);
            o.put(b" selected item(s) - total ");
            o.put_size(total);
            o.put(b"\",\"mono\":true},{\"kind\":\"button\",\"label\":\"Analyze Full Folder\",\"action\":\"analyze_folder\",\"primary\":true}]},{\"kind\":\"divider\"}");

            if let Some(arr) = array_slice(req, "selection") {
                let mut idx: usize = 0;
                for_each_string(arr, |item| {
                    if idx >= count || idx >= 32 {
                        return;
                    }
                    let sz = unsafe { SIZES[idx].max(0) as u64 };
                    let permille = if total > 0 {
                        (sz.saturating_mul(1000) / total).min(1000)
                    } else {
                        0
                    };
                    // Extract basename after last `/` or `\\` (escaped as `\\\\` in JSON).
                    let mut name_start = 0usize;
                    let mut j = 0usize;
                    while j < item.len() {
                        if item[j] == b'/' {
                            name_start = j + 1;
                        } else if item[j] == b'\\' && j + 1 < item.len() && item[j + 1] == b'\\' {
                            name_start = j + 2;
                            j += 1;
                        }
                        j += 1;
                    }
                    let name = &item[name_start..];
                    o.put(b",{\"kind\":\"row\",\"gap\":8,\"children\":[{\"kind\":\"text\",\"text\":\"");
                    o.put(if name.is_empty() { item } else { name });
                    o.put(b"\"},{\"kind\":\"bar\",\"permille\":");
                    o.put_u64(permille);
                    o.put(b",\"color_index\":");
                    o.put_u64((idx % 6) as u64);
                    o.put(b"},{\"kind\":\"text\",\"text\":\"");
                    o.put_percent(sz, total);
                    o.put(b"  ");
                    o.put_size(sz);
                    o.put(b"\",\"mono\":true,\"muted\":true}]}");
                    idx += 1;
                });
            }
            o.put(b"]}]}");
            o.finish()
        }
        _ => 0,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn on_columns(ptr: i32, len: i32) -> i64 {
    let req = input(ptr, len);
    let mut n = 0usize;
    let mut total: u64 = 0;
    unsafe {
        let sizes = &mut *core::ptr::addr_of_mut!(SIZES);
        if let Some(arr) = array_slice(req, "paths") {
            for_each_string(arr, |item| {
                if n >= MAX_COLUMN_PATHS {
                    return;
                }
                let s = stat_raw(item);
                sizes[n] = s;
                if s > 0 {
                    total = total.saturating_add(s as u64);
                }
                n += 1;
            });
        }
        let mut o = Out {
            at: 0,
            overflow: false,
        };
        o.put(b"{\"values\":[");
        for (i, &s) in sizes[..n].iter().enumerate() {
            if i > 0 {
                o.put(b",");
            }
            if s < 0 || total == 0 {
                o.put(b"\"--\"");
            } else {
                o.put(b"\"");
                o.put_percent(s as u64, total);
                o.put(b" (");
                o.put_size(s as u64);
                o.put(b")\"");
            }
        }
        o.put(b"]}");
        o.finish()
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn on_theme(ptr: i32, len: i32) {
    let msg = input(ptr, len);
    unsafe { host_log(msg.as_ptr(), msg.len() as i32) }
}
