//! Lightweight process-tree CPU, GPU (VRAM), and private-memory sampler plus a self-refreshing,
//! click-to-expand native floating HUD window on Windows (stays above WebView2 and updates even
//! when the host app is idle).

use std::collections::HashMap;
use std::time::Instant;

#[derive(Clone, Debug, Default)]
pub struct ProcRow {
    pub pid: u32,
    pub depth: u8,
    pub name: String,
    pub cpu_pct: f32,
    pub mem_mb: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Sample {
    pub cpu_pct: f32,
    pub mem_mb: f32,
    pub gpu_mb: Option<f32>,
    pub procs: Vec<ProcRow>,
}

#[derive(Clone, Copy, Debug)]
pub struct HudConfig {
    pub show_cpu: bool,
    pub show_gpu: bool,
    pub show_mem: bool,
    pub interval_ms: u32,
    pub dark: bool,
}

impl Default for HudConfig {
    fn default() -> Self {
        Self {
            show_cpu: true,
            show_gpu: true,
            show_mem: true,
            interval_ms: 1000,
            dark: true,
        }
    }
}

pub fn format_sample(s: &Sample, cfg: HudConfig) -> String {
    let mut parts = Vec::new();
    if cfg.show_cpu {
        parts.push(format!("CPU {:4.1}%", s.cpu_pct));
    }
    if cfg.show_gpu {
        match s.gpu_mb {
            Some(mb) => parts.push(format!("GPU {:.0} MB", mb)),
            None => parts.push("GPU N/A".into()),
        }
    }
    if cfg.show_mem {
        parts.push(format!("RAM {:.0} MB", s.mem_mb));
    }
    if parts.is_empty() {
        "No metrics".into()
    } else {
        parts.join(" · ")
    }
}

pub fn format_proc_row(r: &ProcRow) -> String {
    let indent = "  ".repeat(r.depth.min(3) as usize);
    let label = format!("{indent}{} ({})", r.name, r.pid);
    format!("{label:<28} {:4.1}%  {:5.0} MB", r.cpu_pct, r.mem_mb)
}

pub struct Sampler {
    last_proc: HashMap<u32, u64>,
    last_wall: Instant,
    cpus: f32,
}

impl Default for Sampler {
    fn default() -> Self {
        Self::new()
    }
}

impl Sampler {
    pub fn new() -> Self {
        let cpus = std::thread::available_parallelism()
            .map(|n| n.get() as f32)
            .unwrap_or(1.0)
            .max(1.0);
        let (raw, _) = proc_tree_stats();
        let times = raw.into_iter().map(|(pid, _, _, t, _)| (pid, t)).collect();
        Self {
            last_proc: times,
            last_wall: Instant::now(),
            cpus,
        }
    }

    pub fn sample(&mut self) -> Sample {
        let now_wall = Instant::now();
        let wall_100ns = now_wall
            .duration_since(self.last_wall)
            .as_nanos()
            .saturating_div(100) as f32;
        let (raw, mem_mb) = proc_tree_stats();
        let mut next_times = HashMap::with_capacity(raw.len());
        let mut total_delta: u64 = 0;
        let mut procs = Vec::with_capacity(raw.len());
        for (pid, depth, name, t, p_mem) in raw {
            let prev = self.last_proc.get(&pid).copied().unwrap_or(t);
            let delta = t.saturating_sub(prev);
            total_delta = total_delta.saturating_add(delta);
            next_times.insert(pid, t);
            let p_cpu = if wall_100ns > 0.0 {
                ((delta as f32 / wall_100ns) / self.cpus * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            };
            procs.push(ProcRow {
                pid,
                depth,
                name,
                cpu_pct: p_cpu,
                mem_mb: p_mem,
            });
        }
        self.last_wall = now_wall;
        self.last_proc = next_times;
        let cpu_pct = if wall_100ns > 0.0 {
            ((total_delta as f32 / wall_100ns) / self.cpus * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };
        Sample {
            cpu_pct,
            mem_mb,
            gpu_mb: current_gpu_mb(),
            procs,
        }
    }
}

type ProcEntry = (u32, u8, String, u64, f32);

/// Returns `((pid, depth, exe_name, cpu_100ns, private_mb)[], total_private_mb)`.
#[cfg(windows)]
fn proc_tree_stats() -> (Vec<ProcEntry>, f32) {
    use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, GetProcessTimes, OpenProcess,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    let self_pid = unsafe { GetCurrentProcessId() };
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut names: HashMap<u32, String> = HashMap::new();
    if let Ok(snap) = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if unsafe { Process32FirstW(snap, &mut entry) }.is_ok() {
            loop {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                names.insert(entry.th32ProcessID, name);
                children
                    .entry(entry.th32ParentProcessID)
                    .or_default()
                    .push(entry.th32ProcessID);
                if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
                    break;
                }
            }
        }
        unsafe {
            let _ = CloseHandle(snap);
        }
    }

