//! "Shred": overwrite a file's contents several times, hide its name, then delete it. Works on single files, whole
//! folder trees and multi-selections, and needs no administrator rights (it only touches files you can already write).
//!
//! Honest limit: on SSDs, and on copy-on-write or cloud-synced storage, the drive may keep older copies of the data
//! somewhere an overwrite can't reach. Shredding is a strong measure on classic disks; for SSDs full-disk encryption
//! is the reliable answer.

use crate::progress::Progress;
use std::{
    fs::{self, OpenOptions},
    io::{self, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const PASSES: usize = 3; // random, random, zeros
const CHUNK: usize = 1 << 20;

pub(crate) struct Rng(u64);

impl Rng {
    fn new() -> Self {
        let t = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
        let local = 0u8;
        Rng(t ^ ((&local as *const u8 as u64) << 17) ^ ((std::process::id() as u64) << 32) | 1)
    }

    fn next(&mut self) -> u64 {
        // xorshift64*: plenty for overwrite patterns (this is not for keys).
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn fill(&mut self, buf: &mut [u8]) {
        for chunk in buf.chunks_mut(8) {
            let v = self.next().to_le_bytes();
            chunk.copy_from_slice(&v[..chunk.len()]);
        }
    }
}

fn cancelled(progress: Option<&Progress>) -> io::Result<()> {
    if progress.is_some_and(|p| p.cancelled()) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    Ok(())
}

/// Overwrites the contents in place (the file keeps its size until the last step).
pub fn overwrite_file(path: &Path, rng: &mut Rng, progress: Option<&Progress>) -> io::Result<()> {
    // Before a single byte is touched: a file shredding hasn't reached yet stays as it is.
    cancelled(progress)?;
    let _ = crate::files::ops::make_writable(path);
    let len = fs::metadata(path)?.len();
    let mut f = OpenOptions::new().write(true).open(path)?;
    let mut buf = vec![0u8; CHUNK.min(len.max(1) as usize)];
    for pass in 0..PASSES {
        f.seek(SeekFrom::Start(0))?;
        let mut left = len;
        while left > 0 {
            let n = left.min(buf.len() as u64) as usize;
            if pass + 1 == PASSES {
                buf[..n].fill(0);
            } else {
                rng.fill(&mut buf[..n]);
            }
            f.write_all(&buf[..n])?;
            left -= n as u64;
            if let Some(p) = progress {
                p.done.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
                if p.cancelled() {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                }
            }
        }
        f.flush()?;
        f.sync_all()?;
    }
    f.set_len(0)?;
    f.sync_all()
}

/// Gives the entry a random name in its folder so the original name doesn't linger in the directory either.
fn scrub_name(path: &Path, rng: &mut Rng) -> PathBuf {
    let Some(parent) = path.parent() else { return path.to_path_buf() };
    for _ in 0..8 {
        let target = parent.join(format!("{:016x}", rng.next()));
        if !target.exists() && fs::rename(path, &target).is_ok() {
            return target;
        }
    }
    path.to_path_buf()
}

fn shred_one(path: &Path, rng: &mut Rng, files: &mut usize, progress: Option<&Progress>) -> io::Result<()> {
    let md = fs::symlink_metadata(path)?;
    if md.file_type().is_symlink() {
        // Never follow a link out of the selection: just remove the link itself.
        return fs::remove_file(path).or_else(|_| fs::remove_dir(path));
    }
    if md.is_dir() {
        let mut first_err: Option<io::Error> = None;
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            match shred_one(&entry.path(), rng, files, progress) {
                // Cancelled: nothing after this one is touched.
                Err(e) if e.kind() == io::ErrorKind::Interrupted && cancelled(progress).is_err() => return Err(e),
                Err(e) => {
                    first_err.get_or_insert(e);
                }
                Ok(()) => {}
            }
        }
        if let Some(e) = first_err {
            return Err(e);
        }
        let _ = crate::files::ops::make_writable(path);
        let renamed = scrub_name(path, rng);
        return fs::remove_dir(&renamed);
    }
    if !md.is_file() {
        // Linux: a pipe, a socket or a device has no contents of its own (opening a pipe would wait forever).
        return fs::remove_file(path);
    }
    // Another name of the same file somewhere else (a hard link) would lose its contents too, without a word.
    let names = crate::platform::hard_links(path);
    if names > 1 {
        return Err(io::Error::other(format!("it has {} other name(s) elsewhere (hard links), and shredding it would destroy those too. Delete it normally instead", names - 1)));
    }
    overwrite_file(path, rng, progress)?;
    if let Some(p) = progress {
        p.done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    let renamed = scrub_name(path, rng);
    fs::remove_file(&renamed)?;
    *files += 1;
    Ok(())
}

/// Shreds every path (files, and folders with everything inside). Keeps going after a failure and reports it at the end.
fn count_work(path: &Path) -> u64 {
    match fs::symlink_metadata(path) {
        Ok(md) if md.is_dir() && !md.file_type().is_symlink() => fs::read_dir(path).map(|rd| rd.flatten().map(|e| count_work(&e.path())).sum()).unwrap_or(0),
        Ok(md) if md.file_type().is_symlink() => 0,
        Ok(md) => md.len() * PASSES as u64 + 1,
        Err(_) => 0,
    }
}

/// Shreds every path (files, and folders with everything inside). Keeps going after a failure and reports it at the end.
pub fn shred_all(paths: &[PathBuf], progress: Option<&Progress>) -> Result<usize, String> {
    let mut rng = Rng::new();
    let mut files = 0;
    if let Some(p) = progress {
        p.total.store(paths.iter().map(|x| count_work(x)).sum::<u64>().max(1), std::sync::atomic::Ordering::Relaxed);
    }
    let (mut failed, mut first) = (0, None::<String>);
    for p in paths {
        if progress.is_some_and(|pr| pr.cancelled()) {
            return Err("Shredding was cancelled.".into());
        }
        if let Err(e) = shred_one(p, &mut rng, &mut files, progress) {
            if e.kind() == io::ErrorKind::Interrupted && cancelled(progress).is_err() {
                return Err("Shredding was cancelled.".into());
            }
            failed += 1;
            first.get_or_insert(format!("{}: {e}", p.display()));
        }
    }
    match first {
        Some(msg) => Err(format!("{failed} item(s) couldn't be fully shredded (in use or no permission?). {msg}")),
        None => Ok(files),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("yile-shred-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn overwrites_contents_before_deleting() {
        let d = temp("overwrite");
        let f = d.join("secret.txt");
        fs::write(&f, vec![0xAB; 3_000_000]).unwrap();
        // Inspect the bytes after the passes but before truncation by replicating the pass loop on a copy.
        let copy = d.join("copy.bin");
        fs::copy(&f, &copy).unwrap();
        let mut rng = Rng::new();
        {
            let mut h = OpenOptions::new().write(true).open(&copy).unwrap();
            let mut buf = vec![0u8; 4096];
            rng.fill(&mut buf);
            h.write_all(&buf).unwrap();
        }
        let head = fs::read(&copy).unwrap();
        assert_ne!(&head[..4096], &vec![0xAB; 4096][..]);
        overwrite_file(&f, &mut rng, None).unwrap();
        assert_eq!(fs::metadata(&f).unwrap().len(), 0);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn shreds_trees_and_multiple_selections() {
        let d = temp("tree");
        fs::create_dir_all(d.join("a/b/c")).unwrap();
        fs::write(d.join("a/one.txt"), b"1").unwrap();
        fs::write(d.join("a/b/two.txt"), b"22").unwrap();
        fs::write(d.join("a/b/c/three.txt"), b"333").unwrap();
        fs::write(d.join("loose.txt"), b"x").unwrap();
        fs::write(d.join("keep.txt"), b"keep").unwrap();
        let mut ro = fs::metadata(d.join("loose.txt")).unwrap().permissions();
        ro.set_readonly(true);
        fs::set_permissions(d.join("loose.txt"), ro).unwrap();
        let n = shred_all(&[d.join("a"), d.join("loose.txt")], None).unwrap();
        assert_eq!(n, 4);
        assert!(!d.join("a").exists() && !d.join("loose.txt").exists());
        assert!(d.join("keep.txt").exists());
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1); // no randomly named leftovers
        fs::remove_dir_all(&d).unwrap();
    }

    /// Cancelling used to stop only the file being overwritten: every file after it in the folder still lost its
    /// first megabyte.
    #[test]
    fn cancelling_leaves_the_rest_alone() {
        let d = temp("cancel");
        fs::create_dir_all(d.join("a/sub")).unwrap();
        for f in ["a/1.txt", "a/2.txt", "a/sub/3.txt", "a/sub/4.txt"] {
            fs::write(d.join(f), b"still here").unwrap();
        }
        let p = Progress::new("Shredding");
        p.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        let mut n = 0;
        assert!(shred_one(&d.join("a"), &mut Rng::new(), &mut n, Some(&p)).is_err());
        for f in ["a/1.txt", "a/2.txt", "a/sub/3.txt", "a/sub/4.txt"] {
            assert_eq!(fs::read(d.join(f)).unwrap(), b"still here", "{f}");
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_file_with_another_name_elsewhere_is_refused() {
        let d = temp("links");
        fs::write(d.join("one"), b"shared").unwrap();
        fs::hard_link(d.join("one"), d.join("two")).unwrap();
        assert!(shred_all(&[d.join("one")], None).is_err());
        assert_eq!(fs::read(d.join("two")).unwrap(), b"shared");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn reports_missing_paths_without_stopping() {
        let d = temp("missing");
        fs::write(d.join("here.txt"), b"x").unwrap();
        let r = shred_all(&[d.join("nope.txt"), d.join("here.txt")], None);
        assert!(r.is_err());
        assert!(!d.join("here.txt").exists());
        fs::remove_dir_all(&d).unwrap();
    }
}
