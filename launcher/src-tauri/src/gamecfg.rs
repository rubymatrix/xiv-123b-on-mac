//! The game's own start-up settings: what ffxivconfig.exe edits.
//!
//! Two files in `<My Documents>/My Games/FINAL FANTASY XIV`, read once when the game starts:
//!
//! - `config.sys`: 0x2AC bytes. 24 little-endian u32s (magic, then display, graphics, sound,
//!   font and network settings), the system font name as wchar[32] at 0x60 and the screenshot
//!   folder as wchar[262] at 0xA0.
//! - `config.pad`: 0x148 bytes. Magic, the chosen DirectInput device's instance and product
//!   GUIDs, "use in the background", the stick dead zone, and which pad input drives each of the
//!   game's 24 pad functions.
//!
//! Fields are documented in client/docs/config_sys.md (ffxiv-pc) and tools/xiv_config.py.
//! Bytes this module does not know about are kept as they are.
//!
//! In-game settings (volumes, keys, HUD layout, macros) are not here: the game saves those
//! itself under `user/<character id>/`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const SYS_SIZE: usize = 0x2AC;
const SYS_MAGIC: u32 = 0x2012_0419;
/// 19 dwords, no font fields. The game converts it on reading.
const SYS_MAGIC_OLDEST: u32 = 0x2010_0706;
/// 24 dwords and the font name, no screenshot folder.
const SYS_MAGIC_OLD: u32 = 0x2010_1020;
const FONT_OFF: usize = 0x60;
const FONT_CHARS: usize = 32;
const SHOT_OFF: usize = 0xA0;
const SHOT_CHARS: usize = (SYS_SIZE - SHOT_OFF) / 2;

/// The game's defaults when there is no file.
const SYS_DEFAULTS: [u32; 24] = [
    SYS_MAGIC, 0, 0xD800, 0, 0, 1280, 720, 7, 4, 0, 1, 2, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 2, 1,
];

const PAD_SIZE: usize = 0x148;
const PAD_MAGIC: u32 = 0x2010_0211;
const PAD_MAP_OFF: usize = 0x2C;
pub const PAD_FUNCTIONS: usize = 24;

/// The first pad as the recompiled client reports it (runtime dinput.c): instance "SIGN" + 0,
/// an Xbox 360 controller's product GUID. host/xivboot.c writes the same.
const RECOMP_PAD_GUIDS: [u8; 32] = [
    0x53, 0x49, 0x47, 0x4E, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0x5E, 0x04, 0x8E, 0x02, 0, 0, 0, 0, 0, 0, b'P', b'I', b'D', b'V', b'I', b'D',
];

/// ffxivconfig.exe's "XInput Compliant Gamepad" preset.
pub const XINPUT_PRESET: [i8; PAD_FUNCTIONS] = [
    0x22, 0x23, 0x20, 0x21, 0x26, 0x27, 0x24, 0x25, 0x2A, 0x2B, 0x28, 0x29, //
    0x09, 0x07, 0x06, 0x08, 0x04, 0x2D, 0x02, 0x05, 0x2F, 0x03, 0x00, 0x01,
];

/// Everything ffxivconfig.exe offers, by name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GameConfig {
    /// 0 automatic, 1 use, 2 do not use.
    pub upnp: u32,
    /// 55296-55551.
    pub port: u32,
    pub adapter: u32,
    pub fullscreen: bool,
    pub width: u32,
    pub height: u32,
    /// 0-9: the 3D scene at 30, 40, 50, 60, 70, 80, 90, 100, 150 or 195 % of the window.
    pub general_quality: u32,
    /// 0-4: 20 to 100 % in steps of 20.
    pub background_quality: u32,
    /// Samples: 0, 2, 4 or 8.
    pub msaa: u32,
    /// 0-4, lowest to highest.
    pub shadow: u32,
    pub ambient_occlusion: bool,
    pub depth_of_field: bool,
    pub disable_cutscene_effects: bool,
    /// 0 high, 1 standard, 2 low.
    pub texture_quality: u32,
    /// 0 highest (16x anisotropic) to 3 low (none).
    pub texture_filter: u32,
    /// 0-4: 60, 30, 20, 15 or 10 frames a second.
    pub fps_limit: u32,
    pub disable_sound: bool,
    pub sound_in_background: bool,
    pub hardware_cursor: bool,
    pub use_system_font: bool,
    pub font_name: String,
    pub font_quality: u32,
    /// 0 fine, 1 normal, 2 thick, 3 thickest.
    pub font_thickness: u32,
    /// Empty: `screenshots` beside config.sys.
    pub screenshot_dir: String,
    pub pad: PadConfig,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PadConfig {
    /// A device is chosen. Without one the game opens no gamepad.
    pub has_device: bool,
    pub background: bool,
    pub dead_zone: u32,
    /// The input for each game function, -1 for none.
    pub map: Vec<i32>,
}

