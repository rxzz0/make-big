//! Uncompressed BIG4 archives in the layout the Red Alert 3 SDK's MakeBig.exe writes.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf, absolute};
use std::sync::mpsc;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

const BUFFER_SIZE: usize = 1024 * 1024;
const READ_AHEAD: usize = 8;
const INDEX_TRAILER: &[u8] = b"L219\0\0\0\0";

struct Entry {
    path: PathBuf,
    name: String,
    size: u32,
    modified: SystemTime,
}

/// Packages a directory like MakeBig.exe and returns the number of files written. Each
/// `exclude` wildcard (`*`, `?`) is matched against a file's lowercase full path.
pub fn make_big(input: &Path, output: &Path, exclude: &[&str]) -> io::Result<usize> {
    // MakeBig uses GetFullPath, so wildcards see the path as given rather than a canonical one.
    let input = absolute(input)?;
    let output = absolute(output)?;
    output
        .file_name()
        .ok_or_else(|| invalid("BIG output needs a file name"))?;
    let parent = output.parent().unwrap();
    fs::create_dir_all(parent)?;
    if fs::canonicalize(parent)?.starts_with(fs::canonicalize(&input)?) {
        return Err(invalid("BIG output must be outside the input directory"));
    }
    let mut entries = Vec::new();
    collect(&input, &input, exclude, &mut entries)?;
    publish(&entries, &output)?;
    Ok(entries.len())
}

/// Packages the files a list names, in list order, and returns the number of files written.
/// Each line is `<archive name>\t<file path>`; `exclude` applies to the lowercase file path.
pub fn make_big_from_list(list: &Path, output: &Path, exclude: &[&str]) -> io::Result<usize> {
    let output = absolute(output)?;
    output
        .file_name()
        .ok_or_else(|| invalid("BIG output needs a file name"))?;
    fs::create_dir_all(output.parent().unwrap())?;
    let mut entries = Vec::new();
    let mut names = HashSet::new();
    for line in fs::read_to_string(list)?
        .lines()
        .filter(|line| !line.is_empty())
    {
        let (name, path) = line
            .split_once('\t')
            .ok_or_else(|| invalid(format!("list line needs <name>\\t<path>: {line}")))?;
        let path = PathBuf::from(path);
        let full = path.to_string_lossy().to_lowercase();
        if exclude
            .iter()
            .any(|pattern| wildcard_matches(pattern, &full))
        {
            continue;
        }
        let name = archive_name(Path::new(name))?;
        if !names.insert(name.to_ascii_uppercase()) {
            return Err(invalid(format!("duplicate BIG name {name}")));
        }
        let metadata = fs::metadata(&path)?;
        if !metadata.is_file() {
            return Err(invalid(format!("not a file {}", path.display())));
        }
        let size = u32::try_from(metadata.len())
            .map_err(|_| invalid(format!("BIG input exceeds 4 GiB {}", path.display())))?;
        entries.push(Entry {
            path,
            name,
            size,
            modified: metadata.modified()?,
        });
    }
    publish(&entries, &output)?;
    Ok(entries.len())
}

/// Lists child directories before files, each in MakeBig's case-insensitive name order.
fn collect(
    root: &Path,
    directory: &Path,
    exclude: &[&str],
    entries: &mut Vec<Entry>,
) -> io::Result<()> {
    let mut children = fs::read_dir(directory)?.collect::<io::Result<Vec<_>>>()?;
    children.sort_by_cached_key(|entry| entry.file_name().to_ascii_uppercase());
    let mut files = Vec::new();
    let mut previous = None;
    for child in children {
        let key = child.file_name().to_ascii_uppercase();
        if previous.as_ref() == Some(&key) {
            return Err(invalid(format!(
                "case-insensitive BIG name collision in {}",
                directory.display()
            )));
        }
        previous = Some(key);
        let kind = child.file_type()?;
        if kind.is_dir() {
            collect(root, &child.path(), exclude, entries)?;
        } else if kind.is_file() {
            files.push(child);
        } else {
            return Err(invalid(format!(
                "unsupported BIG input {}",
                child.path().display()
            )));
        }
    }
    for file in files {
        let path = file.path();
        let full = path.to_string_lossy().to_lowercase();
        if exclude
            .iter()
            .any(|pattern| wildcard_matches(pattern, &full))
        {
            continue;
        }
        let name = archive_name(path.strip_prefix(root).unwrap())?;
        let metadata = file.metadata()?;
        let size = u32::try_from(metadata.len())
            .map_err(|_| invalid(format!("BIG input exceeds 4 GiB {}", path.display())))?;
        entries.push(Entry {
            path,
            name,
            size,
            modified: metadata.modified()?,
        });
    }
    Ok(())
}

