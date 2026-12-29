# Watch Tower UI

These rules apply to the `watch-tower-ui` crate, in addition to the root `AGENTS.md`.

## Required behavior

Search is the app's primary function. Every change must keep the following:

- **Live results:** results update as the user types. Enter only steps between matches.
- **Fixed search layout:** nothing appears, disappears or moves while the user types, and the results area stays open when the search box is empty. Show messages such as "no matches" or a regex error in places that are always present.
- **Independent toggles:** following the file scrolls to new lines, and live search searches them. Changing one never changes the other.
- **No split views:** dropping a tab reorders it, moves it to another window or opens a new window. GPUI's dock splits by default, so turn that off for every drop target. The resizable search pane is not a split view.

If a request compares Watch Tower to another app, build only the behavior it names. Ask before adding anything else that app does.

## Text

- Show text through `translate!`, never hardcoded. Add the message to every catalog in `crates/watch-tower-localization/locales/`. The `translation_keys` test fails on missing and unused messages.
- Pass numbers to messages as numbers, not formatted strings, so plurals and number formats work.
- Escape file names and file content with `watch-tower-text` before showing them.

## Accessibility

- Make everything usable with the keyboard and a screen reader.
- Give every control an accessible name, and call `assert_controls_are_named` in the tests of each new view.

## Adding a setting

1. Add the field, its default and a doc comment to the matching type in `crates/watch-tower-config/src/`. Use `Toggle` for on or off, and the `config_enum!` macro for a list of choices. The doc comment becomes the description in the schema.
2. Update the type's `Display`, if it has one, and its tests for the default and for reading the value.
3. Add a `SettingDef` and a row to the matching page in `src/settings/`, using the helpers in `widgets.rs`. Set the row's `keywords`, so the settings search finds it.
4. Change the value through `AppState::update`, which also saves it. Pass the `Changed` flags for whatever must be applied again, or `Changed::empty()`.
5. Add the title and description to the translation catalogs.
6. Add the setting to `docs/configuration.md`, in both the example and its table's section. A test checks that the example matches the defaults.
7. Run `cargo xtask schema`.
8. Test that the setting takes effect. The shared tests in `src/settings/mod.rs` only check that its control changes the value.

## Adding a command or shortcut

1. Add the action to `src/commands/actions.rs`.
2. Add an entry to `SHORTCUTS` in `src/commands/registry.rs`, with its keys, scope, platforms and menu places.
3. Add its label to the translation catalogs. The message ID is `shortcut-` and the command's ID, with dots and underscores as hyphens.
4. Handle the action in the view it applies to.
5. Add it to the table of each platform in `docs/shortcuts.md`.

## Tests

- Use `#[gpui_kit::test]` with `TestAppContext`, and the helpers in `src/test_support.rs`.
- Create state with `app_state(dir)` in a temporary folder, so tests never touch the user's configuration.
- Wait with `settle(cx)`, which advances the test clock. Never sleep.
