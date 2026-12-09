use std::path::{Path, PathBuf};
use std::process::ExitCode;

use tinsel::app;
use tvim::editor::Editor;
use tvim::session;
use tvim::ui::Tvim;
use tvim::update::{self, Offer};

const USAGE: &str = "\
tvim: a vim-like editor for the terminal

usage: tvim [options] [file or folder]

  file          the file to edit; a folder opens a file browser;
                none reopens the files open when tvim last quit
                in this folder, or browses it
  +N            start on line N
  +             start on the last line
  +/text        start on the first line holding text
  -h, --help    show this and exit
  -V, --version show the version and exit
  --update      update to the latest tvim, or say how
  --glog        the file's history, a year of days and every commit,
                or the repository's with no file

settings are read from ~/.config/tvim/config, one :set or :map line each;
`set noupdatecheck` there stops tvim looking for newer versions";

fn main() -> ExitCode {
    let mut file: Option<PathBuf> = None;
    let mut start: Option<String> = None;
    let mut options = true;
    let mut glog = false;
    for arg in std::env::args().skip(1) {
        let flag = options && (arg.starts_with('+') || arg.starts_with('-') && arg.len() > 1);
        match arg.as_str() {
            _ if file.is_some() && !flag => {
                tinsel::error("tvim opens one file or folder at a time");
                return ExitCode::from(2);
            }
            _ if !options => file = Some(PathBuf::from(arg)),
            "-h" | "--help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "-V" | "--version" => {
                println!("tvim {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--update" => {
                return if update::now_or_say() {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                };
            }
            "--glog" => glog = true,
            "--" => options = false,
            a if a.starts_with('+') => start = Some(a[1..].to_string()),
            a if a.starts_with('-') && a.len() > 1 => {
                tinsel::error(&format!("unknown option {a}"));
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
            _ => file = Some(PathBuf::from(arg)),
        }
    }

    let state = session::state_dir();
    let recent = state.as_deref().map(session::read_recent).unwrap_or_default();
    let mut editor = match &file {
        Some(path) if path.is_dir() => {
            let canon = tvim::paths::canonical(path).unwrap_or_else(|_| path.clone());
            let _ = std::env::set_current_dir(&canon);
            let mut e = Editor::new();
            e.set_recent(recent);
            e.explore(&canon);
            if e.explorer().is_none() {
                let why = e.message().map_or(String::new(), |m| m.text.clone());
                tinsel::error(&format!("can't open {}: {why}", path.display()));
                return ExitCode::FAILURE;
            }
            e
        }
        Some(path) => match Editor::open(path) {
            Ok(mut e) => {
                e.set_recent(recent);
                e.restore_place();
                e
            }
            Err(e) => {
                tinsel::error(&format!("can't open {}: {e}", path.display()));
                return ExitCode::FAILURE;
            }
        },
        // the repository's history, over an empty editor rather than the last session
        None if glog => {
            let mut e = Editor::new();
            e.set_recent(recent);
            e
        }
        None => {
            let mut e = Editor::new();
            e.set_recent(recent);
            if !state.as_deref().is_some_and(|dir| e.restore_session(dir)) {
                e.explore(Path::new("."));
            }
            e
        }
    };
    let config = session::config_path().and_then(|p| std::fs::read_to_string(p).ok());
    let problem = config.and_then(|text| editor.apply_config(&text));
    if let Some(start) = start {
        go_to(&mut editor, &start);
    }
    if glog {
        let whole = file.as_ref().is_none_or(|f| f.is_dir());
        editor.open_glog(whole);
        if editor.glog().is_none() {
            let why = editor.message().map_or(String::new(), |m| m.text.clone());
            tinsel::error(&format!("no history to show: {why}"));
            return ExitCode::FAILURE;
        }
    }
    editor.set_undo_dir(state.as_ref().map(|d| d.join("undo")));
    if let Some(problem) = problem {
        editor.show_error(&problem);
    }
    if let Some(dir) = state.as_deref().filter(|_| editor.options.update_check) {
        match update::offer(dir) {
            Offer::Restart(tvim) => return restart(&tvim),
            Offer::Tell(news) => editor.show_info(&news),
            Offer::Nothing => {}
        }
        update::check_in_background(dir);
    }

    // tvim --glog on its own started from nothing, so it leaves the last session as it was
    let keep_session = glog && file.is_none();
    match app::run(Tvim::new(editor)) {
        Ok(mut tvim) => {
            if let Some(dir) = state.as_ref().filter(|_| !keep_session) {
                if let Err(e) = tvim.editor.save_state(dir) {
                    tinsel::error(&format!("couldn't save the session in {}: {e}", dir.display()));
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            tinsel::error(&format!("tvim stopped: {e}"));
            ExitCode::FAILURE
        }
    }
}

/// Starts the tvim just installed in this one's place, on the same files.
#[cfg(unix)]
fn restart(tvim: &Path) -> ExitCode {
    use std::os::unix::process::CommandExt;
    let err = std::process::Command::new(tvim)
        .args(std::env::args_os().skip(1))
        .exec();
    tinsel::error(&format!("updated, but couldn't start the new tvim: {err}"));
    ExitCode::FAILURE
}

#[cfg(not(unix))]
fn restart(_: &Path) -> ExitCode {
    tinsel::success("updated: start tvim again to use the new one");
    ExitCode::SUCCESS
}

fn go_to(editor: &mut Editor, start: &str) {
    let last = editor.buffer().last_row();
    if let Some(text) = start.strip_prefix('/') {
        let mut keys = tvim::keys::parse("G$/");
        keys.extend(text.chars().map(tinsel::app::Key::Char));
        keys.push(tinsel::app::Key::Enter);
        editor.keys_noremap(&keys);
        return;
    }
    let row = if start.is_empty() {
        last
    } else {
        start.parse::<usize>().map_or(0, |n| n.saturating_sub(1)).min(last)
    };
    editor.keys_noremap(&tvim::keys::parse(&format!("{}G", row + 1)));
}
