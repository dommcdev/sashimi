//! Files that only GIO can reach (smb://, sftp://, mtp://, … without a working gvfs FUSE path):
//! copied into a small cache on the remote lane, then previewed like any local file.

use crate::preview::{self, Content, Entry, Result};
use gio::{glib, prelude::*};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const KEEP: usize = 8;

fn cache_dir() -> PathBuf {
    glib::user_cache_dir().join("sashimi").join("remote")
}

/// A local path to preview, plus the URI to fetch first when GIO has no usable local path.
pub fn resolve(uri: &str) -> (PathBuf, Option<String>) {
    let file = gio::File::for_uri(uri);
    // gvfs reports a FUSE path even when gvfsd-fuse isn't running, so check it exists.
    if let Some(path) = file.path()
        && (file.has_uri_scheme("file")
            || (std::env::var_os("SASHIMI_NO_FUSE").is_none() && path.exists()))
    {
        return (path, None);
    }
    let name = file
        .basename()
        .filter(|n| !n.as_os_str().is_empty() && n.as_os_str() != "/")
        .unwrap_or_else(|| "remote".into());
    let sum = glib::compute_checksum_for_string(glib::ChecksumType::Md5, uri).unwrap_or_default();
    (cache_dir().join(sum.as_str()).join(name), Some(uri.into()))
}

/// Fetches `uri` into `dest` unless a copy with the same size and time is cached. Folders are
/// listed instead. `current` turns false when the selection moves on, which cancels the copy.
pub fn fetch(
    uri: &str,
    dest: &Path,
    current: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(String),
) -> Result<Option<(Content, String)>> {
    let file = gio::File::for_uri(uri);
    let cancel = gio::Cancellable::new();
    let query = || {
        file.query_info(
            "standard::type,standard::size,time::modified",
            gio::FileQueryInfoFlags::NONE,
            Some(&cancel),
        )
    };
    let info = match query() {
        Err(e) if e.matches(gio::IOErrorEnum::NotMounted) => {
            progress("Connecting…".into());
            mount(&file, current)?;
            query()?
        }
        other => other?,
    };
    if info.file_type() == gio::FileType::Directory {
        return listing(&file, &cancel).map(Some);
    }
    let size = info.size().max(0) as u64;
    let modified = Some(info.attribute_uint64("time::modified"))
        .filter(|&t| t > 0)
        .map(|t| UNIX_EPOCH + Duration::from_secs(t));
    if let Ok(meta) = dest.metadata()
        && meta.len() == size
        && modified.is_none_or(|m| meta.modified().ok() == Some(m))
    {
        return Ok(None);
    }
    let dir = dest.parent().ok_or("Bad cache path")?;
    std::fs::create_dir_all(dir)?;
    let partial = dir.join(".partial");
    let mut last = Instant::now();
    let mut report = |done: i64, total: i64| {
        if !current() {
            cancel.cancel();
        } else if last.elapsed() > Duration::from_millis(150) && total > 0 {
            last = Instant::now();
            progress(format!(
                "Downloading…  {} of {}",
                preview::size(done.max(0) as u64),
                preview::size(total as u64)
            ));
        }
    };
    file.copy(
        &gio::File::for_path(&partial),
        gio::FileCopyFlags::OVERWRITE,
        Some(&cancel),
        Some(&mut report),
    )?;
    let copy = std::fs::File::options().write(true).open(&partial)?;
    copy.set_modified(modified.unwrap_or_else(SystemTime::now))?;
    drop(copy);
    std::fs::rename(&partial, dest)?;
    prune(dir);
    Ok(None)
}

/// Mounts the share without prompting (SSH keys, guest or saved credentials), on this worker.
fn mount(file: &gio::File, current: &dyn Fn() -> bool) -> Result<()> {
    let context = glib::MainContext::new();
    let result = context.with_thread_default(|| {
        let result = std::rc::Rc::new(std::cell::RefCell::new(None));
        let out = result.clone();
        let cancel = gio::Cancellable::new();
        file.mount_enclosing_volume(
            gio::MountMountFlags::NONE,
            gio::MountOperation::NONE,
            Some(&cancel),
            move |r| *out.borrow_mut() = Some(r),
        );
        // Give up after a while, or as soon as the selection moves on.
        let deadline = Instant::now() + Duration::from_secs(10);
        while result.borrow().is_none() {
            if Instant::now() > deadline || !current() {
                cancel.cancel();
                break;
            }
            if !context.iteration(false) {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        result.take()
    })?;
    match result {
        Some(Ok(())) => Ok(()),
        Some(Err(e)) if e.matches(gio::IOErrorEnum::AlreadyMounted) => Ok(()),
        Some(Err(e)) => Err(format!("Could not connect: {e}").into()),
        None => Err("Timed out connecting".into()),
    }
}

fn listing(dir: &gio::File, cancel: &gio::Cancellable) -> Result<(Content, String)> {
    let children = dir.enumerate_children(
        "standard::name,standard::display-name,standard::type,standard::size",
        gio::FileQueryInfoFlags::NONE,
        Some(cancel),
    )?;
    let mut entries = Vec::new();
    let mut more = false;
    for info in children {
        let info = info?;
        if entries.len() == preview::ITEMS {
            more = true;
            break;
        }
        let folder = info.file_type() == gio::FileType::Directory;
        entries.push(Entry {
            name: info.display_name().to_string(),
            folder,
            size: (!folder).then(|| info.size().max(0) as u64),
        });
    }
    let n = entries.len();
    Ok(preview::listing(entries, n, more))
}

/// Keep only the few most recently fetched files.
fn prune(keep: &Path) {
    let Ok(dirs) = std::fs::read_dir(cache_dir()) else {
        return;
    };
    let mut dirs: Vec<_> = dirs
        .flatten()
        .filter(|d| d.path() != keep)
        .filter_map(|d| Some((d.metadata().ok()?.modified().ok()?, d.path())))
        .collect();
    dirs.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, dir) in dirs.into_iter().skip(KEEP - 1) {
        let _ = std::fs::remove_dir_all(dir);
    }
}
