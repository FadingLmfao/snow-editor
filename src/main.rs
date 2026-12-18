//! SnowEditor launcher: argument parsing, native window options and the
//! eframe entry point. All editor behaviour lives in the library.

use std::ffi::OsString;
use std::path::PathBuf;

use eframe::egui;
use snow_editor::app::{Launch, SnowApp};
use snow_editor::ui::app_icon;

fn main() {
    match parse_args(std::env::args_os().skip(1)) {
        Ok(Invocation::Run(launch)) => {
            if let Err(error) = run(launch) {
                eprintln!("snow-editor: failed to start: {error}");
                std::process::exit(1);
            }
        }
        Ok(Invocation::Help) => print!("{HELP}"),
        Ok(Invocation::Version) => {
            println!("SnowEditor {}", env!("CARGO_PKG_VERSION"));
        }
        Err(message) => {
            eprintln!("snow-editor: {message}\n\nRun `snow-editor --help` for usage.");
            std::process::exit(2);
        }
    }
}

enum Invocation {
    Run(Launch),
    Help,
    Version,
}

fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Invocation, String> {
    let mut launch = Launch {
        path: None,
        restore: true,
    };
    let mut positional_only = false;
    for argument in args {
        let text = argument.to_string_lossy();
        if !positional_only {
            match text.as_ref() {
                "-h" | "--help" => return Ok(Invocation::Help),
                "-V" | "--version" => return Ok(Invocation::Version),
                "--no-restore" => {
                    launch.restore = false;
                    continue;
                }
                "--" => {
                    positional_only = true;
                    continue;
                }
                _ => {}
            }
        }
        if !positional_only && text.starts_with('-') && text != "-" {
            return Err(format!("unknown option `{text}`"));
        }
        if launch.path.is_some() {
            return Err("only one file or folder can be opened at a time".to_owned());
        }
        launch.path = Some(PathBuf::from(argument));
    }
    Ok(Invocation::Run(launch))
}

fn run(launch: Launch) -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("SnowEditor")
            .with_decorations(false)
            .with_inner_size([1320.0, 840.0])
            .with_min_inner_size([920.0, 580.0])
            .with_icon(app_icon::app_icon()),
        renderer: eframe::Renderer::Glow,
        centered: true,
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        "SnowEditor",
        options,
        Box::new(move |creation_context| Ok(Box::new(SnowApp::new(creation_context, launch)))),
    )
}

const HELP: &str = "\
SnowEditor — a fast, native, keyboard-first code editor written in Rust.

USAGE:
    snow-editor [OPTIONS] [PATH]

ARGS:
    PATH            A file or folder to open at launch

OPTIONS:
    --no-restore    Do not reopen the most recent workspace
    -h, --help      Print this help
    -V, --version   Print the version

KEYBOARD:
    Ctrl+Shift+P    Command palette         Ctrl+P          Go to file
    Ctrl+O          Open file               Ctrl+Shift+O    Open folder
    Ctrl+S          Save                    Ctrl+Shift+S    Save as
    Ctrl+F          Find in file            Ctrl+H          Replace in file
    Ctrl+Shift+F    Search in folder        Ctrl+G          Go to line
    Ctrl+B          Toggle sidebar          Ctrl+Alt+T      Toggle theme
    Ctrl+N          New text file           Ctrl+W          Close editor
    Ctrl+,          Open settings           F1              Command palette
";

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn no_arguments_runs_with_restore() {
        let Ok(Invocation::Run(launch)) = parse_args(args(&[])) else {
            panic!("expected a run invocation");
        };
        assert!(launch.path.is_none());
        assert!(launch.restore);
    }

    #[test]
    fn path_and_no_restore_are_parsed() {
        let Ok(Invocation::Run(launch)) = parse_args(args(&["--no-restore", "examples/demo"]))
        else {
            panic!("expected a run invocation");
        };
        assert_eq!(launch.path, Some(PathBuf::from("examples/demo")));
        assert!(!launch.restore);
    }

    #[test]
    fn help_and_version_short_circuit() {
        assert!(matches!(
            parse_args(args(&["--help"])),
            Ok(Invocation::Help)
        ));
        assert!(matches!(parse_args(args(&["-h"])), Ok(Invocation::Help)));
        assert!(matches!(parse_args(args(&["-V"])), Ok(Invocation::Version)));
        assert!(matches!(
            parse_args(args(&["--version"])),
            Ok(Invocation::Version)
        ));
    }

    #[test]
    fn unknown_options_and_extra_paths_are_rejected() {
        assert!(parse_args(args(&["--nope"])).is_err());
        assert!(parse_args(args(&["-x"])).is_err());
        assert!(parse_args(args(&["one", "two"])).is_err());
        let error = parse_args(args(&["--wat"])).err().unwrap();
        assert!(error.contains("--wat"));
    }

    #[test]
    fn double_dash_allows_paths_that_look_like_flags() {
        let Ok(Invocation::Run(launch)) = parse_args(args(&["--", "-odd-name"])) else {
            panic!("expected a run invocation");
        };
        assert_eq!(launch.path, Some(PathBuf::from("-odd-name")));
    }
}
