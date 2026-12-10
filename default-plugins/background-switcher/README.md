# Background switcher

The background switcher selects a random JPEG or PNG in a directory when it
loads and changes the acting Zellij terminal's background. It preserves the current fit, alignment,
opacity and brightness. The change is temporary and does not update the config
file. At least two images are needed to guarantee a different image each time.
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
}
```

Restart the session after changing the plugin configuration. The shortcut only
works in normal mode. Errors such as an inaccessible or empty directory are
written to the Zellij log. Ctrl+Shift+R removes the image without resetting its
appearance settings. Ctrl+Shift+E opens a dialog to adjust opacity, brightness,
fit and alignment. The values apply to the current session only and are not
saved to the configuration file; Cancel leaves them unchanged. Image selection
and removal are also temporary. This plugin requires a local Zellij terminal; a
remote terminal connected through the web server uses its local configuration.
When multiple clients are attached to the same session, `MessagePlugin` sends
the shortcut to every matching client instance, so their backgrounds may all
change. The plugin also selects an image when each client instance loads.
