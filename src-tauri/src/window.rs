//! OWNER: sidebar agent. Docks each sidebar window to its edge of the primary monitor's work area
//! and resizes it to the visible shape. "main" sits on the right, "shortcuts" on the left.
//!
//! The UI sends logical px. Here they become physical px with the PRIMARY monitor's scale factor,
//! and one SetWindowPos call moves and resizes the window at once, so nothing flickers.
//! A watcher thread (1) re-docks when the work area, scale or position drifts (display or taskbar change),
//! keeps the window topmost, and (2) reports when the cursor enters or leaves the shape, because
//! WebView2 can miss the pointer events.
use crate::model::{SolidRect, WindowShape};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, DeleteObject, GetMonitorInfoW, MonitorFromPoint, SetWindowRgn, MONITORINFO,
    MONITOR_DEFAULTTOPRIMARY, RGN_OR,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowLongPtrW, GetWindowRect, SetWindowPos, ShowWindow, GWL_EXSTYLE, HWND_TOPMOST,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_SHOWNOACTIVATE, WM_NCACTIVATE, WM_NCPAINT, WS_EX_TOPMOST,
};

/// Event the UI listens to as a backstop for a missed pointer-leave. Payload: bool, cursor inside `hit`.
pub const EVENT_POINTER: &str = "sidebar-pointer";
/// The same, for the left sidebar.
pub const EVENT_SHORTCUTS_POINTER: &str = "shortcuts-pointer";
const MAX_LOGICAL: u32 = 2000;
/// The longest a missed pointer-leave goes unnoticed.
const TICK: Duration = Duration::from_millis(25);
/// In ticks: every 1.5 s.
const DOCK_CHECK_EVERY: u32 = 60;
/// In ticks: "outside" is repeated every 250 ms for 1 s.
const REPEAT_EVERY: u32 = 10;
const REPEAT_FOR: u32 = 40;

/// The primary monitor's work area (physical px) and scale factor.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Dock {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    scale: f64,
}

/// Last placement, used to re-dock when the environment changes.
#[derive(Clone)]
struct Placed {
    shape: WindowShape,
    dock: Dock,
    rect: RECT,
}

/// A screen edge, and with it the one window docked there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edge {
    Right,
    Left,
}

impl Edge {
    const ALL: [Edge; 2] = [Edge::Right, Edge::Left];

    fn label(self) -> &'static str {
        match self {
            Edge::Right => "main",
            Edge::Left => "shortcuts",
        }
    }

    fn pointer_event(self) -> &'static str {
        match self {
            Edge::Right => EVENT_POINTER,
            Edge::Left => EVENT_SHORTCUTS_POINTER,
        }
    }

    fn placed(self) -> &'static Mutex<Option<Placed>> {
        static RIGHT: Mutex<Option<Placed>> = Mutex::new(None);
        static LEFT: Mutex<Option<Placed>> = Mutex::new(None);
        match self {
            Edge::Right => &RIGHT,
            Edge::Left => &LEFT,
        }
    }
}

fn primary_dock(app: &AppHandle) -> Option<Dock> {
    let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    // The primary monitor always contains (0, 0).
    let mon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    if unsafe { GetMonitorInfoW(mon, &mut info) } == 0 {
        return None;
    }
    let scale = app.primary_monitor().ok().flatten().map(|m| m.scale_factor()).unwrap_or(1.0);
    let w = info.rcWork;
    Some(Dock { left: w.left, top: w.top, right: w.right, bottom: w.bottom, scale })
}

/// Off the main thread this waits for the main thread, so don't call it in a tight loop.
fn hwnd_of(app: &AppHandle, edge: Edge) -> Option<HWND> {
    let w = app.get_webview_window(edge.label())?;
    Some(w.hwnd().ok()?.0 as HWND)
}

