//! Uncompressed BIG4 archives in the layout the Red Alert 3 SDK's MakeBig.exe writes.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf, absolute};
use std::sync::mpsc;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

/// Buffers in flight between the reader and the writer.
const BUFFERS: usize = 4;
/// Unbuffered writes must be sector-aligned; 4 KiB covers 512-byte and 4 KiB sectors.
const ALIGN: usize = 4096;
const CHUNK: usize = 8 * 1024 * 1024;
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
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // shortcut: assumes sectors of at most 4 KiB, add a buffered fallback if a disk rejects it.
        const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
        options.custom_flags(FILE_FLAG_NO_BUFFERING);
    }
    let file = options.open(&temporary)?;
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

fn write_big(mut file: File, entries: &[Entry], index: &[u8]) -> io::Result<()> {
    let size = u64::from(u32::from_le_bytes(index[4..8].try_into().unwrap()));
    // A reader thread packs the archive into recycled aligned buffers while this thread writes them.
    let (full_sender, full) = mpsc::sync_channel(BUFFERS);
    let (free_sender, free) = mpsc::channel();
    for _ in 0..BUFFERS {
        free_sender.send(AlignedBuffer::new()?).unwrap();
    }
    thread::scope(|scope| {
        scope.spawn(move || {
            let fill = || -> io::Result<()> {
                // Both channels close when the writer stops early.
                let Ok(mut buffer) = free.recv() else {
                    return Ok(());
                };
                let mut length = index.len();
                buffer.bytes()[..length].copy_from_slice(index);
                for entry in entries {
                    let mut input = open_input(&entry.path)?;
                    let mut remaining = entry.size as usize;
                    while remaining > 0 {
                        let end = CHUNK.min(length + remaining);
                        let read = input.read(&mut buffer.bytes()[length..end])?;
                        if read == 0 {
                            return Err(changed(entry));
                        }
                        (length, remaining) = (length + read, remaining - read);
                        if length == CHUNK {
                            if full_sender.send(Ok((buffer, length))).is_err() {
                                return Ok(());
                            }
                            let Ok(next) = free.recv() else {
                                return Ok(());
                            };
                            (buffer, length) = (next, 0);
                        }
                    }
                    let metadata = input.metadata()?;
                    if metadata.len() != u64::from(entry.size)
                        || metadata.modified()? != entry.modified
                    {
                        return Err(changed(entry));
                    }
                }
                let _ = full_sender.send(Ok((buffer, length)));
                Ok(())
            };
            if let Err(error) = fill() {
                let _ = full_sender.send(Err(error));
            }
        });
        // Owned here, so returning early releases a reader blocked on either channel.
        let free_sender = free_sender;
        for message in full {
            let (mut buffer, length) = message?;
            // Unbuffered writes need whole sectors; the padding is cut off below.
            let padded = length.next_multiple_of(ALIGN);
            buffer.bytes()[length..padded].fill(0);
            file.write_all(&buffer.bytes()[..padded])?;
            let _ = free_sender.send(buffer);
        }
        file.set_len(size)
    })
}

/// A CHUNK-sized buffer that starts on an ALIGN boundary, as unbuffered writes require.
struct AlignedBuffer {
    storage: Vec<u8>,
    start: usize,
}

impl AlignedBuffer {
    fn new() -> io::Result<Self> {
        let storage = vec![0; CHUNK + ALIGN];
        let start = storage.as_ptr().align_offset(ALIGN);
        if start >= ALIGN {
            return Err(io::Error::other("could not align the write buffer"));
        }
        Ok(Self { storage, start })
    }

    fn bytes(&mut self) -> &mut [u8] {
        &mut self.storage[self.start..self.start + CHUNK]
    }
}

fn open_input(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
        options.custom_flags(FILE_FLAG_SEQUENTIAL_SCAN);
    }
    options.open(path)
}

fn changed(entry: &Entry) -> io::Error {
    invalid(format!(
        "BIG input changed while packing {}",
        entry.path.display()
    ))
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
