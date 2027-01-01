# Keyboard shortcuts

These are the default shortcuts on each platform. You can change most of them in Settings or in the config file.

## Changing shortcuts

To change a shortcut, add its id to `[shortcuts.keys]` in your [`config.toml`](configuration.md) with a list of keys. An empty list removes the shortcut:

```toml
[shortcuts.keys]
"search.focus" = ["Mod+K"]
"view.zoom_in" = ["Mod+=", "Mod+Plus"]
"search.next_match" = []
```

Write the keys as they appear in the table for your platform. The modifiers are:

- **macOS:** `Cmd`, `Ctrl`, `Option` and `Shift`
- **Windows:** `Ctrl`, `Alt`, `Shift` and `Win`
- **Linux:** `Ctrl`, `Alt`, `Shift` and `Super`

If you share one config between platforms, use `Mod`, which is Cmd on macOS and Ctrl everywhere else.

## Right-click menus

Right-click a log line, a search result or a tab for the commands that apply to it. With the focus in the log or the search results, `Shift+F10` opens the same menu under the selected lines.

## macOS

| Id | What it does | Default | Can be changed |
| --- | --- | --- | --- |
| `window.new` | New Window | `Cmd+N` | Yes |
| `file.open` | Open File | `Cmd+O` | Yes |
| `app.settings` | Open Settings | `Cmd+,` | No |
| `app.about` | About Watch Tower | None | Yes |
| `app.install_command` | Install Command Line Tool | None | Yes |
| `app.quit` | Quit | `Cmd+Q` | No |
| `tabs.move_to_new_window` | Move Tab to New Window | `Cmd+Shift+N` | Yes |
| `file.open_in_editor` | Open in Text Editor | `Cmd+Shift+E` | Yes |
| `tabs.close` | Close Tab | `Cmd+W` | No |
| `window.close` | Close Window | `Cmd+Shift+W` | Yes |
| `window.minimize` | Minimize Window | `Cmd+M` | No |
| `window.zoom` | Maximize or Restore Window | None | Yes |
| `window.bring_all_to_front` | Bring All Windows to Front | None | Yes |
| `edit.copy` | Copy | `Cmd+C` | No |
| `edit.select_all` | Select All | `Cmd+A` | No |
| `settings.close` | Close Settings | `Escape` | No |
| `search.focus` | Find | `Cmd+F` | Yes |
| `search.all_files` | Search All Files | `Cmd+Option+A` | Yes |
| `search.toggle_pane` | Show or Hide Search Pane | None | Yes |
| `search.next_match` | Next Match | `Cmd+G` | Yes |
| `search.previous_match` | Previous Match | `Cmd+Shift+G` | Yes |
| `search.dismiss` | Clear Search | `Escape` | Yes |
| `search.toggle_regex` | Toggle Regex | `Cmd+Option+R` | Yes |
| `search.toggle_case` | Toggle Match Case | `Cmd+Option+C` | Yes |
| `search.toggle_live` | Toggle Live Search | None | Yes |
| `search.copy_results` | Copy All Results | None | Yes |
| `search.open_result` | Show Result in Log | `Enter` | Yes |
| `follow.toggle` | Toggle Follow Tail | `Cmd+Shift+F` | Yes |
| `follow.toggle_in_log` | Toggle Follow Tail in the Log | `F` | Yes |
| `log.jump_top` | Jump to Top | `Cmd+Up` | Yes |
| `log.jump_bottom` | Jump to Bottom | `Cmd+Down` | Yes |
| `log.go_to_line` | Go to Line | `Cmd+L` | Yes |
| `log.encoding` | Choose Text Encoding | None | Yes |
| `log.toggle_wrap` | Toggle Line Wrapping | `Cmd+Option+Z` | Yes |
| `rows.previous` | Previous Row | `Up` | Yes |
| `rows.next` | Next Row | `Down` | Yes |
| `rows.page_up` | Page Up | `PageUp` | Yes |
| `rows.page_down` | Page Down | `PageDown` | Yes |
| `rows.first` | First Row | `Home` | Yes |
| `rows.last` | Last Row | `End` | Yes |
| `rows.extend_up` | Extend Selection Up | `Shift+Up` | Yes |
| `rows.extend_down` | Extend Selection Down | `Shift+Down` | Yes |
| `rows.extend_page_up` | Extend Selection a Page Up | `Shift+PageUp` | Yes |
| `rows.extend_page_down` | Extend Selection a Page Down | `Shift+PageDown` | Yes |
| `rows.scroll_left` | Scroll Left | `Left` | Yes |
| `rows.scroll_right` | Scroll Right | `Right` | Yes |
| `rows.show_menu` | Show Right-Click Menu | `Shift+F10` | Yes |
| `tabs.next` | Next Tab | `Cmd+Shift+]`, `Ctrl+Tab` | Yes |
| `tabs.previous` | Previous Tab | `Cmd+Shift+[`, `Ctrl+Shift+Tab` | Yes |
| `tabs.move_left` | Move Tab Left | `Cmd+Shift+PageUp` | Yes |
| `tabs.move_right` | Move Tab Right | `Cmd+Shift+PageDown` | Yes |
| `tabs.go_to_1` to `tabs.go_to_8` | Go to Tab 1 to 8 | `Cmd+1` to `Cmd+8` | Yes |
| `tabs.go_to_last` | Go to Last Tab | `Cmd+9` | Yes |
| `view.zoom_in` | Larger Text | `Cmd+=`, `Cmd+Plus` | Yes |
| `view.zoom_out` | Smaller Text | `Cmd+-` | Yes |
| `view.reset_zoom` | Default Text Size | `Cmd+0` | Yes |

