//! A tiny Trailmix plugin written in Rust with no dependencies. It shows the whole ABI:
//!
//! * `alloc(len)`: the host asks for room to write a message.
//! * `on_command(ptr, len) -> i64`: gets a JSON request, returns `(reply_ptr << 32) | reply_len`
//!   where the reply is JSON like `{"actions":[{"type":"notify","text":"hi"}]}`.
//! * `on_theme(ptr, len)`: optional; gets the theme as JSON whenever it changes.
//! * `host.log(ptr, len)`: the only function the host offers.
#![no_std]

use core::panic::PanicInfo;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    // A trap: the host drops this instance and starts a fresh one next time.
    core::arch::wasm32::unreachable()
}

#[link(wasm_import_module = "host")]
unsafe extern "C" {
    #[link_name = "log"]
    fn host_log(ptr: *const u8, len: i32);
}

const HEAP: usize = 16 * 1024;
static mut HEAP_BUF: [u8; HEAP] = [0; HEAP];
static mut HEAP_AT: usize = 0;
static mut REPLY: [u8; 2048] = [0; 2048];

#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: i32) -> i32 {
    let len = len.max(0) as usize;
    if len > HEAP {
        return -1;
    }
    // Messages are consumed at once, so wrapping around is safe.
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
    unsafe { core::slice::from_raw_parts(ptr as *const u8, len as usize) }
}

/// The raw text of `"key":"..."` (escapes left as they are, so it can be echoed into JSON).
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
}

fn reply(kind: &str, prefix: &str, raw: &[u8]) -> i64 {
    let mut o = Out {
        at: 0,
        overflow: false,
    };
    o.put(b"{\"actions\":[{\"type\":\"");
    o.put(kind.as_bytes());
    o.put(b"\",\"text\":\"");
    o.put(prefix.as_bytes());
    o.put(raw);
    o.put(b"\"}]}");
    if o.overflow {
        const ERR: &[u8] = br#"{"actions":[{"type":"notify","text":"Output too large to display"}]}"#;
        unsafe {
            let buf = &mut *core::ptr::addr_of_mut!(REPLY);
            buf[..ERR.len()].copy_from_slice(ERR);
        }
        let ptr = core::ptr::addr_of!(REPLY) as usize as i64;
        return (ptr << 32) | ERR.len() as i64;
    }
    let ptr = core::ptr::addr_of!(REPLY) as usize as i64;
    (ptr << 32) | o.at as i64
}

#[unsafe(no_mangle)]
pub extern "C" fn on_command(ptr: i32, len: i32) -> i64 {
    let req = input(ptr, len);
    let cwd = field(req, "cwd").unwrap_or(b"(unknown)");
    match field(req, "command") {
        Some(b"hello.greet") => reply("notify", "Hello from a Rust plugin! You are in ", cwd),
        Some(b"hello.copy_folder") => reply("copy", "", cwd),
        _ => 0,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn on_theme(ptr: i32, len: i32) {
    // Real plugins would restyle whatever they draw; this one just says it heard.
    let msg = input(ptr, len);
    unsafe { host_log(msg.as_ptr(), msg.len() as i32) }
}