/// What the settings window shows: the folder, whether the files exist, their settings.
#[derive(Clone, Debug, Serialize)]
pub struct GameSettings {
    pub folder: PathBuf,
    pub exists: bool,
    /// For the recompiled client, which has no multisampling or Windows fonts yet.
    pub recomp: bool,
    pub config: GameConfig,
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap())
}

fn put_u32(b: &mut [u8], i: usize, v: u32) {
    b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
}

fn wstr(b: &[u8], off: usize, chars: usize) -> String {
    let units: Vec<u16> = b[off..off + chars * 2]
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&c| c != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

fn put_wstr(b: &mut [u8], off: usize, chars: usize, s: &str, what: &str) -> Result<(), String> {
    let units: Vec<u16> = s.encode_utf16().collect();
    if units.len() >= chars {
        return Err(format!("{what} is too long ({} characters at most)", chars - 1));
    }
    let slot = &mut b[off..off + chars * 2];
    slot.fill(0);
    for (i, u) in units.iter().enumerate() {
        slot[i * 2..i * 2 + 2].copy_from_slice(&u.to_le_bytes());
    }
    Ok(())
}

fn sys_defaults() -> Vec<u8> {
    let mut b = vec![0u8; SYS_SIZE];
    for (i, v) in SYS_DEFAULTS.iter().enumerate() {
        put_u32(&mut b, i, *v);
    }
    put_wstr(&mut b, FONT_OFF, FONT_CHARS, "MS UI Gothic", "").unwrap();
    b
}

/// config.sys in the newest format, converted the way the game converts older ones. None for a
/// file the game would ignore.
fn sys_current(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 4 {
        return None;
    }
    let magic = u32_at(data, 0);
    if magic == SYS_MAGIC {
        let mut b = data.to_vec();
        if b.len() < SYS_SIZE {
            b.extend_from_slice(&sys_defaults()[b.len()..]);
        }
        return Some(b);
    }
    let mut old = [0u32; 24];
    for (i, v) in old.iter_mut().enumerate().take(data.len() / 4) {
        *v = u32_at(data, i);
    }
    let mut v = SYS_DEFAULTS;
    let mut b = sys_defaults();
    match magic {
        SYS_MAGIC_OLDEST => {
            v[1..7].copy_from_slice(&old[1..7]);
            v[7] = [7, 9, 2, 0, 4, 1].get(old[9] as usize).copied().unwrap_or(7);
            v[9] = old[7];
            v[10] = old[8];
            v[11..17].copy_from_slice(&old[10..16]);
            v[18..21].copy_from_slice(&old[16..19]);
        }
        SYS_MAGIC_OLD => {
            v[1..24].copy_from_slice(&old[1..24]);
            let end = (FONT_OFF + FONT_CHARS * 2).min(data.len());
            if end > FONT_OFF {
                b[FONT_OFF..end].copy_from_slice(&data[FONT_OFF..end]);
            }
        }
        _ => return None,
    }
    v[0] = SYS_MAGIC;
    for (i, x) in v.iter().enumerate() {
        put_u32(&mut b, i, *x);
    }
    Some(b)
}

fn msaa_samples(kind: u32) -> u32 {
    match kind {
        0 => 0,
        k => k + 1,
    }
}

fn pad_defaults(recomp: bool) -> Vec<u8> {
    let mut b = vec![0u8; PAD_SIZE];
    put_u32(&mut b, 0, PAD_MAGIC);
    put_u32(&mut b, 10, 2);
    for x in &mut b[PAD_MAP_OFF..PAD_MAP_OFF + PAD_FUNCTIONS] {
        *x = 0xFF;
    }
    // The recompiled client has one way to see a pad, so it can be picked ahead of time.
    if recomp {
        b[4..36].copy_from_slice(&RECOMP_PAD_GUIDS);
        for (i, v) in XINPUT_PRESET.iter().enumerate() {
            b[PAD_MAP_OFF + i] = *v as u8;
        }
    }
    b
}

fn pad_current(data: &[u8], recomp: bool) -> Vec<u8> {
    if data.len() >= PAD_SIZE && u32_at(data, 0) == PAD_MAGIC {
        data.to_vec()
    } else {
        pad_defaults(recomp)
    }
}

fn parse(sys: &[u8], pad: &[u8]) -> GameConfig {
    let f = |i| u32_at(sys, i);
    GameConfig {
        upnp: f(1),
        port: f(2),
        adapter: f(3),
        fullscreen: f(4) != 0,
        width: f(5),
        height: f(6),
        general_quality: f(7),
        background_quality: f(8),
        msaa: msaa_samples(f(9)),
        shadow: f(11),
        ambient_occlusion: f(12) != 0,
        depth_of_field: f(13) != 0,
        disable_cutscene_effects: f(14) != 0,
        texture_quality: f(15),
        texture_filter: f(16),
        fps_limit: f(17),
        disable_sound: f(18) != 0,
        sound_in_background: f(19) != 0,
        hardware_cursor: f(20) != 0,
        use_system_font: f(21) != 0,
        font_quality: f(22),
        font_thickness: f(23),
        font_name: wstr(sys, FONT_OFF, FONT_CHARS),
        screenshot_dir: wstr(sys, SHOT_OFF, SHOT_CHARS),
        pad: PadConfig {
            has_device: pad[4..36].iter().any(|&x| x != 0),
            background: u32_at(pad, 9) != 0,
            dead_zone: u32_at(pad, 10),
            map: pad[PAD_MAP_OFF..PAD_MAP_OFF + PAD_FUNCTIONS]
                .iter()
                .map(|&x| x as i8 as i32)
                .collect(),
        },
    }
}

fn check(c: &GameConfig) -> Result<(), String> {
    let within = |v: u32, max: u32, what: &str| {
        if v > max {
            Err(format!("{what} is out of range"))
        } else {
            Ok(())
        }
    };
    within(c.upnp, 2, "UPnP port mapping")?;
    if !(0xD800..=0xD8FF).contains(&c.port) {
        return Err("Invalid port. Use 55296 - 55551.".into());
    }
    if !(640..=16384).contains(&c.width) || !(360..=16384).contains(&c.height) {
        return Err("the window size is out of range".into());
    }
    within(c.general_quality, 9, "General Drawing Quality")?;
    within(c.background_quality, 4, "Background Drawing Quality")?;
    if ![0, 2, 4, 8].contains(&c.msaa) {
        return Err("multisampling must be 0, 2, 4 or 8".into());
    }
    within(c.shadow, 4, "Shadow Detail")?;
    within(c.texture_quality, 2, "Texture Quality")?;
    within(c.texture_filter, 3, "Texture Filtering")?;
    within(c.fps_limit, 4, "Frame Rate Limit")?;
    within(c.font_thickness, 3, "font thickness")?;
    within(c.font_quality, 15, "font quality")?;
    within(c.pad.dead_zone, 100, "dead zone")?;
    if c.pad.map.len() != PAD_FUNCTIONS || c.pad.map.iter().any(|&v| !(-1..=127).contains(&v)) {
        return Err("the gamepad map is malformed".into());
    }
    Ok(())
}

/// The new config.sys: `old` (or the defaults) with every named field from `c`.
fn build_sys(old: Option<&[u8]>, c: &GameConfig) -> Result<Vec<u8>, String> {
    let mut b = old.and_then(sys_current).unwrap_or_else(sys_defaults);
    let flag = |v: bool| v as u32;
    let kind = if c.msaa == 0 { 0 } else { c.msaa - 1 };
    if u32_at(&b, 9) != kind {
        put_u32(&mut b, 9, kind);
        put_u32(&mut b, 10, 1);
    }
    for (i, v) in [
        (1, c.upnp),
        (2, c.port),
        (3, c.adapter),
        (4, flag(c.fullscreen)),
        (5, c.width),
        (6, c.height),
        (7, c.general_quality),
        (8, c.background_quality),
        (11, c.shadow),
        (12, flag(c.ambient_occlusion)),
        (13, flag(c.depth_of_field)),
        (14, flag(c.disable_cutscene_effects)),
        (15, c.texture_quality),
        (16, c.texture_filter),
        (17, c.fps_limit),
        (18, flag(c.disable_sound)),
        (19, flag(c.sound_in_background)),
        (20, flag(c.hardware_cursor)),
        (21, flag(c.use_system_font)),
        (22, c.font_quality),
        (23, c.font_thickness),
    ] {
        put_u32(&mut b, i, v);
    }
    put_wstr(&mut b, FONT_OFF, FONT_CHARS, &c.font_name, "the font name")?;
    put_wstr(&mut b, SHOT_OFF, SHOT_CHARS, &c.screenshot_dir, "the screenshot folder")?;
    Ok(b)
}

fn build_pad(old: Option<&[u8]>, p: &PadConfig, recomp: bool) -> Vec<u8> {
    let mut b = match old {
        Some(d) => pad_current(d, recomp),
        None => pad_defaults(recomp),
    };
    put_u32(&mut b, 9, p.background as u32);
    put_u32(&mut b, 10, p.dead_zone);
    for (i, v) in p.map.iter().enumerate() {
        b[PAD_MAP_OFF + i] = *v as i8 as u8;
    }
    b
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)
        .and_then(|_| std::fs::rename(&tmp, path))
        .map_err(|e| format!("could not write {}: {e}", path.display()))
}

