//! Desktop shortcuts: discovery, grouping, launching and a reversible "tidy desktop" vault.
//!
//! The vault never deletes or overwrites user data. A move is written to the manifest before it
//! happens, so a crash at any point leaves a record of where each item came from.
use crate::icons::{icon_data_url, Com};
use crate::model::{
    ShortcutGroup, ShortcutItem, ShortcutKind, ShortcutSource, ShortcutsConfig, ShortcutsState, VaultReport,
    EVENT_SHORTCUTS_UPDATED,
};
use crate::settings::{config_dir, write_json_atomic};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{c_void, OsStr};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use windows_sys::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_PublicDesktop, SHGetKnownFolderPath, ShellExecuteW};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

// Declared here because windows-sys gates them behind features this crate does not enable.
#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemFree(pv: *const c_void);
}
#[link(name = "kernel32")]
extern "system" {
    fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
}

const CONFIG_FILE: &str = "shortcuts.json";
const MANIFEST_FILE: &str = "vault-manifest.json";
const POLL: Duration = Duration::from_secs(5);
const OWN_SHORTCUT: &str = "token sidebar.lnk";
const WORKSPACE_FOLDER: &str = "startups or builds";

/// Serializes tidy and restore, which both rewrite the manifest.
static VAULT_LOCK: Mutex<()> = Mutex::new(());

/// Vault file name to the path the item was moved from.
type Manifest = BTreeMap<String, String>;

struct Dirs {
    vault: PathBuf,
    desktop: PathBuf,
    public_desktop: PathBuf,
    config: PathBuf,
}

impl Dirs {
    fn of(app: &AppHandle) -> Result<Self, String> {
        let local = app.path().app_local_data_dir().map_err(|e| e.to_string())?;
        Ok(Dirs {
            vault: local.join("desktop-vault"),
            desktop: desktop_dir(),
            public_desktop: public_desktop_dir(),
            config: config_dir(app)?,
        })
    }

    /// In precedence order: the first of two same-named items wins.
    fn sources(&self) -> [(&Path, ShortcutSource); 3] {
        [
            (&self.vault, ShortcutSource::Vault),
            (&self.desktop, ShortcutSource::Desktop),
            (&self.public_desktop, ShortcutSource::PublicDesktop),
        ]
    }

    fn manifest(&self) -> PathBuf {
        self.config.join(MANIFEST_FILE)
    }
}

fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    let mut raw: *mut u16 = std::ptr::null_mut();
    let hr = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut raw) };
    let path = (hr >= 0 && !raw.is_null()).then(|| {
        let len = (0..).take_while(|&i| unsafe { *raw.add(i) } != 0).count();
        PathBuf::from(std::ffi::OsString::from_wide(unsafe { std::slice::from_raw_parts(raw, len) }))
    });
    // Must be freed whether or not the call succeeded.
    unsafe { CoTaskMemFree(raw.cast()) };
    path
}

fn desktop_dir() -> PathBuf {
    known_folder(&FOLDERID_Desktop).unwrap_or_else(|| {
        let home = PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default());
        let onedrive = home.join("OneDrive").join("Desktop");
        if onedrive.is_dir() {
            onedrive
        } else {
            home.join("Desktop")
        }
    })
}

fn public_desktop_dir() -> PathBuf {
    known_folder(&FOLDERID_PublicDesktop).unwrap_or_else(|| PathBuf::from(r"C:\Users\Public\Desktop"))
}

struct Entry {
    name: String,
    path: PathBuf,
    is_dir: bool,
}

/// The visible items of one folder, sorted by name. A missing folder is empty.
fn entries(dir: &Path) -> Vec<Entry> {
    const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<Entry> = read
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let meta = e.metadata().ok()?;
            let lower = name.to_lowercase();
            let skip = lower == "desktop.ini"
                || lower == OWN_SHORTCUT
                || name.starts_with('.')
                || meta.file_attributes() & HIDDEN_OR_SYSTEM != 0;
            let path = e.path();
            (!skip).then(|| Entry { name, is_dir: path.is_dir(), path })
        })
        .collect();
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

