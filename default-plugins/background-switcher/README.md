# Background switcher

The background switcher restores the last selected background and its fit,
alignment, opacity, brightness and mascot visibility when it loads. The first time it loads, it
selects a random JPEG or PNG. It stores the background, including a cleared
background, in `.zellij-background-switcher.kdl` inside the configured directory;
the directory must be writable. It does not update the Zellij config file.
At least two images are needed to guarantee a different image each time.
Images in subdirectories and symbolic links are not followed.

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

Restart the session after changing the plugin configuration. The shortcut only
works in normal mode. Errors such as an inaccessible or empty directory are
written to the Zellij log. Ctrl+Shift+R removes the image without resetting its
appearance settings. Ctrl+Shift+E opens a dialog to adjust opacity, brightness,
fit, alignment and mascot visibility. Showing a mascot requires a model path
in the terminal configuration; choose `on` or `off` in the Show mascot dropdown
using the left and right arrow keys or the mouse.
Turning it off does not remove the model path.
Existing state files without a mascot setting retain the terminal's configured
default. Changes are saved for the next session; Cancel leaves them
unchanged. If saving fails, the change is not applied and an error is shown.
This plugin requires a local Zellij terminal; a
remote terminal connected through the web server uses its local configuration.
When multiple clients are attached to the same session, `MessagePlugin` sends
the shortcut to every matching client instance, so their backgrounds may all
change. Clients using the same directory share the saved background; the last
change wins.
