use rand::seq::SliceRandom;
use std::collections::{BTreeMap, VecDeque};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use zellij_tile::prelude::*;
use zellij_utils::input::terminal::TerminalConfig;

#[derive(Default)]
struct State {
    directory: PathBuf,
    ready: bool,
    failed: bool,
    pending: VecDeque<Pending>,
    settings_prompt: Option<u64>,
    images: ImageShuffle,
}

#[derive(Default)]
struct ImageShuffle {
    all: Vec<PathBuf>,
    remaining: Vec<PathBuf>,
    last: Option<PathBuf>,
}

impl ImageShuffle {
    fn new(images: Vec<PathBuf>) -> Self {
        Self {
            all: images,
            ..Self::default()
        }
    }

    fn restored(&mut self, current: &Path) {
        if self.all.iter().any(|image| image == current) {
            self.remaining = self.all.clone();
            self.remaining.shuffle(&mut rand::rng());
            self.remaining.retain(|image| image != current);
            self.last = Some(current.to_path_buf());
        }
    }

    fn next(&mut self, current: Option<&Path>) -> Result<&Path, String> {
        if self.remaining.is_empty() {
            self.remaining.clone_from(&self.all);
            self.remaining.shuffle(&mut rand::rng());
            let previous = self.last.as_deref().or(current);
            let len = self.remaining.len();
            if len > 1 && self.remaining.last().map(PathBuf::as_path) == previous {
                self.remaining.swap(0, len - 1);
            }
        }
        self.remaining
            .last()
            .map(PathBuf::as_path)
            .ok_or_else(|| "no JPEG or PNG images found in the directory".to_owned())
    }

    fn selected(&mut self) {
        self.last = self.remaining.pop();
    }
}

enum Pending {
    Restore,
    Switch,
    Clear,
}

#[derive(Debug, Clone, PartialEq)]
struct SavedBackground {
    image: BackgroundImage,
    mascot_enabled: Option<bool>,
}

const STATE_FILE: &str = ".zellij-background-switcher.kdl";

register_plugin!(State);

impl ZellijPlugin for State {
    fn load(&mut self, configuration: BTreeMap<String, String>) {
        subscribe(&[
            EventType::HostFolderChanged,
            EventType::FailedToChangeHostFolder,
            EventType::PromptResult,
        ]);
        let Some(directory) = configuration.get("directory") else {
            self.failed = true;
            eprintln!("background-switcher: configure an absolute directory");
            return;
        };
        self.directory = PathBuf::from(directory);
        if !self.directory.is_absolute() {
            self.failed = true;
            eprintln!("background-switcher: directory must be absolute: {directory}");
            return;
        }
        self.pending.push_back(Pending::Restore);
        change_host_folder(self.directory.clone());
    }

    fn update(&mut self, event: Event) -> bool {
        match event {
            Event::HostFolderChanged(path) if path == self.directory && !self.ready => {
                match image_files(Path::new("/host"), &self.directory) {
                    Ok(images) => self.images = ImageShuffle::new(images),
                    Err(error) => {
                        self.failed = true;
                        self.pending.clear();
                        self.report_error(&error);
                        return false;
                    },
                }
                self.ready = true;
                while let Some(action) = self.pending.pop_front() {
                    let result = match action {
                        Pending::Restore => self.restore(),
                        Pending::Switch => self.try_switch(),
                        Pending::Clear => self.clear(),
                    };
                    if let Err(error) = result {
                        self.report_error(&error);
                    }
                }
            },
            Event::FailedToChangeHostFolder(error) => {
                self.failed = true;
                self.pending.clear();
                eprintln!(
                    "background-switcher: cannot access {}: {}",
                    self.directory.display(),
                    error.unwrap_or_else(|| "unknown error".to_owned())
                );
            },
            Event::PromptResult(id, result) if self.settings_prompt == Some(id) => {
                self.settings_prompt = None;
                match result {
                    PromptResult::Answered(PromptValue::Form(values)) => {
                        if let Err(error) = self.apply_settings(&values) {
                            self.report_error(&error);
                        }
                    },
                    PromptResult::Cancelled => {},
                    PromptResult::Error(error) => self.report_error(&error),
                    other => self.report_error(&format!("unexpected dialog result: {other:?}")),
                }
            },
            _ => {},
        }
        false
    }