/// Kind and display name.
fn classify(name: &str, is_dir: bool) -> (ShortcutKind, String) {
    if is_dir {
        return (ShortcutKind::Folder, name.to_string());
    }
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    match ext.to_lowercase().as_str() {
        "lnk" | "url" => (ShortcutKind::App, stem.to_string()),
        "exe" | "bat" | "cmd" | "appref-ms" => (ShortcutKind::App, name.to_string()),
        _ => (ShortcutKind::File, name.to_string()),
    }
}

const GAMES: &[&str] = &[
    "steam", "valorant", "dota", "brawlhalla", "roblox player", "honkai", "hoyoplay", "epic games", "rockstar",
    "riot", "rainbow six", "siege", "modrinth", "lossless", "steins", "hd2", "arsenal", "game", "minecraft",
    "league", "genshin", "fortnite", "cs2",
];
const CREATE: &[&str] = &[
    "blender", "capcut", "obs", "pureref", "medal", "roblox studio", "wallpaper", "netflix", "spotify",
    "photoshop", "figma", "premiere", "davinci", "audacity", "vlc", "music", "video",
];
const BROWSERS: &[&str] = &[
    "brave", "chrome", "edge", "firefox", "zen", "opera", "arc", "zotero", "notion", "obsidian", "anki", "word",
    "excel", "powerpoint",
];

/// Keywords short or common enough to sit inside unrelated words ("search", "1Password").
const WHOLE_WORD: &[&str] = &["arc", "edge", "obs", "opera", "riot", "word", "zen"];

/// Substring match, except that `WHOLE_WORD` keywords need a word boundary. Digits may follow.
fn has_keyword(name: &str, keyword: &str) -> bool {
    name.match_indices(keyword).any(|(at, _)| {
        !WHOLE_WORD.contains(&keyword)
            || !name[..at].chars().next_back().is_some_and(char::is_alphanumeric)
                && !name[at + keyword.len()..].chars().next().is_some_and(char::is_alphabetic)
    })
}

fn auto_group(kind: &ShortcutKind, name: &str) -> &'static str {
    match kind {
        ShortcutKind::Folder => "folders",
        ShortcutKind::File => "files",
        ShortcutKind::App => {
            let name = name.to_lowercase();
            [("games", GAMES), ("create", CREATE), ("browsers", BROWSERS)]
                .into_iter()
                .find(|(_, words)| words.iter().any(|w| has_keyword(&name, w)))
                .map_or("tools", |(id, _)| id)
        }
    }
}

fn default_groups() -> Vec<ShortcutGroup> {
    [
        ("games", "Games"),
        ("create", "Create & Media"),
        ("browsers", "Browsers & Study"),
        ("tools", "Tools"),
        ("folders", "Folders"),
        ("files", "Files & Docs"),
    ]
    .into_iter()
    .map(|(id, name)| ShortcutGroup { id: id.into(), name: name.into(), icon: id.into(), custom: false })
    .collect()
}

fn default_config() -> ShortcutsConfig {
    ShortcutsConfig { groups: default_groups(), overrides: BTreeMap::new(), hidden_ids: Vec::new() }
}

/// A missing file gives defaults. An invalid one is kept as a backup, never overwritten.
fn load_config(dir: &Path) -> ShortcutsConfig {
    let path = dir.join(CONFIG_FILE);
    let Ok(text) = std::fs::read_to_string(&path) else { return default_config() };
    match serde_json::from_str::<ShortcutsConfig>(&text) {
        Ok(c) if !c.groups.is_empty() => c,
        _ => {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let _ = std::fs::rename(&path, dir.join(format!("{CONFIG_FILE}.corrupt-{secs}.bak")));
            default_config()
        }
    }
}

fn save_config(dir: &Path, config: &ShortcutsConfig) -> Result<(), String> {
    if config.groups.is_empty() {
        return Err("At least one group is required".into());
    }
    let mut ids = BTreeSet::new();
    if !config.groups.iter().all(|g| !g.id.is_empty() && ids.insert(g.id.as_str())) {
        return Err("Group ids must be unique and not empty".into());
    }
    write_json_atomic(&dir.join(CONFIG_FILE), config)
}

