# make-big

A fast drop-in replacement for `MakeBig.exe` from the Command & Conquer: Red Alert 3 Mod SDK. It packs a directory into an uncompressed BIG4 archive with the same bytes as the original tool.

## Usage

```
make-big -f "<directory>" -x:*.asset -o:"<archive.big>"
make-big -f -l:"<list.txt>" -o:"<archive.big>"
```

The command line matches `MakeBig.exe`, so the SDK's build scripts can call either tool:

| Option | Meaning |
| --- | --- |
| `-o:<file>`, `--outputfile:<file>` | Archive to write. Required. |
| `-x:<wildcard>`, `--exclude:<wildcard>` | Skip files whose full path matches the wildcard (`*`, `?`, case-insensitive). Repeatable. |
| `-l:<file>`, `--list:<file>` | Pack the files a UTF-8 list names instead of a directory, in list order. Each line is `<archive name><TAB><file path>`. Exclusion wildcards still apply to the file paths. Duplicate names are an error. |
| `-f`, `--force` | Overwrite an existing archive without asking. |
| `-q`, `--quiet` | Print nothing. An existing archive is kept unless `-f` is given. |
| `-v`, `--verbose` | Print the archive and directory paths. |
| `-h`, `--help` | Print help. |
| `--version` | Print `make-big <version>`. |

Option names are case-insensitive. The exit code is 0 on success and 1 on any error.

## Compatibility

- Archive entries use lowercase paths relative to the directory, with `\` separators. Subdirectories come before the files of each directory, both sorted by name without regard to case.
- An exclusion wildcard is matched against the whole lowercase path, as in `MakeBig.exe`. Use `*.asset`, not `.asset`.
- Output is byte-identical to `MakeBig.exe` for synthetic test trees and for full mod `Streams.big` (470 MB) and `Misc.big` (1.8 GB) archives.
- Differences: make-big refuses to write the archive inside the directory it packs. It also refuses non-ASCII file names, names of 260 characters or more, and files over 4 GiB. In each of these cases it exits with an error instead of writing an archive.
- The archive is written to a temporary file and renamed into place, so a failed run leaves an existing archive untouched.

## Build

Requires Rust 1.85 or newer on Windows.

```
cargo build --release
```

The executable is `target\release\make-big.exe`. `.cargo/config.toml` links the C runtime statically.

## License

MIT