/// Where the window rect must be for this shape: flush with that edge of the work area.
fn target_rect(edge: Edge, shape: &WindowShape, d: Dock) -> RECT {
    let w = (f64::from(shape.width_px.min(MAX_LOGICAL)) * d.scale).round() as i32;
    let h = (f64::from(shape.height_px.min(MAX_LOGICAL)) * d.scale).round() as i32;
    let h = h.min(d.bottom - d.top);
    let y = d.top + (f64::from(shape.top_px) * d.scale).round() as i32;
    let y = y.min(d.bottom - h).max(d.top);
    let x = match edge {
        Edge::Right => d.right - w,
        Edge::Left => d.left,
    };
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

/// Parts of the shape in physical px, relative to the window. Rounded outwards so no edge pixel is cut.
fn scale_rects(rects: &[SolidRect], scale: f64) -> Vec<RECT> {
    let lo = |v: i32| (f64::from(v) * scale).floor() as i32;
    let hi = |v: i32| (f64::from(v) * scale).ceil() as i32;
    rects.iter().map(|r| RECT { left: lo(r.x), top: lo(r.y), right: hi(r.x + r.w), bottom: hi(r.y + r.h) }).collect()
}

/// Clip the window to `rects`, so clicks anywhere else reach the app behind. Empty: the whole window.
fn clip(hwnd: HWND, rects: &[RECT]) {
    unsafe {
        if rects.is_empty() {
            SetWindowRgn(hwnd, std::ptr::null_mut(), 1);
            return;
        }
        let all = CreateRectRgn(0, 0, 0, 0);
        for r in rects {
            let part = CreateRectRgn(r.left, r.top, r.right, r.bottom);
            CombineRgn(all, all, part, RGN_OR);
            DeleteObject(part);
        }
        // Windows owns the region after a successful call.
        if SetWindowRgn(hwnd, all, 1) == 0 {
            DeleteObject(all);
        }
    }
}

/// Tauri makes the client area cover the title bar, but Windows still paints one on a window with a region: its
/// close button and, after a click, its blue bar. They showed through the clear corners. So nothing may paint it.
/// Call on the window's own thread.
pub(crate) fn never_paint_title_bar(hwnd: HWND) {
    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
        match msg {
            WM_NCPAINT => 0,
            // -1 asks Windows to change the active state without painting it.
            WM_NCACTIVATE => DefSubclassProc(hwnd, msg, w, -1),
            _ => DefSubclassProc(hwnd, msg, w, l),
        }
    }
    unsafe { SetWindowSubclass(hwnd, Some(proc), 1, 0) };
}

fn place(app: &AppHandle, edge: Edge, shape: WindowShape) -> Result<(), String> {
    let hwnd = hwnd_of(app, edge).ok_or("window not ready")?;
    place_at(hwnd, edge, primary_dock(app).ok_or("no primary monitor")?, shape)
}

fn place_at(hwnd: HWND, edge: Edge, dock: Dock, shape: WindowShape) -> Result<(), String> {
    let r = target_rect(edge, &shape, dock);
    let solid = scale_rects(&shape.solid, dock.scale);
    if solid.is_empty() {
        clip(hwnd, &solid);
    }
    let ok = unsafe { SetWindowPos(hwnd, HWND_TOPMOST, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE) };
    if ok == 0 {
        return Err("SetWindowPos failed".into());
    }
    if !solid.is_empty() {
        clip(hwnd, &solid);
    }
    *edge.placed().lock().map_err(|e| e.to_string())? = Some(Placed { shape, dock, rect: r });
    Ok(())
}

fn window_rect(hwnd: HWND) -> Option<RECT> {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    (unsafe { GetWindowRect(hwnd, &mut r) } != 0).then_some(r)
}

fn same_rect(a: &RECT, b: &RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

/// Called once at startup, on the main thread. Dock both windows and start the watcher.
pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    let dock = primary_dock(app);
    // Centred on the work area, where the page will draw the tab.
    let top = dock.map_or(100, |d| ((f64::from(d.bottom - d.top) / d.scale - 92.0) / 2.0).round() as u32);
    for edge in Edge::ALL {
        if let Some(hwnd) = hwnd_of(app, edge) {
            // Earlier webviews can send their first region while Tauri creates the remaining windows.
            // Never replace an already mounted tab with the empty startup region.
            if let Some(dock) = dock {
                if edge.placed().lock().unwrap_or_else(|p| p.into_inner()).is_none() {
                    let _ = place_at(hwnd, edge, dock, WindowShape { width_px: 32, height_px: 92, top_px: top, solid: vec![], hit: vec![] });
                }
            }
            never_paint_title_bar(hwnd);
        }
    }
    let handle = app.clone();
    std::thread::spawn(move || watch(&handle));
    Ok(())
}

/// Decides when the page needs to hear where the pointer is.
/// The page can miss its own leave event, or see an old move after ours. So "outside" is said again
/// when the shape changes and a few times after that, or one lost event would leave the sidebar open.
#[derive(Default)]
struct Reports {
    last: Option<(bool, Vec<SolidRect>)>,
    ticks: u32,
}

