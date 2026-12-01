//! Installing the game from the player's own disc image.
//!
//! The player picks (or drops) a `.7z` dump, an `.iso`, or a `.bin`/`.cue`. The launcher:
//!   1. checks the image against the known good hashes in KNOWN (size first, then MD5);
//!   2. unpacks a `.7z` to a temporary folder and finds the disc image inside;
//!   3. reads the image's ISO 9660 file system (Joliet names when there are any) into a folder,
//!      from 2048-byte sectors (.iso) or raw 2352-byte ones (.bin), or its UDF one when there is
//!      no ISO 9660;
//!   4. runs the client's `tools/xiv_install.py --disc <folder>`, the same path as a mounted disc.
//! The patches up to 1.23b and the client build follow as usual. The mirror download
//! (lib.rs, install_from_mirror) ends here too.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use md5::{Digest, Md5};

use crate::client::{self, Progress};

/// A known good image: what a player's file must match, byte for byte.
pub struct Known {
    pub title: &'static str,
    /// "7z", "iso" or "bin": which kind of file the hash is of
    pub kind: Kind,
    pub size: u64,
    pub md5: &'static str,
    /// where the reference comes from
    pub source: &'static str,
}

/// Every reference hash. Add a disc's ISO or track hashes here only with a source.
pub const KNOWN: &[Known] = &[Known {
    title: "Final Fantasy XIV Online (USA, Japan) (En,Ja,Fr,De)",
    kind: Kind::SevenZip,
    size: 4_894_433_109,
    md5: "43add2b67823daacb1ed3382d68c4544",
    source: "the 7z archive of a DiscImageCreator/Redump-style dump, measured from a known good copy (project record, 2026-11-29)",
}];

/// Set by the window's Cancel: every step stops at its next check.
pub static CANCEL: AtomicBool = AtomicBool::new(false);
const CANCELLED: &str = "Cancelled.";

fn cancelled() -> bool {
    CANCEL.load(Ordering::SeqCst)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[serde(rename = "7z")]
    SevenZip,
    Iso,
    Bin,
}

impl Kind {
    pub fn of(path: &Path) -> Option<Kind> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "7z" => Some(Kind::SevenZip),
            "iso" => Some(Kind::Iso),
            "bin" | "cue" => Some(Kind::Bin),
            _ => None,
        }
    }
}

