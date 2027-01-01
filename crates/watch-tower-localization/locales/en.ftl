# watch-tower
# Copyright (C) 2026-2027 Chris Tisdale
#
# This program is free software: you can redistribute it and/or modify
# it under the terms of the GNU General Public License as published by
# the Free Software Foundation, either version 3 of the License, or
# (at your option) any later version.
#
# This program is distributed in the hope that it will be useful,
# but WITHOUT ANY WARRANTY; without even the implied warranty of
# MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
# GNU General Public License for more details.
#
# You should have received a copy of the GNU General Public License
# along with this program.  If not, see <http://www.gnu.org/licenses/>.

-product-name = Watch Tower

# The name of this catalog's language, in that language.
language-name = English

app-title = { -product-name }
app-name = { -product-name }
test-count = { $count } results
about-title = About { -product-name }
about-description = Real-time file tailing & regex search.
about-version = Version { $version }
about-copyright = Copyright © { $year } { $author }
about-report-bug = Report a Bug
about-license = Licenses
license-title = Licenses
license-description = { -product-name } is made possible by these open source projects.
license-column-name = License
license-column-users = Used by
license-users-more = { $names } and { $count } more
license-back = All Licenses
menu-file = File
menu-install-command = Install Command Line Tool
menu-quit-app = Quit { -product-name }
menu-exit = Exit
menu-quit = Quit
menu-move-tab-to-new-window = Move Tab to New Window
menu-open-in-text-editor = Open in Text Editor
menu-close-tab = Close Tab
menu-close-window = Close Window
status-version = v{ $version }
config-load-error-title = Settings file couldn't be read
config-load-error = { -product-name } is using default settings.
config-load-error-moved = { -product-name } is using default settings. A backup of your settings file was made: { $file }
config-settings-unreadable-title = { $count ->
    [one] A setting couldn't be read
   *[other] Some settings couldn't be read
}
config-settings-unreadable = { $count ->
    [one] { -product-name } is using the default for { $settings }.
   *[other] { -product-name } is using the defaults for these settings: { $settings }.
}
config-settings-unreadable-backup = { $count ->
    [one] { -product-name } is using the default for { $settings }. A backup of your settings file was made: { $file }
   *[other] { -product-name } is using the defaults for these settings: { $settings }. A backup of your settings file was made: { $file }
}
config-save-error-title = Settings couldn't be saved
config-save-error = Your changes will be lost when { -product-name } closes.
config-load-error-reveal = Show in Finder
config-load-error-reveal-folder = Open containing folder
notice-details = Details
notice-button-label = { $button }: { $message }
notice-dismiss = Dismiss
window-title-file = { $file } — { -product-name }
tab-close-tooltip = Close { $name }
folder-no-files = Couldn't find any files to open in { $folders }
drop-not-responding = Couldn't open { $files } because the drive or network share isn't responding. Try again once it is available.
folder-too-many-files-title = Too many files to open
folder-too-many-files = The folders you chose have { $count } files, and at most { $limit } can be opened at once. None were opened.
move-tab-failed = Couldn't open a new window
install-command-prompt = { -product-name } wants to add the watch-tower command to /usr/local/bin.
install-command-done = Command line tool installed. Type watch-tower in a terminal to use it.
install-command-failed-title = Couldn't install the command line tool
install-command-not-installed = Move { -product-name } to the Applications folder, open it from there and try again.
install-command-taken = { $path } already exists and isn't a link. Move or delete it, then try again.
text-editor-failed-title = Couldn't open { $name } in a text editor
text-editor-missing = The file no longer exists.
text-editor-is-watch-tower = { -product-name } is the default application for this file. Choose a text editor in Settings.
text-editor-not-started = Couldn't start { $program }. Check the text editor in Settings.
tab-list-label = Open files
tab-new-lines-label = { $path }, new lines
tab-list-tooltip = Show all tabs
tab-list-filter = Filter tabs
tab-list-no-match = No tabs match
empty-title = Open a log to start tailing
empty-description = Open a log or text file to follow live updates and search it.
empty-recent = Recent files
empty-recent-missing = Not found
empty-recent-remove = Remove { $name } from recent files
clear-recent-files = Clear recent files
empty-drop-hint = or drop one or more files anywhere in this window
follow-tail = Follow tail
follow-tail-tooltip = Follow tail: scroll the log to new lines as they arrive
follow-resume = { $count ->
    [0] Resume following
    [one] { $count } new line · Resume
   *[other] { $count } new lines · Resume
}
monitoring-pause = Pause
monitoring-resume = Resume
monitoring-pause-tooltip = Pause: stop reading new lines from the file
monitoring-resume-tooltip = Resume: read the lines added while paused, and keep reading new ones
jump-bottom = Bottom
jump-bottom-tooltip = Jump to the bottom and follow new lines
go-to-line-title = Go to Line
go-to-line-field = Line number
go-to-line-confirm = Go
go-to-line-range = { $last ->
    [0] This log has no lines yet.
    [one] This log has { $last } line.
   *[other] Enter a number from 1 to { $last }.
}
go-to-line-indexing = The line is shown once the log is read.
go-to-line-invalid = Enter a line number such as { $example }.
log-view-label = Log
follow-on = Following the end of the file
follow-off = No longer following the end of the file
log-row-label = { $text }, line { $line }
log-row-label-empty = Blank, line { $line }
log-row-label-loading = Loading, line { $line }
file-read-error = Can't read { $name }: { $error }
file-read-error-retry-hint = { -product-name } will read it again when it changes.
file-read-retry = Retry
file-not-responding = { $name } isn't responding
file-not-responding-hint = The drive or network share it's on may be unavailable. { -product-name } keeps trying, and the other tabs aren't affected.
file-not-regular = not a regular file
file-error-permission = permission denied
file-error-not-found = file not found. It will open when it's created
file-empty-title = { $name } is empty
file-empty-detail = New lines will appear here as they are written.
file-unreadable-title = Nothing to show from { $name }
file-unreadable-detail = Its lines will appear here once it can be read.
truncated = ... [truncated]
copy-too-large-title = Selection too large to copy
copy-too-large = The selected lines add up to more than { $megabytes } MB. Select fewer lines and copy again.
copy-failed-title = Couldn't copy
copy-failed = The selected lines couldn't be read from the file.

