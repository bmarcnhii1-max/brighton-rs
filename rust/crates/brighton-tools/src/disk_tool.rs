//! `BrightonDiskTool` command line (port of `tools/disk-tool/main.swift`).

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use brighton_firmware::disk_editor::{BrightonDiskEditor, Kind};
use brighton_firmware::disk_options::BrightonDiskResize;

pub const USAGE: &str = concat!(
    "usage: BrightonDiskTool apps DISK [ICON_DIR]\n",
    "       BrightonDiskTool install DISK IPA...\n",
    "       BrightonDiskTool remove DISK APP_FOLDER\n",
    "       BrightonDiskTool put DISK photo|inbox|file SOURCE [NAME]\n",
    "       BrightonDiskTool ls DISK PATH\n",
    "       BrightonDiskTool cat DISK PATH\n",
    "       BrightonDiskTool rm DISK PATH\n",
    "       BrightonDiskTool resize DISK GIB\n",
    "\n",
);

static UNIQUE_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let counter = UNIQUE_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{:x}{:x}{:x}", std::process::id(), nanos, counter)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PutKind {
    Photo,
    Inbox,
    File,
}

impl PutKind {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "photo" => Some(Self::Photo),
            "inbox" => Some(Self::Inbox),
            "file" => Some(Self::File),
            _ => None,
        }
    }

    fn into_kind(self) -> Kind {
        match self {
            Self::Photo => Kind::Photo,
            Self::Inbox => Kind::Inbox,
            Self::File => Kind::File,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Apps { icons: Option<PathBuf> },
    Install { ipas: Vec<PathBuf> },
    Remove { folder: String },
    Put {
        kind: PutKind,
        source: PathBuf,
        name: String,
    },
    Ls { path: String },
    Rm { path: String },
    Cat { path: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage;

pub fn parse_gib(text: &str) -> Option<u64> {
    text.parse::<u64>().ok()
}

/// Swift shifts the parsed `UInt64` left by 30, discarding overflow bits.
pub fn resize_bytes(gib: u64) -> u64 {
    gib.wrapping_shl(30)
}

/// Parses `resize DISK GIB`, returning the requested byte count.
pub fn parse_resize(arguments: &[String]) -> Option<u64> {
    if arguments.len() != 3 || arguments[0] != "resize" {
        return None;
    }
    parse_gib(&arguments[2]).map(resize_bytes)
}

/// The file name used when `put` has no explicit NAME argument.
pub fn last_path_component(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let is_separator = |character: char| character == '/' || (cfg!(windows) && character == '\\');
    let characters: Vec<char> = path.chars().collect();
    let mut end = characters.len();
    while end > 0 && is_separator(characters[end - 1]) {
        end -= 1;
    }
    if end == 0 {
        return characters[0].to_string();
    }
    let mut start = end;
    while start > 0 && !is_separator(characters[start - 1]) {
        start -= 1;
    }
    characters[start..end].iter().collect()
}

/// Validates the subcommand arguments after the disk editor was opened,
/// matching the order of `tools/disk-tool/main.swift`.
pub fn parse_after_editor(arguments: &[String]) -> Result<Action, Usage> {
    let command = arguments.first().map(String::as_str).ok_or(Usage)?;
    match command {
        "apps" => Ok(Action::Apps {
            icons: arguments.get(2).map(PathBuf::from),
        }),
        "install" => {
            if arguments.len() <= 2 {
                return Err(Usage);
            }
            Ok(Action::Install {
                ipas: arguments[2..].iter().map(PathBuf::from).collect(),
            })
        }
        "remove" => {
            if arguments.len() != 3 {
                return Err(Usage);
            }
            Ok(Action::Remove {
                folder: arguments[2].clone(),
            })
        }
        "put" => {
            if arguments.len() < 4 {
                return Err(Usage);
            }
            let kind = PutKind::parse(&arguments[2]).ok_or(Usage)?;
            let source = PathBuf::from(&arguments[3]);
            let name = if arguments.len() > 4 {
                arguments[4].clone()
            } else {
                last_path_component(&arguments[3])
            };
            Ok(Action::Put {
                kind,
                source,
                name,
            })
        }
        "ls" => {
            if arguments.len() != 3 {
                return Err(Usage);
            }
            Ok(Action::Ls {
                path: arguments[2].clone(),
            })
        }
        "rm" => {
            if arguments.len() != 3 {
                return Err(Usage);
            }
            Ok(Action::Rm {
                path: arguments[2].clone(),
            })
        }
        "cat" => {
            if arguments.len() != 3 {
                return Err(Usage);
            }
            Ok(Action::Cat {
                path: arguments[2].clone(),
            })
        }
        _ => Err(Usage),
    }
}

fn execute(editor: &mut BrightonDiskEditor, action: Action) -> Result<(), String> {
    match action {
        Action::Apps { icons } => {
            if let Some(icons) = &icons {
                fs::create_dir_all(icons).map_err(|error| error.to_string())?;
            }
            let apps = editor
                .apps(icons.is_some())
                .map_err(|error| error.to_string())?;
            for app in apps {
                println!(
                    "{}\t{}\t{}\t{}\t{}",
                    app.folder,
                    app.name,
                    app.bundle_identifier,
                    app.version,
                    if app.is_protected { "protected" } else { "" }
                );
                if let Some(icons) = &icons {
                    if let Some(icon) = &app.icon {
                        fs::write(icons.join(format!("{}.png", app.folder)), icon)
                            .map_err(|error| error.to_string())?;
                    }
                }
            }
        }
        Action::Install { ipas } => {
            let staging = std::env::temp_dir().join(format!("brighton-disk-{}", unique_id()));
            let result = (|| -> Result<(), String> {
                let installed = editor
                    .install_ipas(&ipas, &staging)
                    .map_err(|error| error.to_string())?;
                for app in installed {
                    println!("installed {}", app.name);
                }
                editor.commit().map_err(|error| error.to_string())?;
                Ok(())
            })();
            let _ = fs::remove_dir_all(&staging);
            result?;
        }
        Action::Remove { folder } => {
            editor
                .remove_app(&folder)
                .map_err(|error| error.to_string())?;
            editor.commit().map_err(|error| error.to_string())?;
        }
        Action::Put { kind, source, name } => {
            editor
                .put(&source, kind.into_kind(), &name)
                .map_err(|error| error.to_string())?;
            editor.commit().map_err(|error| error.to_string())?;
        }
        Action::Ls { path } => {
            let names = editor
                .children(&path)
                .map_err(|error| error.to_string())?;
            for name in names {
                println!("{name}");
            }
        }
        Action::Rm { path } => {
            editor
                .remove_item(&path)
                .map_err(|error| error.to_string())?;
            let committed = editor.commit().map_err(|error| error.to_string())?;
            if committed {
                println!("removed {path}");
            } else {
                println!("no such path");
            }
        }
        Action::Cat { path } => {
            let bytes = editor.read(&path).map_err(|error| error.to_string())?;
            let mut output = io::stdout().lock();
            output
                .write_all(&bytes)
                .map_err(|error| error.to_string())?;
            output.flush().map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

fn usage() -> u8 {
    eprint!("{USAGE}");
    2
}

/// Runs the command and returns the process exit code.
pub fn run(arguments: &[String]) -> u8 {
    if arguments.len() < 2 {
        return usage();
    }
    if arguments[0] == "resize" {
        let Some(bytes) = parse_resize(arguments) else {
            return usage();
        };
        return match BrightonDiskResize::resize(Path::new(&arguments[1]), bytes) {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("{error}");
                1
            }
        };
    }
    let mut editor = match BrightonDiskEditor::new(Path::new(&arguments[1])) {
        Ok(editor) => editor,
        Err(error) => {
            eprintln!("{error}");
            return 1;
        }
    };
    let action = match parse_after_editor(arguments) {
        Ok(action) => action,
        Err(Usage) => return usage(),
    };
    match execute(&mut editor, action) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn usage_text_matches_swift() {
        assert_eq!(
            USAGE,
            concat!(
                "usage: BrightonDiskTool apps DISK [ICON_DIR]\n",
                "       BrightonDiskTool install DISK IPA...\n",
                "       BrightonDiskTool remove DISK APP_FOLDER\n",
                "       BrightonDiskTool put DISK photo|inbox|file SOURCE [NAME]\n",
                "       BrightonDiskTool ls DISK PATH\n",
                "       BrightonDiskTool cat DISK PATH\n",
                "       BrightonDiskTool rm DISK PATH\n",
                "       BrightonDiskTool resize DISK GIB\n",
                "\n",
            )
        );
    }

    #[test]
    fn resize_parses_decimal_and_shifts() {
        assert_eq!(parse_gib("2"), Some(2));
        assert_eq!(parse_gib("+2"), Some(2));
        assert_eq!(parse_gib(""), None);
        assert_eq!(parse_gib("-1"), None);
        assert_eq!(parse_gib(" 2"), None);
        assert_eq!(parse_gib("2 "), None);
        assert_eq!(parse_gib("0x2"), None);
        assert_eq!(resize_bytes(2), 2 << 30);
        assert_eq!(parse_resize(&args(&["resize", "disk.hfs", "3"])), Some(3 << 30));
        assert_eq!(parse_resize(&args(&["resize", "disk.hfs"])), None);
        assert_eq!(parse_resize(&args(&["resize", "disk.hfs", "x"])), None);
        assert_eq!(parse_resize(&args(&["ls", "disk.hfs", "3"])), None);
    }

    #[test]
    fn put_kinds_are_exact() {
        assert_eq!(PutKind::parse("photo"), Some(PutKind::Photo));
        assert_eq!(PutKind::parse("inbox"), Some(PutKind::Inbox));
        assert_eq!(PutKind::parse("file"), Some(PutKind::File));
        assert_eq!(PutKind::parse("Photo"), None);
        assert_eq!(PutKind::parse("other"), None);
        assert_eq!(PutKind::Photo.into_kind(), Kind::Photo);
        assert_eq!(PutKind::Inbox.into_kind(), Kind::Inbox);
        assert_eq!(PutKind::File.into_kind(), Kind::File);
    }

    #[test]
    fn last_path_component_handles_separators() {
        assert_eq!(last_path_component("photo.jpg"), "photo.jpg");
        assert_eq!(last_path_component("/tmp/photos/photo.jpg"), "photo.jpg");
        assert_eq!(last_path_component("/tmp/photos/"), "photos");
        assert_eq!(last_path_component("."), ".");
        assert_eq!(last_path_component(".."), "..");
        assert_eq!(last_path_component("/"), "/");
        assert_eq!(last_path_component(""), "");
        #[cfg(windows)]
        assert_eq!(last_path_component("C:\\photos\\photo.jpg"), "photo.jpg");
    }

    #[test]
    fn subcommands_match_swift_argument_rules() {
        assert_eq!(
            parse_after_editor(&args(&["apps", "disk.hfs"])),
            Ok(Action::Apps { icons: None })
        );
        assert_eq!(
            parse_after_editor(&args(&["apps", "disk.hfs", "icons", "extra"])),
            Ok(Action::Apps {
                icons: Some(PathBuf::from("icons"))
            })
        );
        assert_eq!(parse_after_editor(&args(&["install", "disk.hfs"])), Err(Usage));
        assert_eq!(
            parse_after_editor(&args(&["install", "disk.hfs", "a.ipa", "b.ipa"])),
            Ok(Action::Install {
                ipas: vec![PathBuf::from("a.ipa"), PathBuf::from("b.ipa")]
            })
        );
        assert_eq!(parse_after_editor(&args(&["remove", "disk.hfs"])), Err(Usage));
        assert_eq!(
            parse_after_editor(&args(&["remove", "disk.hfs", "App"])),
            Ok(Action::Remove {
                folder: "App".to_owned()
            })
        );
        assert_eq!(
            parse_after_editor(&args(&["put", "disk.hfs", "photo", "a/b.jpg"])),
            Ok(Action::Put {
                kind: PutKind::Photo,
                source: PathBuf::from("a/b.jpg"),
                name: "b.jpg".to_owned()
            })
        );
        assert_eq!(
            parse_after_editor(&args(&["put", "disk.hfs", "photo", "a/b.jpg", "name.jpg", "x"])),
            Ok(Action::Put {
                kind: PutKind::Photo,
                source: PathBuf::from("a/b.jpg"),
                name: "name.jpg".to_owned()
            })
        );
        assert_eq!(
            parse_after_editor(&args(&["put", "disk.hfs", "photo"])),
            Err(Usage)
        );
        assert_eq!(
            parse_after_editor(&args(&["put", "disk.hfs", "bad", "a"])),
            Err(Usage)
        );
        assert_eq!(
            parse_after_editor(&args(&["ls", "disk.hfs", "/Applications"])),
            Ok(Action::Ls {
                path: "/Applications".to_owned()
            })
        );
        assert_eq!(parse_after_editor(&args(&["ls", "disk.hfs"])), Err(Usage));
        assert_eq!(
            parse_after_editor(&args(&["rm", "disk.hfs", "/x"])),
            Ok(Action::Rm {
                path: "/x".to_owned()
            })
        );
        assert_eq!(
            parse_after_editor(&args(&["cat", "disk.hfs", "/x"])),
            Ok(Action::Cat {
                path: "/x".to_owned()
            })
        );
        assert_eq!(parse_after_editor(&args(&["cat", "disk.hfs"])), Err(Usage));
        assert_eq!(parse_after_editor(&args(&["bogus", "disk.hfs"])), Err(Usage));
    }

    #[test]
    fn insufficient_arguments_exit_with_usage_code() {
        assert_eq!(run(&[]), 2);
        assert_eq!(run(&args(&["ls"])), 2);
        assert_eq!(run(&args(&["resize", "disk.hfs"])), 2);
        assert_eq!(run(&args(&["resize", "disk.hfs", "nope"])), 2);
    }
}
