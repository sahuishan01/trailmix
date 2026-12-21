//! Trailmix OS-native Web Browser plugin (`wasm32-unknown-unknown`, zero-WASI).
//!
//! Declares the `webview` permission in `plugin.toml` and asks the host to lazily open,
//! navigate, or cleanly close its sandboxed native WebView (WebView2 on Windows, WKWebView
//! on macOS, WebKitGTK on Linux).
#![no_std]

use core::panic::PanicInfo;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

const HEAP: usize = 8 * 1024;
static mut HEAP_BUF: [u8; HEAP] = [0; HEAP];
static mut HEAP_AT: usize = 0;
static mut REPLY: [u8; 1024] = [0; 1024];

#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: i32) -> i32 {
    let len = len.max(0) as usize;
    unsafe {
        if HEAP_AT + len > HEAP {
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

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn reply(json: &[u8]) -> i64 {
    unsafe {
        let buf = &mut *core::ptr::addr_of_mut!(REPLY);
        let n = json.len().min(buf.len());
        buf[..n].copy_from_slice(&json[..n]);
        let ptr = core::ptr::addr_of!(REPLY) as usize as i64;
        (ptr << 32) | n as i64
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn on_command(ptr: i32, len: i32) -> i64 {
    let req = input(ptr, len);
    if contains(req, b"\"web.close\"") {
        return reply(br#"{"actions":[{"type":"close_webview"}]}"#);
    }
    if contains(req, b"\"web.open\"") {
        return reply(
            br#"{"actions":[{"type":"open_webview","url":"https://duckduckgo.com"}]}"#,
        );
    }
    reply(br#"{"actions":[]}"#)
}