menu-settings = Settings...
menu-edit = Edit
menu-copy = Copy
menu-select-all = Select All
menu-copy-all-results = Copy All Results
menu-show-result = Show Result in Log
menu-view = View
menu-toggle-tailing = Toggle Follow Tail
menu-text-encoding = Text Encoding…
menu-toggle-wrap-lines = Toggle Line Wrapping
menu-go = Go
menu-jump-top = Jump to Top
menu-jump-bottom = Jump to Bottom
menu-go-to-line = Go to Line…
# macOS lists the open windows in this menu only if it is named "Window";
# under any other name the application lists them itself.
menu-window = Window
menu-minimize-window = Minimize
menu-zoom-window = Zoom
menu-maximize-window = Maximize or Restore
menu-full-screen = Toggle Full Screen
menu-bring-all-to-front = Bring All to Front
menu-help = Help
menu-zoom-in = Bigger Text
menu-zoom-out = Smaller Text
menu-reset-zoom = Actual Size

settings-title = { -product-name } Settings
settings-search = Search settings
settings-pages = Settings pages
done = Done
settings-about-setting = About { $setting }
settings-auto-save = Changes are saved automatically

settings-appearance = Appearance
settings-theme = Theme
settings-theme-source = Window theme
settings-theme-source-desktop = Match KDE Plasma
settings-theme-source-system = Match system light or dark mode
settings-theme-source-fixed = Always use one theme
settings-color-theme = Color theme
settings-light-theme = Light appearance theme
settings-dark-theme = Dark appearance theme
settings-theme-search = Search themes
theme-dark = Dark
theme-light = Light
theme-option = { $name } ({ $mode })
settings-log-text = Log text
settings-content-font = Font
settings-content-font-description = Any installed font; a monospace one keeps columns aligned
settings-content-font-default = { $font } (default)
settings-content-font-search = Search fonts
settings-content-font-filter = Fonts to show
settings-content-font-filter-monospace = Monospace
settings-content-font-filter-all = All fonts
settings-content-font-missing = “{ $font }” isn’t installed, so { $fallback } is used
settings-content-font-size = Text size (px)
settings-font-size-increase = Increase text size
settings-font-size-decrease = Decrease text size
settings-content-font-size-description = Also in the View menu: Bigger Text and Smaller Text
settings-row-density = Line spacing
settings-row-density-compact = Compact
settings-row-density-normal = Normal
settings-row-density-relaxed = Relaxed
settings-tab-width = Tab width
settings-tab-width-value = { $count } columns
settings-ansi = ANSI colors
settings-ansi-description = Color codes that programs write into logs
settings-ansi-render = Show colors
settings-ansi-strip = Remove codes
settings-show-whitespace = Show tabs
settings-show-whitespace-description = Mark tab characters with an arrow
settings-wrap-lines = Wrap long lines
settings-wrap-lines-description = Continue long lines on the next row instead of scrolling sideways
settings-preview = Preview