    // DFS walk so the expanded HUD displays parent -> child hierarchy.
    let mut tree: Vec<(u32, u8)> = Vec::new();
    let mut stack: Vec<(u32, u8)> = vec![(self_pid, 0)];
    while let Some((cur, depth)) = stack.pop() {
        if tree.len() >= 64 || tree.iter().any(|(p, _)| *p == cur) {
            continue;
        }
        tree.push((cur, depth));
        if let Some(kids) = children.get(&cur) {
            for &kid in kids.iter().rev() {
                stack.push((kid, depth.saturating_add(1)));
            }
        }
    }

    let to_u64 = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | (f.dwLowDateTime as u64);
    let read_handle = |h: HANDLE| -> (u64, f32) {
        let (mut c, mut e, mut k, mut u) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        let cpu = if unsafe { GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) }.is_ok() {
            to_u64(k).saturating_add(to_u64(u))
        } else {
            0
        };
        let mut pmc = PROCESS_MEMORY_COUNTERS_EX {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        let mem = if unsafe {
            K32GetProcessMemoryInfo(
                h,
                (&mut pmc as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
                pmc.cb,
            )
        }
        .as_bool()
        {
            pmc.WorkingSetSize as f32 / (1024.0 * 1024.0)
        } else {
            0.0
        };
        (cpu, mem)
    };

    let mut out = Vec::with_capacity(tree.len());
    let mut total_mb = 0.0f32;
    for (pid, depth) in tree {
        let name = names.remove(&pid).unwrap_or_else(|| {
            if pid == self_pid {
                "trailmix.exe".into()
            } else {
                "child".into()
            }
        });
        let (cpu, mem) = if pid == self_pid {
            read_handle(unsafe { GetCurrentProcess() })
        } else if let Ok(h) = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        {
            let v = read_handle(h);
            unsafe {
                let _ = CloseHandle(h);
            }
            v
        } else {
            (0, 0.0)
        };
        total_mb += mem;
        out.push((pid, depth, name, cpu, mem));
    }

    (out, total_mb)
}

#[cfg(windows)]
fn current_gpu_mb() -> Option<f32> {
    use std::cell::RefCell;
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
        IDXGIAdapter3, IDXGIFactory1,
    };
    use windows::core::Interface;
    thread_local! {
        static DXGI_FACTORY: RefCell<Option<IDXGIFactory1>> = const { RefCell::new(None) };
    }
    let factory = DXGI_FACTORY.with(|slot| {
        let mut guard = slot.borrow_mut();
        if let Some(f) = guard.as_ref() {
            return Some(f.clone());
        }
        let created: IDXGIFactory1 = unsafe { CreateDXGIFactory1().ok()? };
        *guard = Some(created.clone());
        Some(created)
    })?;
    let adapter = unsafe { factory.EnumAdapters1(0).ok()? };
    let adapter3: IDXGIAdapter3 = adapter.cast().ok()?;
    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    unsafe {
        adapter3
            .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info)
            .ok()?;
    }
    Some(info.CurrentUsage as f32 / (1024.0 * 1024.0))
}

#[cfg(target_os = "linux")]
fn proc_tree_stats() -> (Vec<ProcEntry>, f32) {
    let mem_mb = std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| {
            s.split_whitespace()
                .nth(1)
                .and_then(|p| p.parse::<u64>().ok())
        })
        .map_or(0.0, |rss_pages| {
            (rss_pages * 4096) as f32 / (1024.0 * 1024.0)
        });
    (Vec::new(), mem_mb)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn proc_tree_stats() -> (Vec<ProcEntry>, f32) {
    (Vec::new(), 0.0)
}

#[cfg(not(windows))]
fn current_gpu_mb() -> Option<f32> {
    None
}

