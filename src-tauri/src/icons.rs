//! Real Windows shell icons as `data:image/png;base64,...`, cached on disk. No image or base64 crates.
//!
//! The image has the size Windows gives the "large" icon: 32x32 at 100% scaling, larger in a
//! DPI-aware process on a scaled display. The UI scales it.
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::Mutex;
use std::time::UNIX_EPOCH;
use windows_sys::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS,
    HBITMAP, HDC,
};
use windows_sys::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

// Declared here because windows-sys gates them behind features this crate does not enable.
#[link(name = "shell32")]
extern "system" {
    fn SHGetFileInfoW(path: *const u16, attributes: u32, info: *mut SHFILEINFOW, size: u32, flags: u32) -> usize;
}
#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(reserved: *const c_void, flags: u32) -> i32;
    fn CoUninitialize();
}

/// Shell icon lookups are not reliably thread safe.
static SHELL: Mutex<()> = Mutex::new(());

/// COM for the current thread, needed by the shell to resolve shortcuts and to launch things.
pub(crate) struct Com(bool);

impl Com {
    pub(crate) fn init() -> Self {
        const APARTMENT_THREADED: u32 = 0x2;
        // Fails only when the thread already runs COM in another mode, which works too.
        Com(unsafe { CoInitializeEx(std::ptr::null(), APARTMENT_THREADED) } >= 0)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}

struct Icon(HICON);

impl Drop for Icon {
    fn drop(&mut self) {
        unsafe { DestroyIcon(self.0) };
    }
}

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { DeleteObject(self.0) };
        }
    }
}

struct ScreenDc(HDC);

impl Drop for ScreenDc {
    fn drop(&mut self) {
        unsafe { ReleaseDC(std::ptr::null_mut(), self.0) };
    }
}

/// Icon of any file, shortcut, program or folder. `None` if Windows has none or the path is gone.
pub fn icon_data_url(path: &Path, cache_dir: &Path) -> Option<String> {
    let cached = cache_dir.join(format!("{:016x}.png", cache_key(path)?));
    if let Ok(png) = std::fs::read(&cached) {
        if png.starts_with(PNG_MAGIC) {
            return Some(data_url(&png));
        }
    }
    let (w, h, rgba) = extract_rgba(path)?;
    let png = encode_png(w, h, &rgba);
    // A failed cache write only costs speed.
    if std::fs::create_dir_all(cache_dir).is_ok() {
        let tmp = cached.with_extension("tmp");
        if std::fs::write(&tmp, &png).and_then(|_| std::fs::rename(&tmp, &cached)).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
    Some(data_url(&png))
}

fn data_url(png: &[u8]) -> String {
    format!("data:image/png;base64,{}", base64(png))
}

/// FNV-1a over canonical path, modified time and size, so a changed file gets a new icon.
fn cache_key(path: &Path) -> Option<u64> {
    let meta = std::fs::metadata(path).ok()?;
    let canonical = std::fs::canonicalize(path).ok()?;
    let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    let text = format!("{}|{modified}|{}", canonical.to_string_lossy().to_lowercase(), meta.len());
    Some(text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)))
}

/// Width, height and top-down RGBA pixels.
fn extract_rgba(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let _guard = SHELL.lock().unwrap_or_else(|p| p.into_inner());
    let _com = Com::init();
    let mut info: SHFILEINFOW = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<SHFILEINFOW>() as u32;
    let ok = unsafe { SHGetFileInfoW(wide.as_ptr(), 0, &mut info, size, SHGFI_ICON | SHGFI_LARGEICON) };
    if ok == 0 || info.hIcon.is_null() {
        return None;
    }
    let icon = Icon(info.hIcon);
    icon_pixels(icon.0)
}