close-window-title = Close { $count } tabs?
close-window-description = Closing this window closes all of its tabs.
close-window-confirm = Close Window
quit-title = { $windows ->
    [one] Quit with { $tabs } tabs open?
   *[other] Quit with { $windows } windows and { $tabs } tabs open?
}
quit-description = They won't be opened again at the next start.
quit-description-restored = They'll be opened again at the next start.
quit-confirm = Quit
settings-general = General
settings-startup = Startup
settings-session-restore = On startup, restore
settings-session-restore-previous-windows = Previous windows and tabs
settings-session-restore-empty-window = Empty window
settings-restore-search = Restore each tab's search
settings-restore-search-description = Restored tabs get back their search, its options, and whether they followed the tail
settings-recent-files = Recent files
settings-remember-recent = Remember recent files
settings-remember-recent-description = Turning this off also clears the list
settings-recent-limit = Number of recent files
settings-missing-recent = Missing recent files
settings-missing-recent-description = What happens to recent files that no longer exist. Kept files are marked as missing.
settings-missing-recent-keep = Keep them
settings-missing-recent-remove = Remove them at startup
settings-windows = Windows
settings-confirm-close = Ask before closing several tabs
settings-confirm-close-description = When closing more than one tab at once asks first. "If not restored" asks only when startup won't restore the tabs. Closing the last window quits. Logging out or shutting down never asks.
settings-confirm-close-description-macos = When closing more than one tab at once asks first. "If not restored" asks only when startup won't restore the tabs. Closing the last window quits, unless { -product-name } keeps running. Quitting from the Dock or when logging out never asks.
settings-confirm-close-never = Never
settings-confirm-close-window = Closing a window
settings-confirm-close-quit = Quitting
settings-confirm-close-quit-not-restored = Quitting, if not restored
settings-confirm-close-window-or-quit = Closing or quitting
settings-open-files-in = Open files in
settings-open-files-in-description = Where files from the command line, or dropped on a window, open
settings-open-files-in-new-tab = A new tab
settings-open-files-in-new-window = A new window
settings-keep-running = Keep running without windows
settings-keep-running-description = { -product-name } stays open after its last window closes; click its Dock icon for a new one
settings-files = Files
settings-text-editor = Text editor
settings-text-editor-description-macos = The application that Open in Text Editor uses, by name or path, such as Visual Studio Code. Leave empty for the default text editor.
settings-text-editor-description-windows = The program that Open in Text Editor uses, such as the path of Code.exe. It needs a window of its own, and can’t be a .cmd or .bat file. Leave empty for Notepad.
settings-text-editor-description-linux = The program that Open in Text Editor uses, by name or path, such as gedit. It needs a window of its own. Leave empty for the default application for the file.
settings-text-editor-default = System default
settings-tailing-search = Tailing & search
settings-defaults = Defaults
settings-follow-tail = Follow tail when opening a file
settings-follow-tail-description = New tabs scroll to new lines as the file grows
settings-live-search = Search new lines as the file grows
settings-live-search-description = New tabs keep their search results up to date as lines are appended. This is separate from following the tail.
settings-regex-default = Enable regex search by default
settings-all-files-default = Search all files by default
settings-all-files-default-description = Windows start with All files turned on. Restored windows keep it on or off, as you left it.