/// Shows, updates, or hides the owned native floating performance HUD window on Windows.
/// Click the right chevron (`▾`/`▴`) to expand/collapse the full process tree; drag anywhere else
/// on the header bar to reposition.
#[cfg(windows)]
pub fn set_hud(owner_hwnd: isize, visible: bool, cfg: HudConfig) {
    use std::cell::RefCell;
    use windows::Win32::Foundation::{
        COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateFontW, CreateSolidBrush, DT_LEFT, DT_SINGLELINE, DT_VCENTER,
        DeleteObject, DrawTextW, EndPaint, FONT_CHARSET, FONT_CLIP_PRECISION,
        FONT_OUTPUT_PRECISION, FONT_QUALITY, FillRect, FrameRect, InvalidateRect, PAINTSTRUCT,
        ScreenToClient, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
    };
    use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
    use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
    use windows::Win32::UI::WindowsAndMessaging::{
        CHILDID_SELF, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW,
        EVENT_OBJECT_LOCATIONCHANGE, GetClientRect, GetWindowRect, HTCAPTION, HTCLIENT, IsIconic,
        KillTimer, LWA_ALPHA, OBJID_WINDOW, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetLayeredWindowAttributes, SetTimer,
        SetWindowPos, ShowWindow, WINEVENT_OUTOFCONTEXT, WM_ERASEBKGND, WM_LBUTTONUP, WM_MOVING,
        WM_NCDESTROY, WM_NCHITTEST, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows::core::{PCWSTR, w};

    const TIMER_ID: usize = 1;
    const HDR_H: i32 = 28;
    const ROW_H: i32 = 18;
    const TOGGLE_W: i32 = 28;

    struct HudState {
        hwnd: isize,
        owner_hwnd: isize,
        offset_x: i32,
        offset_y: i32,
        hook: isize,
        class_registered: bool,
        expanded: bool,
        text: String,
        rows: Vec<String>,
        cfg: HudConfig,
        sampler: Option<Sampler>,
    }

    thread_local! {
        static HUD: RefCell<HudState> = const {
            RefCell::new(HudState {
                hwnd: 0,
                owner_hwnd: 0,
                offset_x: 0,
                offset_y: 0,
                hook: 0,
                class_registered: false,
                expanded: false,
                text: String::new(),
                rows: Vec::new(),
                cfg: HudConfig {
                    show_cpu: true,
                    show_gpu: true,
                    show_mem: true,
                    interval_ms: 1000,
                    dark: true,
                },
                sampler: None,
            })
        };
    }

    fn sync_hud_pos(hud_hwnd: HWND) {
        let (owner, offset_x, offset_y) = HUD.with(|cell| {
            let st = cell.borrow();
            (st.owner_hwnd, st.offset_x, st.offset_y)
        });
        if owner == 0 {
            return;
        }
        let owner_h = HWND(owner as _);
        if unsafe { IsIconic(owner_h) }.as_bool() {
            return;
        }
        let mut owner_rc = RECT::default();
        let mut hud_rc = RECT::default();
        if unsafe { GetWindowRect(owner_h, &mut owner_rc) }.is_err()
            || unsafe { GetWindowRect(hud_hwnd, &mut hud_rc) }.is_err()
        {
            return;
        }
        let w = hud_rc.right - hud_rc.left;
        let h = hud_rc.bottom - hud_rc.top;
        let margin = 8;
        let min_x = owner_rc.left + margin;
        let min_y = owner_rc.top + margin;
        let max_x = (owner_rc.right - margin - w).max(min_x);
        let max_y = (owner_rc.bottom - margin - h).max(min_y);
        let new_x = (owner_rc.left + offset_x).clamp(min_x, max_x);
        let new_y = (owner_rc.top + offset_y).clamp(min_y, max_y);
        if new_x != hud_rc.left || new_y != hud_rc.top {
            unsafe {
                let _ = SetWindowPos(
                    hud_hwnd,
                    None,
                    new_x,
                    new_y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }

    unsafe extern "system" fn owner_location_hook(
        _hook: HWINEVENTHOOK,
        _event: u32,
        hwnd: HWND,
        id_object: i32,
        id_child: i32,
        _event_thread: u32,
        _event_time: u32,
    ) {
        if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 {
            return;
        }
        let (owner, hud) = HUD.with(|cell| {
            let st = cell.borrow();
            (st.owner_hwnd, st.hwnd)
        });
        if owner != 0 && hud != 0 && hwnd.0 as isize == owner {
            sync_hud_pos(HWND(hud as _));
        }
    }

    fn refresh_hud(hwnd: HWND) {
        let (w_px, h_px) = HUD.with(|cell| {
            let mut st = cell.borrow_mut();
            let sampler = st.sampler.get_or_insert_with(Sampler::new);
            let sample = sampler.sample();
            st.text = format_sample(&sample, st.cfg);
            st.rows = sample.procs.iter().map(format_proc_row).collect();
            if st.expanded {
                let shown = st.rows.len().clamp(1, 18) as i32;
                (390, HDR_H + 6 + shown * ROW_H + 6)
            } else {
                let w = (st.text.len() as i32 * 8 + 44).clamp(160, 460);
                (w, HDR_H)
            }
        });
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                w_px,
                h_px,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            sync_hud_pos(hwnd);
            let _ = InvalidateRect(Some(hwnd), None, true);
        }
    }

    unsafe extern "system" fn hud_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_NCHITTEST => {
                let x = (lparam.0 & 0xffff) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
                let mut pt = POINT { x, y };
                let mut rc = RECT::default();
                unsafe {
                    let _ = ScreenToClient(hwnd, &mut pt);
                    let _ = GetClientRect(hwnd, &mut rc);
                }
                if pt.y <= HDR_H && pt.x < rc.right - TOGGLE_W {
                    LRESULT(HTCAPTION as isize)
                } else {
                    LRESULT(HTCLIENT as isize)
                }
            }
            WM_MOVING => {
                let owner = HUD.with(|cell| cell.borrow().owner_hwnd);
                if owner != 0 && lparam.0 != 0 {
                    let mut owner_rc = RECT::default();
                    if unsafe { GetWindowRect(HWND(owner as _), &mut owner_rc) }.is_ok() {
                        let rc = unsafe { &mut *(lparam.0 as *mut RECT) };
                        let w = rc.right - rc.left;
                        let h = rc.bottom - rc.top;
                        let margin = 8;
                        let min_x = owner_rc.left + margin;
                        let min_y = owner_rc.top + margin;
                        let max_x = (owner_rc.right - margin - w).max(min_x);
                        let max_y = (owner_rc.bottom - margin - h).max(min_y);
                        rc.left = rc.left.clamp(min_x, max_x);
                        rc.top = rc.top.clamp(min_y, max_y);
                        rc.right = rc.left + w;
                        rc.bottom = rc.top + h;
                        HUD.with(|cell| {
                            let mut st = cell.borrow_mut();
                            st.offset_x = rc.left - owner_rc.left;
                            st.offset_y = rc.top - owner_rc.top;
                        });
                    }
                }
                LRESULT(1)
            }
            WM_LBUTTONUP => {
                HUD.with(|cell| {
                    let mut st = cell.borrow_mut();
                    st.expanded = !st.expanded;
                });
                refresh_hud(hwnd);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_TIMER => {
                if wparam.0 == TIMER_ID {
                    refresh_hud(hwnd);
                }
                LRESULT(0)
            }
            WM_NCDESTROY => {
                let _ = unsafe { KillTimer(Some(hwnd), TIMER_ID) };
                HUD.with(|cell| {
                    let mut st = cell.borrow_mut();
                    if st.hook != 0 {
                        unsafe {
                            let _ = UnhookWinEvent(HWINEVENTHOOK(st.hook as _));
                        }
                        st.hook = 0;
                    }
                    if st.hwnd == hwnd.0 as isize {
                        st.hwnd = 0;
                    }
                    st.sampler = None;
                });
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
                let (txt, rows, expanded, dark) = HUD.with(|s| {
                    let s = s.borrow();
                    (s.text.clone(), s.rows.clone(), s.expanded, s.cfg.dark)
                });
                let bg = if dark { 0x0024_1e1c } else { 0x00f8_f6f4 };
                let border = if dark { 0x004a_403c } else { 0x00d0_cbc6 };
                let fg = if dark { 0x00f0_ece8 } else { 0x001a_1a1a };
                let muted = if dark { 0x00a0_9894 } else { 0x005c_5c5c };
                let mut rc = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rc);
                    let bg_brush = CreateSolidBrush(COLORREF(bg));
                    let br_brush = CreateSolidBrush(COLORREF(border));
                    let _ = FillRect(hdc, &rc, bg_brush);
                    let _ = FrameRect(hdc, &rc, br_brush);
                    let font = CreateFontW(
                        -12,
                        0,
                        0,
                        0,
                        400,
                        0,
                        0,
                        0,
                        FONT_CHARSET(0),
                        FONT_OUTPUT_PRECISION(0),
                        FONT_CLIP_PRECISION(0),
                        FONT_QUALITY(0),
                        0,
                        w!("Consolas"),
                    );
                    let old = SelectObject(hdc, font.into());
                    let _ = SetBkMode(hdc, TRANSPARENT);
                    let _ = SetTextColor(hdc, COLORREF(fg));

                    let mut hdr_rc = RECT {
                        left: 10,
                        top: 0,
                        right: rc.right - TOGGLE_W,
                        bottom: HDR_H,
                    };
                    let mut wide_hdr: Vec<u16> = txt.encode_utf16().collect();
                    let _ = DrawTextW(
                        hdc,
                        &mut wide_hdr,
                        &mut hdr_rc,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                    );

                    let mut tog_rc = RECT {
                        left: rc.right - TOGGLE_W + 6,
                        top: 0,
                        right: rc.right - 4,
                        bottom: HDR_H,
                    };
                    let mut arrow: Vec<u16> =
                        (if expanded { "▴" } else { "▾" }).encode_utf16().collect();
                    let _ = DrawTextW(
                        hdc,
                        &mut arrow,
                        &mut tog_rc,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                    );

                    if expanded {
                        let sep = RECT {
                            left: 1,
                            top: HDR_H,
                            right: rc.right - 1,
                            bottom: HDR_H + 1,
                        };
                        let _ = FillRect(hdc, &sep, br_brush);
                        let _ = SetTextColor(hdc, COLORREF(muted));
                        let mut y = HDR_H + 6;
                        for line in rows.iter().take(18) {
                            let mut rrc = RECT {
                                left: 10,
                                top: y,
                                right: rc.right - 8,
                                bottom: y + ROW_H,
                            };
                            let mut wline: Vec<u16> = line.encode_utf16().collect();
                            let _ = DrawTextW(
                                hdc,
                                &mut wline,
                                &mut rrc,
                                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                            );
                            y += ROW_H;
                        }
                    }

                    let _ = SelectObject(hdc, old);
                    let _ = DeleteObject(font.into());
                    let _ = DeleteObject(bg_brush.into());
                    let _ = DeleteObject(br_brush.into());
                    let _ = EndPaint(hwnd, &ps);
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    let show_hwnd = HUD.with(|cell| {
        let mut st = cell.borrow_mut();
        st.cfg = cfg;
        st.owner_hwnd = owner_hwnd;
        if !visible {
            if st.hook != 0 {
                unsafe {
                    let _ = UnhookWinEvent(HWINEVENTHOOK(st.hook as _));
                }
                st.hook = 0;
            }
            if st.hwnd != 0 {
                let h = HWND(st.hwnd as _);
                unsafe {
                    let _ = KillTimer(Some(h), TIMER_ID);
                    let _ = ShowWindow(h, SW_HIDE);
                }
            }
            return None;
        }
        if owner_hwnd == 0 {
            return None;
        }
        if !st.class_registered {
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(hud_wndproc),
                hInstance: HINSTANCE::default(),
                lpszClassName: w!("TrailmixPerfHud"),
                ..Default::default()
            };
            unsafe {
                let _ = RegisterClassW(&wc);
            }
            st.class_registered = true;
        }
        if st.hwnd == 0 {
            let mut owner_rc = RECT::default();
            let (x, y) = if unsafe { GetWindowRect(HWND(owner_hwnd as _), &mut owner_rc) }.is_ok() {
                let x = owner_rc.right - 300 - 18;
                let y = owner_rc.bottom - HDR_H - 40;
                st.offset_x = x - owner_rc.left;
                st.offset_y = y - owner_rc.top;
                (x, y)
            } else {
                (100, 100)
            };
            let created = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                    w!("TrailmixPerfHud"),
                    PCWSTR::null(),
                    WS_POPUP,
                    x,
                    y,
                    300,
                    HDR_H,
                    Some(HWND(owner_hwnd as _)),
                    None,
                    None,
                    None,
                )
            };
            if let Ok(h) = created {
                unsafe {
                    let _ = SetLayeredWindowAttributes(h, COLORREF(0), 238, LWA_ALPHA);
                }
                st.hwnd = h.0 as isize;
            }
        }
        if st.hwnd != 0 && st.hook == 0 {
            let hook = unsafe {
                SetWinEventHook(
                    EVENT_OBJECT_LOCATIONCHANGE,
                    EVENT_OBJECT_LOCATIONCHANGE,
                    None,
                    Some(owner_location_hook),
                    GetCurrentProcessId(),
                    GetCurrentThreadId(),
                    WINEVENT_OUTOFCONTEXT,
                )
            };
            if !hook.is_invalid() {
                st.hook = hook.0 as isize;
            }
        }
        (st.hwnd != 0).then_some(HWND(st.hwnd as _))
    });

    if let Some(h) = show_hwnd {
        let interval = cfg.interval_ms.clamp(250, 5000);
        unsafe {
            let _ = SetTimer(Some(h), TIMER_ID, interval, None);
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        }
        refresh_hud(h);
    }
}

#[cfg(not(windows))]
pub fn set_hud(_owner_hwnd: isize, _visible: bool, _cfg: HudConfig) {}