fn icon_pixels(icon: HICON) -> Option<(u32, u32, Vec<u8>)> {
    let mut info: ICONINFO = unsafe { std::mem::zeroed() };
    if unsafe { GetIconInfo(icon, &mut info) } == 0 {
        return None;
    }
    // GetIconInfo hands over copies that we must delete.
    let color = Bitmap(info.hbmColor);
    let mask = Bitmap(info.hbmMask);
    let dc = ScreenDc(unsafe { GetDC(std::ptr::null_mut()) });
    if dc.0.is_null() {
        return None;
    }

    let source = if color.0.is_null() { mask.0 } else { color.0 };
    let mut bm: BITMAP = unsafe { std::mem::zeroed() };
    let bm_size = std::mem::size_of::<BITMAP>() as i32;
    if unsafe { GetObjectW(source, bm_size, (&mut bm as *mut BITMAP).cast()) } == 0 {
        return None;
    }
    let width = u32::try_from(bm.bmWidth).ok().filter(|w| (1..=256).contains(w))?;
    // A monochrome icon has no color bitmap: its mask holds the AND half above the XOR half.
    let rows = u32::try_from(bm.bmHeight).ok()?;
    let height = if color.0.is_null() { rows / 2 } else { rows };
    if !(1..=256).contains(&height) {
        return None;
    }
    let plane = (width * height * 4) as usize;

    let (mut pixels, mask_pixels) = if color.0.is_null() {
        let mut both = dib_bits(dc.0, mask.0, width, rows)?;
        let xor = both.split_off(plane);
        (xor, both)
    } else {
        (dib_bits(dc.0, color.0, width, height)?, dib_bits(dc.0, mask.0, width, height)?)
    };
    pixels.truncate(plane);
    bgra_to_rgba(&mut pixels, &mask_pixels);
    Some((width, height, pixels))
}

/// The bitmap as top-down 32-bit BGRA.
fn dib_bits(dc: HDC, bitmap: HBITMAP, width: u32, height: u32) -> Option<Vec<u8>> {
    let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
    info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = width as i32;
    info.bmiHeader.biHeight = -(height as i32);
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = 0; // BI_RGB
    let mut buf = vec![0u8; (width * height * 4) as usize];
    let lines = unsafe { GetDIBits(dc, bitmap, 0, height, buf.as_mut_ptr().cast(), &mut info, DIB_RGB_COLORS) };
    (lines == height as i32).then_some(buf)
}

/// Swaps to RGBA. Icons without an alpha channel take their transparency from the mask (white = clear).
fn bgra_to_rgba(pixels: &mut [u8], mask: &[u8]) {
    let no_alpha = pixels.chunks_exact(4).all(|p| p[3] == 0);
    for (p, m) in pixels.chunks_exact_mut(4).zip(mask.chunks_exact(4)) {
        p.swap(0, 2);
        if no_alpha {
            p[3] = if m[0] == 0 { 255 } else { 0 };
        }
    }
}

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

/// 8-bit RGBA PNG with uncompressed (stored) deflate blocks.
fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(rgba.len() + height as usize);
    for row in rgba.chunks_exact(width as usize * 4) {
        raw.push(0); // filter: none
        raw.extend_from_slice(row);
    }

    let mut zlib = vec![0x78, 0x01];
    let mut blocks = raw.chunks(0xffff).peekable();
    while let Some(block) = blocks.next() {
        let len = block.len() as u16;
        zlib.push(u8::from(blocks.peek().is_none()));
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]); // depth 8, RGBA, deflate, adaptive, no interlace

    let mut png = PNG_MAGIC.to_vec();
    for (kind, data) in [(b"IHDR", &header), (b"IDAT", &zlib), (b"IEND", &Vec::new())] {
        png.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = png.len();
        png.extend_from_slice(kind);
        png.extend_from_slice(data);
        let crc = crc32(&png[start..]);
        png.extend_from_slice(&crc.to_be_bytes());
    }
    png
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |crc, &b| {
        (0..8).fold(crc ^ u32::from(b), |c, _| if c & 1 == 1 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 })
    })
}