impl Reports {
    fn due(&mut self, inside: bool, hit: &[SolidRect]) -> bool {
        if self.last.as_ref().is_none_or(|(was, at)| *was != inside || at != hit) {
            self.last = Some((inside, hit.to_vec()));
            self.ticks = 0;
            return true;
        }
        self.ticks = self.ticks.saturating_add(1);
        !inside && self.ticks <= REPEAT_FOR && self.ticks % REPEAT_EVERY == 0
    }
}

/// What the watcher keeps for one window.
struct Watched {
    edge: Edge,
    window: Option<HWND>,
    reports: Reports,
}

fn watch(app: &AppHandle) {
    let mut tick = 0u32;
    let mut watched = Edge::ALL.map(|edge| Watched { edge, window: None, reports: Reports::default() });
    loop {
        std::thread::sleep(TICK);
        tick = tick.wrapping_add(1);
        for w in &mut watched {
            w.window = w.window.or_else(|| hwnd_of(app, w.edge));
            let Some(hwnd) = w.window else { continue };
            let Some(rect) = window_rect(hwnd) else {
                // The handle is dead. Look it up again.
                w.window = None;
                continue;
            };
            if let Some((now, hit)) = pointer_inside(w.edge, &rect) {
                if w.reports.due(now, &hit) {
                    let _ = app.emit(w.edge.pointer_event(), now);
                }
            }
        }
        if tick % DOCK_CHECK_EVERY == 0 {
            // On the main thread, like `set_window_shape`, so an old shape can't be put back over a newer one.
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                for edge in Edge::ALL {
                    if let Some(hwnd) = hwnd_of(&handle, edge) {
                        redock(&handle, edge, hwnd);
                    }
                }
                crate::monitor::keep_in_reach(&handle);
            });
        }
    }
}

/// Whether the pointer is inside, and the `hit` that was checked. `None` when the cursor can't be read or nothing is placed yet.
fn pointer_inside(edge: Edge, win: &RECT) -> Option<(bool, Vec<SolidRect>)> {
    let mut p = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut p) } == 0 {
        return None;
    }
    let placed = edge.placed().lock().ok()?;
    placed.as_ref().map(|q| (cursor_inside(p, win, &q.shape, q.dock.scale), q.shape.hit.clone()))
}

/// Whether `p` is over a part of the shape that counts as inside. A morph's cover does not.
fn cursor_inside(p: POINT, win: &RECT, shape: &WindowShape, scale: f64) -> bool {
    let within = |r: &RECT, x: i32, y: i32| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
    if !within(win, p.x, p.y) {
        return false;
    }
    let parts = if shape.hit.is_empty() { &shape.solid } else { &shape.hit };
    parts.is_empty() || scale_rects(parts, scale).iter().any(|r| within(r, p.x - win.left, p.y - win.top))
}

/// Re-dock when the work area, scale or window rect no longer matches the last placement.
fn redock(app: &AppHandle, edge: Edge, hwnd: HWND) {
    redock_at(hwnd, edge, || primary_dock(app));
}