settings-language-region = Language & region
settings-language = Language
settings-locale = Display language
settings-locale-search = Search languages
settings-locale-description = The language of menus, settings and messages. Now showing { $language }.
settings-locale-system = System default
settings-numbers = Numbers
settings-number-format = Number format
settings-number-format-description = Used for line and match counts. Example: { $example }
settings-number-format-search = Search number formats
settings-number-format-language = Match display language
settings-number-format-system = System region ({ $region })
settings-unknown = unknown
number-format-en-US = English (United States)
number-format-en-GB = English (United Kingdom)
number-format-en-IN = English (India)
number-format-de-DE = German (Germany)
number-format-de-CH = German (Switzerland)
number-format-es-ES = Spanish (Spain)
number-format-es-MX = Spanish (Mexico)
number-format-fr-FR = French (France)
number-format-fr-CH = French (Switzerland)
number-format-it-IT = Italian (Italy)
number-format-ja-JP = Japanese (Japan)
number-format-pt-BR = Portuguese (Brazil)
number-format-sv-SE = Swedish (Sweden)
settings-group-line-numbers = Group digits in line numbers
settings-group-line-numbers-description = Show 1,234,567 instead of 1234567 in the line number gutter.

settings-highlighting = Highlighting
settings-highlight-rules = Global row highlight rules
settings-highlight-description = The first rule that matches a row styles it, in every open tab.
settings-add-rule = Add rule
settings-new-rule-name = Rule { $number }
settings-new-rule-pattern = PATTERN
settings-rule-name = Rule name
settings-rule-pattern = Pattern
settings-rule-foreground = Text color
settings-rule-background = Background color
settings-rule-color-invalid = Use #RRGGBB or #RRGGBBAA.
settings-rule-pattern-invalid = Invalid pattern: { $message }
settings-toggle-regex = Toggle regex
settings-toggle-case = Toggle case sensitivity
settings-toggle-bold = Toggle bold
toggle-regex-label = .*
toggle-bold-label = B
settings-move-up = Move Up
settings-move-down = Move Down
delete = Delete
settings-rule-details = Colors and style
settings-rule-more = More actions
settings-rule-deleted = Deleted “{ $name }”
settings-rule-undo = Undo
settings-rule-color-none = None
settings-rule-color-custom = Custom…
settings-rule-control-label = { $control }, { $rule }
settings-rule-color-label = { $field } { $color }, { $rule }
settings-rule-opacity-label = Background opacity { $percent }%, { $rule }
settings-rule-opacity = Opacity
settings-rule-opacity-increase = Increase opacity
settings-rule-opacity-decrease = Decrease opacity
settings-rule-style = Style
settings-rule-style-row = Whole row
settings-rule-style-match = Matched text only
settings-color-danger = Danger
settings-color-warning = Warning
settings-color-info = Info
settings-color-success = Success
settings-color-primary = Primary
settings-color-muted = Muted
default-errors = Errors
default-warnings = Warnings