fn adler32(data: &[u8]) -> u32 {
    let (a, b) = data.iter().fold((1u32, 0u32), |(a, b), &x| {
        let a = (a + u32::from(x)) % 65521;
        (a, (b + a) % 65521)
    });
    (b << 16) | a
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (0..3).fold(0u32, |n, i| (n << 8) | u32::from(chunk.get(i).copied().unwrap_or(0)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks chunk CRCs and the zlib checksum, and returns (width, height, pixels).
    fn decode(png: &[u8]) -> (u32, u32, Vec<u8>) {
        assert!(png.starts_with(PNG_MAGIC));
        let be = |b: &[u8]| u32::from_be_bytes(b.try_into().unwrap());
        let mut rest = &png[8..];
        let mut chunks = Vec::new();
        while !rest.is_empty() {
            let len = be(&rest[..4]) as usize;
            assert_eq!(crc32(&rest[4..8 + len]), be(&rest[8 + len..12 + len]));
            chunks.push((rest[4..8].to_vec(), rest[8..8 + len].to_vec()));
            rest = &rest[12 + len..];
        }
        let names: Vec<_> = chunks.iter().map(|c| c.0.as_slice()).collect();
        assert_eq!(names, [b"IHDR", b"IDAT", b"IEND"]);
        let (w, h) = (be(&chunks[0].1[..4]), be(&chunks[0].1[4..8]));
        let z = &chunks[1].1;
        let mut raw = Vec::new();
        let mut at = 2;
        loop {
            let last = z[at] == 1;
            let len = u16::from_le_bytes([z[at + 1], z[at + 2]]);
            assert_eq!(!len, u16::from_le_bytes([z[at + 3], z[at + 4]]));
            raw.extend_from_slice(&z[at + 5..at + 5 + len as usize]);
            at += 5 + len as usize;
            if last {
                break;
            }
        }
        assert_eq!(adler32(&raw), be(&z[at..]));
        let pixels = raw.chunks_exact(w as usize * 4 + 1).flat_map(|row| row[1..].to_vec()).collect();
        (w, h, pixels)
    }

    #[test]
    fn checksums_and_base64_match_known_values() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
        for (input, expected) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(input.as_bytes()), expected);
        }
    }

    #[test]
    fn png_roundtrips_including_multiple_deflate_blocks() {
        for side in [2u32, 200] {
            let rgba: Vec<u8> = (0..side * side * 4).map(|i| (i % 251) as u8).collect();
            assert_eq!(decode(&encode_png(side, side, &rgba)), (side, side, rgba));
        }
    }

    #[test]
    fn mask_supplies_alpha_only_when_the_icon_has_none() {
        let mut legacy = vec![1, 2, 3, 0, 4, 5, 6, 0];
        bgra_to_rgba(&mut legacy, &[0, 0, 0, 0, 255, 255, 255, 0]);
        assert_eq!(legacy, [3, 2, 1, 255, 6, 5, 4, 0]);
        let mut modern = vec![1, 2, 3, 128, 4, 5, 6, 0];
        bgra_to_rgba(&mut modern, &[255; 8]);
        assert_eq!(modern, [3, 2, 1, 128, 6, 5, 4, 0]);
    }

    #[test]
    fn real_windows_icons_are_visible_and_cached() {
        let cache = tempfile::tempdir().unwrap();
        for path in [r"C:\Windows\notepad.exe", r"C:\Windows"] {
            let (w, h, rgba) = extract_rgba(Path::new(path)).expect(path);
            assert_eq!(w, h);
            assert!(rgba.chunks_exact(4).any(|p| p[3] != 0), "{path} is fully transparent");
            let first = icon_data_url(Path::new(path), cache.path()).expect(path);
            assert!(first.starts_with("data:image/png;base64,iVBORw0KGgo"));
            assert_eq!(icon_data_url(Path::new(path), cache.path()).unwrap(), first);
        }
        assert_eq!(std::fs::read_dir(cache.path()).unwrap().count(), 2);
        assert_eq!(icon_data_url(Path::new(r"C:\no\such\file"), cache.path()), None);
    }

    #[test]
    fn repeated_extraction_leaks_no_gdi_or_user_objects() {
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        #[link(name = "user32")]
        extern "system" {
            fn GetGuiResources(process: *mut c_void, flags: u32) -> u32;
        }
        let count = |kind| unsafe { GetGuiResources(GetCurrentProcess(), kind) };
        let notepad = Path::new(r"C:\Windows\notepad.exe");
        // Warm up whatever the shell allocates once.
        for _ in 0..5 {
            extract_rgba(notepad).unwrap();
        }
        let before = (count(0), count(1));
        for _ in 0..300 {
            extract_rgba(notepad).unwrap();
        }
        // Other tests run in parallel, so allow noise far below one object per call.
        assert!(count(0) < before.0 + 60, "GDI objects grew from {} to {}", before.0, count(0));
        assert!(count(1) < before.1 + 60, "USER objects grew from {} to {}", before.1, count(1));
    }
}
