//! 7-Zip's command line (`7z.exe`, next to `7zG.exe`; `7z` or `7zz` on Linux), run without a window: listing, unpacking
//! and packing. Yile shows the progress and asks the questions; 7-Zip only does the work.

use crate::{
    files::{
        engine::{self, Outcome, Resolver},
        naming::unique_path,
        ops::{OpKind, OpRequest},
    },
    archfs,
    progress::{phase, Progress},
};
use std::{
    ffi::OsString,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{channel, RecvTimeoutError},
    },
    time::{Duration, SystemTime},
};

#[derive(Debug)]
pub enum Fail {
    /// It needs a password, or the one given is wrong.
    Password,
    Cancelled,
    Other(String),
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Item {
    /// Inside the archive, with `/`.
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub encrypted: bool,
}

/// A compressed .tar: 7-Zip sees a lone .tar in it. Unwrapped on the way, so you see what's in the .tar.
fn wrapped_tar(archive: &Path) -> bool {
    let n = archive.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    [".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tbz", ".tar.xz", ".txz", ".tar.zst", ".tzst"].iter().any(|e| n.ends_with(e))
}

fn command() -> Result<Command, Fail> {
    let exe = crate::archive::cli().ok_or_else(|| Fail::Other("7-Zip wasn't found. Set its folder in Settings > Programs.".into()))?;
    let mut c = Command::new(exe);
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    Ok(c)
}

/// Always given, also when empty: otherwise 7-Zip would stop and wait for someone to type one.
fn password_arg(pw: Option<&str>) -> OsString {
    format!("-p{}", pw.unwrap_or_default()).into()
}

/// Runs `main` (fed by `feed`, when there is one) to its end. `heard` gets its output as it comes. Some: it's done, but
/// with a warning.
fn run(feed: Option<Command>, mut main: Command, cancelled: &dyn Fn() -> bool, heard: &mut dyn FnMut(&[u8])) -> Result<Option<String>, Fail> {
    let start = |c: &mut Command| c.spawn().map_err(|e| Fail::Other(format!("Couldn't start 7-Zip: {e}")));
    let mut feeder = None;
    if let Some(mut f) = feed {
        let mut child = start(&mut f)?;
        main.stdin(Stdio::from(child.stdout.take().unwrap()));
        feeder = Some(child);
    }
    let mut child = match start(&mut main) {
        Ok(c) => c,
        Err(e) => {
            if let Some(f) = feeder.as_mut() {
                stop(f);
            }
            return Err(e);
        }
    };
    // (It still holds the reading end of the pipe: a feeder must notice when the main one is gone.)
    drop(main);
    let errors = |c: &mut Child| {
        let mut e = c.stderr.take().unwrap();
        std::thread::spawn(move || {
            let mut v = Vec::new();
            let _ = e.read_to_end(&mut v);
            v
        })
    };
    let main_errors = errors(&mut child);
    let feed_errors = feeder.as_mut().map(errors);
    let (tx, rx) = channel();
    let mut out = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 64 << 10];
        while let Ok(n) = out.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    loop {
        if cancelled() {
            stop(&mut child);
            if let Some(f) = feeder.as_mut() {
                stop(f);
            }
            return Err(Fail::Cancelled);
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(b) => heard(&b),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let code = |c: &mut Child| c.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
    let mut worst = code(&mut child);
    let mut said = main_errors.join().unwrap_or_default();
    if let (Some(f), Some(e)) = (feeder.as_mut(), feed_errors) {
        let c = code(f);
        // What went wrong first is what to say.
        let mut e = e.join().unwrap_or_default();
        if c != 0 {
            e.append(&mut said);
            said = e;
            worst = worst.max(c);
        }
    }
    let said = String::from_utf8_lossy(&said);
    match worst {
        0 => Ok(None),
        // Done, with a remark (say, a file that was in use, or something after the archive's end).
        1 => match failure(&said, 1) {
            Fail::Other(w) => Ok(Some(w)),
            f => Err(f),
        },
        c => Err(failure(&said, c)),
    }
}

fn stop(c: &mut Child) {
    let _ = c.kill();
    let _ = c.wait();
}

/// What 7-Zip's complaint means, in one line.
fn failure(said: &str, code: i32) -> Fail {
    // (Its messages, not file names: those come after a colon on the same line, so the start is what counts.)
    let about_password = |l: &str| ["Wrong password", "Cannot open encrypted archive", "Enter password"].iter().any(|w| l.contains(w));
    let lines: Vec<&str> = said.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.iter().any(|l| about_password(l)) {
        return Fail::Password;
    }
    let line = lines.iter().find_map(|l| l.strip_prefix("ERROR:").or_else(|| l.strip_prefix("ERROR = "))).or_else(|| lines.iter().copied().find(|l| !l.starts_with("ERROR") && *l != "WARNINGS:")).map(str::trim).filter(|l| !l.is_empty());
    Fail::Other(match (line, code) {
        (Some(l), _) => format!("7-Zip says: {l}"),
        (None, 8) => "7-Zip ran out of memory".into(),
        (None, c) => format!("7-Zip stopped with error {c}"),
    })
}

// ---- listing ---------------------------------------------------------------------------------------------------------

pub fn list(archive: &Path, pw: Option<&str>, cancelled: &dyn Fn() -> bool) -> Result<Vec<Item>, Fail> {
    let mut out = Vec::new();
    let mut main = command()?;
    main.args(["l", "-slt", "-sccUTF-8"]).arg(password_arg(pw));
    let feed = unwrap_tar(archive, pw, &mut main)?;
    run(feed, main, cancelled, &mut |b| out.extend_from_slice(b))?;
    let stem = archive.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(parse(&String::from_utf8_lossy(&out), &stem))
}

/// Points `main` at the archive; for a compressed .tar that means a second 7-Zip feeding it the .tar.
fn unwrap_tar(archive: &Path, pw: Option<&str>, main: &mut Command) -> Result<Option<Command>, Fail> {
    if !wrapped_tar(archive) {
        main.arg("--").arg(archive);
        return Ok(None);
    }
    main.args(["-si", "-ttar"]);
    let mut f = command()?;
    f.args(["x", "-so"]).arg(password_arg(pw)).arg("--").arg(archive);
    Ok(Some(f))
}

/// `7z l -slt`: after a line of dashes, a block of "Key = value" lines per item, with an empty line between them.
fn parse(text: &str, stem: &str) -> Vec<Item> {
    let mut items = Vec::new();
    let Some(start) = text.lines().position(|l| l.trim_end() == "----------") else { return items };
    let mut cur: Option<Item> = None;
    let mut skip = false;
    let mut done = |cur: &mut Option<Item>, skip: &mut bool| {
        if let Some(mut i) = cur.take().filter(|_| !*skip) {
            // A lone compressed file (.gz, .xz) may not say what it was called.
            if i.path.is_empty() {
                i.path = stem.to_owned();
            }
            items.push(i);
        }
        *skip = false;
    };
    for line in text.lines().skip(start + 1) {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            done(&mut cur, &mut skip);
            continue;
        }
        let Some((key, value)) = line.split_once(" =") else { continue };
        let value = value.strip_prefix(' ').unwrap_or(value);
        let i = cur.get_or_insert_with(Item::default);
        match key {
            "Path" => i.path = if cfg!(windows) { value.replace('\\', "/") } else { value.to_owned() },
            "Size" => i.size = value.parse().unwrap_or(0),
            "Modified" => i.modified = time(value),
            "Folder" => i.is_dir |= value == "+",
            "Attributes" => i.is_dir |= value.starts_with('D'),
            "Encrypted" => i.encrypted = value == "+",
            // A hidden extra of a file (NTFS), not a file.
            "Alternate Stream" => skip = value == "+",
            _ => {}
        }
    }
    done(&mut cur, &mut skip);
    items
}

/// "2026-12-25 15:04:05" (sometimes with a fraction), in local time.
fn time(s: &str) -> Option<SystemTime> {
    let t = chrono::NaiveDateTime::parse_from_str(s.get(..19)?, "%Y-%m-%d %H:%M:%S").ok()?;
    t.and_local_timezone(chrono::Local).earliest().map(SystemTime::from)
}

// ---- unpacking and packing -------------------------------------------------------------------------------------------

static NEXT: AtomicU64 = AtomicU64::new(1);

/// A folder of its own for something in the making, removed when dropped.
struct Stage(PathBuf);

impl Stage {
    /// In the destination itself: same drive, so putting the finished files in their place is only a rename.
    fn new(dir: &Path) -> Result<Self, String> {
        let p = dir.join(format!(".yile-unpack-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&p).map_err(|e| format!("couldn't write there: {e}"))?;
        Ok(Self(p))
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A list of names for 7-Zip (a command line has room for only so many).
struct ListFile(PathBuf);

impl ListFile {
    fn new(names: impl Iterator<Item = String>) -> Result<Self, String> {
        let p = std::env::temp_dir().join(format!("yile-list-{}-{}.txt", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::write(&p, names.collect::<Vec<_>>().join("\n")).map_err(|e| e.to_string())?;
        Ok(Self(p))
    }

    fn arg(&self) -> OsString {
        let mut a = OsString::from("-i@");
        a.push(&self.0);
        a
    }
}

impl Drop for ListFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// " 45% 12 - folder/name": (45, the name). The newest one in what just came.
fn percent(b: &[u8]) -> Option<(u64, Option<String>)> {
    let text = String::from_utf8_lossy(b);
    let at = text.rfind('%')?;
    let start = text[..at].rfind(|c: char| !c.is_ascii_digit()).map_or(0, |i| i + text[i..].chars().next().map_or(1, char::len_utf8));
    let n = text[start..at].parse().ok().filter(|n| *n <= 100)?;
    let name = text[at + 1..].split_once(" - ").map(|(_, n)| n.split(char::is_control).next().unwrap_or_default().trim().to_owned()).filter(|n| !n.is_empty());
    Some((n, name))
}

/// Unpacks `inner` (or everything, when empty) into `to`, with the folders it's in. Some: 7-Zip had a warning.
fn unpack(archive: &Path, inner: &[String], to: &Path, p: &Progress) -> Result<Option<String>, String> {
    let cancelled = || p.cancelled();
    let index = archfs::index(archive, &cancelled)?;
    let (mut bytes, mut locked) = (0, false);
    for i in inner.iter().map(String::as_str).chain(inner.is_empty().then_some("")) {
        if !i.is_empty() && index.find(i).is_none() {
            return Err(format!("{i} isn't in there any more"));
        }
        let (b, _, l) = index.total(i);
        bytes += b;
        locked |= l;
    }
    if let Some(free) = crate::platform::free_space(to).filter(|f| *f < bytes) {
        let size = crate::ui::util::format_size;
        return Err(format!("not enough free space: {} needed, {} free", size(bytes), size(free)));
    }
    let before = p.done.load(Ordering::Relaxed);
    // (Its size is known only now: several archives add up as they come.)
    p.total.store(before + bytes, Ordering::Relaxed);
    let names = if inner.is_empty() { None } else { Some(ListFile::new(inner.iter().map(|i| if cfg!(windows) { i.replace('/', "\\") } else { i.clone() }))?) };
    let warning = archfs::with_password(archive, &cancelled, &mut |pw| {
        if locked && pw.is_none() {
            return Err(Fail::Password);
        }
        // A wrong password leaves empty or broken files behind.
        let _ = std::fs::remove_dir_all(to);
        std::fs::create_dir_all(to).map_err(|e| Fail::Other(e.to_string()))?;
        let mut main = command()?;
        let mut out = OsString::from("-o");
        out.push(to);
        main.args(["x", "-y", "-bso0", "-bse2", "-bsp1", "-sccUTF-8", "-scsUTF-8"]).arg(password_arg(pw)).arg(out);
        if let Some(n) = &names {
            // Names as they are: a * or ? in one (fine on Linux) isn't a pattern.
            main.arg("-spd").arg(n.arg());
        }
        let feed = unwrap_tar(archive, pw, &mut main)?;
        run(feed, main, &cancelled, &mut |b| report(p, before, bytes, b))
    })?;
    p.done.store(before + bytes, Ordering::Relaxed);
    Ok(warning.map(|w| format!("it's unpacked, but better check it. {w}")))
}

fn report(p: &Progress, before: u64, bytes: u64, b: &[u8]) {
    if let Some((n, name)) = percent(b) {
        p.done.store(before + (bytes as f64 * n as f64 / 100.0) as u64, Ordering::Relaxed);
        if let Some(name) = name {
            p.set_current(&name);
        }
    }
}

/// Everything Yile does with archives as a job: copying out of one, unpacking whole ones, packing.
pub fn run_op(req: &OpRequest, p: &Progress, opts: engine::Options, resolve: &mut Resolver) -> Outcome {
    let mut out = Outcome::default();
    let Some(dest) = req.dest.as_deref() else { return out };
    let Some(_turn) = engine::DriveTurn::wait(&crate::nav::drive_key(dest), p) else {
        out.cancelled = true;
        return out;
    };
    p.set_phase(phase::RUNNING);
    if matches!(req.kind, OpKind::CompressZip | OpKind::Compress7z) {
        match pack(&req.sources, dest, req.kind == OpKind::CompressZip, p) {
            Ok((made, warning)) => {
                out.arrived.push((PathBuf::new(), made));
                out.errors.extend(warning.map(|w| (req.sources[0].clone(), w)));
            }
            Err(e) if !p.cancelled() => out.errors.push((req.sources[0].clone(), e)),
            Err(_) => {}
        }
        out.cancelled = p.cancelled();
        return out;
    }
    let stage = match Stage::new(dest) {
        Ok(s) => s,
        Err(e) => {
            out.errors.push((dest.to_path_buf(), e));
            return out;
        }
    };
    // What's unpacked and still has to go to its place (where names that exist already are asked about).
    let mut ready: Vec<PathBuf> = Vec::new();
    if matches!(req.kind, OpKind::Extract | OpKind::ExtractToFolder) {
        for (n, archive) in req.sources.iter().enumerate() {
            let at = stage.0.join(n.to_string());
            match unpack(archive, &[], &at, p) {
                Ok(warning) => out.errors.extend(warning.map(|w| (archive.clone(), w))),
                Err(_) if p.cancelled() => break,
                Err(e) => {
                    out.errors.push((archive.clone(), e));
                    continue;
                }
            }
            let inside: Vec<PathBuf> = std::fs::read_dir(&at).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
            if req.kind == OpKind::Extract && inside.len() <= 1 {
                ready.extend(inside);
                continue;
            }
            // Several things: they get a folder, so they don't end up strewn between what's already there.
            let folder = unique_path(dest, &crate::archive::extract_folder_name(archive), true);
            match std::fs::rename(&at, &folder) {
                Ok(()) => out.arrived.push((archive.clone(), folder)),
                Err(e) => out.errors.push((archive.clone(), e.to_string())),
            }
        }
    } else {
        // Copied out of an archive: each one from where it is in there.
        let mut by_archive: Vec<(PathBuf, Vec<String>)> = Vec::new();
        for s in &req.sources {
            match archfs::split(s) {
                Some((a, inner)) if !inner.is_empty() => match by_archive.iter_mut().find(|(b, _)| *b == a) {
                    Some((_, v)) => v.push(inner),
                    None => by_archive.push((a, vec![inner])),
                },
                _ => ready.push(s.clone()),
            }
        }
        for (n, (archive, inner)) in by_archive.iter().enumerate() {
            let at = stage.0.join(n.to_string());
            match unpack(archive, inner, &at, p) {
                Ok(warning) => {
                    out.errors.extend(warning.map(|w| (archive.clone(), w)));
                    ready.extend(inner.iter().map(|i| archfs::on_disk(&at, i)));
                }
                Err(_) if p.cancelled() => break,
                Err(e) => out.errors.push((archive.clone(), e)),
            }
        }
    }
    if p.cancelled() {
        out.cancelled = true;
    } else if !ready.is_empty() {
        let put = OpRequest { kind: OpKind::Move, sources: ready, dest: Some(dest.to_path_buf()), record: false };
        let more = engine::run(&put, p, engine::Options { staged: true, ..opts }, resolve);
        out.arrived.extend(more.arrived);
        out.errors.extend(more.errors);
        out.replaced = more.replaced;
        (out.skipped, out.identical, out.cancelled) = (more.skipped, more.identical, more.cancelled);
    }
    out
}

fn size_of(path: &Path, p: &Progress) -> u64 {
    let mut sum = 0;
    let mut todo = vec![path.to_path_buf()];
    while let Some(t) = todo.pop() {
        let Ok(md) = std::fs::symlink_metadata(&t) else { continue };
        if md.is_dir() {
            if p.cancelled() {
                break;
            }
            todo.extend(std::fs::read_dir(&t).into_iter().flatten().flatten().map(|e| e.path()));
        } else {
            sum += md.len();
        }
    }
    sum
}

/// Makes "stem.zip" / "stem.7z" in `dest`. It gets its real name only once it's complete. The second part: what couldn't
/// be read (the rest is in there).
fn pack(sources: &[PathBuf], dest: &Path, zip: bool, p: &Progress) -> Result<(PathBuf, Option<String>), String> {
    let bytes = sources.iter().map(|s| size_of(s, p)).sum();
    p.total.store(bytes, Ordering::Relaxed);
    let stage = Stage::new(dest)?;
    let name = format!("{}.{}", crate::archive::default_stem(sources), if zip { "zip" } else { "7z" });
    let made = stage.0.join(&name);
    // Full paths: 7-Zip stores each under its own name, not with the folders it's in.
    let names = ListFile::new(sources.iter().map(|s| s.to_string_lossy().into_owned()))?;
    let start = || -> Result<Command, Fail> {
        let mut c = command()?;
        c.arg("a").arg(if zip { "-tzip" } else { "-t7z" }).args(["-y", "-bso0", "-bse2", "-bsp1", "-sccUTF-8", "-scsUTF-8", "-spd"]);
        if zip {
            // Names in Unicode, so ä and ö come out right everywhere.
            c.arg("-mcu=on");
        }
        c.arg(names.arg()).arg("--").arg(&made);
        Ok(c)
    };
    let result = start().and_then(|c| run(None, c, &|| p.cancelled(), &mut |b| report(p, 0, bytes, b)));
    let warning = match result {
        // (Some files couldn't be read, being in use: 7-Zip packs the rest.)
        Ok(w) => w.map(|w| format!("the archive was made, but something may be missing. {w}")),
        Err(Fail::Cancelled) => return Err("cancelled".into()),
        Err(Fail::Other(e)) => return Err(e),
        Err(Fail::Password) => return Err("7-Zip asked for a password".into()),
    };
    let to = unique_path(dest, &name, false);
    std::fs::rename(&made, &to).map_err(|e| e.to_string())?;
    Ok((to, warning))
}

// ---- opening a file that's in an archive -----------------------------------------------------------------------------

const OPENED: &str = "yile-open-";

/// Unpacks files from an archive to a temporary folder, so another program can open them. They're write-protected there:
/// changes wouldn't get back into the archive, so a program had better say so than lose them. Also 7-Zip's warning, if any.
pub fn take_out(paths: &[PathBuf], p: &Progress) -> Result<(Vec<PathBuf>, Option<String>), String> {
    let dir = std::env::temp_dir().join(format!("{OPENED}{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    p.set_phase(phase::RUNNING);
    let mut out = Vec::new();
    let mut warning = None;
    for (n, path) in paths.iter().enumerate() {
        let (archive, inner) = archfs::split(path).ok_or("the archive is gone")?;
        let at = dir.join(n.to_string());
        match unpack(&archive, std::slice::from_ref(&inner), &at, p) {
            Ok(w) => warning = warning.or(w),
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(e);
            }
        }
        let file = archfs::on_disk(&at, &inner);
        if let Ok(md) = std::fs::metadata(&file) {
            let mut perm = md.permissions();
            perm.set_readonly(true);
            let _ = std::fs::set_permissions(&file, perm);
        }
        out.push(file);
    }
    Ok((out, warning))
}

/// Files opened out of archives a while ago (they can't go right away: the other program may still have them open).
pub fn clean_up_opened() {
    std::thread::spawn(|| {
        for e in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
            let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a > Duration::from_secs(2 * 24 * 3600));
            if old && e.file_name().to_string_lossy().starts_with(OPENED) && e.file_type().is_ok_and(|t| t.is_dir()) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_technical_listing() {
        let text = "\n7-Zip 24.09 (x64)\n\nListing archive: t.7z\n\n--\nPath = t.7z\nType = 7z\nPhysical Size = 300\n\n----------\nPath = a b\nSize = 0\nModified = 2026-12-25 15:04:05.1234567\nAttributes = D drwxr-xr-x\nEncrypted = -\n\nPath = a b/ä = ö.txt\r\nSize = 12\r\nModified = 2026-12-25 15:04:05\r\nAttributes = A -rw-r--r--\r\nEncrypted = +\r\n\nPath = a b/x:stream\nSize = 9\nAlternate Stream = +\n\nPath = old\nFolder = +\nSize = \n\nSize = 5\nModified = \n\n";
        let v = parse(text, "stem");
        assert_eq!(v.iter().map(|i| (i.path.as_str(), i.is_dir, i.size, i.encrypted)).collect::<Vec<_>>(), [("a b", true, 0, false), ("a b/ä = ö.txt", false, 12, true), ("old", true, 0, false), ("stem", false, 5, false)]);
        assert_eq!(crate::ui::util::format_time(v[0].modified), "2026-12-25 15:04");
        assert!(parse("ERROR: nothing", "x").is_empty());
    }

    #[test]
    fn reads_progress_and_complaints() {
        assert_eq!(percent(b"  3%\x08\x08\x08\x08 45% 12 - a b/\xc3\xa4.txt\r"), Some((45, Some("a b/ä.txt".into()))));
        assert_eq!(percent("ä7%".as_bytes()), Some((7, None)));
        assert_eq!(percent(b"nothing"), None);
        assert!(matches!(failure("\nERROR: Wrong password? : x.txt\n", 2), Fail::Password));
        assert!(matches!(failure("ERROR: a.7z\nCannot open encrypted archive. Wrong password?\n", 2), Fail::Password));
        assert!(matches!(failure("ERROR: CRC Failed : x.txt", 2), Fail::Other(e) if e == "7-Zip says: CRC Failed : x.txt"));
    }

    fn op(kind: OpKind, sources: &[PathBuf], dest: &Path) -> Outcome {
        let req = OpRequest { kind, sources: sources.to_vec(), dest: Some(dest.to_path_buf()), record: false };
        run_op(&req, &Progress::default(), engine::Options::default(), &mut |c| Some(vec![engine::Resolution::KeepBoth; c.len()]))
    }

    fn names(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    /// The whole way around with the 7-Zip on this computer (nothing to test without one).
    #[test]
    fn packs_looks_into_and_unpacks() {
        crate::archive::configure("");
        if crate::archive::cli().is_none() {
            return;
        }
        let root = std::env::temp_dir().join(format!("yile-7z-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("in/ä b/deep")).unwrap();
        std::fs::write(root.join("in/ä b/deep/ö.txt"), "hello").unwrap();
        std::fs::write(root.join("in/ä b/[1].txt"), "one").unwrap();
        std::fs::write(root.join("in/top.txt"), "top").unwrap();
        for (kind, ext) in [(OpKind::CompressZip, "zip"), (OpKind::Compress7z, "7z")] {
            let d = root.join(ext);
            std::fs::create_dir(&d).unwrap();
            // Two things: named after the folder they're in, and a folder of their own when unpacked.
            let out = op(kind, &[root.join("in/ä b"), root.join("in/top.txt")], &d);
            assert!(out.errors.is_empty(), "{:?}", out.errors);
            assert_eq!(names(&d), [format!("in.{ext}")]);
            let zip = d.join(format!("in.{ext}"));
            let top = archfs::read_dir(&zip, "").unwrap().unwrap();
            assert_eq!(top.len(), 2);
            assert_eq!(archfs::count(&zip.join("ä b")), Some((8, 2)));
            assert!(archfs::read_dir(&zip, "nope").unwrap().is_none());
            // Copied out: only what was asked for, without the folders around it. A second time: kept beside the first.
            for _ in 0..2 {
                let out = op(OpKind::Copy, &[zip.join("ä b").join("deep"), zip.join("ä b").join("[1].txt")], &d);
                assert!(out.errors.is_empty(), "{:?}", out.errors);
            }
            assert!(names(&d).starts_with(&["[1].txt".to_owned()]));
            assert_eq!(std::fs::read_to_string(d.join("deep/ö.txt")).unwrap(), "hello");
            let out = op(OpKind::Extract, &[zip.clone()], &d);
            assert_eq!(out.arrived[0].1, d.join("in"));
            assert_eq!(names(&d.join("in")), ["top.txt", "ä b"]);
            // A lone folder inside: no second folder around it, unless asked for.
            let one = op(kind, &[root.join("in/ä b")], &d).arrived[0].1.clone();
            assert_eq!(op(OpKind::Extract, &[one.clone()], &root.join("in/ä b/deep")).arrived[0].1, root.join("in/ä b/deep/ä b"));
            std::fs::remove_dir_all(root.join("in/ä b/deep/ä b")).unwrap();
            let f = op(OpKind::ExtractToFolder, &[one], &d).arrived[0].1.clone();
            assert_eq!(names(&f), ["ä b"]);
            assert!(names(&d).iter().all(|n| !n.starts_with(".yile")), "nothing left behind");
        }
        let cancelled = Progress::default();
        cancelled.cancel.store(true, Ordering::Relaxed);
        let req = OpRequest { kind: OpKind::Extract, sources: vec![root.join("zip/in.zip")], dest: Some(root.clone()), record: false };
        assert!(run_op(&req, &cancelled, engine::Options::default(), &mut |_| None).cancelled);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