/// What the check found.
#[derive(Debug, PartialEq)]
pub enum Verdict {
    /// matches this reference
    Good(&'static str),
    /// no reference of this kind of file to check against: the disc's own files are checked later
    Unchecked,
}

const WRONG: &str = "This doesn't look like a FINAL FANTASY XIV disc image. Choose your disc image (.7z, .iso, or .bin/.cue).";
const DAMAGED: &str = "Your disc image is damaged or incomplete: its checksum doesn't match a good copy. Make the image again from your disc.";

fn md5_file(path: &Path, size: u64, report: &mut dyn FnMut(f32)) -> Result<String, String> {
    let mut f = BufReader::with_capacity(1 << 20, File::open(path).map_err(|e| e.to_string())?);
    let mut hash = Md5::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut done = 0u64;
    loop {
        if cancelled() {
            return Err(CANCELLED.into());
        }
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        done += n as u64;
        if done % (64 << 20) < n as u64 {
            report(done as f32 / size.max(1) as f32);
        }
    }
    Ok(hex::encode(hash.finalize()))
}

/// Checks `path` against the references of its kind in `table`: a size no reference has means the
/// wrong file (or one cut short), a matching size with another MD5 a damaged one.
pub fn verify_against(
    table: &[Known],
    path: &Path,
    report: &mut dyn FnMut(f32),
) -> Result<Verdict, String> {
    let kind = Kind::of(path).ok_or(WRONG)?;
    let refs: Vec<&Known> = table.iter().filter(|k| k.kind == kind).collect();
    if refs.is_empty() {
        return Ok(Verdict::Unchecked);
    }
    let size = std::fs::metadata(path)
        .map_err(|e| format!("Can't read your disc image: {e}"))?
        .len();
    let same_size: Vec<&&Known> = refs.iter().filter(|k| k.size == size).collect();
    if same_size.is_empty() {
        return Err(if refs.iter().any(|k| size < k.size && size > k.size / 2) {
            DAMAGED.into()
        } else {
            WRONG.into()
        });
    }
    let md5 = md5_file(path, size, report)?;
    same_size
        .iter()
        .find(|k| k.md5.eq_ignore_ascii_case(&md5))
        .map(|k| Verdict::Good(k.title))
        .ok_or_else(|| DAMAGED.to_string())
}

/// KNOWN, or in a debug build the file XIV_LAUNCHER_DISC_HASHES names (the end-to-end tests' small
/// images): a JSON list of {title, kind, size, md5, source}.
fn references() -> Result<Vec<Known>, String> {
    let Some(file) = crate::testenv::setting("XIV_LAUNCHER_DISC_HASHES") else {
        return Ok(KNOWN.iter().map(|k| Known { ..*k }).collect());
    };
    #[derive(serde::Deserialize)]
    struct Entry {
        title: String,
        kind: Kind,
        size: u64,
        md5: String,
        source: String,
    }
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{file}: {e}"))?;
    let entries: Vec<Entry> = serde_json::from_str(&text).map_err(|e| format!("{file}: {e}"))?;
    let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    Ok(entries
        .into_iter()
        .map(|e| Known {
            title: leak(e.title),
            kind: e.kind,
            size: e.size,
            md5: leak(e.md5),
            source: leak(e.source),
        })
        .collect())
}

pub fn verify(path: &Path, report: &mut dyn FnMut(f32)) -> Result<Verdict, String> {
    verify_against(&references()?, path, report)
}

/* --- the archive -------------------------------------------------------------------------------- */

/// Unpacks the disc image files (.iso, .bin, .cue) at the top of a .7z into `dest`. Other entries
/// are skipped, and names never leave `dest`.
fn unpack_7z(archive: &Path, dest: &Path, report: &mut dyn FnMut(f32)) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let total = std::fs::metadata(archive)
        .map(|m| m.len())
        .unwrap_or(0)
        .max(1);
    let mut written = 0u64;
    sevenz_rust2::decompress_file_with_extract_fn(archive, dest, |entry, reader, _| {
        let name = Path::new(entry.name()).file_name().map(|n| n.to_owned());
        let Some(name) =
            name.filter(|n| Kind::of(Path::new(n)).is_some_and(|k| k != Kind::SevenZip))
        else {
            std::io::copy(reader, &mut std::io::sink())?;
            return Ok(true);
        };
        let mut out = std::io::BufWriter::new(File::create(dest.join(name))?);
        let mut buf = vec![0u8; 1 << 20];
        loop {
            if cancelled() {
                return Err(std::io::Error::other(CANCELLED).into());
            }
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            written += n as u64;
            if written % (64 << 20) < n as u64 {
                // the image is about as big as the archive (DVD data barely compresses)
                report((written as f32 / total as f32).min(1.0));
            }
        }
        out.flush()?;
        Ok(true)
    })
    .map_err(|e| {
        if cancelled() {
            CANCELLED.to_string()
        } else {
            format!("Your disc image's archive couldn't be unpacked ({e}). It may be damaged.")
        }
    })
}

/// The disc image in a folder: a .cue's .bin, else an .iso, else a .bin.
fn find_image(dir: &Path) -> Option<PathBuf> {
    let files: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| Some(e.ok()?.path()))
        .collect();
    let ext = |p: &PathBuf, e: &str| p.extension().is_some_and(|x| x.eq_ignore_ascii_case(e));
    files
        .iter()
        .find(|p| ext(p, "cue"))
        .or_else(|| files.iter().find(|p| ext(p, "iso")))
        .or_else(|| files.iter().find(|p| ext(p, "bin")))
        .cloned()
}

/* --- the disc's file system ---------------------------------------------------------------------- */

/// Reads 2048-byte logical sectors from an image whose sectors are `size` bytes, with the data
/// `offset` bytes in (2048/0 for an .iso; 2352/16 for MODE1, 2352/24 for MODE2 form 1).
struct Sectors {
    file: File,
    size: u64,
    offset: u64,
}

impl Sectors {
    fn open(path: &Path) -> Result<Sectors, String> {
        let mut file = File::open(path).map_err(|e| format!("Can't read your disc image: {e}"))?;
        // a raw sector starts with the sync pattern 00 FF*10 00; byte 15 is the mode
        let mut head = [0u8; 16];
        let raw = file.read_exact(&mut head).is_ok()
            && head[0] == 0
            && head[1..11].iter().all(|&b| b == 0xFF)
            && head[11] == 0;
        let (size, offset) = match (raw, head[15]) {
            (false, _) => (2048, 0),
            (true, 2) => (2352, 24),
            (true, _) => (2352, 16),
        };
        Ok(Sectors { file, size, offset })
    }