/// MakeBig's `-x` wildcards: `*` matches any run of characters and `?` any one character.
fn wildcard_matches(pattern: &str, text: &str) -> bool {
    let (pattern, text): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), text.chars().collect());
    let (mut p, mut t) = (0, 0);
    let mut star = None;
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if let Some((star_p, star_t)) = star {
            p = star_p + 1;
            t = star_t + 1;
            star = Some((star_p, t));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

fn archive_name(path: &Path) -> io::Result<String> {
    let name = path
        .to_str()
        .filter(|name| name.is_ascii() && name.len() < 260)
        .ok_or_else(|| invalid(format!("invalid archive name {}", path.display())))?;
    Ok(name.replace('/', "\\").to_ascii_lowercase())
}

/// Writes the archive next to `output` and renames it into place once every input is copied.
fn publish(entries: &[Entry], output: &Path) -> io::Result<()> {
    let index_end = entries
        .iter()
        .try_fold(16 + INDEX_TRAILER.len() as u32, |offset, entry| {
            offset.checked_add(9 + entry.name.len() as u32)
        })
        .ok_or_else(|| invalid("BIG index exceeds 4 GiB"))?;
    let size = entries
        .iter()
        .try_fold(index_end, |offset, entry| offset.checked_add(entry.size))
        .ok_or_else(|| invalid("BIG archive exceeds 4 GiB"))?;
    let count = u32::try_from(entries.len()).map_err(|_| invalid("too many BIG entries"))?;
    let index = encode_index(entries, size, count, index_end);

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let mut temporary = output.file_name().unwrap().to_os_string();
    temporary.push(format!(".{}.{nonce}.tmp", std::process::id()));
    let temporary = output.with_file_name(temporary);
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)?;
    let result = write_big(file, entries, &index).and_then(|()| fs::rename(&temporary, output));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Header: magic, little-endian archive size, then big-endian count, index size and entries.
fn encode_index(entries: &[Entry], size: u32, count: u32, index_end: u32) -> Vec<u8> {
    let mut index = Vec::with_capacity(index_end as usize);
    index.extend_from_slice(b"BIG4");
    index.extend(size.to_le_bytes());
    index.extend(count.to_be_bytes());
    index.extend(index_end.to_be_bytes());
    let mut offset = index_end;
    for entry in entries {
        index.extend(offset.to_be_bytes());
        index.extend(entry.size.to_be_bytes());
        index.extend_from_slice(entry.name.as_bytes());
        index.push(0);
        offset += entry.size;
    }
    index.extend_from_slice(INDEX_TRAILER);
    index
}

fn write_big(file: File, entries: &[Entry], index: &[u8]) -> io::Result<()> {
    let mut output = BufWriter::with_capacity(BUFFER_SIZE, file);
    output.write_all(index)?;
    // A reader thread fills recycled buffers so input reads overlap the writes.
    let (full_sender, full) = mpsc::sync_channel(READ_AHEAD);
    let (free_sender, free) = mpsc::channel();
    for _ in 0..=READ_AHEAD {
        free_sender.send(vec![0; BUFFER_SIZE]).unwrap();
    }
    thread::scope(|scope| {
        scope.spawn(move || {
            let read = || -> io::Result<()> {
                for entry in entries {
                    let mut input = File::open(&entry.path)?;
                    let mut remaining = entry.size as usize;
                    while remaining > 0 {
                        // Both receivers close when the writer stops early.
                        let Ok(mut buffer) = free.recv() else {
                            return Ok(());
                        };
                        let chunk = remaining.min(BUFFER_SIZE);
                        input.read_exact(&mut buffer[..chunk])?;
                        if full_sender.send(Ok((buffer, chunk))).is_err() {
                            return Ok(());
                        }
                        remaining -= chunk;
                    }
                    let metadata = input.metadata()?;
                    if metadata.len() != u64::from(entry.size)
                        || metadata.modified()? != entry.modified
                    {
                        return Err(invalid(format!(
                            "BIG input changed while packing {}",
                            entry.path.display()
                        )));
                    }
                }
                Ok(())
            };
            if let Err(error) = read() {
                let _ = full_sender.send(Err(error));
            }
        });
        // Owned here, so returning early releases a reader blocked on either channel.
        let free_sender = free_sender;
        for message in full {
            let (buffer, length): (Vec<u8>, usize) = message?;
            output.write_all(&buffer[..length])?;
            let _ = free_sender.send(buffer);
        }
        Ok::<_, io::Error>(())
    })?;
    output.flush()
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
mod tests {
    use super::wildcard_matches;

    #[test]
    fn wildcards_match_whole_paths() {
        assert!(wildcard_matches("*.asset", r"c:\mod\data\a.asset"));
        assert!(!wildcard_matches("*.asset", r"c:\mod\data\a.asset.bak"));
        assert!(wildcard_matches(r"*\sub\q?.xml", r"c:\in\abc\sub\q1.xml"));
        assert!(!wildcard_matches(r"*\sub\q?.xml", r"c:\in\abc\sub\q10.xml"));
        assert!(!wildcard_matches("a.txt", r"c:\in\a.txt"));
        assert!(wildcard_matches("", ""));
    }
}
