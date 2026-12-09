use std::path::{Path, PathBuf};

use tinsel::app::{Choice, Event, Key, Palette};

use super::{Editor, Input, Mode, cwd, dir_of, listed};
use crate::buffer::Pos;
use crate::explorer::{Action, Explorer};
use crate::finder::{Finder, Pick};
use crate::grep::{Grep, Jump};

impl Editor {
    /// Space p: the command palette.
    pub fn open_palette(&mut self) {
        self.reset_for_picker();
        let items = crate::palette::items();
        let mut palette = Palette::new(items.iter().map(|i| i.label.clone()))
            .placeholder("what to do")
            .title("everything")
            .footer("↑↓ choose · enter run · esc close");
        for (n, item) in items.iter().enumerate() {
            palette = palette.hint(n, item.hint.clone());
        }
        self.palette = Some((crate::ui::in_theme_palette(palette), items));
    }

    /// :options: every option on one screen.
    pub fn open_settings(&mut self) {
        self.reset_for_picker();
        self.settings = Some(crate::settings::Settings::new(&self.options));
    }

    /// Where :options saves, in place of the usual config.
    pub fn set_config_path(&mut self, path: PathBuf) {
        self.config_path = Some(path);
    }

    /// Where :options saves the options.
    pub fn config_path(&self) -> Option<PathBuf> {
        self.config_path.clone().or_else(crate::session::config_path)
    }

    pub fn settings(&self) -> Option<&crate::settings::Settings> {
        self.settings.as_ref()
    }

    pub(super) fn settings_input(&mut self, input: Input) {
        let (Input::Key(key), Some(s)) = (input, self.settings.as_mut()) else {
            return;
        };
        let act = s.key(key, &self.options);
        self.settings_act(act);
    }

    /// A click on setting `index` in :options.
    pub fn click_setting(&mut self, index: usize) {
        if let Some(s) = self.settings.as_mut() {
            let act = s.click(index, &self.options);
            self.settings_act(act);
        }
    }