/// An error means the file exists but cannot be trusted; callers that write must then stop.
fn load_manifest(path: &Path) -> Result<Manifest, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{} is damaged: {e}", path.display())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Manifest::new()),
        Err(e) => Err(format!("Could not read {}: {e}", path.display())),
    }
}

/// The user's override if that group still exists, else the automatic one, else "tools" or the first group.
fn group_for(id: &str, kind: &ShortcutKind, name: &str, config: &ShortcutsConfig) -> String {
    let exists = |g: &str| config.groups.iter().any(|x| x.id == g);
    let wanted = config.overrides.get(id).map(String::as_str).filter(|g| exists(g));
    let chosen = wanted.unwrap_or_else(|| auto_group(kind, name));
    if exists(chosen) {
        chosen.to_string()
    } else if exists("tools") {
        "tools".to_string()
    } else {
        config.groups.first().map(|g| g.id.clone()).unwrap_or_default()
    }
}

fn build_state(dirs: &Dirs, config: ShortcutsConfig, icon: impl Fn(&Path) -> Option<String>) -> ShortcutsState {
    // Only display needs it here, so a damaged manifest must not hide the shortcuts.
    let manifest = load_manifest(&dirs.manifest()).unwrap_or_default();
    let mut seen = BTreeSet::new();
    let mut items = Vec::new();
    let (mut vault_count, mut desktop_count) = (0, 0);
    for (dir, source) in dirs.sources() {
        for entry in entries(dir) {
            let id = entry.name.to_lowercase();
            if !seen.insert(id.clone()) {
                continue;
            }
            let path = entry.path.to_string_lossy().into_owned();
            let original_path = match source {
                ShortcutSource::Vault => {
                    vault_count += 1;
                    manifest.get(&entry.name).cloned().unwrap_or_else(|| path.clone())
                }
                _ => {
                    desktop_count += 1;
                    path.clone()
                }
            };
            let (kind, name) = classify(&entry.name, entry.is_dir);
            items.push(ShortcutItem {
                group_id: group_for(&id, &kind, &name, &config),
                icon_data_url: icon(&entry.path),
                hidden: config.hidden_ids.contains(&id),
                source,
                id,
                name,
                path,
                original_path,
                kind,
            });
        }
    }
    items.sort_by_key(|i| i.name.to_lowercase());
    ShortcutsState { groups: config.groups, items, vault_count, desktop_count }
}

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

/// Renames without ever replacing an existing target (`std::fs::rename` would).
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (wide(from), wide(to));
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Moves a file or folder to a path that does not exist yet.
fn move_item(from: &Path, to: &Path) -> io::Result<()> {
    const NOT_SAME_DEVICE: i32 = 17;
    match rename_new(from, to) {
        Err(e) if e.raw_os_error() == Some(NOT_SAME_DEVICE) => copy_then_delete(from, to),
        other => other,
    }
}