settings-diagnostics = Diagnostics
settings-logging = Logging
settings-log-level = Log level
settings-log-format = Log format
settings-log-timestamp-format = Timestamp format
settings-log-timestamp-format-description = How times are written in the log, using strftime codes such as %H:%M:%S. Leave empty for the default.
settings-log-timestamp-format-codes = See all format codes
settings-log-timestamp-format-invalid = This isn’t a valid format, so the last valid one is still used.
settings-log-rotation = Log rotation
settings-log-rotation-daily = Daily
settings-log-rotation-size = By size
settings-log-rotation-size-and-daily = By size and daily
settings-log-size-limit = Log file size limit
settings-log-size-megabytes = { $megabytes } MB
settings-log-retention = Retained log files
settings-log-spans = Span events
settings-log-spans-description = Extra detail about internal operations, for troubleshooting
settings-logging-failed = Couldn’t apply the logging settings: { $error }
settings-log-folder = Log files
settings-log-folder-description = Where the log is written. When reporting a problem, raise the log level, repeat what went wrong, and attach the newest file. To log from the very start, before settings load, set the WATCH_TOWER_LOG environment variable to a level such as debug.
settings-log-folder-unknown = The log folder can’t be found
settings-log-folder-open = Open Log Folder
settings-log-level-overridden = WATCH_TOWER_LOG sets the log level for this run, until you pick one here.
settings-log-level-off = Off
settings-log-level-trace = Trace
settings-log-level-debug = Debug
settings-log-level-info = Info
settings-log-level-warn = Warning
settings-log-level-error = Error
settings-log-format-compact = Compact
settings-log-format-pretty = Pretty
settings-log-format-json = JSON
settings-log-spans-new = New
settings-log-spans-enter = Enter
settings-log-spans-exit = Exit
settings-log-spans-close = Close
settings-count = { $count }
settings-advanced = Advanced
settings-advanced-description = Only needed when reporting a problem

settings-shortcuts = Keyboard shortcuts
settings-shortcut-display = Shortcut display
settings-shortcut-display-symbols = Symbols (⇧⌘F)
settings-shortcut-display-text = Text (Shift+Cmd+F)
shortcuts-intro = Click a shortcut and press the new keys. Changes apply immediately.
shortcuts-reset-all = Reset all to defaults
shortcuts-reset-all-done = Keyboard shortcuts were reset to their defaults.
shortcuts-reset = Reset to default
shortcuts-add = Add another shortcut
shortcuts-add-label = Add a shortcut for { $name }
shortcuts-change-label = Change { $keys } for { $name }
shortcuts-remove-label = Remove { $keys } from { $name }
shortcuts-reset-label = Reset { $name } to its default
shortcuts-recording-label = Press the new keys for { $name }
shortcuts-use-here-label = Use these keys for { $name }
shortcuts-remove = Remove { $keys }
shortcuts-none = None
shortcuts-recording = Press keys…
shortcuts-recording-hint = Press the new keys, or Esc to cancel.
shortcuts-blocked-needs-modifier = Add Ctrl, Alt or { $primary }, so the key can still be typed in text fields.
shortcuts-blocked-system = { $keys } is reserved by the operating system.
shortcuts-blocked-fixed = { $keys } is used by { $name }, which can't be changed.
shortcuts-conflict = { $keys } is already used by { $name }.
shortcuts-use-here = Use here
shortcuts-warn-text-fields = Doesn't work while typing in a text field.
shortcuts-warn-types-character = In text fields, Option with this key types a special character instead.
shortcuts-warn-system = Your desktop may use { $keys }, so it might not reach { -product-name }.
shortcuts-invalid-config = The configuration file has an unusable value ({ $values }), so the default is used.
shortcuts-fixed = Standard shortcut; it can't be changed
shortcuts-customized = Changed

shortcuts-group-app = App & window
shortcuts-group-log = Log
shortcuts-group-rows = Rows
shortcuts-group-rows-description = Moving through rows in the log and in the search results.
shortcuts-group-tabs = Tabs
shortcuts-group-text-size = Text size
shortcuts-group-system = Standard shortcuts
shortcuts-group-system-description = These follow the operating system's conventions and can't be changed.