    fn read(&mut self, lba: u64, out: &mut [u8]) -> Result<(), String> {
        let err = |e: std::io::Error| format!("Your disc image is damaged or incomplete ({e}).");
        if self.size == 2048 {
            self.file.seek(SeekFrom::Start(lba * 2048)).map_err(err)?;
            return self.file.read_exact(out).map_err(err);
        }
        for (i, chunk) in out.chunks_mut(2048).enumerate() {
            self.file
                .seek(SeekFrom::Start((lba + i as u64) * self.size + self.offset))
                .map_err(err)?;
            self.file.read_exact(chunk).map_err(err)?;
        }
        Ok(())
    }
}

struct Record {
    name: String,
    lba: u64,
    len: u64,
    dir: bool,
    more: bool,
}

fn le32(b: &[u8]) -> u64 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64
}

fn record(b: &[u8], joliet: bool) -> Option<Record> {
    let name_len = *b.get(32)? as usize;
    let raw = b.get(33..33 + name_len)?;
    if raw == [0] || raw == [1] {
        return None; // . and ..
    }
    let mut name = if joliet {
        let units: Vec<u16> = raw
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(raw).to_ascii_lowercase()
    };
    if let Some(i) = name.find(';') {
        name.truncate(i);
    }
    let name = name.trim_end_matches('.').to_string();
    if name.is_empty() || name.contains(['/', '\\']) || name == ".." {
        return None;
    }
    Some(Record {
        name,
        lba: le32(&b[2..]),
        len: le32(&b[10..]),
        dir: b[25] & 2 != 0,
        more: b[25] & 0x80 != 0,
    })
}

fn read_dir(s: &mut Sectors, lba: u64, len: u64, joliet: bool) -> Result<Vec<Record>, String> {
    let mut data = vec![0u8; len.div_ceil(2048) as usize * 2048];
    s.read(lba, &mut data)?;
    let mut out = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let n = data[at] as usize;
        if n == 0 {
            at = (at / 2048 + 1) * 2048; // records never cross a sector
            continue;
        }
        if let Some(r) = data.get(at..at + n).and_then(|b| record(b, joliet)) {
            out.push(r);
        }
        at += n;
    }
    Ok(out)
}

/// Copies every file on the disc image into `dest`.
pub fn extract(image: &Path, dest: &Path, report: &mut dyn FnMut(f32)) -> Result<(), String> {
    let mut s = Sectors::open(image)?;
    // volume descriptors from sector 16: the primary (1), a Joliet supplementary (2) when there is one
    let mut root = None;
    for lba in 16..64 {
        let mut vd = [0u8; 2048];
        s.read(lba, &mut vd)?;
        if &vd[1..6] != b"CD001" || vd[0] == 255 {
            break;
        }
        let joliet =
            vd[0] == 2 && vd[88] == b'%' && vd[89] == b'/' && matches!(vd[90], b'@' | b'C' | b'E');
        if vd[0] == 1 && root.is_none() || joliet {
            root = Some((le32(&vd[156 + 2..]), le32(&vd[156 + 10..]), joliet));
        }
    }
    let total = std::fs::metadata(image)
        .map(|m| m.len())
        .unwrap_or(1)
        .max(1);
    let Some((lba, len, joliet)) = root else {
        // DVD images are often UDF only
        return match udf::root(&mut s)? {
            Some(root) => udf::extract(&mut s, root, dest, total, report),
            None => Err("Your disc image has no file system this launcher can read.".into()),
        };
    };
    let mut done = 0u64;
    let mut stack = vec![(lba, len, dest.to_path_buf(), 0)];
    let mut buf = vec![0u8; 1 << 20];
    while let Some((lba, len, dir, depth)) = stack.pop() {
        if depth > 16 {
            return Err("Your disc image is damaged: its folders nest too deep.".into());
        }
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let mut continuing: Option<String> = None;
        for r in read_dir(&mut s, lba, len, joliet)? {
            let path = dir.join(&r.name);
            if r.dir {
                stack.push((r.lba, r.len, path, depth + 1));
                continue;
            }
            // a file over 4 GB is several records of one name, each flagged but the last
            let append = continuing.as_deref() == Some(r.name.as_str());
            continuing = r.more.then(|| r.name.clone());
            let mut out = std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .append(append)
                .truncate(!append)
                .open(&path)
                .map_err(|e| e.to_string())?;
            let (mut left, mut at) = (r.len, r.lba);
            while left > 0 {
                if cancelled() {
                    return Err(CANCELLED.into());
                }
                let n = left.min(buf.len() as u64) as usize;
                let sectors = n.div_ceil(2048);
                let chunk = &mut buf[..sectors * 2048];
                s.read(at, chunk)?;
                out.write_all(&chunk[..n]).map_err(|e| e.to_string())?;
                left -= n as u64;
                at += sectors as u64;
                done += n as u64;
                if done % (64 << 20) < n as u64 {
                    report((done as f32 / total as f32).min(1.0));
                }
            }
        }
    }
    Ok(())
}