/// The settings in `folder` (the game's `My Games/FINAL FANTASY XIV`), or the game's defaults.
pub fn load(folder: &Path, recomp: bool) -> GameSettings {
    let sys = std::fs::read(folder.join("config.sys")).ok();
    let pad = std::fs::read(folder.join("config.pad")).ok();
    let sys_buf = sys.as_deref().and_then(sys_current);
    let exists = sys_buf.is_some();
    let sys_buf = sys_buf.unwrap_or_else(sys_defaults);
    let pad_buf = match &pad {
        Some(d) => pad_current(d, recomp),
        None => pad_defaults(recomp),
    };
    GameSettings {
        folder: folder.to_path_buf(),
        exists,
        recomp,
        config: parse(&sys_buf, &pad_buf),
    }
}

/// Writes both files, keeping whatever else they hold. A file that would not change is left alone.
pub fn save(folder: &Path, c: &GameConfig, recomp: bool) -> Result<(), String> {
    check(c)?;
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    for (name, data) in [
        ("config.sys", {
            let old = std::fs::read(folder.join("config.sys")).ok();
            build_sys(old.as_deref(), c)?
        }),
        ("config.pad", {
            let old = std::fs::read(folder.join("config.pad")).ok();
            build_pad(old.as_deref(), &c.pad, recomp)
        }),
    ] {
        let path = folder.join(name);
        if std::fs::read(&path).ok().as_deref() != Some(&data[..]) {
            write_atomic(&path, &data)?;
        }
    }
    Ok(())
}

