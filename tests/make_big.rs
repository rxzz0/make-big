#![cfg(windows)]

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn make_big(args: &[&str]) -> i32 {
    let status = Command::new(env!("CARGO_BIN_EXE_make-big"))
        .args(args)
        .output()
        .unwrap()
        .status;
    status.code().unwrap()
}

#[test]
fn matches_ea_makebig_command_line_and_archives() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("make-big-test-{}-{nonce}", std::process::id()));
    let input = root.join("in");
    for directory in ["Abc/Sub", "def", "Zed", "empty"] {
        fs::create_dir_all(input.join(directory)).unwrap();
    }
    let files: &[(&str, &[u8])] = &[
        ("a.txt", b"abc"),
        ("z.txt", b"z"),
        ("B.txt", b"B"),
        ("_under.txt", b"_"),
        ("Abc/C.BIN", b"hello"),
        ("Abc/a.asset", b"x"),
        ("Abc/b.ASSET", b"y"),
        ("Abc/Sub/Q1.xml", b"q"),
        ("Abc/Sub/keep.asset.bak", b"w"),
        ("def/a.bin", b"r"),
        ("def/zero.dat", b""),
        ("Zed/k.tmp", b"k"),
        ("Zed/space name.dat", b"m"),
    ];
    for &(name, content) in files {
        fs::write(input.join(name), content).unwrap();
    }
    let input = input.to_str().unwrap();
    let path = |name: &str| root.join(name).to_str().unwrap().to_owned();

    // Both archives were written by the RA3 SDK MakeBig.exe from the same tree and arguments.
    let one = path("one.big");
    let one_output = format!("-o:{one}");
    assert_eq!(make_big(&["-f", input, "-x:*.asset", &one_output]), 0);
    assert_eq!(
        fs::read(&one).unwrap(),
        b"BIG4\x01\x01\0\0\0\0\0\x0b\0\0\0\xf1\0\0\0\xf1\0\0\0\x01abc\\sub\\keep.asset.bak\0\
          \0\0\0\xf2\0\0\0\x01abc\\sub\\q1.xml\0\0\0\0\xf3\0\0\0\x05abc\\c.bin\0\
          \0\0\0\xf8\0\0\0\x01def\\a.bin\0\0\0\0\xf9\0\0\0\0def\\zero.dat\0\
          \0\0\0\xf9\0\0\0\x01zed\\k.tmp\0\0\0\0\xfa\0\0\0\x01zed\\space name.dat\0\
          \0\0\0\xfb\0\0\0\x03a.txt\0\0\0\0\xfe\0\0\0\x01b.txt\0\0\0\0\xff\0\0\0\x01z.txt\0\
          \0\0\x01\0\0\0\0\x01_under.txt\0L219\0\0\0\0wqhellorkmabcBz_"
    );
    // MakeBig keeps an existing archive unless -f is given; -q answers no without asking.
    assert_eq!(make_big(&["-q", input, "-x:*.asset", &one_output]), 1);

    // A list reproduces the same archive from the same files in the order it names.
    let listed = [
        "Abc/Sub/keep.asset.bak",
        "Abc/Sub/Q1.xml",
        "Abc/a.asset",
        "Abc/C.BIN",
        "def/a.bin",
        "def/zero.dat",
        "Zed/k.tmp",
        "Zed/space name.dat",
        "a.txt",
        "B.txt",
        "z.txt",
        "_under.txt",
    ];
    let lines: String = listed
        .iter()
        .map(|name| format!("{name}\t{input}\\{}\n", name.replace('/', "\\")))
        .collect();
    let list = path("list.txt");
    fs::write(&list, &lines).unwrap();
    let from_list = path("from-list.big");
    let list_arg = format!("-l:{list}");
    let list_output = format!("-o:{from_list}");
    assert_eq!(make_big(&["-f", &list_arg, "-x:*.asset", &list_output]), 0);
    assert_eq!(fs::read(&from_list).unwrap(), fs::read(&one).unwrap());
    fs::write(&list, format!("{lines}A.TXT\t{input}\\a.txt\n")).unwrap();
    assert_eq!(make_big(&["-f", &list_arg, &list_output]), 1);

    let two = path("two.big");
    let trailing = format!("{input}\\");
    let two_output = format!("-o:{two}");
    let args = [
        "-f",
        &trailing,
        "-X:*.ASSET",
        "-x:*.tmp",
        "--exclude:*\\abc\\sub\\q?.xml",
        &two_output,
    ];
    assert_eq!(make_big(&args), 0);
    assert_eq!(
        fs::read(&two).unwrap(),
        b"BIG4\xd6\0\0\0\0\0\0\x09\0\0\0\xc8\0\0\0\xc8\0\0\0\x01abc\\sub\\keep.asset.bak\0\
          \0\0\0\xc9\0\0\0\x05abc\\c.bin\0\0\0\0\xce\0\0\0\x01def\\a.bin\0\
          \0\0\0\xcf\0\0\0\0def\\zero.dat\0\0\0\0\xcf\0\0\0\x01zed\\space name.dat\0\
          \0\0\0\xd0\0\0\0\x03a.txt\0\0\0\0\xd3\0\0\0\x01b.txt\0\0\0\0\xd4\0\0\0\x01z.txt\0\
          \0\0\0\xd5\0\0\0\x01_under.txt\0L219\0\0\0\0whellormabcBz_"
    );

    let empty = path("new/empty.big");
    let empty_input = format!("{input}\\empty");
    assert_eq!(make_big(&["-f", &empty_input, &format!("-o:{empty}")]), 0);
    assert_eq!(
        fs::read(&empty).unwrap(),
        b"BIG4\x18\0\0\0\0\0\0\0\0\0\0\x18L219\0\0\0\0"
    );
    assert_eq!(make_big(&["-f", &path("missing"), "-o:x.big"]), 1);
    assert_eq!(make_big(&["-f", input]), 1);

    // Rust Mod Studio's updater reads the installed version from this line.
    let version = Command::new(env!("CARGO_BIN_EXE_make-big"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim(),
        concat!("make-big ", env!("CARGO_PKG_VERSION"))
    );

    fs::remove_dir_all(root).unwrap();
}