fn redock_at(hwnd: HWND, edge: Edge, dock: impl FnOnce() -> Option<Dock>) {
    // The dock first: looking it up can take a while, and the placement may change meanwhile.
    let Some(dock) = dock() else { return };
    let Some(p) = edge.placed().lock().ok().and_then(|g| g.clone()) else { return };
    let cur = window_rect(hwnd);
    if dock != p.dock || cur.is_none_or(|c| !same_rect(&c, &p.rect)) {
        let _ = place_at(hwnd, edge, dock, p.shape);
    } else if unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST == 0 {
        unsafe { SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
    }
}

/// Show both windows without taking focus. Used by the tray and by a second launch.
pub fn show(app: &AppHandle) {
    for edge in Edge::ALL {
        if let Some(hwnd) = hwnd_of(app, edge) {
            unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
            redock(app, edge, hwnd);
        }
    }
    crate::monitor::apply_visibility(app, crate::settings::current(app).show_agent_monitor);
}

/// Resize and reposition so the OS window equals the visible shape (never blocks clicks elsewhere).
#[tauri::command]
pub fn set_window_shape(app: AppHandle, shape: WindowShape) -> Result<(), String> {
    place(&app, Edge::Right, shape)
}

/// `set_window_shape` for the left sidebar.
#[tauri::command]
pub fn set_shortcuts_window_shape(app: AppHandle, shape: WindowShape) -> Result<(), String> {
    place(&app, Edge::Left, shape)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dock(scale: f64) -> Dock {
        Dock { left: 0, top: 0, right: 1920, bottom: 1040, scale }
    }
    fn shape(w: u32, h: u32, top: u32) -> WindowShape {
        WindowShape { width_px: w, height_px: h, top_px: top, solid: vec![], hit: vec![] }
    }

    #[test]
    fn solid_parts_scale_and_round_outwards() {
        let mut s = shape(338, 400, 0);
        s.solid = vec![SolidRect { x: 1, y: 3, w: 101, h: 50 }];
        let r = scale_rects(&s.solid, 1.25)[0];
        assert_eq!((r.left, r.top, r.right, r.bottom), (1, 3, 128, 67));
    }

    /// The tab at rest inside the cover of a closing strip, at 150%.
    #[test]
    fn only_the_target_shape_counts_as_inside_during_a_morph() {
        let win = RECT { left: 1000, top: 100, right: 1600, bottom: 1300 };
        let mut s = shape(400, 800, 0);
        s.solid = vec![SolidRect { x: 200, y: 0, w: 200, h: 500 }];
        s.hit = vec![SolidRect { x: 368, y: 20, w: 32, h: 52 }];
        let inside = |s: &WindowShape, x, y| cursor_inside(POINT { x, y }, &win, s, 1.5);
        assert!(inside(&s, 1560, 160), "on the tab");
        assert!(!inside(&s, 1400, 400), "in the cover, over empty desktop");
        assert!(!inside(&s, 1560, 700), "in the cover, below the tab");
        assert!(!inside(&s, 1610, 160), "right of the window");

        s.hit.clear();
        assert!(inside(&s, 1400, 400), "without `hit`, `solid` counts");
        assert!(!inside(&s, 1100, 400), "outside `solid`");
        s.solid.clear();
        assert!(inside(&s, 1100, 400), "without parts, the whole window counts");
    }

    #[test]
    fn outside_is_repeated_for_a_while_and_after_each_new_shape() {
        let tab = [SolidRect { x: 0, y: 20, w: 32, h: 52 }];
        let strip = [SolidRect { x: 0, y: 20, w: 80, h: 500 }];
        let mut r = Reports::default();
        assert!(r.due(true, &tab));
        assert!((0..200).all(|_| !r.due(true, &tab)), "inside is said once");
        assert!(r.due(false, &tab));
        assert!(r.due(false, &strip), "the strip opened after the pointer had gone");
        assert_eq!((0..400).filter(|_| r.due(false, &strip)).count(), 4, "then it goes quiet");
    }

    #[test]
    fn flush_with_right_edge_at_100_percent() {
        let r = target_rect(Edge::Right, &shape(338, 400, 180), dock(1.0));
        assert_eq!((r.left, r.right, r.top, r.bottom), (1582, 1920, 180, 580));
    }

    #[test]
    fn scales_logical_px_at_150_percent() {
        let r = target_rect(Edge::Right, &shape(100, 200, 100), dock(1.5));
        assert_eq!((r.right, r.right - r.left, r.top, r.bottom - r.top), (1920, 150, 150, 300));
    }

    #[test]
    fn stays_inside_the_work_area() {
        let r = target_rect(Edge::Right, &shape(100, 900, 500), dock(1.0));
        assert_eq!((r.top, r.bottom), (140, 1040));
    }

    #[test]
    fn respects_a_work_area_offset_by_the_taskbar() {
        let d = Dock { left: 0, top: 40, right: 1880, bottom: 1080, scale: 1.0 };
        let r = target_rect(Edge::Right, &shape(50, 100, 0), d);
        assert_eq!((r.right, r.top), (1880, 40));
    }

    /// A real window with a title bar, fully transparent and click-through (off screen it has no pixels to read). The same steps without the fix must paint over the marker.
    #[test]
    fn windows_never_paints_a_title_bar() {
        use windows_sys::Win32::Graphics::Gdi::{GetPixel, GetWindowDC, ReleaseDC, SetPixel};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SendMessageW, SetLayeredWindowAttributes, LWA_ALPHA, WS_CAPTION, WS_EX_LAYERED,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_SYSMENU,
        };
        const MARKER: u32 = 0x00FF_00FF;
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let null = std::ptr::null_mut();
        let survives = |fixed: bool| unsafe {
            let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT;
            let hwnd = CreateWindowExW(ex, class.as_ptr(), std::ptr::null(), WS_CAPTION | WS_SYSMENU, 0, 0, 200, 200, null, null, null, std::ptr::null());
            assert!(!hwnd.is_null());
            SetLayeredWindowAttributes(hwnd, 0, 0, LWA_ALPHA);
            if fixed {
                never_paint_title_bar(hwnd);
            }
            clip(hwnd, &[RECT { left: 0, top: 0, right: 200, bottom: 200 }]);
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let mut kept = true;
            for (msg, w) in [(WM_NCACTIVATE, 0), (WM_NCACTIVATE, 1), (WM_NCPAINT, 1)] {
                let dc = GetWindowDC(hwnd);
                SetPixel(dc, 60, 12, MARKER);
                assert_eq!(GetPixel(dc, 60, 12), MARKER, "the test can read the window");
                SendMessageW(hwnd, msg, w, 0);
                kept &= GetPixel(dc, 60, 12) == MARKER;
                ReleaseDC(hwnd, dc);
            }
            DestroyWindow(hwnd);
            kept
        };
        assert!(!survives(false), "without the fix Windows paints the bar");
        assert!(survives(true));
    }

    /// Real hidden windows. Looking up the monitor waits for the main thread, which may handle a new shape first.
    #[test]
    fn a_shape_set_during_the_dock_check_is_not_undone() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP};
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let null = std::ptr::null_mut();
        let create = || unsafe { CreateWindowExW(0, class.as_ptr(), std::ptr::null(), WS_POPUP, 0, 0, 10, 10, null, null, null, std::ptr::null()) };
        let size = |hwnd| {
            let r = window_rect(hwnd).unwrap();
            (r.left, r.right - r.left, r.bottom - r.top)
        };
        let (right, left) = (create(), create());
        assert!(!right.is_null() && !left.is_null());
        place_at(right, Edge::Right, dock(1.0), shape(32, 92, 100)).unwrap();
        place_at(left, Edge::Left, dock(1.0), shape(48, 120, 100)).unwrap();
        redock_at(right, Edge::Right, || {
            place_at(right, Edge::Right, dock(1.0), shape(338, 400, 100)).unwrap();
            Some(dock(1.0))
        });
        // A work area change moves each window with its own shape.
        let moved = Dock { left: 40, ..dock(1.0) };
        redock_at(left, Edge::Left, || Some(moved));
        let got = (size(right), size(left));
        unsafe {
            DestroyWindow(right);
            DestroyWindow(left);
        }
        assert_eq!(got, ((1582, 338, 400), (40, 48, 120)));
    }

    #[test]
    fn flush_with_left_edge_at_100_percent() {
        let r = target_rect(Edge::Left, &shape(338, 400, 180), dock(1.0));
        assert_eq!((r.left, r.right, r.top, r.bottom), (0, 338, 180, 580));
    }

    #[test]
    fn left_edge_scales_logical_px_at_150_percent() {
        let r = target_rect(Edge::Left, &shape(100, 200, 100), dock(1.5));
        assert_eq!((r.left, r.right, r.top, r.bottom), (0, 150, 150, 450));
    }

    #[test]
    fn left_edge_respects_a_work_area_offset_by_the_taskbar() {
        let d = Dock { left: 60, top: 40, right: 1920, bottom: 1080, scale: 1.0 };
        let r = target_rect(Edge::Left, &shape(50, 2000, 0), d);
        assert_eq!((r.left, r.right, r.top, r.bottom), (60, 110, 40, 1080));
    }

    #[test]
    fn cursor_inside_a_left_docked_window_is_relative_to_its_left_edge() {
        let mut s = shape(80, 400, 100);
        s.hit = vec![SolidRect { x: 0, y: 20, w: 32, h: 52 }];
        let win = target_rect(Edge::Left, &s, dock(1.5));
        let inside = |x, y| cursor_inside(POINT { x, y }, &win, &s, 1.5);
        assert!(inside(0, 180), "on the screen edge");
        assert!(inside(47, 180), "on the tab");
        assert!(!inside(48, 180), "right of the tab");
        assert!(!inside(-1, 180), "left of the window");
    }
}