    fn settings_act(&mut self, act: crate::settings::Act) {
        use crate::settings::{Act, changes, set_word, update_config};
        let Some(before) = self.settings.as_ref().map(|s| s.before.clone()) else {
            return;
        };
        match act {
            Act::Nothing | Act::Ask => {}
            Act::Set(word) => self.ex(&format!("set {word}")),
            Act::Close => self.settings = None,
            Act::Keep => {
                self.settings = None;
                self.info("kept for now; :options again to save them");
            }
            Act::Undo => {
                let names: Vec<&str> = crate::settings::SETTINGS
                    .iter()
                    .map(|s| s.name)
                    .filter(|n| set_word(n, &before) != set_word(n, &self.options))
                    .collect();
                for name in names {
                    self.ex(&format!("set {}", set_word(name, &before)));
                }
                self.settings = None;
                self.info("put back as they were");
            }
            Act::Save => {
                let words = changes(&before, &self.options);
                let Some(path) = self.config_path() else {
                    return self.error("nowhere to save them: HOME isn't set");
                };
                let old = std::fs::read_to_string(&path).unwrap_or_default();
                let written = path
                    .parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|()| std::fs::write(&path, update_config(&old, &words)));
                self.settings = None;
                match written {
                    Ok(()) => {
                        let n = match words.len() {
                            1 => "1 option".to_string(),
                            n => format!("{n} options"),
                        };
                        self.info(format!("saved {n} to {}", crate::paths::tilde(&path)));
                    }
                    Err(e) => self.error(format!("couldn't save them to {}: {e}", path.display())),
                }
            }
        }
    }

    pub fn palette(&self) -> Option<&Palette> {
        self.palette.as_ref().map(|(p, _)| p)
    }

    pub(super) fn palette_input(&mut self, input: Input) {
        let event = match input {
            Input::Key(k) => Event::Key(k),
            Input::Paste(text) => Event::Paste(text),
        };
        self.palette_event(&event);
    }

    /// A click on an item runs it; a click outside closes the palette.
    pub fn palette_mouse(&mut self, m: &tinsel::app::Mouse) {
        self.palette_event(&Event::Mouse(*m));
    }

    fn palette_event(&mut self, event: &Event) {
        let Some((palette, items)) = self.palette.as_mut() else {
            return;
        };
        match palette.handle(event) {
            None => {}
            Some(Choice::Picked(i)) => {
                let keys = items[i].keys.clone();
                self.palette = None;
                self.keys_noremap(&crate::keys::parse(&keys));
            }
            Some(_) => self.palette = None,
        }
    }

    pub fn grep_picker(&self) -> Option<&Grep> {
        self.grep.as_ref()
    }

    pub fn wait_for_grep(&mut self) {
        if let Some(g) = self.grep.as_mut() {
            g.wait();
        }
    }

    pub fn grep(&mut self, query: Option<&str>) {
        let root = cwd();
        self.grep_in(&root, query.unwrap_or(""));
    }

    pub fn grep_in(&mut self, root: &Path, query: &str) {
        self.reset_for_picker();
        self.grep = Some(Grep::new(root, query));
    }

    pub(super) fn grep_input(&mut self, input: Input) {
        let Some(g) = self.grep.as_mut() else { return };
        let key = match input {
            Input::Paste(text) => return g.paste(&text),
            Input::Key(k) => k,
        };
        self.message = None;
        match g.key(key) {
            Jump::Nothing => {}
            Jump::Close => self.grep = None,
            Jump::Keep(title, spots) => {
                self.grep = None;
                self.keep_quickfix(&title, spots);
            }
            Jump::Open { path, row, col, query } => {
                self.chose_place(&path, Pos::new(row, col));
                if self.go_to(&path, Pos::new(row, col)) {
                    self.grep = None;
                    self.last_search = Some(crate::regex::escape(&query));
                    self.search_backward = false;
                    self.search_shown = true;
                }
            }
        }
    }

    pub fn pick_buffer_list(&mut self) {
        let root = cwd();
        let names: Vec<String> = self
            .buffers()
            .into_iter()
            .filter_map(|b| b.path)
            .map(|p| listed(&crate::paths::canonical(&p).unwrap_or(p)))
            .collect();
        self.pending.clear();
        self.finder = Some(Finder::from_list(&root, names, "open files"));
    }

    pub fn finder(&self) -> Option<&Finder> {
        self.finder.as_ref()
    }

    pub fn find_files(&mut self, query: Option<&str>) {
        let root = cwd();
        self.find_files_in(&root, query.unwrap_or(""));
    }

    pub fn find_files_in(&mut self, root: &Path, query: &str) {
        self.reset_for_picker();
        self.finder = Some(Finder::new(root, query));
    }

    pub(super) fn finder_input(&mut self, input: Input) {
        let Some(f) = self.finder.as_mut() else { return };
        let key = match input {
            Input::Paste(text) => return f.paste(&text),
            Input::Key(k) => k,
        };
        self.message = None;
        match f.key(key) {
            Pick::Nothing => {}
            Pick::Close => self.finder = None,
            Pick::Open(path) => {
                if self.open_or_report(&path) {
                    self.finder = None;
                }
            }
        }
    }

    pub fn explorer(&self) -> Option<&Explorer> {
        self.explorer.as_ref()
    }

    pub fn explorer_focused(&self) -> bool {
        self.explorer.is_some() && self.explorer_focused && !self.zen()
    }

    pub fn zen(&self) -> bool {
        self.zen.is_some()
    }

    pub(crate) fn leave_zen(&mut self) {
        self.zen = None;
        self.focus_timer = None;
    }

    pub fn toggle_zen(&mut self) {
        match self.zen.take() {
            Some(focused) => {
                self.explorer_focused = focused;
                self.focus_timer = None;
            }
            None => {
                self.zen = Some(self.explorer_focused);
                self.explorer_focused = false;
            }
        }
    }

    /// :zen N: zen mode with an N minute timer, started at `now` on the app's clock.
    pub fn focus_for(&mut self, minutes: f64, now: f64) {
        if self.zen.is_none() {
            self.toggle_zen();
        }
        let mut timer = tinsel::app::Timer::new(std::time::Duration::from_secs_f64(minutes * 60.0));
        timer.start_at(now);
        self.focus_timer = Some((timer, minutes, false));
        self.info(format!("focusing for {}", minutes_said(minutes)));
    }

    /// The focus timer and its length in minutes.
    pub fn focus_timer(&self) -> Option<(&tinsel::app::Timer, f64)> {
        self.focus_timer.as_ref().map(|(t, m, _)| (t, *m))
    }

    /// The message to show once the focus timer has run out by `now`. Only the first call
    /// after it ends gets it.
    pub fn focus_finished_at(&mut self, now: f64) -> Option<String> {
        let (timer, minutes, told) = self.focus_timer.as_mut()?;
        if *told || !timer.done_at(now) {
            return None;
        }
        *told = true;
        let said = format!("{} of focus, done", minutes_said(*minutes));
        self.info(said.clone());
        Some(said)
    }

    // where the git menu looks for a repo when there's no file: the explorer's folder, if it's open
    pub(crate) fn working_dir(&self) -> PathBuf {
        self.explorer
            .as_ref()
            .map(|x| x.root().to_path_buf())
            .unwrap_or_else(cwd)
    }

    pub(crate) fn file_dir(&self) -> PathBuf {
        self.file
            .path
            .as_deref()
            .map_or_else(|| PathBuf::from("."), |p| dir_of(p).to_path_buf())
    }

    // the working folder when the file is inside it, so its tree shows where the file sits
    pub(super) fn sidebar_root(&self) -> PathBuf {
        let dir = self.file_dir();
        let cwd = std::env::current_dir().and_then(|d| crate::paths::canonical(&d)).ok();
        match (cwd, crate::paths::canonical(&dir).ok()) {
            (Some(cwd), Some(d)) if d.starts_with(&cwd) => cwd,
            _ => dir,
        }
    }

    pub(super) fn current_file(&self) -> Option<PathBuf> {
        self.file.path.as_ref().and_then(|p| crate::paths::canonical(p).ok())
    }

    // keeps the open file showing in the sidebar, or moves the sidebar to its folder
    pub(super) fn follow_file(&mut self) {
        let Some(path) = self.current_file() else { return };
        let Some(x) = self.explorer.as_mut() else { return };
        if !x.reveal(&path) {
            let dir = self.file_dir();
            let focused = self.explorer_focused;
            self.explore(&dir);
            self.explorer_focused = focused;
        }
    }

    pub fn toggle_explorer_focus(&mut self) {
        self.leave_zen();
        if self.explorer.is_none() {
            let dir = self.sidebar_root();
            self.explore(&dir);
        } else {
            self.explorer_focused = !self.explorer_focused;
        }
    }

    pub fn toggle_explorer(&mut self) {
        self.leave_zen();
        if self.explorer.take().is_none() {
            let dir = self.sidebar_root();
            self.explore(&dir);
        } else {
            self.explorer_focused = false;
        }
    }

    pub fn explore(&mut self, dir: &Path) {
        let current = self.current_file();
        match Explorer::open(dir, current.as_deref()) {
            Ok(x) => {
                self.explorer = Some(x);
                self.explorer_focused = true;
                self.mode = Mode::Normal;
                self.pending.clear();
                self.message = None;
                self.refresh_tree();
            }
            Err(e) => self.error(format!("\"{}\" {e}", dir.display())),
        }
    }

    pub fn explorer_rows(&self) -> usize {
        // less the sidebar's heading and the gap under it
        self.text_rows().saturating_sub(2).max(1)
    }

    pub(super) fn explorer_input(&mut self, input: Input) {
        let rows = self.explorer_rows();
        let Some(x) = self.explorer.as_mut() else { return };
        let key = match input {
            Input::Paste(text) => return x.paste(&text),
            Input::Key(k) => k,
        };
        self.message = None;
        let root = x.root().to_path_buf();
        let action = x.key(key, rows);
        if self.explorer.as_ref().is_some_and(|x| x.root() != root) || matches!(key, Key::Char('R') | Key::Ctrl('l')) {
            self.refresh_tree();
        }
        match action {
            Action::Nothing => {}
            Action::Error(e) => self.error(e),
            Action::Command => self.begin_cmdline(':', String::new()),
            Action::Close => {
                self.explorer = None;
                self.explorer_focused = false;
            }
            Action::Leave => self.explorer_focused = false,
            Action::Open(path) => {
                self.open_or_report(&path);
            }
        }
    }

    pub(super) fn reset_for_picker(&mut self) {
        self.pending.clear();
        self.message = None;
        self.leave_visual_if_any();
        self.mode = Mode::Normal;
    }
}

// 25 minutes, 1 minute, 30 seconds
fn minutes_said(m: f64) -> String {
    if m < 1.0 {
        format!("{} seconds", (m * 60.0).round())
    } else if m == 1.0 {
        "1 minute".into()
    } else if m.fract() == 0.0 {
        format!("{m} minutes")
    } else {
        format!("{m:.1} minutes")
    }
}
