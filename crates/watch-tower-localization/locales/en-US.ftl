# watch-tower
# Copyright (C) 2026 Chris Tisdale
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

# The product name, used in every message that names the application.
-product-name = Watch Tower

app-title = { -product-name }
app-name = { -product-name }
test-count = { $count } results
menu-file = File
menu-quit-app = Quit { -product-name }
menu-exit = Exit
menu-quit = Quit
menu-close-tab = Close Tab
status-version = v{ $version }
config-load-error-title = Settings file couldn't be read
config-load-error = { -product-name } is using default settings.
config-load-error-moved = { -product-name } is using default settings. Your file was saved as { $file }.
config-load-error-reveal = Show in Finder
config-load-error-details = Details
window-title-file = { $file } — { -product-name }
tab-close-tooltip = Close { $name }
tab-list-tooltip = Show all tabs
tab-list-filter = Filter tabs
tab-list-no-match = No tabs match
empty-title = Open a log to start tailing
empty-description = Open a log or text file to follow live updates and search it.
empty-recent = Recent files
empty-drop-hint = or drop one or more files anywhere in this window
