//! The agent monitor window: a small HUD the user can drag anywhere.
//! Positions are physical screen px. The page sends sizes in logical px.
use crate::model::{MonitorSize, MonitorState};
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{AppHandle, Manager, WebviewWindow, WindowEvent};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowLongPtrW, GetWindowRect, IsWindowVisible, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_STYLE,
    STYLESTRUCT, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SW_HIDE, SW_SHOWNOACTIVATE, WM_STYLECHANGING, WS_CAPTION, WS_SYSMENU, WS_THICKFRAME,
};

const LABEL: &str = "monitor";
const FILE_NAME: &str = "monitor.json";
/// Logical px. The collapsed pill, and the bounds of anything the page may ask for.
const PILL: (u32, u32) = (176, 40);
const EXPANDED_WIDTH: u32 = 320;
/// Logical px bounds of a card the user resizes.
const MIN_CARD: (u32, u32) = (260, 160);
const MAX_SIZE: (u32, u32) = (800, 900);
/// Physical px the pointer travels before a press on a handle resizes anything.
const DRAG_PX: i32 = 3;

/// The state as last known, and whether it still has to be written.
static STATE: Mutex<Option<(MonitorState, bool)>> = Mutex::new(None);

fn file(app: &AppHandle) -> Option<PathBuf> {
    Some(crate::settings::config_dir(app).ok()?.join(FILE_NAME))
}

fn load(app: &AppHandle) -> MonitorState {
    let stored = file(app).and_then(|p| serde_json::from_slice(&std::fs::read(p).ok()?).ok());
    sanitized(stored.unwrap_or(MonitorState { collapsed: true, ..Default::default() }))
}

/// A custom size needs both sides, inside the card's bounds.
fn sanitized(mut s: MonitorState) -> MonitorState {
    (s.width_px, s.height_px) = match (s.width_px, s.height_px) {
        (Some(w), Some(h)) => (Some(w.clamp(MIN_CARD.0, MAX_SIZE.0)), Some(h.clamp(MIN_CARD.1, MAX_SIZE.1))),
        _ => (None, None),
    };
    s
}

fn update(app: &AppHandle, change: impl FnOnce(&mut MonitorState)) -> MonitorState {
    let mut guard = STATE.lock().unwrap_or_else(|p| p.into_inner());
    let (state, dirty) = guard.get_or_insert_with(|| (load(app), false));
    let before = *state;
    change(state);
    *dirty |= *state != before;
    *state
}

/// Write the state if it changed. Called every 2 s and on quit, so a drag writes once, not on every move.
pub fn flush(app: &AppHandle) {
    let mut guard = STATE.lock().unwrap_or_else(|p| p.into_inner());
    let Some((state, dirty)) = guard.as_mut() else { return };
    if *dirty {
        if let Some(path) = file(app) {
            *dirty = crate::settings::write_json_atomic(&path, state).is_err();
        }
    }
}

fn window(app: &AppHandle) -> Option<(WebviewWindow, HWND)> {
    let w = app.get_webview_window(LABEL)?;
    let hwnd = w.hwnd().ok()?.0 as HWND;
    Some((w, hwnd))
}

fn rect_of(hwnd: HWND) -> Option<RECT> {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    (unsafe { GetWindowRect(hwnd, &mut r) } != 0).then_some(r)
}

/// Work area of the monitor nearest to `at`.
fn work_area(at: POINT) -> Option<RECT> {
    let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let monitor = unsafe { MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST) };
    (unsafe { GetMonitorInfoW(monitor, &mut info) } != 0).then_some(info.rcWork)
}