fn copy_then_delete(from: &Path, to: &Path) -> io::Result<()> {
    if to.symlink_metadata().is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let is_dir = from.symlink_metadata()?.is_dir();
    if let Err(e) = copy_tree(from, to) {
        let _ = remove(to);
        return Err(e);
    }
    remove(from).map_err(|e| {
        // A folder may be half deleted by now, so its copy is the only complete one: keep it.
        if is_dir {
            io::Error::other(format!("copied, but the original could not be fully removed: {e}"))
        } else {
            let _ = remove(to);
            e
        }
    })
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    let meta = from.symlink_metadata()?;
    if meta.is_symlink() {
        return Err(io::Error::other("contains a link that cannot be copied to another drive"));
    }
    if !meta.is_dir() {
        return std::fs::copy(from, to).map(|_| ());
    }
    std::fs::create_dir(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        copy_tree(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

fn remove(path: &Path) -> io::Result<()> {
    if path.symlink_metadata()?.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

/// True if the item, or anything inside it, exists only in OneDrive's cloud.
/// Moving such a placeholder out of the synced folder can lose its content.
fn online_only(path: &Path) -> bool {
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
    walkdir::WalkDir::new(path)
        .into_iter()
        .filter_map(Result::ok)
        .any(|e| e.metadata().is_ok_and(|m| m.file_attributes() & (OFFLINE | RECALL_ON_DATA_ACCESS) != 0))
}

/// True if `path` is `dir` or lies inside it. Windows paths ignore case.
fn within(path: &Path, dir: &Path) -> bool {
    let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    lower(path).starts_with(lower(dir))
}

/// `name`, or `name (2).ext` and so on until it is free in the vault and the manifest.
fn free_name(vault: &Path, manifest: &Manifest, name: &str, is_dir: bool) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if !is_dir && dot > 0 => name.split_at(dot),
        _ => (name, ""),
    };
    let taken = |candidate: &str| {
        vault.join(candidate).symlink_metadata().is_ok()
            || manifest.keys().any(|k| k.to_lowercase() == candidate.to_lowercase())
    };
    std::iter::once(name.to_string())
        .chain((2..).map(|n| format!("{stem} ({n}){ext}")))
        .find(|c| !taken(c))
        .expect("endless candidates")
}

/// Moves desktop items into the vault. `protected` are paths that must stay where they are.
fn tidy(dirs: &Dirs, protected: &[PathBuf]) -> Result<VaultReport, String> {
    let _lock = VAULT_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let manifest_path = dirs.manifest();
    let mut manifest = load_manifest(&manifest_path)?;
    std::fs::create_dir_all(&dirs.vault).map_err(|e| format!("Could not create the vault: {e}"))?;
    let mut report = VaultReport { moved: 0, skipped: Vec::new() };

    for dir in [&dirs.desktop, &dirs.public_desktop] {
        for entry in entries(dir) {
            let in_use = entry.name.to_lowercase() == WORKSPACE_FOLDER && entry.is_dir
                || protected.iter().any(|p| within(p, &entry.path))
                || within(&dirs.vault, &entry.path);
            if in_use {
                continue;
            }
            if online_only(&entry.path) {
                report.skipped.push(format!("{} (online-only OneDrive content)", entry.name));
                continue;
            }
            let vault_name = free_name(&dirs.vault, &manifest, &entry.name, entry.is_dir);
            let target = dirs.vault.join(&vault_name);
            // Record first: if the app dies during the move, the origin is already on disk.
            manifest.insert(vault_name.clone(), entry.path.to_string_lossy().into_owned());
            write_json_atomic(&manifest_path, &manifest)?;
            match move_item(&entry.path, &target) {
                Ok(()) => report.moved += 1,
                Err(e) => {
                    report.skipped.push(format!("{} ({e})", entry.name));
                    // Keep the record if anything reached the vault.
                    if target.symlink_metadata().is_err() {
                        manifest.remove(&vault_name);
                        write_json_atomic(&manifest_path, &manifest)?;
                    }
                }
            }
        }
    }
    Ok(report)
}

/// Moves every recorded item back where it came from, without overwriting anything.
fn restore(dirs: &Dirs) -> Result<VaultReport, String> {
    let _lock = VAULT_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let manifest_path = dirs.manifest();
    let mut manifest = load_manifest(&manifest_path)?;
    let mut report = VaultReport { moved: 0, skipped: Vec::new() };

    for (name, original) in manifest.clone() {
        let source = dirs.vault.join(&name);
        let target = PathBuf::from(&original);
        let in_vault = source.symlink_metadata().is_ok();
        let at_origin = target.symlink_metadata().is_ok();
        if !in_vault {
            if !at_origin {
                report.skipped.push(format!("{name} (no longer in the vault)"));
                continue;
            }
            // Already back, or it never left.
        } else if at_origin {
            report.skipped.push(format!("{name} (something already exists at {original})"));
            continue;
        } else {
            let parent = target.parent().map_or(Ok(()), std::fs::create_dir_all);
            if let Err(e) = parent.and_then(|_| move_item(&source, &target)) {
                report.skipped.push(format!("{name} ({e})"));
                continue;
            }
            report.moved += 1;
        }
        manifest.remove(&name);
        write_json_atomic(&manifest_path, &manifest)?;
    }

    for entry in entries(&dirs.vault) {
        if !manifest.contains_key(&entry.name) {
            report.skipped.push(format!("{} (original location unknown, left in the vault)", entry.name));
        }
    }
    Ok(report)
}

/// Every name in the three folders, to notice changes cheaply.
fn listing(dirs: &Dirs) -> Vec<Vec<String>> {
    dirs.sources().into_iter().map(|(dir, _)| entries(dir).into_iter().map(|e| e.name).collect()).collect()
}

fn emit(app: &AppHandle) {
    let _ = app.emit(EVENT_SHORTCUTS_UPDATED, ());
}

fn state(app: &AppHandle) -> Result<ShortcutsState, String> {
    let dirs = Dirs::of(app)?;
    let cache = dirs.config.join("icon-cache");
    Ok(build_state(&dirs, load_config(&dirs.config), |p| icon_data_url(p, &cache)))
}

/// Watches the three folders and tells the UI when their contents change.
pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    let app = app.clone();
    std::thread::Builder::new().name("shortcuts-poll".into()).spawn(move || {
        let Ok(dirs) = Dirs::of(&app) else { return };
        let mut last = listing(&dirs);
        loop {
            std::thread::sleep(POLL);
            let now = listing(&dirs);
            if now != last {
                last = now;
                emit(&app);
            }
        }
    })?;
    Ok(())
}

// The `async` commands run off the main thread, so slow disks and icon loading do not freeze the UI.

#[tauri::command(async)]
pub fn get_shortcuts(app: AppHandle) -> Result<ShortcutsState, String> {
    state(&app)
}

#[tauri::command(async)]
pub fn launch_shortcut(path: String) -> Result<(), String> {
    let target = Path::new(&path);
    if !target.is_absolute() || !target.exists() {
        return Err(format!("Not found: {path}"));
    }
    let _com = Com::init();
    let (verb, file) = (wide("open"), wide(target));
    let folder = target.parent().map(wide);
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            folder.as_ref().map_or(std::ptr::null(), |f| f.as_ptr()),
            SW_SHOWNORMAL,
        )
    };
    // Values above 32 mean success.
    if result as usize > 32 {
        Ok(())
    } else {
        Err(format!("Windows could not open {path} (error {})", result as usize))
    }
}