shortcut-file-open = Open File
shortcut-app-settings = Open Settings
shortcut-app-about = About { -product-name }
shortcut-app-install-command = Install Command Line Tool
shortcut-app-quit = Quit
shortcut-file-open-in-editor = Open in Text Editor
shortcut-tabs-close = Close Tab
shortcut-window-new = New Window
shortcut-window-close = Close Window
shortcut-window-minimize = Minimize Window
shortcut-window-zoom = Maximize or Restore Window
shortcut-window-full-screen = Toggle Full Screen
shortcut-window-bring-all-to-front = Bring All Windows to Front
shortcut-edit-copy = Copy
shortcut-edit-select-all = Select All
shortcut-settings-close = Close Settings
shortcut-follow-toggle = Toggle Follow Tail
shortcut-follow-toggle-in-log = Toggle Follow Tail in the Log
shortcut-log-jump-top = Jump to Top
shortcut-log-jump-bottom = Jump to Bottom
shortcut-log-go-to-line = Go to Line
shortcut-log-encoding = Choose Text Encoding
shortcut-log-toggle-wrap = Toggle Line Wrapping
shortcut-rows-previous = Previous Row
shortcut-rows-next = Next Row
shortcut-rows-page-up = Page Up
shortcut-rows-page-down = Page Down
shortcut-rows-first = First Row
shortcut-rows-last = Last Row
shortcut-rows-extend-up = Extend Selection Up
shortcut-rows-extend-down = Extend Selection Down
shortcut-rows-extend-page-up = Extend Selection a Page Up
shortcut-rows-extend-page-down = Extend Selection a Page Down
shortcut-rows-scroll-left = Scroll Left
shortcut-rows-scroll-right = Scroll Right
shortcut-rows-show-menu = Show Right-Click Menu
shortcut-tabs-move-to-new-window = Move Tab to New Window
shortcut-tabs-next = Next Tab
shortcut-tabs-previous = Previous Tab
shortcut-tabs-move-left = Move Tab Left
shortcut-tabs-move-right = Move Tab Right
shortcut-tabs-go-to-1 = Go to Tab 1
shortcut-tabs-go-to-2 = Go to Tab 2
shortcut-tabs-go-to-3 = Go to Tab 3
shortcut-tabs-go-to-4 = Go to Tab 4
shortcut-tabs-go-to-5 = Go to Tab 5
shortcut-tabs-go-to-6 = Go to Tab 6
shortcut-tabs-go-to-7 = Go to Tab 7
shortcut-tabs-go-to-8 = Go to Tab 8
shortcut-tabs-go-to-last = Go to Last Tab
shortcut-view-zoom-in = Larger Text
shortcut-view-zoom-out = Smaller Text
shortcut-view-reset-zoom = Default Text Size

status-lines = { $count ->
    [one] { $count } line
   *[other] { $count } lines
}
status-indexing = Indexing…
status-not-responding = Not responding
status-search = Search: { $mode }
status-indexing-size = Indexing { $size }…
status-encoding = Encoding: { $name }
status-encoding-tooltip = Change the text encoding of this log
encoding-detect = Detect Automatically
encoding-with-script = { $script } ({ $name })
encoding-western = Western European
encoding-central-european = Central European
encoding-cyrillic = Cyrillic
encoding-greek = Greek
encoding-turkish = Turkish
encoding-baltic = Baltic
encoding-hebrew = Hebrew
encoding-arabic = Arabic
encoding-japanese = Japanese
encoding-simplified-chinese = Simplified Chinese
encoding-traditional-chinese = Traditional Chinese
encoding-korean = Korean
encoding-thai = Thai
encoding-vietnamese = Vietnamese
status-size-bytes = { $size } B
status-size-kb = { $size } KB
status-size-mb = { $size } MB
status-size-gb = { $size } GB
status-updated-now = updated just now
status-updated-seconds = updated { $count } s ago
status-updated-minutes = updated { $count } min ago
status-updated-hours = updated { $count } h ago
status-updated-days = updated { $count ->
        [one] { $count } day
       *[other] { $count } days
    } ago