/// A `w` by `h` rect at `(x, y)`, moved as little as needed to be fully inside `work`.
fn clamped(x: i32, y: i32, w: i32, h: i32, work: RECT) -> RECT {
    let (w, h) = (w.min(work.right - work.left), h.min(work.bottom - work.top));
    let x = x.min(work.right - w).max(work.left);
    let y = y.min(work.bottom - h).max(work.top);
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

/// Resize keeping the side nearest the screen's edge, so expanding grows inwards and collapsing returns.
#[derive(Default)]
struct Anchor {
    last: Option<(i32, i32, i32, i32)>,
    right: bool,
    bottom: bool,
}

static ANCHOR: Mutex<Anchor> = Mutex::new(Anchor { last: None, right: false, bottom: false });

fn resized(anchor: &mut Anchor, old: RECT, w: i32, h: i32, work: RECT) -> RECT {
    // Resizing can move the centre across the midline. Only pick new edges after a move.
    let bounds = |r: RECT| (r.left, r.top, r.right, r.bottom);
    if anchor.last != Some(bounds(old)) {
        anchor.right = old.left + old.right > work.left + work.right;
        anchor.bottom = old.top + old.bottom > work.top + work.bottom;
    }
    let x = if anchor.right { old.right - w } else { old.left };
    let y = if anchor.bottom { old.bottom - h } else { old.top };
    let next = clamped(x, y, w, h, work);
    anchor.last = Some(bounds(next));
    next
}

/// Where the window starts: where it was left, else the top right, clear of both edge tabs.
fn start_rect(state: MonitorState, w: i32, h: i32, scale: f64, work: RECT) -> RECT {
    let gap = |v: f64| (v * scale).round() as i32;
    let x = state.x.unwrap_or(work.right - w - gap(20.0));
    let y = state.y.unwrap_or(work.top + gap(24.0));
    clamped(x, y, w, h, work)
}

fn move_to(hwnd: HWND, r: RECT) -> Result<(), String> {
    let ok = unsafe { SetWindowPos(hwnd, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE | SWP_NOZORDER) };
    if ok == 0 {
        return Err("SetWindowPos failed".into());
    }
    Ok(())
}

/// The styles that give a window a frame.
const FRAME: u32 = WS_CAPTION | WS_THICKFRAME | WS_SYSMENU;

/// Tao gives even an undecorated window a caption and hides it by covering it with the client area. Windows can
/// still repaint that hidden frame on an activation change, and it showed through the clear corners of the HUD.
/// So the monitor has no frame styles, and is also never allowed to paint one. Call on the window's own thread.
fn drop_frame(hwnd: HWND) {
    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
        // Tao writes its whole style back whenever a window flag changes.
        if msg == WM_STYLECHANGING && w as i32 == GWL_STYLE {
            (*(l as *mut STYLESTRUCT)).styleNew &= !FRAME;
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
    crate::window::never_paint_title_bar(hwnd);
    unsafe {
        SetWindowSubclass(hwnd, Some(proc), 1, 0);
        SetWindowLongPtrW(hwnd, GWL_STYLE, (GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & !FRAME) as isize);
        SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Called once at startup, on the main thread, after the tray exists.
pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    let state = update(app, |_| {});
    let Some((w, hwnd)) = window(app) else { return Ok(()) };
    drop_frame(hwnd);

    let scale = w.scale_factor().unwrap_or(1.0);
    let custom = state.width_px.zip(state.height_px);
    let size = if state.collapsed { PILL } else { custom.unwrap_or((EXPANDED_WIDTH, 260)) };
    let px = |v: u32| (f64::from(v) * scale).round() as i32;
    // Without a saved place, (0, 0) picks the primary monitor.
    let at = POINT { x: state.x.unwrap_or(0), y: state.y.unwrap_or(0) };
    if let Some(work) = work_area(at) {
        let _ = move_to(hwnd, start_rect(state, px(size.0), px(size.1), scale, work));
    }

    let handle = app.clone();
    w.on_window_event(move |event| {
        if let WindowEvent::Moved(p) = event {
            // Windows reports a minimized window at -32000.
            if p.x > -32000 && p.y > -32000 {
                update(&handle, |s| (s.x, s.y) = (Some(p.x), Some(p.y)));
            }
        }
    });
    apply_visibility(app, crate::settings::current(app).show_agent_monitor);
    Ok(())
}

/// Show or hide without taking focus, and keep the tray's check mark in step.
pub fn apply_visibility(app: &AppHandle, on: bool) {
    if let Some((w, hwnd)) = window(app) {
        if on {
            // Clear the previous layer first. Tao also enforces the bottom layer on activation.
            if crate::settings::current(app).monitor_in_background {
                let _ = w.set_always_on_top(false);
                let _ = w.set_always_on_bottom(true);
            } else {
                let _ = w.set_always_on_bottom(false);
                let _ = w.set_always_on_top(true);
            }
        }
        unsafe { ShowWindow(hwnd, if on { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
        if on {
            keep_in_reach(app);
        }
    }
    crate::tray::sync_monitor(app, on);
}

/// Keep a visible monitor on a screen, after a display or taskbar change.
pub fn keep_in_reach(app: &AppHandle) {
    let Some((_, hwnd)) = window(app) else { return };
    if unsafe { IsWindowVisible(hwnd) } == 0 {
        return;
    }
    let Some(r) = rect_of(hwnd) else { return };
    let Some(work) = work_area(POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 }) else { return };
    let inside = clamped(r.left, r.top, r.right - r.left, r.bottom - r.top, work);
    if (inside.left, inside.top, inside.right, inside.bottom) != (r.left, r.top, r.right, r.bottom) {
        let _ = move_to(hwnd, inside);
    }
}

#[tauri::command]
pub fn set_monitor_size(app: AppHandle, width_px: u32, height_px: u32) -> Result<(), String> {
    let (w, hwnd) = window(&app).ok_or("window not ready")?;
    let scale = w.scale_factor().map_err(|e| e.to_string())?;
    let px = |v: u32, max: u32| (f64::from(v.clamp(1, max)) * scale).round() as i32;
    let old = rect_of(hwnd).ok_or("window not ready")?;
    let work = work_area(POINT { x: (old.left + old.right) / 2, y: (old.top + old.bottom) / 2 }).ok_or("no monitor")?;
    let next = resized(&mut ANCHOR.lock().unwrap_or_else(|p| p.into_inner()), old, px(width_px, MAX_SIZE.0), px(height_px, MAX_SIZE.1), work);
    move_to(hwnd, next)
}

/// `None` for `x` or `y` keeps the stored position. `None` for the size means fit the content.
#[tauri::command]
pub fn save_monitor_state(
    app: AppHandle,
    x: Option<i32>,
    y: Option<i32>,
    collapsed: bool,
    width_px: Option<u32>,
    height_px: Option<u32>,
) -> Result<(), String> {
    update(&app, |s| {
        *s = sanitized(MonitorState { x: x.or(s.x), y: y.or(s.y), collapsed, width_px, height_px });
    });
    flush(&app);
    Ok(())
}

/// The edge or corner being dragged.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    N,
    S,
    E,
    W,
    Ne,
    Nw,
    Se,
    Sw,
}

impl Edge {
    /// Which side moves on each axis: -1 left or top, 1 right or bottom, 0 neither.
    fn sides(self) -> (i32, i32) {
        match self {
            Edge::N => (0, -1),
            Edge::S => (0, 1),
            Edge::E => (1, 0),
            Edge::W => (-1, 0),
            Edge::Ne => (1, -1),
            Edge::Nw => (-1, -1),
            Edge::Se => (1, 1),
            Edge::Sw => (-1, 1),
        }
    }
}

/// `start` with `edge` dragged by `(dx, dy)` physical px. The opposite edge stays put; the size stays within
/// the card's bounds and the work area.
fn dragged_rect(start: RECT, edge: Edge, dx: i32, dy: i32, scale: f64, work: RECT) -> RECT {
    let px = |v: u32| (f64::from(v) * scale).round() as i32;
    let axis = |side: i32, lo: i32, hi: i32, delta: i32, min: i32, max: i32, bounds: (i32, i32)| {
        let room = if side < 0 { hi - bounds.0 } else { bounds.1 - lo };
        let size = (hi - lo + side * delta).min(max).min(room).max(min);
        if side < 0 { (hi - size, size) } else { (lo, size) }
    };
    let (sx, sy) = edge.sides();
    let (x, w) = axis(sx, start.left, start.right, dx, px(MIN_CARD.0), px(MAX_SIZE.0), (work.left, work.right));
    let (y, h) = axis(sy, start.top, start.bottom, dy, px(MIN_CARD.1), px(MAX_SIZE.1), (work.top, work.bottom));
    clamped(x, y, w, h, work)
}

/// A resize in progress, all in physical px, so no DPI rounding accumulates while it runs.
struct Resize {
    edge: Edge,
    pointer: POINT,
    start: RECT,
    work: RECT,
    scale: f64,
    moved: bool,
}

static RESIZE: Mutex<Option<Resize>> = Mutex::new(None);

fn cursor() -> Result<POINT, String> {
    let mut at = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut at) } == 0 {
        return Err("GetCursorPos failed".into());
    }
    Ok(at)
}

/// Move the dragged edge to the pointer. Nothing happens until it has travelled far enough to be a drag.
fn follow_pointer(hwnd: HWND, r: &mut Resize) -> Result<(), String> {
    let at = cursor()?;
    let (dx, dy) = (at.x - r.pointer.x, at.y - r.pointer.y);
    r.moved |= dx.abs().max(dy.abs()) >= DRAG_PX;
    if r.moved {
        move_to(hwnd, dragged_rect(r.start, r.edge, dx, dy, r.scale, r.work))?;
    }
    Ok(())
}

/// Call while the primary button is down on a resize handle.
#[tauri::command]
pub fn begin_monitor_resize(app: AppHandle, edge: Edge) -> Result<(), String> {
    let (w, hwnd) = window(&app).ok_or("window not ready")?;
    let scale = w.scale_factor().map_err(|e| e.to_string())?;
    let start = rect_of(hwnd).ok_or("window not ready")?;
    let work = work_area(POINT { x: (start.left + start.right) / 2, y: (start.top + start.bottom) / 2 }).ok_or("no monitor")?;
    let resize = Resize { edge, pointer: cursor()?, start, work, scale, moved: false };
    *RESIZE.lock().unwrap_or_else(|p| p.into_inner()) = Some(resize);
    Ok(())
}

#[tauri::command]
pub fn update_monitor_resize(app: AppHandle) -> Result<(), String> {
    let (_, hwnd) = window(&app).ok_or("window not ready")?;
    match RESIZE.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        Some(r) => follow_pointer(hwnd, r),
        None => Ok(()),
    }
}

/// The new size in logical px, or `None` if the press never became a drag.
#[tauri::command]
pub fn end_monitor_resize(app: AppHandle) -> Result<Option<MonitorSize>, String> {
    let (_, hwnd) = window(&app).ok_or("window not ready")?;
    let Some(mut r) = RESIZE.lock().unwrap_or_else(|p| p.into_inner()).take() else { return Ok(None) };
    follow_pointer(hwnd, &mut r)?;
    if !r.moved {
        return Ok(None);
    }
    let now = rect_of(hwnd).ok_or("window not ready")?;
    let logical = |v: i32| (f64::from(v) / r.scale).round() as u32;
    Ok(Some(MonitorSize { width_px: logical(now.right - now.left), height_px: logical(now.bottom - now.top) }))
}

#[tauri::command]
pub fn get_monitor_state(app: AppHandle) -> Result<MonitorState, String> {
    Ok(update(&app, |_| {}))
}

#[tauri::command]
pub fn start_monitor_drag(app: AppHandle) -> Result<(), String> {
    let (w, _) = window(&app).ok_or("window not ready")?;
    w.start_dragging().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: RECT = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
    fn parts(r: RECT) -> (i32, i32, i32, i32) {
        (r.left, r.top, r.right - r.left, r.bottom - r.top)
    }

    #[test]
    fn starts_top_right_without_a_saved_place_and_on_screen_with_a_stale_one() {
        let none = MonitorState { collapsed: true, ..Default::default() };
        assert_eq!(parts(start_rect(none, 176, 40, 1.0, WORK)), (1724, 24, 176, 40));
        let gone = MonitorState { x: Some(3000), y: Some(-500), ..none };
        assert_eq!(parts(start_rect(gone, 176, 40, 1.0, WORK)), (1744, 0, 176, 40));
    }

    #[test]
    fn expanding_grows_inwards_and_collapsing_returns_to_the_same_place() {
        for (x, y) in [(850, 490), (900, 515), (20, 30), (1700, 30), (20, 980), (1700, 980)] {
            let pill = clamped(x, y, 176, 40, WORK);
            let mut anchor = Anchor::default();
            let card = resized(&mut anchor, pill, 320, 440, WORK);
            assert!(card.left >= 0 && card.top >= 0 && card.right <= 1920 && card.bottom <= 1040);
            assert_eq!(parts(resized(&mut anchor, card, 176, 40, WORK)), parts(pill), "from {x},{y}");
        }
    }

    /// A real window framed like tao's: a caption hidden behind a client area that covers the whole window.
    /// Transparent and click-through, its pixels are read from its own surface.
    #[test]
    fn activating_and_deactivating_paints_no_corner_pixels() {
        use windows_sys::Win32::Graphics::Gdi::{GetPixel, GetWindowDC, ReleaseDC, SetPixel};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SendMessageW, SetLayeredWindowAttributes, LWA_ALPHA, WM_NCACTIVATE,
            WM_NCCALCSIZE, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
        };
        unsafe extern "system" fn borderless(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
            if msg == WM_NCCALCSIZE { 0 } else { DefSubclassProc(hwnd, msg, w, l) }
        }
        const MARKER: u32 = 0x00FF_00FF;
        const CORNERS: [(i32, i32); 4] = [(1, 1), (198, 1), (1, 198), (198, 198)];
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let null = std::ptr::null_mut();
        let painted = |fixed: bool| unsafe {
            let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT;
            let hwnd = CreateWindowExW(ex, class.as_ptr(), std::ptr::null(), WS_CAPTION | WS_SYSMENU, 0, 0, 200, 200, null, null, null, std::ptr::null());
            assert!(!hwnd.is_null());
            SetLayeredWindowAttributes(hwnd, 0, 0, LWA_ALPHA);
            SetWindowSubclass(hwnd, Some(borderless), 9, 0);
            if fixed {
                drop_frame(hwnd);
                // Tao writes its whole style back whenever a window flag changes.
                SetWindowLongPtrW(hwnd, GWL_STYLE, (GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 | WS_CAPTION | WS_SYSMENU) as isize);
            }
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let mut painted = 0;
            for active in [1, 0, 1, 0] {
                let dc = GetWindowDC(hwnd);
                for (x, y) in CORNERS {
                    SetPixel(dc, x, y, MARKER);
                    assert_eq!(GetPixel(dc, x, y), MARKER, "the test can read the window");
                }
                SendMessageW(hwnd, WM_NCACTIVATE, active, 0);
                painted += CORNERS.iter().filter(|(x, y)| GetPixel(dc, *x, *y) != MARKER).count();
                ReleaseDC(hwnd, dc);
            }
            DestroyWindow(hwnd);
            painted
        };
        assert!(painted(false) > 0, "a captioned window repaints its corners");
        assert_eq!(painted(true), 0);
    }

    const CARD: RECT = RECT { left: 500, top: 300, right: 820, bottom: 700 };

    #[test]
    fn each_edge_follows_the_pointer_and_leaves_the_opposite_one_fixed() {
        let cases = [
            (Edge::E, (500, 300, 360, 400)),
            (Edge::W, (540, 300, 280, 400)),
            (Edge::S, (500, 300, 320, 430)),
            (Edge::N, (500, 330, 320, 370)),
            (Edge::Se, (500, 300, 360, 430)),
            (Edge::Sw, (540, 300, 280, 430)),
            (Edge::Ne, (500, 330, 360, 370)),
            (Edge::Nw, (540, 330, 280, 370)),
        ];
        for (edge, expected) in cases {
            assert_eq!(parts(dragged_rect(CARD, edge, 40, 30, 1.0, WORK)), expected, "{edge:?}");
        }
    }

    #[test]
    fn a_dragged_card_stays_between_its_minimum_and_maximum_size() {
        assert_eq!(parts(dragged_rect(CARD, Edge::Se, -999, -999, 1.0, WORK)), (500, 300, 260, 160));
        assert_eq!(parts(dragged_rect(CARD, Edge::Nw, 999, 999, 1.0, WORK)), (560, 540, 260, 160));
        let wide = RECT { left: 0, top: 0, right: 3840, bottom: 2100 };
        assert_eq!(parts(dragged_rect(CARD, Edge::Se, 2000, 2000, 1.0, wide)), (500, 300, 800, 900));
        assert_eq!(parts(dragged_rect(CARD, Edge::Se, 2000, 2000, 1.5, wide)), (500, 300, 1200, 1350));
    }

    #[test]
    fn a_dragged_edge_stops_at_the_work_area() {
        assert_eq!(parts(dragged_rect(CARD, Edge::Nw, -999, -999, 1.0, WORK)), (20, 0, 800, 700));
        assert_eq!(parts(dragged_rect(CARD, Edge::Se, 999, 999, 1.0, WORK)), (500, 300, 800, 740));
    }

    #[test]
    fn a_card_shorter_than_the_minimum_grows_to_it_without_leaving_the_screen() {
        let short = RECT { left: 1600, top: 940, right: 1920, bottom: 1040 };
        assert_eq!(parts(dragged_rect(short, Edge::W, -10, 0, 1.0, WORK)), (1590, 880, 330, 160));
    }

    #[test]
    fn a_state_saved_before_custom_sizes_still_loads() {
        let old: MonitorState = serde_json::from_str(r#"{"x":10,"y":11,"collapsed":false}"#).unwrap();
        assert_eq!(old, MonitorState { x: Some(10), y: Some(11), ..Default::default() });
    }

    #[test]
    fn a_custom_size_needs_both_sides_and_is_clamped() {
        let size = |width_px, height_px| {
            let s = sanitized(MonitorState { width_px, height_px, ..Default::default() });
            (s.width_px, s.height_px)
        };
        assert_eq!(size(Some(10), Some(5000)), (Some(260), Some(900)));
        assert_eq!(size(Some(400), None), (None, None));
    }

    #[test]
    fn never_larger_than_the_work_area() {
        let small = RECT { left: 0, top: 0, right: 300, bottom: 200 };
        assert_eq!(parts(clamped(50, 50, 320, 440, small)), (0, 0, 300, 200));
    }
}