## Windows

| Id | What it does | Default | Can be changed |
| --- | --- | --- | --- |
| `window.new` | New Window | `Ctrl+N` | Yes |
| `file.open` | Open File | `Ctrl+O` | Yes |
| `app.settings` | Open Settings | `Ctrl+,` | Yes |
| `app.about` | About Watch Tower | None | Yes |
| `app.quit` | Quit | None | Yes |
| `tabs.move_to_new_window` | Move Tab to New Window | `Ctrl+Shift+N` | Yes |
| `file.open_in_editor` | Open in Text Editor | `Ctrl+E` | Yes |
| `tabs.close` | Close Tab | `Ctrl+W` | No |
| `window.close` | Close Window | `Ctrl+Shift+W` | Yes |
| `window.minimize` | Minimize Window | None | Yes |
| `window.zoom` | Maximize or Restore Window | None | Yes |
| `window.full_screen` | Toggle Full Screen | `F11` | Yes |
| `edit.copy` | Copy | `Ctrl+C` | No |
| `edit.select_all` | Select All | `Ctrl+A` | No |
| `settings.close` | Close Settings | `Escape` | No |
| `search.focus` | Find | `Ctrl+F` | Yes |
| `search.all_files` | Search All Files | `Alt+A` | Yes |
| `search.toggle_pane` | Show or Hide Search Pane | None | Yes |
| `search.next_match` | Next Match | `Ctrl+G` | Yes |
| `search.previous_match` | Previous Match | `Ctrl+Shift+G` | Yes |
| `search.dismiss` | Clear Search | `Escape` | Yes |
| `search.toggle_regex` | Toggle Regex | `Alt+R` | Yes |
| `search.toggle_case` | Toggle Match Case | `Alt+C` | Yes |
| `search.toggle_live` | Toggle Live Search | None | Yes |
| `search.copy_results` | Copy All Results | None | Yes |
| `search.open_result` | Show Result in Log | `Enter` | Yes |
| `follow.toggle` | Toggle Follow Tail | `Ctrl+Shift+F` | Yes |
| `follow.toggle_in_log` | Toggle Follow Tail in the Log | `F` | Yes |
| `log.jump_top` | Jump to Top | `Ctrl+Home` | Yes |
| `log.jump_bottom` | Jump to Bottom | `Ctrl+End` | Yes |
| `log.go_to_line` | Go to Line | `Ctrl+L` | Yes |
| `log.encoding` | Choose Text Encoding | None | Yes |
| `log.toggle_wrap` | Toggle Line Wrapping | `Alt+Z` | Yes |
| `rows.previous` | Previous Row | `Up` | Yes |
| `rows.next` | Next Row | `Down` | Yes |
| `rows.page_up` | Page Up | `PageUp` | Yes |
| `rows.page_down` | Page Down | `PageDown` | Yes |
| `rows.first` | First Row | `Home` | Yes |
| `rows.last` | Last Row | `End` | Yes |
| `rows.extend_up` | Extend Selection Up | `Shift+Up` | Yes |
| `rows.extend_down` | Extend Selection Down | `Shift+Down` | Yes |
| `rows.extend_page_up` | Extend Selection a Page Up | `Shift+PageUp` | Yes |
| `rows.extend_page_down` | Extend Selection a Page Down | `Shift+PageDown` | Yes |
| `rows.scroll_left` | Scroll Left | `Left` | Yes |
| `rows.scroll_right` | Scroll Right | `Right` | Yes |
| `rows.show_menu` | Show Right-Click Menu | `Shift+F10` | Yes |
| `tabs.next` | Next Tab | `Ctrl+Shift+]`, `Ctrl+Tab` | Yes |
| `tabs.previous` | Previous Tab | `Ctrl+Shift+[`, `Ctrl+Shift+Tab` | Yes |
| `tabs.move_left` | Move Tab Left | `Ctrl+Shift+PageUp` | Yes |
| `tabs.move_right` | Move Tab Right | `Ctrl+Shift+PageDown` | Yes |
| `tabs.go_to_1` to `tabs.go_to_8` | Go to Tab 1 to 8 | `Ctrl+1` to `Ctrl+8` | Yes |
| `tabs.go_to_last` | Go to Last Tab | `Ctrl+9` | Yes |
| `view.zoom_in` | Larger Text | `Ctrl+=`, `Ctrl+Plus` | Yes |
| `view.zoom_out` | Smaller Text | `Ctrl+-` | Yes |
| `view.reset_zoom` | Default Text Size | `Ctrl+0` | Yes |