    fn pipe(&mut self, message: PipeMessage) -> bool {
        match message.name.as_str() {
            "background-switcher" | "zellij:background-switcher" | "next" => {
                if self.ready {
                    if let Err(error) = self.try_switch() {
                        self.report_error(&error);
                    }
                } else if self.failed {
                    self.report_error("directory is unavailable");
                } else {
                    self.pending.push_back(Pending::Switch);
                }
            },
            "clear" => {
                self.pending.clear();
                if self.ready {
                    if let Err(error) = self.clear() {
                        self.report_error(&error);
                    }
                } else if self.failed {
                    self.report_error("directory is unavailable");
                } else {
                    self.pending.push_back(Pending::Clear);
                }
            },
            "settings" if !self.ready => self.report_error("directory is not available yet"),
            "settings" if self.settings_prompt.is_none() => match current_settings() {
                Ok((image, mascot_enabled)) => {
                    self.settings_prompt = Some(prompt(settings_dialog(&image, mascot_enabled)))
                },
                Err(error) => self.report_error(&error),
            },
            _ => {},
        }
        false
    }
}

impl State {
    fn restore(&mut self) -> Result<(), String> {
        match read_saved_background(Path::new("/host"))? {
            Some(saved) => {
                apply_saved_background(&saved)?;
                self.images.restored(Path::new(&saved.image.path));
                Ok(())
            },
            None => self.try_switch(),
        }
    }

    fn try_switch(&mut self) -> Result<(), String> {
        let mut image = current_background()?;
        let current = (!image.path.is_empty()).then(|| Path::new(&image.path));
        let selected = self.images.next(current)?;
        image.path = selected
            .to_str()
            .ok_or("selected image path is not valid UTF-8")?
            .to_owned();
        self.save_and_apply(image)?;
        self.images.selected();
        Ok(())
    }

    fn clear(&self) -> Result<(), String> {
        let mut image = current_background()?;
        image.path.clear();
        self.save_and_apply(image)
    }

    fn apply_settings(&self, values: &BTreeMap<String, PromptValue>) -> Result<(), String> {
        let mut image = current_background()?;
        let mascot_enabled = apply_form(&mut image, values)?;
        let saved = SavedBackground {
            image,
            mascot_enabled: Some(mascot_enabled),
        };
        save_background(Path::new("/host"), &saved)?;
        apply_saved_background(&saved)
    }

    fn save_and_apply(&self, image: BackgroundImage) -> Result<(), String> {
        save_image(Path::new("/host"), &image)?;
        set_terminal_background_image(Some(image), false);
        Ok(())
    }

    fn report_error(&self, error: &str) {
        eprintln!("background-switcher: {error}");
        prompt(PromptRequest::info("Background image", error).placement(PromptPlacement::Center));
    }
}

fn read_saved_background(directory: &Path) -> Result<Option<SavedBackground>, String> {
    let path = directory.join(STATE_FILE);
    let contents = match std::fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("cannot read saved background: {error}")),
    };
    let document = contents
        .parse::<kdl::KdlDocument>()
        .map_err(|error| format!("invalid saved background: {error}"))?;
    let terminal = document
        .get("terminal")
        .ok_or("saved background is missing terminal")?;
    let config = TerminalConfig::from_kdl(terminal)
        .map_err(|error| format!("invalid saved background: {error}"))?;
    let image = config
        .background_image
        .ok_or("saved background image is missing")?;
    Ok(Some(SavedBackground {
        image,
        mascot_enabled: config.background_mascot_enabled,
    }))
}

fn saved_background_config(saved: &SavedBackground) -> Result<String, String> {
    Ok(TerminalConfig {
        background_image: Some(saved.image.clone()),
        background_mascot_enabled: saved.mascot_enabled,
        ..TerminalConfig::default()
    }
    .to_kdl()
    .ok_or("cannot serialize background")?
    .to_string())
}

