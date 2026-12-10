use rand::RngExt;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use zellij_tile::prelude::*;
use zellij_utils::input::terminal::TerminalConfig;

#[derive(Default)]
struct State {
    directory: PathBuf,
    ready: bool,
    failed: bool,
    pending: usize,
    settings_prompt: Option<u64>,
}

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
        self.pending = 1;
        change_host_folder(self.directory.clone());
    }

    fn update(&mut self, event: Event) -> bool {
        match event {
            Event::HostFolderChanged(path) if path == self.directory => {
                self.ready = true;
                while self.pending > 0 {
                    self.pending -= 1;
                    self.switch();
                }
            },
            Event::FailedToChangeHostFolder(error) => {
                self.failed = true;
                self.pending = 0;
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
                    self.switch();
                } else if self.failed {
                    self.report_error("directory is unavailable");
                } else {
                    self.pending += 1;
                }
            },
            "clear" => {
                self.pending = 0;
                if let Err(error) = self.clear() {
                    self.report_error(&error);
                }
            },
            "settings" if self.settings_prompt.is_none() => match current_background() {
                Ok(image) => self.settings_prompt = Some(prompt(settings_dialog(&image))),
                Err(error) => self.report_error(&error),
            },
            _ => {},
        }
        false
    }
}

impl State {
    fn switch(&mut self) {
        if let Err(error) = self.try_switch() {
            self.report_error(&error);
        }
    }

    fn try_switch(&mut self) -> Result<(), String> {
        let mut image = current_background()?;
        let candidates = image_files(Path::new("/host"), &self.directory)?;
        let current = (!image.path.is_empty()).then(|| Path::new(&image.path));
        let selected = choose_image(&candidates, current)?;
        image.path = selected
            .to_str()
            .ok_or("selected image path is not valid UTF-8")?
            .to_owned();
        set_terminal_background_image(Some(image), false);
        Ok(())
    }

    fn clear(&self) -> Result<(), String> {
        let mut image = current_background()?;
        image.path.clear();
        set_terminal_background_image(Some(image), false);
        Ok(())
    }

    fn apply_settings(&self, values: &BTreeMap<String, PromptValue>) -> Result<(), String> {
        let mut image = current_background()?;
        apply_form(&mut image, values)?;
        set_terminal_background_image(Some(image), false);
        Ok(())
    }

    fn report_error(&self, error: &str) {
        eprintln!("background-switcher: {error}");
        prompt(PromptRequest::info("Background image", error).placement(PromptPlacement::Center));
    }
}

fn current_background() -> Result<BackgroundImage, String> {
    let snapshot = read_config();
    let setting = snapshot
        .setting(SettingKey::TerminalBackgroundImage)
        .ok_or("could not read the current background configuration")?;
    background_from_setting(setting.current_value.as_deref())
}

fn settings_dialog(image: &BackgroundImage) -> PromptRequest {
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
    ])
    .title("Background image")
    .message("Changes apply to this session only.")
    .buttons("Apply", "Cancel")
    .placement(PromptPlacement::Center)
    .capture_all_keys(true)
}

fn apply_form(
    image: &mut BackgroundImage,
    values: &BTreeMap<String, PromptValue>,
) -> Result<(), String> {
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
    image.opacity = opacity;
    image.brightness = brightness;
    image.fit = fit;
    image.horizontal_align = horizontal_align;
    image.vertical_align = vertical_align;
    Ok(())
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

fn choose_image<'a>(images: &'a [PathBuf], current: Option<&Path>) -> Result<&'a Path, String> {
    let candidates: Vec<&Path> = images
        .iter()
        .map(PathBuf::as_path)
        .filter(|path| images.len() == 1 || Some(*path) != current)
        .collect();
    if candidates.is_empty() {
        return Err("no JPEG or PNG images found in the directory".to_owned());
    }
    Ok(candidates[rand::rng().random_range(0..candidates.len())])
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
    fn chooses_another_image_when_possible() {
        let images = [PathBuf::from("/a.jpg"), PathBuf::from("/b.jpg")];
        for _ in 0..10 {
            assert_eq!(
                choose_image(&images, Some(Path::new("/a.jpg"))).unwrap(),
                Path::new("/b.jpg")
            );
        }
        assert_eq!(
            choose_image(&images[..1], Some(Path::new("/a.jpg"))).unwrap(),
            Path::new("/a.jpg")
        );
        assert!(choose_image(&[], None).is_err());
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
        ])
    }

    #[test]
    fn applies_form_to_current_image_without_changing_path() {
        let mut image = BackgroundImage::new("/new.jpg");
        apply_form(&mut image, &form_values()).unwrap();
        assert_eq!(image.path, "/new.jpg");
        assert_eq!(image.opacity, 0.35);
        assert_eq!(image.brightness, 1.0);
        assert_eq!(image.fit, BackgroundImageFit::Contain);
        assert_eq!(
            image.horizontal_align,
            BackgroundImageHorizontalAlign::Right
        );
        assert_eq!(image.vertical_align, BackgroundImageVerticalAlign::Top);
        assert!(settings_dialog(&image).check().is_ok());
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
    }
}
