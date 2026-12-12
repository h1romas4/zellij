# Background switcher

The background switcher restores the last selected background and its fit,
alignment, opacity, brightness and mascot visibility when it loads. The first time it loads, it
selects a random JPEG or PNG. It stores the background, including a cleared
background, in `.zellij-background-switcher.kdl` inside the configured directory;
the directory must be writable. It does not update the Zellij config file.
Images are scanned once when the plugin loads and shuffled; each image is shown
once per cycle. The restored image counts as already shown in the first cycle.
The order is reshuffled after each cycle, avoiding a repeat at its boundary.
Restart the session to pick up directory changes. Images in subdirectories and
symbolic links are not followed.

Add these blocks to `config.kdl`, replacing the directory with an absolute path
on the machine running both the session and the terminal window:

```kdl
plugins {
    background-switcher location="zellij:background-switcher" {
        directory "/home/user/Pictures/wallpaper"
    }
}
load_plugins {
    "background-switcher"
}
keybinds {
    normal {
        bind "Ctrl Shift w" { MessagePlugin "background-switcher"; }
        bind "Ctrl Shift r" { MessagePlugin "background-switcher" { name "clear"; }; }
        bind "Ctrl Shift e" { MessagePlugin "background-switcher" { name "settings"; }; }
    }
}
terminal {
    background_image "" fit="cover" opacity=0.5 brightness=0.7
    // Optional: required to show the mascot.
    background_mascot "/home/user/Pictures/mascot.glb"
}
```

Restart the session after changing the plugin configuration. Shortcuts work in
normal mode:

- `Ctrl+Shift+W`: choose another image.
- `Ctrl+Shift+R`: clear the image without resetting its appearance.
- `Ctrl+Shift+E`: adjust image appearance and mascot visibility.

To show the mascot, configure a model path and select `on` in the dialog using
the arrow keys or mouse. The mascot is opaque regardless of image opacity;
it shares the image brightness setting, even when the image is cleared.
Turning it off keeps the model path. Older state files without a mascot setting
retain the terminal's configured default.

Changes are saved for the next session. Cancel leaves them unchanged; a failed
save is reported and not applied. Directory errors are written to the Zellij log.

The plugin requires a local Zellij terminal. Web-connected terminals use their
local configuration. A shortcut reaches every matching plugin instance in the
session; clients sharing a directory also share saved settings, and the last
change wins.