#[tauri::command(async)]
pub fn open_shortcut_location(path: String) -> Result<(), String> {
    // A quote cannot occur in a Windows path and would break out of the argument below.
    if path.contains('"') || !Path::new(&path).exists() {
        return Err(format!("Not found: {path}"));
    }
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{path}\""))
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not open Explorer: {e}"))
}

#[tauri::command(async)]
pub fn save_shortcuts_config(app: AppHandle, config: ShortcutsConfig) -> Result<ShortcutsState, String> {
    save_config(&config_dir(&app)?, &config)?;
    emit(&app);
    state(&app)
}

#[tauri::command(async)]
pub fn tidy_desktop(app: AppHandle) -> Result<VaultReport, String> {
    let protected: Vec<PathBuf> =
        [std::env::current_exe(), std::env::current_dir()].into_iter().flatten().collect();
    let result = tidy(&Dirs::of(&app)?, &protected);
    // Even a failed run may have moved items.
    emit(&app);
    result
}

#[tauri::command(async)]
pub fn restore_desktop(app: AppHandle) -> Result<VaultReport, String> {
    let result = restore(&Dirs::of(&app)?);
    emit(&app);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, Dirs) {
        let root = tempfile::tempdir().unwrap();
        let dirs = Dirs {
            vault: root.path().join("vault"),
            desktop: root.path().join("desktop"),
            public_desktop: root.path().join("public"),
            config: root.path().join("config"),
        };
        std::fs::create_dir_all(&dirs.desktop).unwrap();
        std::fs::create_dir_all(&dirs.public_desktop).unwrap();
        (root, dirs)
    }

    fn write(path: PathBuf, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(path: PathBuf) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    fn item<'a>(state: &'a ShortcutsState, id: &str) -> &'a ShortcutItem {
        state.items.iter().find(|i| i.id == id).unwrap_or_else(|| panic!("no item {id}"))
    }

    #[test]
    fn apps_folders_and_files_are_categorized() {
        let group = |name: &str, is_dir| {
            let (kind, display) = classify(name, is_dir);
            auto_group(&kind, &display)
        };
        for (name, expected) in [
            ("Dota 2.url", "games"),
            ("Roblox Player.lnk", "games"),
            ("Tom Clancy's Rainbow Six® Siege X.url", "games"),
            ("Roblox Studio.lnk", "create"),
            ("Blender 5.3.lnk", "create"),
            ("HD2Arsenal.lnk", "games"),
            ("OBS Studio.url", "create"),
            ("Obsidian.lnk", "browsers"),
            ("Zen.exe", "browsers"),
            ("1Password.lnk", "tools"),
            ("Everything Search.lnk", "tools"),
            ("Discord.lnk", "tools"),
            ("video notes.pdf", "files"),
        ] {
            assert_eq!(group(name, false), expected, "{name}");
        }
        assert_eq!(group("Games", true), "folders");
        assert!(matches!(classify("a.LNK", false), (ShortcutKind::App, n) if n == "a"));
        assert!(matches!(classify("run.cmd", false), (ShortcutKind::App, n) if n == "run.cmd"));
    }

    #[test]
    fn scan_skips_junk_and_prefers_vault_then_user_desktop() {
        let (_root, dirs) = fixture();
        write(dirs.vault.join("Steam.lnk"), "vault");
        write(dirs.desktop.join("steam.lnk"), "user");
        write(dirs.desktop.join("Brave.lnk"), "user");
        write(dirs.public_desktop.join("Brave.lnk"), "public");
        for junk in ["desktop.ini", ".secret", "Token Sidebar.lnk"] {
            write(dirs.desktop.join(junk), "");
        }
        let state = build_state(&dirs, default_config(), |_| None);
        assert_eq!(state.items.len(), 2);
        assert!(matches!(item(&state, "steam.lnk").source, ShortcutSource::Vault));
        assert!(matches!(item(&state, "brave.lnk").source, ShortcutSource::Desktop));
        assert_eq!((state.vault_count, state.desktop_count), (1, 1));
    }

    #[test]
    fn config_persists_overrides_and_hidden_items() {
        let (_root, dirs) = fixture();
        write(dirs.desktop.join("Discord.lnk"), "");
        write(dirs.desktop.join("notes.txt"), "");
        let mut config = load_config(&dirs.config);
        assert_eq!(config.groups.len(), 6);
        config.overrides.insert("discord.lnk".into(), "games".into());
        config.overrides.insert("notes.txt".into(), "deleted-group".into());
        config.hidden_ids.push("notes.txt".into());
        save_config(&dirs.config, &config).unwrap();

        let state = build_state(&dirs, load_config(&dirs.config), |_| None);
        assert_eq!(item(&state, "discord.lnk").group_id, "games");
        assert!(!item(&state, "discord.lnk").hidden);
        assert_eq!(item(&state, "notes.txt").group_id, "files");
        assert!(item(&state, "notes.txt").hidden);

        config.groups.clear();
        assert!(save_config(&dirs.config, &config).is_err());
        assert_eq!(load_config(&dirs.config).groups.len(), 6);
    }

    #[test]
    fn damaged_config_is_backed_up() {
        let (_root, dirs) = fixture();
        write(dirs.config.join(CONFIG_FILE), "{ nope");
        assert_eq!(load_config(&dirs.config).groups.len(), 6);
        let kept = std::fs::read_dir(&dirs.config).unwrap().flatten().next().unwrap();
        assert_eq!(read(kept.path()), "{ nope");
    }

    #[test]
    fn tidy_then_restore_puts_every_item_back() {
        let (root, dirs) = fixture();
        write(dirs.desktop.join("Steam.lnk"), "user steam");
        write(dirs.public_desktop.join("Steam.lnk"), "public steam");
        write(dirs.desktop.join("Coding").join("main.rs"), "code");
        write(dirs.desktop.join("Token Sidebar.lnk"), "keep");
        write(dirs.desktop.join("desktop.ini"), "keep");
        write(dirs.desktop.join("Startups or Builds").join("app.txt"), "keep");
        write(dirs.desktop.join("Workspace").join("repo").join("x"), "keep");
        let protected = [root.path().join("desktop").join("workspace").join("repo")];

        let report = tidy(&dirs, &protected).unwrap();
        assert_eq!((report.moved, report.skipped.len()), (3, 0));
        for kept in ["Token Sidebar.lnk", "desktop.ini", "Startups or Builds", "Workspace"] {
            assert!(dirs.desktop.join(kept).exists(), "{kept}");
        }
        assert!(!dirs.desktop.join("Steam.lnk").exists());
        assert_eq!(read(dirs.vault.join("Steam (2).lnk")), "public steam");
        let manifest = load_manifest(&dirs.manifest()).unwrap();
        assert_eq!(manifest["Steam (2).lnk"], dirs.public_desktop.join("Steam.lnk").to_string_lossy());
        let state = build_state(&dirs, default_config(), |_| None);
        assert_eq!(item(&state, "coding").original_path, dirs.desktop.join("Coding").to_string_lossy());

        let report = restore(&dirs).unwrap();
        assert_eq!((report.moved, report.skipped.len()), (3, 0));
        assert_eq!(read(dirs.desktop.join("Steam.lnk")), "user steam");
        assert_eq!(read(dirs.public_desktop.join("Steam.lnk")), "public steam");
        assert_eq!(read(dirs.desktop.join("Coding").join("main.rs")), "code");
        assert!(load_manifest(&dirs.manifest()).unwrap().is_empty());
    }

    #[test]
    fn restore_never_overwrites() {
        let (_root, dirs) = fixture();
        write(dirs.desktop.join("a.txt"), "old");
        tidy(&dirs, &[]).unwrap();
        write(dirs.desktop.join("a.txt"), "new");
        let report = restore(&dirs).unwrap();
        assert_eq!((report.moved, report.skipped.len()), (0, 1));
        assert_eq!(read(dirs.desktop.join("a.txt")), "new");
        assert_eq!(read(dirs.vault.join("a.txt")), "old");
        assert_eq!(load_manifest(&dirs.manifest()).unwrap().len(), 1);
    }

    #[test]
    fn a_locked_file_is_skipped_and_the_rest_still_move() {
        use std::os::windows::fs::OpenOptionsExt;
        let (_root, dirs) = fixture();
        write(dirs.desktop.join("locked.txt"), "x");
        write(dirs.desktop.join("free.txt"), "y");
        let _held = std::fs::OpenOptions::new().read(true).share_mode(0).open(dirs.desktop.join("locked.txt")).unwrap();
        let report = tidy(&dirs, &[]).unwrap();
        assert_eq!(report.moved, 1);
        assert!(report.skipped[0].starts_with("locked.txt ("));
        assert_eq!(load_manifest(&dirs.manifest()).unwrap().keys().collect::<Vec<_>>(), ["free.txt"]);
    }

    #[test]
    fn damaged_manifest_stops_tidy_and_restore() {
        let (_root, dirs) = fixture();
        write(dirs.desktop.join("a.txt"), "x");
        write(dirs.manifest(), "{ nope");
        assert!(tidy(&dirs, &[]).is_err());
        assert!(restore(&dirs).is_err());
        assert!(dirs.desktop.join("a.txt").exists());
        assert_eq!(read(dirs.manifest()), "{ nope");
    }

    #[test]
    fn cross_drive_fallback_copies_folders_and_refuses_to_replace() {
        let (root, _dirs) = fixture();
        let (from, to) = (root.path().join("from"), root.path().join("to"));
        write(from.join("sub").join("f"), "data");
        copy_then_delete(&from, &to).unwrap();
        assert!(!from.exists());
        assert_eq!(read(to.join("sub").join("f")), "data");
        write(from.clone(), "other");
        assert!(copy_then_delete(&from, &to).is_err());
        assert!(rename_new(&from, &to.join("sub").join("f")).is_err());
        assert_eq!(read(to.join("sub").join("f")), "data");
    }

    #[test]
    fn user_desktop_resolves_to_a_real_folder() {
        assert!(desktop_dir().is_dir());
        assert!(public_desktop_dir().is_dir());
    }
}