fn apply_saved_background(saved: &SavedBackground) -> Result<(), String> {
    reconfigure(saved_background_config(saved)?, false);
    Ok(())
}

fn save_image(directory: &Path, image: &BackgroundImage) -> Result<(), String> {
    let mascot_enabled = read_saved_background(directory)?.and_then(|saved| saved.mascot_enabled);
    save_background(
        directory,
        &SavedBackground {
            image: image.clone(),
            mascot_enabled,
        },
    )
}

fn save_background(directory: &Path, saved: &SavedBackground) -> Result<(), String> {
    let contents = saved_background_config(saved)?;
    let temp_path = directory.join(format!(".{STATE_FILE}.{:016x}.tmp", rand::random::<u64>()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp_path)
        .map_err(|error| format!("cannot create background state file: {error}"))?;
    let result = file.write_all(contents.as_bytes()).and_then(|_| {
        file.sync_all()?;
        std::fs::rename(&temp_path, directory.join(STATE_FILE))
    });
    if let Err(error) = result {
        if let Err(cleanup_error) = std::fs::remove_file(&temp_path) {
            return Err(format!(
                "cannot save background: {error}; cannot remove temporary file: {cleanup_error}"
            ));
        }
        return Err(format!("cannot save background: {error}"));
    }
    Ok(())
}

fn current_background() -> Result<BackgroundImage, String> {
    let snapshot = read_config();
    let setting = snapshot
        .setting(SettingKey::TerminalBackgroundImage)
        .ok_or("could not read the current background configuration")?;
    background_from_setting(setting.current_value.as_deref())
}

fn current_settings() -> Result<(BackgroundImage, bool), String> {
    let snapshot = read_config();
    let image = snapshot
        .setting(SettingKey::TerminalBackgroundImage)
        .ok_or("could not read the current background configuration")?;
    let mascot = snapshot
        .setting(SettingKey::TerminalBackgroundMascotEnabled)
        .ok_or("could not read the current mascot configuration")?;
    let enabled = match mascot.current_value.as_deref() {
        None | Some("true") => true,
        Some("false") => false,
        Some(_) => return Err("invalid current mascot configuration".to_owned()),
    };
    Ok((
        background_from_setting(image.current_value.as_deref())?,
        enabled,
    ))
}

fn settings_dialog(image: &BackgroundImage, mascot_enabled: bool) -> PromptRequest {
    let fit = match image.fit {
        BackgroundImageFit::Cover => "cover",
        BackgroundImageFit::Contain => "contain",
    };
    let horizontal = match image.horizontal_align {
        BackgroundImageHorizontalAlign::Left => "left",
        BackgroundImageHorizontalAlign::Center => "center",
        BackgroundImageHorizontalAlign::Right => "right",
    };
    let vertical = match image.vertical_align {
        BackgroundImageVerticalAlign::Top => "top",
        BackgroundImageVerticalAlign::Middle => "middle",
        BackgroundImageVerticalAlign::Bottom => "bottom",
    };
    let decimal = |id, label, value: f32| {
        FormField::input(id, label)
            .required()
            .validate(r"^(0(\.[0-9]+)?|1(\.0+)?)$")
            .default_value(value.to_string())
    };
    PromptRequest::form(vec![
        decimal("opacity", "Opacity (0-1)", image.opacity),
        decimal("brightness", "Brightness (0-1)", image.brightness),
        FormField::select("fit", "Fit", ["cover", "contain"]).default_value(fit),
        FormField::select("horizontal", "Horizontal", ["left", "center", "right"])
            .default_value(horizontal),
        FormField::select("vertical", "Vertical", ["top", "middle", "bottom"])
            .default_value(vertical),
        FormField::select("mascot", "Show mascot", ["on", "off"])
            .default_value(if mascot_enabled { "on" } else { "off" }),
    ])
    .title("Background image")
    .message("Changes are saved. Mascot requires a configured model path.")
    .buttons("Apply", "Cancel")
    .placement(PromptPlacement::Center)
    .capture_all_keys(true)
}

fn apply_form(
    image: &mut BackgroundImage,
    values: &BTreeMap<String, PromptValue>,
) -> Result<bool, String> {
    let decimal = |key| match values.get(key) {
        Some(PromptValue::Text(value)) => value
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
            .map(|value| value as f32)
            .ok_or_else(|| format!("{key} must be between 0 and 1")),
        _ => Err(format!("missing {key}")),
    };
    let choice = |key| match values.get(key) {
        Some(PromptValue::Choice(value)) => Ok(value.as_str()),
        _ => Err(format!("missing {key}")),
    };
    let opacity = decimal("opacity")?;
    let brightness = decimal("brightness")?;
    let fit = match choice("fit")? {
        "cover" => BackgroundImageFit::Cover,
        "contain" => BackgroundImageFit::Contain,
        _ => return Err("invalid fit".to_owned()),
    };
    let horizontal_align = match choice("horizontal")? {
        "left" => BackgroundImageHorizontalAlign::Left,
        "center" => BackgroundImageHorizontalAlign::Center,
        "right" => BackgroundImageHorizontalAlign::Right,
        _ => return Err("invalid horizontal alignment".to_owned()),
    };
    let vertical_align = match choice("vertical")? {
        "top" => BackgroundImageVerticalAlign::Top,
        "middle" => BackgroundImageVerticalAlign::Middle,
        "bottom" => BackgroundImageVerticalAlign::Bottom,
        _ => return Err("invalid vertical alignment".to_owned()),
    };
    let mascot_enabled = match choice("mascot")? {
        "on" => true,
        "off" => false,
        _ => return Err("invalid mascot setting".to_owned()),
    };
    image.opacity = opacity;
    image.brightness = brightness;
    image.fit = fit;
    image.horizontal_align = horizontal_align;
    image.vertical_align = vertical_align;
    Ok(mascot_enabled)
}

fn background_from_setting(value: Option<&str>) -> Result<BackgroundImage, String> {
    match value {
        Some(node) => {
            let document = format!("terminal {{\n{node}\n}}")
                .parse::<kdl::KdlDocument>()
                .map_err(|error| format!("invalid current background configuration: {error}"))?;
            let terminal = document
                .get("terminal")
                .ok_or("current terminal configuration is missing")?;
            TerminalConfig::from_kdl(terminal)
                .map_err(|error| format!("invalid current background configuration: {error}"))?
                .background_image
                .ok_or_else(|| "current background configuration is missing".to_owned())
        },
        None => Ok(BackgroundImage::new("")),
    }
}

fn image_files(mounted_directory: &Path, directory: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(mounted_directory)
        .map_err(|error| format!("cannot read {}: {error}", directory.display()))?;
    let mut images = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("cannot read directory entry: {error}"))?;
        let file_type = entry
            .file_type()
            .map_err(|error| format!("cannot inspect {}: {error}", entry.path().display()))?;
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name();
        let path = Path::new(&name);
        let supported = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("jpg")
                    || extension.eq_ignore_ascii_case("jpeg")
                    || extension.eq_ignore_ascii_case("png")
            });
        if supported {
            let path = directory.join(name);
            if path.to_str().is_none() {
                return Err(format!("image path is not valid UTF-8: {}", path.display()));
            }
            images.push(path);
        }
    }
    images.sort();
    Ok(images)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zellij_tile::prelude::{BackgroundImageFit, BackgroundImageHorizontalAlign};

    #[test]
    fn reads_only_regular_jpeg_and_png_files() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["a.JPG", "b.jpeg", "c.PNG", "notes.txt"] {
            std::fs::write(directory.path().join(name), []).unwrap();
        }
        std::fs::create_dir(directory.path().join("folder.jpg")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            directory.path().join("a.JPG"),
            directory.path().join("link.jpg"),
        )
        .unwrap();
        let images = image_files(directory.path(), Path::new("/wallpapers")).unwrap();
        assert_eq!(
            images,
            [
                "/wallpapers/a.JPG",
                "/wallpapers/b.jpeg",
                "/wallpapers/c.PNG"
            ]
            .map(PathBuf::from)
        );
    }

    #[test]
    fn shuffled_cycles_have_no_repeats_and_do_not_repeat_at_boundaries() {
        use std::collections::BTreeSet;
        let images: Vec<PathBuf> = ["/a.jpg", "/b.jpg", "/c.jpg", "/d.png"]
            .into_iter()
            .map(PathBuf::from)
            .collect();
        let mut shuffle = ImageShuffle::new(images.clone());
        let mut previous = None;
        for _ in 0..20 {
            let mut seen = BTreeSet::new();
            for _ in 0..images.len() {
                let selected = shuffle.next(None).unwrap().to_path_buf();
                assert_ne!(previous.as_ref(), Some(&selected));
                assert!(seen.insert(selected.clone()));
                assert_eq!(shuffle.next(None).unwrap(), selected);
                shuffle.selected();
                previous = Some(selected);
            }
            assert_eq!(seen, images.iter().cloned().collect());
        }
    }

    #[test]
    fn restored_image_counts_towards_first_cycle() {
        let mut shuffle = ImageShuffle::new(
            ["/a.jpg", "/b.jpg", "/c.png"]
                .into_iter()
                .map(PathBuf::from)
                .collect(),
        );
        shuffle.restored(Path::new("/a.jpg"));
        let first = shuffle
            .next(Some(Path::new("/a.jpg")))
            .unwrap()
            .to_path_buf();
        assert_ne!(first, Path::new("/a.jpg"));
        shuffle.selected();
        let second = shuffle.next(None).unwrap().to_path_buf();
        assert_ne!(second, Path::new("/a.jpg"));
        assert_ne!(first, second);
        shuffle.selected();
        assert_ne!(shuffle.next(None).unwrap(), second);
    }

    #[test]
    fn shuffle_handles_empty_single_and_external_current_images() {
        assert!(ImageShuffle::default().next(None).is_err());
        let mut single = ImageShuffle::new(vec![PathBuf::from("/a.jpg")]);
        for _ in 0..3 {
            assert_eq!(
                single.next(Some(Path::new("/a.jpg"))).unwrap(),
                Path::new("/a.jpg")
            );
            single.selected();
        }
        let mut shuffle = ImageShuffle::new(vec![PathBuf::from("/a.jpg"), PathBuf::from("/b.jpg")]);
        shuffle.restored(Path::new("/other.jpg"));
        assert!(shuffle.next(Some(Path::new("/other.jpg"))).is_ok());
    }

    #[test]
    fn keeps_current_background_appearance() {
        let image = background_from_setting(Some(
            r#"background_image "/old.jpg" fit="contain" horizontal_align="right" opacity=0.5 brightness=0.7"#,
        ))
        .unwrap();
        assert_eq!(image.fit, BackgroundImageFit::Contain);
        assert_eq!(
            image.horizontal_align,
            BackgroundImageHorizontalAlign::Right
        );
        assert_eq!(image.opacity, 0.5);
        assert_eq!(image.brightness, 0.7);
        assert!(background_from_setting(Some("background_image false")).is_err());
    }

    fn form_values() -> BTreeMap<String, PromptValue> {
        BTreeMap::from([
            ("opacity".into(), PromptValue::Text("0.35".into())),
            ("brightness".into(), PromptValue::Text("1".into())),
            ("fit".into(), PromptValue::Choice("contain".into())),
            ("horizontal".into(), PromptValue::Choice("right".into())),
            ("vertical".into(), PromptValue::Choice("top".into())),
            ("mascot".into(), PromptValue::Choice("off".into())),
        ])
    }

    #[test]
    fn applies_form_to_current_image_without_changing_path() {
        let mut image = BackgroundImage::new("/new.jpg");
        assert!(!apply_form(&mut image, &form_values()).unwrap());
        assert_eq!(image.path, "/new.jpg");
        assert_eq!(image.opacity, 0.35);
        assert_eq!(image.brightness, 1.0);
        assert_eq!(image.fit, BackgroundImageFit::Contain);
        assert_eq!(
            image.horizontal_align,
            BackgroundImageHorizontalAlign::Right
        );
        assert_eq!(image.vertical_align, BackgroundImageVerticalAlign::Top);
        assert!(settings_dialog(&image, false).check().is_ok());
    }

    #[test]
    fn invalid_form_does_not_change_background() {
        let image = BackgroundImage::new("");
        for value in ["-0.1", "1.00000001", "NaN", "inf", ""] {
            let mut values = form_values();
            values.insert("opacity".into(), PromptValue::Text(value.into()));
            let mut result = image.clone();
            assert!(apply_form(&mut result, &values).is_err());
            assert_eq!(result, image);
        }
        let mut values = form_values();
        values.insert("fit".into(), PromptValue::Choice("stretch".into()));
        let mut result = image.clone();
        assert!(apply_form(&mut result, &values).is_err());
        assert_eq!(result, image);
        let mut values = form_values();
        values.remove("mascot");
        assert!(apply_form(&mut result, &values).is_err());
        assert_eq!(result, image);
        values.insert("mascot".into(), PromptValue::Choice("unknown".into()));
        assert!(apply_form(&mut result, &values).is_err());
        assert_eq!(result, image);
    }

    #[test]
    fn mascot_dropdown_accepts_both_states() {
        for (choice, expected) in [("on", true), ("off", false)] {
            let mut values = form_values();
            values.insert("mascot".into(), PromptValue::Choice(choice.into()));
            let mut image = BackgroundImage::new("");
            assert_eq!(apply_form(&mut image, &values), Ok(expected));
        }
    }

    #[test]
    fn saves_and_restores_background_including_a_cleared_path() {
        let directory = tempfile::tempdir().unwrap();
        assert_eq!(read_saved_background(directory.path()).unwrap(), None);
        let mut image = BackgroundImage::new("/wallpapers/a \"quote\".jpg");
        apply_form(&mut image, &form_values()).unwrap();
        let mut saved = SavedBackground {
            image: image.clone(),
            mascot_enabled: Some(false),
        };
        save_background(directory.path(), &saved).unwrap();
        assert_eq!(
            read_saved_background(directory.path()).unwrap(),
            Some(saved.clone())
        );
        image.path.clear();
        save_image(directory.path(), &image).unwrap();
        saved.image = image;
        assert_eq!(
            read_saved_background(directory.path()).unwrap(),
            Some(saved)
        );
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn invalid_or_unwritable_saved_state_is_reported() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join(STATE_FILE), "invalid").unwrap();
        assert!(read_saved_background(directory.path()).is_err());
        std::fs::remove_file(directory.path().join(STATE_FILE)).unwrap();
        std::fs::create_dir(directory.path().join(STATE_FILE)).unwrap();
        assert!(save_background(
            directory.path(),
            &SavedBackground {
                image: BackgroundImage::new("/a.jpg"),
                mascot_enabled: Some(true),
            }
        )
        .is_err());
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn old_saved_state_remains_compatible_and_retains_mascot_setting() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join(STATE_FILE),
            "terminal {\n background_image \"/old.jpg\"\n}",
        )
        .unwrap();
        let old = read_saved_background(directory.path()).unwrap().unwrap();
        assert_eq!(old.mascot_enabled, None);
        save_image(directory.path(), &BackgroundImage::new("/new.jpg")).unwrap();
        assert_eq!(
            read_saved_background(directory.path())
                .unwrap()
                .unwrap()
                .mascot_enabled,
            None
        );
        for enabled in [false, true] {
            let saved = SavedBackground {
                image: BackgroundImage::new("/new.jpg"),
                mascot_enabled: Some(enabled),
            };
            save_background(directory.path(), &saved).unwrap();
            save_image(directory.path(), &BackgroundImage::new("")).unwrap();
            let restored = read_saved_background(directory.path()).unwrap().unwrap();
            assert_eq!(restored.mascot_enabled, Some(enabled));
            assert!(restored.image.path.is_empty());
            assert!(!saved_background_config(&restored)
                .unwrap()
                .contains("background_mascot \""));
        }
    }
}