/// UDF, the DVD file system (ECMA-167, as UDF 1.02 to 2.60 use it): enough to read every file on
/// a game disc. One partition, no sparing or virtual partitions, files in short, long or embedded
/// allocation descriptors.
mod udf {
    use super::{cancelled, le32, Sectors, CANCELLED};
    use std::io::Write;
    use std::path::Path;

    const DAMAGED: &str = "Your disc image is damaged: its UDF file system doesn't read.";

    fn le16(b: &[u8]) -> u16 {
        u16::from_le_bytes([b[0], b[1]])
    }

    fn le64(b: &[u8]) -> u64 {
        u64::from_le_bytes(b[..8].try_into().unwrap())
    }

    fn sector(s: &mut Sectors, lba: u64) -> Result<Vec<u8>, String> {
        let mut b = vec![0u8; 2048];
        s.read(lba, &mut b)?;
        Ok(b)
    }

    /// Where the partition starts and the root directory's file entry (a block in it).
    pub struct Root {
        part: u64,
        dir: u64,
    }

    pub fn root(s: &mut Sectors) -> Result<Option<Root>, String> {
        let avdp = sector(s, 256)?;
        if le16(&avdp) != 2 {
            return Ok(None);
        }
        let (vds_len, vds_at) = (le32(&avdp[16..]), le32(&avdp[20..]));
        let (mut part, mut fsd) = (None, None);
        for i in 0..(vds_len / 2048).min(64) {
            let d = sector(s, vds_at + i)?;
            match le16(&d) {
                5 => part = part.or(Some(le32(&d[188..]))),
                6 => {
                    if le32(&d[212..]) != 2048 {
                        return Err(DAMAGED.into());
                    }
                    fsd = Some(le32(&d[252..]));
                }
                8 => break,
                _ => {}
            }
        }
        let (Some(part), Some(fsd)) = (part, fsd) else {
            return Ok(None);
        };
        let set = sector(s, part + fsd)?;
        if le16(&set) != 256 {
            return Err(DAMAGED.into());
        }
        Ok(Some(Root {
            part,
            dir: le32(&set[404..]),
        }))
    }

    /// One piece of a file: `len` bytes from `lba`, or zeros where nothing was recorded.
    struct Extent {
        lba: Option<u64>,
        len: u64,
    }

    struct Entry {
        dir: bool,
        len: u64,
        extents: Vec<Extent>,
        embedded: Option<Vec<u8>>,
    }

    fn entry(s: &mut Sectors, part: u64, block: u64) -> Result<Entry, String> {
        let fe = sector(s, part + block)?;
        let (ea_at, ad_at) = match le16(&fe) {
            261 => (168, 176),
            266 => (208, 216), // extended file entry (UDF 2.x)
            _ => return Err(DAMAGED.into()),
        };
        let dir = fe[27] == 4;
        let len = le64(&fe[56..]);
        let l_ea = le32(&fe[ea_at..]) as usize;
        let l_ad = le32(&fe[ea_at + 4..]) as usize;
        let ads = fe.get(ad_at + l_ea..ad_at + l_ea + l_ad).ok_or(DAMAGED)?;
        let mut e = Entry {
            dir,
            len,
            extents: Vec::new(),
            embedded: None,
        };
        let step = match le16(&fe[34..]) & 7 {
            0 => 8,
            1 => 16,
            3 => {
                e.embedded = Some(ads.to_vec());
                return Ok(e);
            }
            _ => return Err(DAMAGED.into()),
        };
        for ad in ads.chunks_exact(step) {
            let raw = le32(ad);
            let (kind, n) = (raw >> 30, raw & 0x3FFF_FFFF);
            if n == 0 {
                break;
            }
            if kind == 3 {
                return Err(DAMAGED.into()); // continued elsewhere: not on game discs
            }
            e.extents.push(Extent {
                lba: (kind == 0).then(|| part + le32(&ad[4..])),
                len: n,
            });
        }
        Ok(e)
    }

    fn read_all(s: &mut Sectors, e: &Entry) -> Result<Vec<u8>, String> {
        if let Some(b) = &e.embedded {
            return Ok(b[..(e.len as usize).min(b.len())].to_vec());
        }
        let mut out = Vec::new();
        for x in &e.extents {
            let mut b = vec![0u8; x.len.div_ceil(2048) as usize * 2048];
            if let Some(lba) = x.lba {
                s.read(lba, &mut b)?;
            }
            out.extend_from_slice(&b[..x.len as usize]);
        }
        out.truncate(e.len as usize);
        Ok(out)
    }

