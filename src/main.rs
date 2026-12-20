//! Drop-in replacement for the Red Alert 3 SDK's MakeBig.exe.
#![forbid(unsafe_code)]

mod big;

use std::io::{self, Write};
use std::path::{Path, absolute};
use std::process::ExitCode;

const HELP: &str = "make-big: packs a directory into a BIG archive (MakeBig.exe compatible)

usage: make-big [options] <directory>
       make-big [options] -l:<list>
  -o:<file>, --outputfile:<file>   archive to write (required)
  -x:<wildcard>, --exclude:<wildcard>
                                   skip files whose full path matches, e.g. -x:*.asset (repeatable)
  -l:<file>, --list:<file>         pack the files a UTF-8 list names instead of a directory, in list
                                   order; one `<archive name><TAB><file path>` per line
  -f, --force                      overwrite an existing archive without asking
  -q, --quiet                      print nothing; an existing archive is kept unless -f is given
  -v, --verbose                    print the archive and directory paths
  -h, --help                       print this help
  --version                        print the version";

fn main() -> ExitCode {
    let mut directory = None;
    let mut output = None;
    let mut list = None;
    let (mut help, mut quiet, mut verbose, mut force) = (false, false, false, false);
    let mut exclude = Vec::new();
    // MakeBig's rules: `-key[:value]`, keys case-insensitive, values trimmed of spaces and
    // quotes, unknown keys ignored, the last directory wins.
    for arg in std::env::args_os().skip(1) {
        let arg = arg.to_string_lossy().into_owned();
        let Some(option) = arg.strip_prefix('-') else {
            directory = Some(arg);
            continue;
        };
        let (key, value) = match option.split_once(':') {
            Some((key, value)) => (key, value.trim_matches([' ', '"'])),
            None => (option.trim_matches([' ', '"']), ""),
        };
        match key.to_lowercase().as_str() {
            "h" | "-help" => help = true,
            "-version" => {
                println!("make-big {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "q" | "-quiet" => quiet = true,
            "v" | "-verbose" => verbose = true,
            "f" | "-force" => force = true,
            "x" | "-exclude" => exclude.push(value.to_lowercase()),
            "l" | "-list" => list = Some(value.to_owned()).filter(|value| !value.is_empty()),
            "o" | "-outputfile" => {
                output = Some(value.to_owned()).filter(|value| !value.is_empty())
            }
            _ => {}
        }
    }
    if help {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let (Some(directory), Some(output)) = (list.clone().or(directory), output) else {
        if !quiet {
            println!("Please give a directory or a list and an output file (-o:<file>). See -h.");
        }
        return ExitCode::FAILURE;
    };
    let shown = |path: &str| absolute(path).map_or(path.into(), |path| path.display().to_string());
    let input_exists = if list.is_some() {
        Path::new(&directory).is_file()
    } else {
        Path::new(&directory).is_dir()
    };
    if !input_exists {
        if !quiet {
            let kind = if list.is_some() {
                "list file"
            } else {
                "directory"
            };
            println!("{} is not a {kind}.", shown(&directory));
        }
        return ExitCode::FAILURE;
    }
    if Path::new(&output).exists() && !force {
        if quiet {
            return ExitCode::FAILURE;
        }
        print!(
            "{} already exists. Overwrite it? [y/n][n]: ",
            shown(&output)
        );
        let _ = io::stdout().flush();
        let mut answer = String::new();
        let _ = io::stdin().read_line(&mut answer);
        if !matches!(answer.trim_end(), "y" | "Y") {
            println!("Kept the existing {}.", shown(&output));
            return ExitCode::FAILURE;
        }
    }
    if verbose && !quiet {
        println!("Archive: {}", shown(&output));
        let kind = if list.is_some() { "List" } else { "Directory" };
        println!("{kind}: {}", shown(&directory));
    }
    let exclude = exclude.iter().map(String::as_str).collect::<Vec<_>>();
    let packed = if list.is_some() {
        big::make_big_from_list(Path::new(&directory), Path::new(&output), &exclude)
    } else {
        big::make_big(Path::new(&directory), Path::new(&output), &exclude)
    };
    match packed {
        Ok(files) => {
            if !quiet {
                println!("{files} files added");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Error: Could not create {}. {error}", shown(&output));
            ExitCode::FAILURE
        }
    }
}