/// Where the client's install, sources and "My Documents" live on this machine: Application
/// Support on macOS, `%LOCALAPPDATA%` on Windows, the XDG data folder elsewhere. The client
/// uses the same rule (host/xiv_misc.c `xiv_data_root`). A folder under the old name,
/// FFXIV1_0, is moved here once and left as a link to the new one.
pub fn data_root() -> Option<PathBuf> {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    let base = if cfg!(target_os = "macos") {
        home()?.join("Library/Application Support")
    } else if cfg!(windows) {
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| Some(home()?.join(".local/share")))?
    };
    let root = base.join("xiv-on-anything");
    // A test launcher must not move the real folder.
    if crate::testenv::home().is_none() {
        migrate(&base.join("FFXIV1_0"), &root);
    }
    Some(root)
}

fn migrate(old: &Path, new: &Path) {
    let is_dir = std::fs::symlink_metadata(old).is_ok_and(|m| m.is_dir());
    if !is_dir || new.symlink_metadata().is_ok() || std::fs::rename(old, new).is_err() {
        return;
    }
    crate::logging::info(format!("moved {} to {}", old.display(), new.display()));
    #[cfg(unix)]
    let _ = std::os::unix::fs::symlink("xiv-on-anything", old);
}

/// The game's `My Games/FINAL FANTASY XIV`. `windows_documents` is the player's Documents folder,
/// which ffxivgame.exe uses as itself on Windows. The recompiled client's "My Documents" is
/// `Documents` in the data root; the launcher hands that folder to it (XIV_DOCUMENTS).
pub fn game_folder(windows_documents: Option<PathBuf>) -> Option<PathBuf> {
    Some(documents(windows_documents)?.join("My Games").join("FINAL FANTASY XIV"))
}