follow-resume-tooltip = Jump to the newest lines and follow the tail again

menu-new-window = New Window
menu-open = Open...
file-dialog-prompt = Select file(s) to tail
empty-open-file = Open File...
empty-settings = Settings
empty-about = About { -product-name }

menu-toggle-search = Toggle Search Pane
menu-find = Find...
menu-search-all-files = Search All Files...
menu-next-match = Next Match
menu-previous-match = Previous Match
shortcuts-group-search = Search
shortcut-search-focus = Find
shortcut-search-all-files = Search All Files
shortcut-search-toggle-pane = Show or Hide Search Pane
shortcut-search-next-match = Next Match
shortcut-search-previous-match = Previous Match
shortcut-search-dismiss = Clear Search
shortcut-search-toggle-regex = Toggle Regex
shortcut-search-toggle-case = Toggle Match Case
shortcut-search-toggle-live = Toggle Live Search
shortcut-search-copy-results = Copy All Results
shortcut-search-open-result = Show Result in Log
search-placeholder-literal = Search text
search-placeholder-regex = Search regular expression
search-regex-tooltip = Use regular expression
search-case-tooltip = Match case
search-previous-tooltip = Previous match
search-next-tooltip = Next match
search-live-label = Live search
search-live-tooltip = Live search: also search lines added to the file
search-live-tooltip-files = Live search: also search lines added to the files
search-tail-label = Tail results
search-tail-tooltip = Tail results: jump to the newest match and follow new ones with live search
search-clear = Clear search
search-copy-all = Copy all
search-copy-all-tooltip = Copy all results to the clipboard
search-results-label = Search results
search-searching = Searching…
search-match-count = { $count ->
    [one] { $count } match
   *[other] { $count } matches
}
search-match-count-limit = { $count }+ matches
search-match-none = No matches
search-match-position = { $current } of { $count }
search-match-position-limit = { $current } of { $count }+
search-match-new = +{ $count } new
search-error = Search failed. Check the search expression and file, or consult the logs for details.
search-not-responding = { $file } isn’t responding. The search will finish once it does.
search-pattern-error-at = { $message } at position { $position }
search-no-matches = No matches for “{ $query }”
search-live-off = Live search is off. New lines aren’t searched.
search-out-of-date = The file changed since this search. Results may be out of date.
search-skipped-text = Some lines are too long to search whole. Only their first { $size } MB was searched.
search-limit-note = Showing the first { $count } matches. Narrow the query to see the rest.
search-scope = Results in { $file }
search-all-files = All files
search-all-files-narrow = All
search-all-files-label = Search all open files
search-all-files-tooltip = Search all open files for this
search-all-files-off-tooltip = Go back to searching one file
search-result-label = { $text }, { $file }, line { $line }
search-ready-files = { $count ->
    [one] Ready to search { $count } open file
   *[other] Ready to search { $count } open files
}
search-scope-files = { $count ->
    [one] Searching { $count } open file
   *[other] Searching { $count } open files
}
search-files-matched = Matches in { $matched } of { $count } files
search-no-matches-files = { $count ->
    [one] No matches for “{ $query }” in { $count } file
   *[other] No matches for “{ $query }” in { $count } files
}
search-out-of-date-files = { $count ->
    [one] { $count } file changed since this search. Press Enter to search again.
   *[other] { $count } files changed since this search. Press Enter to search again.
}
search-limit-note-files = Showing { $count } matches, shared between the files. Narrow the query to see the rest.
search-files-not-responding = { $count ->
    [one] { $files } isn’t responding. Its results will be added once it does.
   *[other] { $count } files aren’t responding: { $files }. Their results will be added once they do.
}
search-files-failed = { $count ->
    [one] Couldn’t search { $files }
   *[other] Couldn’t search { $count } files: { $files }
}
search-scope-literal = text
search-scope-regex = regex
search-scope-case = case-sensitive
search-scope-ignore-case = ignore case