    fn name(raw: &[u8]) -> Option<String> {
        let (kind, rest) = raw.split_first()?;
        let name = match kind {
            8 => rest.iter().map(|&c| c as char).collect(),
            16 => {
                let units: Vec<u16> = rest
                    .chunks_exact(2)
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))
                    .collect();
                String::from_utf16_lossy(&units)
            }
            _ => return None,
        };
        (!name.is_empty() && !name.contains(['/', '\\']) && name != "." && name != "..")
            .then_some(name)
    }

    /// The directory's children: name, block of their file entry.
    fn children(data: &[u8]) -> Vec<(String, u64)> {
        let mut out = Vec::new();
        let mut at = 0;
        while at + 38 <= data.len() {
            let d = &data[at..];
            if le16(d) != 257 {
                break;
            }
            let flags = d[18];
            let l_fi = d[19] as usize;
            let l_iu = le16(&d[36..]) as usize;
            let size = (38 + l_iu + l_fi + 3) & !3;
            if flags & (4 | 8) == 0 {
                if let Some(n) = d.get(38 + l_iu..38 + l_iu + l_fi).and_then(name) {
                    out.push((n, le32(&d[24..])));
                }
            }
            at += size;
        }
        out
    }

    pub fn extract(
        s: &mut Sectors,
        root: Root,
        dest: &Path,
        total: u64,
        report: &mut dyn FnMut(f32),
    ) -> Result<(), String> {
        let mut done = 0u64;
        let mut buf = vec![0u8; 1 << 20];
        let mut stack = vec![(root.dir, dest.to_path_buf(), 0)];
        while let Some((block, dir, depth)) = stack.pop() {
            if depth > 16 {
                return Err("Your disc image is damaged: its folders nest too deep.".into());
            }
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let listing = entry(s, root.part, block)?;
            for (name, child) in children(&read_all(s, &listing)?) {
                let path = dir.join(&name);
                let e = entry(s, root.part, child)?;
                if e.dir {
                    stack.push((child, path, depth + 1));
                    continue;
                }
                let mut out = std::fs::File::create(&path).map_err(|e| e.to_string())?;
                if e.embedded.is_some() {
                    out.write_all(&read_all(s, &e)?)
                        .map_err(|e| e.to_string())?;
                    continue;
                }
                let mut left = e.len;
                for x in &e.extents {
                    let mut x_left = x.len.min(left);
                    let mut at = x.lba;
                    while x_left > 0 {
                        if cancelled() {
                            return Err(CANCELLED.into());
                        }
                        let n = x_left.min(buf.len() as u64) as usize;
                        let sectors = n.div_ceil(2048);
                        let chunk = &mut buf[..sectors * 2048];
                        match at {
                            Some(lba) => s.read(lba, chunk)?,
                            None => chunk.fill(0),
                        }
                        out.write_all(&chunk[..n]).map_err(|e| e.to_string())?;
                        x_left -= n as u64;
                        left -= n as u64;
                        at = at.map(|l| l + sectors as u64);
                        done += n as u64;
                        if done % (64 << 20) < n as u64 {
                            report((done as f32 / total as f32).min(1.0));
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

/* --- the install -------------------------------------------------------------------------------- */

pub struct InstallArgs<'a> {
    pub image: &'a Path,
    /// where the game goes (the FINAL FANTASY XIV folder)
    pub install_dir: &'a Path,
    /// a scratch folder, removed afterwards
    pub work_dir: &'a Path,
    pub server_host: &'a str,
    pub app_dir: &'a Path,
}

/// Where a new install goes: `game/` in the launcher's data folder. A game folder chosen in
/// Settings stays where it is.
pub fn default_install_dir(data: &Path) -> PathBuf {
    if let Some(home) = crate::testenv::home() {
        return home.join("game");
    }
    data.join("game").join("FINAL FANTASY XIV")
}

fn is_disc(dir: &Path) -> bool {
    dir.join("ffxivsetup.exe").is_file() && dir.join("data").join("data1.hdr").is_file()
}

/// The install's steps: check, unpack, read the image, the sources, install.
pub const STEPS: u32 = 5;

pub fn install(a: &InstallArgs, report: &mut dyn FnMut(Progress)) -> Result<(), String> {
    let result = install_in(a, report);
    let _ = std::fs::remove_dir_all(a.work_dir);
    result
}

fn install_in(a: &InstallArgs, report: &mut dyn FnMut(Progress)) -> Result<(), String> {
    let step = |n: u32, label: &str| Progress {
        step: n,
        steps: STEPS,
        label: label.into(),
        ..Default::default()
    };
    if !client::buildable() {
        // TODO(linux, steam deck, windows): xiv_install.py is macOS-only for now
        return Err(
            "Installing from your disc image works on Apple silicon Macs only, for now.".into(),
        );
    }

    let label = "Checking your disc image";
    report(step(1, label));
    let verdict = verify(a.image, &mut |f| {
        report(Progress {
            fraction: Some(f),
            ..step(1, label)
        })
    })?;

    let _ = std::fs::remove_dir_all(a.work_dir);
    let mut image = a.image.to_path_buf();
    if Kind::of(&image) == Some(Kind::SevenZip) {
        let label = "Unpacking your disc image";
        report(step(2, label));
        let unpacked = a.work_dir.join("image");
        unpack_7z(&image, &unpacked, &mut |f| {
            report(Progress {
                fraction: Some(f),
                ..step(2, label)
            })
        })?;
        image = find_image(&unpacked).ok_or("Your disc image's archive holds no .iso or .bin.")?;
    }
    if image
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cue"))
    {
        let bin = image.with_extension("bin");
        image = if bin.is_file() {
            bin
        } else {
            find_bin(&image).ok_or("The .bin your .cue names isn't beside it.")?
        };
    }

    let label = "Reading the disc";
    report(step(3, label));
    let disc = a.work_dir.join("disc");
    extract(&image, &disc, &mut |f| {
        report(Progress {
            fraction: Some(f),
            ..step(3, label)
        })
    })?;
    if !is_disc(&disc) {
        return Err(match verdict {
            Verdict::Good(_) => "Your disc image read, but its setup files are missing.".into(),
            Verdict::Unchecked => WRONG.into(),
        });
    }
    // the unpacked archive is no longer needed: room for the install
    let _ = std::fs::remove_dir_all(a.work_dir.join("image"));

    let src = client::source();
    if cancelled() {
        return Err(CANCELLED.into());
    }
    client::fetch_sources(&src, report, 4, STEPS)?;

    let label = "Installing the game from your disc image";
    report(step(5, label));
    std::fs::create_dir_all(a.app_dir).map_err(|e| e.to_string())?;
    let mut cmd = Command::new("/usr/bin/python3");
    cmd.arg("tools/xiv_install.py")
        .arg("--disc")
        .arg(&disc)
        .arg("--install-dir")
        .arg(a.install_dir)
        .arg("--server")
        .arg(a.server_host)
        .arg("--app-dir")
        .arg(a.app_dir)
        .current_dir(&src.dir);
    client::run_cancellable(cmd, Some(&CANCEL), &mut |line| {
        // xiv_unpack's bar: "\r  [####   ]  12.3%  ..." arrives as one line at the end; others are steps
        report(Progress {
            detail: line.trim().chars().take(120).collect(),
            ..step(5, label)
        });
    })
}

/// The FILE a .cue names.
fn find_bin(cue: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(cue).ok()?;
    let line = text
        .lines()
        .find(|l| l.trim_start().to_ascii_uppercase().starts_with("FILE"))?;
    let name = line.split('"').nth(1)?;
    let name = Path::new(name).file_name()?;
    let p = cue.parent()?.join(name);
    p.is_file().then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small UDF-only image: ffxivsetup.exe (embedded in its file entry), data/data1.hdr
    /// (5000 bytes over three sectors), and no ISO 9660 at all.
    fn udf_image() -> Vec<u8> {
        const PART: usize = 300;
        let mut img = vec![0u8; (PART + 10) * 2048];
        let at = |n: usize| n * 2048;
        let put16 = |img: &mut Vec<u8>, o: usize, v: u16| img[o..o + 2].copy_from_slice(&v.to_le_bytes());
        let put32 = |img: &mut Vec<u8>, o: usize, v: u32| img[o..o + 4].copy_from_slice(&v.to_le_bytes());
        // anchor at 256 -> descriptors at 257: partition, logical volume, terminator
        put16(&mut img, at(256), 2);
        put32(&mut img, at(256) + 16, 3 * 2048);
        put32(&mut img, at(256) + 20, 257);
        put16(&mut img, at(257), 5);
        put32(&mut img, at(257) + 188, PART as u32);
        put16(&mut img, at(258), 6);
        put32(&mut img, at(258) + 212, 2048);
        put32(&mut img, at(258) + 252, 0);
        put16(&mut img, at(259), 8);
        // block 0: file set, root at block 1
        let b = |n: usize| at(PART + n);
        put16(&mut img, b(0), 256);
        put32(&mut img, b(0) + 404, 1);
        // a file entry: directory or file, short allocation (one extent) or embedded data
        let entry = |img: &mut Vec<u8>, n: usize, dir: bool, len: u64, data: Option<&[u8]>, extent: u32| {
            let o = b(n);
            img[o..o + 2].copy_from_slice(&261u16.to_le_bytes());
            img[o + 27] = if dir { 4 } else { 5 };
            img[o + 56..o + 64].copy_from_slice(&len.to_le_bytes());
            match data {
                Some(d) => {
                    img[o + 34..o + 36].copy_from_slice(&3u16.to_le_bytes());
                    img[o + 172..o + 176].copy_from_slice(&(d.len() as u32).to_le_bytes());
                    img[o + 176..o + 176 + d.len()].copy_from_slice(d);
                }
                None => {
                    img[o + 172..o + 176].copy_from_slice(&8u32.to_le_bytes());
                    img[o + 176..o + 180].copy_from_slice(&(len as u32).to_le_bytes());
                    img[o + 180..o + 184].copy_from_slice(&extent.to_le_bytes());
                }
            }
        };
        // file identifiers: (name, block, is dir); the parent's comes first
        let fids = |img: &mut Vec<u8>, n: usize, kids: &[(&str, u32, bool)]| -> u64 {
            let mut o = b(n);
            let start = o;
            let mut one = |img: &mut Vec<u8>, name: &[u8], block: u32, flags: u8| {
                img[o..o + 2].copy_from_slice(&257u16.to_le_bytes());
                img[o + 18] = flags;
                img[o + 19] = name.len() as u8;
                img[o + 24..o + 28].copy_from_slice(&block.to_le_bytes());
                img[o + 38..o + 38 + name.len()].copy_from_slice(name);
                o += (38 + name.len() + 3) & !3;
            };
            one(img, b"", 0, 8);
            for (name, block, dir) in kids {
                let mut raw = vec![8u8];
                raw.extend_from_slice(name.as_bytes());
                one(img, &raw, *block, if *dir { 2 } else { 0 });
            }
            (o - start) as u64
        };
        let root_len = fids(&mut img, 2, &[("ffxivsetup.exe", 3, false), ("data", 4, true)]);
        entry(&mut img, 1, true, root_len, None, 2);
        entry(&mut img, 3, false, 2, Some(b"MZ"), 0);
        let data_len = fids(&mut img, 5, &[("data1.hdr", 6, false)]);
        entry(&mut img, 4, true, data_len, None, 5);
        entry(&mut img, 6, false, 5000, None, 7);
        for (i, byte) in img[b(7)..b(7) + 5000].iter_mut().enumerate() {
            *byte = (i % 251) as u8;
        }
        img
    }

    #[test]
    fn reads_a_udf_only_image() {
        let dir = scratch("udf");
        let image = dir.join("disc.iso");
        std::fs::write(&image, udf_image()).unwrap();
        let out = dir.join("out");
        extract(&image, &out, &mut |_| {}).unwrap();
        assert_eq!(std::fs::read(out.join("ffxivsetup.exe")).unwrap(), b"MZ");
        let hdr = std::fs::read(out.join("data").join("data1.hdr")).unwrap();
        assert_eq!(hdr.len(), 5000);
        assert!(hdr.iter().enumerate().all(|(i, &b)| b == (i % 251) as u8));
        assert!(is_disc(&out));
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xiv-disc-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn hash_check() {
        let dir = scratch("hash");
        let good = dir.join("image.7z");
        std::fs::write(&good, b"a good disc").unwrap();
        // md5("a good disc")
        let md5 = hex::encode(Md5::digest(b"a good disc"));
        let table = [Known {
            title: "Test disc",
            kind: Kind::SevenZip,
            size: 11,
            md5: Box::leak(md5.into_boxed_str()),
            source: "test",
        }];
        assert_eq!(
            verify_against(&table, &good, &mut |_| {}),
            Ok(Verdict::Good("Test disc"))
        );

        // same size, other bytes: damaged
        let bad = dir.join("bad.7z");
        std::fs::write(&bad, b"a bad  disc").unwrap();
        assert_eq!(
            verify_against(&table, &bad, &mut |_| {}),
            Err(DAMAGED.into())
        );

        // cut short: damaged; something else entirely: wrong
        let short = dir.join("short.7z");
        std::fs::write(&short, b"a good").unwrap();
        assert_eq!(
            verify_against(&table, &short, &mut |_| {}),
            Err(DAMAGED.into())
        );
        let other = dir.join("other.7z");
        std::fs::write(&other, b"a").unwrap();
        assert_eq!(
            verify_against(&table, &other, &mut |_| {}),
            Err(WRONG.into())
        );

        // no reference for .iso files: checked by its contents later
        let iso = dir.join("disc.iso");
        std::fs::write(&iso, b"x").unwrap();
        assert_eq!(
            verify_against(&table, &iso, &mut |_| {}),
            Ok(Verdict::Unchecked)
        );
        assert_eq!(
            verify_against(&table, &dir.join("disc.zip"), &mut |_| {}),
            Err(WRONG.into())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn known_table_is_well_formed() {
        for k in KNOWN {
            assert_eq!(k.md5.len(), 32, "{}", k.title);
            assert!(k.md5.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(!k.source.is_empty());
        }
    }

    /// A directory record: name, extent, length, flags.
    fn rec(name: &[u8], lba: u32, len: u32, flags: u8) -> Vec<u8> {
        let mut r = vec![0u8; 33 + name.len() + (1 - name.len() % 2)];
        r[0] = r.len() as u8;
        r[2..6].copy_from_slice(&lba.to_le_bytes());
        r[10..14].copy_from_slice(&len.to_le_bytes());
        r[25] = flags;
        r[32] = name.len() as u8;
        r[33..33 + name.len()].copy_from_slice(name);
        r
    }

    /// A tiny ISO 9660 image: ffxivsetup.exe at the root, data/data1.hdr below.
    fn tiny_iso() -> Vec<u8> {
        let mut img = vec![0u8; 2048 * 24];
        let s = |n: usize| n * 2048;
        let mut pvd = vec![0u8; 2048];
        pvd[0] = 1;
        pvd[1..6].copy_from_slice(b"CD001");
        let root = rec(&[0], 18, 2048, 2);
        pvd[156..156 + root.len()].copy_from_slice(&root);
        img[s(16)..s(17)].copy_from_slice(&pvd);
        img[s(17)] = 255;
        img[s(17) + 1..s(17) + 6].copy_from_slice(b"CD001");
        let mut at = s(18);
        for r in [
            rec(&[0], 18, 2048, 2),
            rec(&[1], 18, 2048, 2),
            rec(b"FFXIVSETUP.EXE;1", 20, 5, 0),
            rec(b"DATA", 19, 2048, 2),
        ] {
            img[at..at + r.len()].copy_from_slice(&r);
            at += r.len();
        }
        let mut at = s(19);
        for r in [
            rec(&[0], 19, 2048, 2),
            rec(&[1], 18, 2048, 2),
            rec(b"DATA1.HDR;1", 21, 3000, 0),
        ] {
            img[at..at + r.len()].copy_from_slice(&r);
            at += r.len();
        }
        img[s(20)..s(20) + 5].copy_from_slice(b"setup");
        for i in 0..3000 {
            img[s(21) + i] = (i % 251) as u8;
        }
        img
    }

    #[test]
    fn reads_iso_and_raw_bin() {
        let dir = scratch("iso");
        let iso = tiny_iso();
        std::fs::write(dir.join("disc.iso"), &iso).unwrap();
        extract(&dir.join("disc.iso"), &dir.join("out-iso"), &mut |_| {}).unwrap();
        assert!(is_disc(&dir.join("out-iso")));
        assert_eq!(
            std::fs::read(dir.join("out-iso/ffxivsetup.exe")).unwrap(),
            b"setup"
        );
        let hdr = std::fs::read(dir.join("out-iso/data/data1.hdr")).unwrap();
        assert_eq!(hdr.len(), 3000);
        assert_eq!(hdr[2999], (2999 % 251) as u8);

        // the same disc as raw MODE1/2352 sectors
        let mut bin = Vec::new();
        for sector in iso.chunks(2048) {
            let mut raw = vec![0u8; 2352];
            raw[1..11].fill(0xFF);
            raw[15] = 1;
            raw[16..16 + 2048].copy_from_slice(sector);
            bin.extend_from_slice(&raw);
        }
        std::fs::write(dir.join("disc.bin"), &bin).unwrap();
        std::fs::write(
            dir.join("disc.cue"),
            "FILE \"disc.bin\" BINARY\n  TRACK 01 MODE1/2352\n",
        )
        .unwrap();
        assert_eq!(find_bin(&dir.join("disc.cue")), Some(dir.join("disc.bin")));
        extract(&dir.join("disc.bin"), &dir.join("out-bin"), &mut |_| {}).unwrap();
        assert_eq!(
            std::fs::read(dir.join("out-bin/data/data1.hdr")).unwrap(),
            hdr
        );

        // not a disc at all
        std::fs::write(dir.join("junk.iso"), vec![7u8; 2048 * 20]).unwrap();
        assert!(extract(&dir.join("junk.iso"), &dir.join("out-junk"), &mut |_| {}).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