pub fn documents(windows_documents: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(home) = crate::testenv::home() {
        return Some(home.join("documents"));
    }
    if cfg!(windows) {
        return windows_documents;
    }
    Some(data_root()?.join("Documents"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gamecfg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn no_files_gives_the_game_defaults() {
        let d = temp("defaults");
        let s = load(&d, true);
        assert!(!s.exists);
        let c = s.config;
        assert_eq!((c.width, c.height, c.port), (1280, 720, 0xD800));
        assert_eq!(c.font_name, "MS UI Gothic");
        assert!(c.hardware_cursor && c.pad.has_device);
        assert_eq!(c.pad.map[14], 6); // A
    }

    #[test]
    fn round_trips_and_keeps_unknown_bytes() {
        let d = temp("roundtrip");
        let mut sys = sys_defaults();
        sys.extend_from_slice(b"extra");
        std::fs::write(d.join("config.sys"), &sys).unwrap();
        let mut c = load(&d, true).config;
        c.width = 3440;
        c.height = 1440;
        c.fullscreen = true;
        c.msaa = 4;
        c.fps_limit = 1;
        c.screenshot_dir = "C:\\Shots".into();
        c.pad.map[0] = -1;
        save(&d, &c, true).unwrap();
        let back = load(&d, true);
        assert!(back.exists);
        assert_eq!(back.config, c);
        let raw = std::fs::read(d.join("config.sys")).unwrap();
        assert!(raw.ends_with(b"extra"));
        assert_eq!((u32_at(&raw, 9), u32_at(&raw, 10)), (3, 1));
    }

    #[test]
    fn converts_the_oldest_format() {
        let mut old = vec![0u8; 19 * 4];
        let vals = [SYS_MAGIC_OLDEST, 1, 0xD801, 0, 1, 1920, 1080, 1, 1, 2, 3];
        for (i, v) in vals.iter().enumerate() {
            put_u32(&mut old, i, *v);
        }
        let b = sys_current(&old).unwrap();
        assert_eq!(u32_at(&b, 0), SYS_MAGIC);
        assert_eq!(u32_at(&b, 5), 1920);
        assert_eq!(u32_at(&b, 7), 2); // {7,9,2,0,4,1}[2]
        assert_eq!((u32_at(&b, 9), u32_at(&b, 10)), (1, 1));
        assert_eq!(u32_at(&b, 11), 3);
    }

    #[test]
    fn refuses_a_bad_port() {
        let d = temp("port");
        let mut c = load(&d, true).config;
        c.port = 80;
        assert!(save(&d, &c, true).is_err());
        assert!(!d.join("config.sys").exists());
    }

    #[test]
    fn moves_the_old_folder_once() {
        let d = temp("migrate");
        let (old, new) = (d.join("FFXIV1_0"), d.join("xiv-on-anything"));
        std::fs::create_dir_all(old.join("Documents")).unwrap();
        migrate(&old, &new);
        assert!(new.join("Documents").is_dir());
        #[cfg(unix)]
        assert!(old.join("Documents").is_dir()); // through the link
        migrate(&old, &new); // a link now: nothing to do
        assert!(new.is_dir());
    }
}