## Linux

| Id | What it does | Default | Can be changed |
| --- | --- | --- | --- |
| `window.new` | New Window | `Ctrl+N` | Yes |
| `file.open` | Open File | `Ctrl+O` | Yes |
| `app.settings` | Open Settings | `Ctrl+,` | Yes |
| `app.about` | About Watch Tower | None | Yes |
| `app.quit` | Quit | `Ctrl+Q` | No |
| `tabs.move_to_new_window` | Move Tab to New Window | `Ctrl+Shift+N` | Yes |
| `file.open_in_editor` | Open in Text Editor | `Ctrl+E` | Yes |
| `tabs.close` | Close Tab | `Ctrl+W` | No |
| `window.close` | Close Window | `Ctrl+Shift+W` | Yes |
| `window.minimize` | Minimize Window | None | Yes |
| `window.zoom` | Maximize or Restore Window | None | Yes |
| `window.full_screen` | Toggle Full Screen | `F11` | Yes |
| `edit.copy` | Copy | `Ctrl+C` | No |
| `edit.select_all` | Select All | `Ctrl+A` | No |
| `settings.close` | Close Settings | `Escape` | No |
| `search.focus` | Find | `Ctrl+F` | Yes |
| `search.all_files` | Search All Files | `Alt+A` | Yes |
| `search.toggle_pane` | Show or Hide Search Pane | None | Yes |
| `search.next_match` | Next Match | `Ctrl+G` | Yes |
| `search.previous_match` | Previous Match | `Ctrl+Shift+G` | Yes |
| `search.dismiss` | Clear Search | `Escape` | Yes |
| `search.toggle_regex` | Toggle Regex | `Alt+R` | Yes |
| `search.toggle_case` | Toggle Match Case | `Alt+C` | Yes |
| `search.toggle_live` | Toggle Live Search | None | Yes |
| `search.copy_results` | Copy All Results | None | Yes |
| `search.open_result` | Show Result in Log | `Enter` | Yes |
| `follow.toggle` | Toggle Follow Tail | `Ctrl+Shift+F` | Yes |
| `follow.toggle_in_log` | Toggle Follow Tail in the Log | `F` | Yes |
| `log.jump_top` | Jump to Top | `Ctrl+Home` | Yes |
| `log.jump_bottom` | Jump to Bottom | `Ctrl+End` | Yes |
| `log.go_to_line` | Go to Line | `Ctrl+L` | Yes |
| `log.encoding` | Choose Text Encoding | None | Yes |
| `log.toggle_wrap` | Toggle Line Wrapping | `Alt+Z` | Yes |
| `rows.previous` | Previous Row | `Up` | Yes |
| `rows.next` | Next Row | `Down` | Yes |
| `rows.page_up` | Page Up | `PageUp` | Yes |
| `rows.page_down` | Page Down | `PageDown` | Yes |
| `rows.first` | First Row | `Home` | Yes |
| `rows.last` | Last Row | `End` | Yes |
| `rows.extend_up` | Extend Selection Up | `Shift+Up` | Yes |
| `rows.extend_down` | Extend Selection Down | `Shift+Down` | Yes |
| `rows.extend_page_up` | Extend Selection a Page Up | `Shift+PageUp` | Yes |
| `rows.extend_page_down` | Extend Selection a Page Down | `Shift+PageDown` | Yes |
| `rows.scroll_left` | Scroll Left | `Left` | Yes |
| `rows.scroll_right` | Scroll Right | `Right` | Yes |
| `rows.show_menu` | Show Right-Click Menu | `Shift+F10` | Yes |
| `tabs.next` | Next Tab | `Ctrl+Shift+]`, `Ctrl+Tab` | Yes |
| `tabs.previous` | Previous Tab | `Ctrl+Shift+[`, `Ctrl+Shift+Tab` | Yes |
| `tabs.move_left` | Move Tab Left | `Ctrl+Shift+PageUp` | Yes |
| `tabs.move_right` | Move Tab Right | `Ctrl+Shift+PageDown` | Yes |
| `tabs.go_to_1` to `tabs.go_to_8` | Go to Tab 1 to 8 | `Ctrl+1` to `Ctrl+8` | Yes |
| `tabs.go_to_last` | Go to Last Tab | `Ctrl+9` | Yes |
| `view.zoom_in` | Larger Text | `Ctrl+=`, `Ctrl+Plus` | Yes |
| `view.zoom_out` | Smaller Text | `Ctrl+-` | Yes |
| `view.reset_zoom` | Default Text Size | `Ctrl+0` | Yes |
