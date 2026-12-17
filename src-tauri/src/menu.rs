//! Oblique's own commands, for app-kit's command table (Epic 22, slice b).
//!
//! app-kit builds the menu bar around them: the App menu with Settings…, Undo and Redo named
//! after what they would do (from the document host's history), Cut, Copy, Paste, the Window
//! menu. Every activation reaches the webview as app-kit's `command` event carrying the id,
//! and what each command does lives in TypeScript (`src/app/menu.ts`), in the same functions
//! the keyboard paths call. Rust stays plumbing (architecture.md).
//!
//! **A menu accelerator is consumed by `NSMenu` before the key reaches the webview,** so a
//! command's chord is written here and nowhere else (`SHORTCUTS`), and held unique by a test.
//!
//! **File.** New, Open…, Open Recent, Close, Save, Save As… and Revert to Saved… are app-kit's,
//! against the document host (`AppKit::install`), which also brings the close guard, relaunch
//! restore and Finder opens. Oblique adds Import… and Export after them: sections 4 and 5, past
//! app-kit's own (New and Open 0, Close 2, Save, Save As… and Revert 3), as the menu standard
//! orders File. Document Settings… follows in section 6, the Page Setup group.
//!
//! **Open vs Import.** Open replaces the whole project (`.oblique` only); Import adds image
//! nodes to the current one and never touches the project file.

use preset_app_kit::platform::{ai_available, Platform};
use preset_app_kit::{shortcut, Command, MenuName};

/// The commands that run a model or an AI backend. A platform without AI does not declare them
/// (`commands`), so the menu has no such item, not a disabled one (platform-support.md,
/// decision 2). The Smart Select tool and the Draw Things settings are the webview's
/// (`src/ai/availability.ts`); the depth map is the only one of these on the menu.
pub const AI_COMMANDS: &[&str] = &["layer-create-depth-map"];

/// app-kit's switches for its built-in items: every slot on.
pub const MENU_CONFIG: &str = include_str!("../menu.toml");

/// Every accelerator Oblique binds, by command id: written here and nowhere else, in one
/// canonical order (`CmdOrCtrl`, `Ctrl`, `Alt`, `Shift`, then the key), and held unique by a
/// test against what app-kit and macOS bind themselves.
pub const SHORTCUTS: &[(&str, &str)] = &[
    ("file-import", shortcut::IMPORT),
    ("file-export-png", "CmdOrCtrl+Shift+E"),
    ("file-export-proof", "CmdOrCtrl+Alt+Shift+E"),
    // Affinity's Document Setup chord (menu standard decision 11); Shift+Cmd+P stays Page Setup.
    ("file-document-settings", "CmdOrCtrl+Alt+P"),
    ("edit-duplicate", "CmdOrCtrl+D"),
    // View > Left and Right Panel: the family's bracket pattern (menu standard decision 14).
    // app-kit 0.1.2 has no constants or built-in slots for them yet (`shortcut::BACK` and
    // `FORWARD` hold these two strings under their old names), so they are written out.
    ("view-left-panel", "CmdOrCtrl+["),
    ("view-right-panel", "CmdOrCtrl+]"),
    // View > Zoom (view-menu-zoom.md): Cmd+= rather than Cmd+Shift+= so Zoom In needs no Shift.
    ("view-zoom-in", shortcut::ZOOM_IN),
    ("view-zoom-out", shortcut::ZOOM_OUT),
    // Fit in Window is Cmd+0 and Actual Size Opt+Cmd+0 (decision 4). Cmd+1 to Cmd+9 are modes
    // across the family and stay unbound here until Oblique has some.
    ("view-fit", "CmdOrCtrl+0"),
    ("view-actual", "CmdOrCtrl+Alt+0"),
    ("view-snap-layers", "CmdOrCtrl+;"),
    // Selection fill (selection-fill-overlay.md): unbound in the menu standard and in Oblique.
    ("view-selection-fill", "CmdOrCtrl+Shift+H"),
    // Layer order (drag-reorder.md): Opt+Up and Opt+Down everywhere, Shift with them for the
    // ends of the stack (menu standard decision 3). Forward is earlier in the stack, where
    // index 0 is the top, so these are app-kit's `MOVE_EARLIER` and `MOVE_LATER`. Cmd+[ and
    // Cmd+] are the side panels above, not layer order.
    ("layer-forward", shortcut::MOVE_EARLIER),
    ("layer-backward", shortcut::MOVE_LATER),
    ("layer-front", "Alt+Shift+Up"),
    ("layer-back", "Alt+Shift+Down"),
    // InDesign's chord (Epic 20 story 7).
    ("type-convert-outlines", "CmdOrCtrl+Shift+O"),
];

/// A command with its accelerator from `SHORTCUTS`, if it has one.
fn item(id: &str, label: &str) -> Command {
    let c = Command::item(id, label);
    match SHORTCUTS.iter().find(|(i, _)| *i == id) {
        Some((_, accelerator)) => c.accelerator(accelerator),
        None => c,
    }
}

/// A check item, ticked to start with: View > Snap to Layers (snapping.md), Show Selection Fill
/// and the two panels.
/// The webview's store owns the state, and the menu is told it back (`useCommands`).
fn toggle(id: &str, label: &str) -> Command {
    let c = Command::toggle(id, label);
    match SHORTCUTS.iter().find(|(i, _)| *i == id) {
        Some((_, accelerator)) => c.accelerator(accelerator),
        None => c,
    }
}

/// Every command Oblique adds to app-kit's, in menu order, for `platform`: without AI the
/// `AI_COMMANDS` are left out and nothing else changes.
pub fn commands(platform: Platform) -> Vec<Command> {
    let ai = ai_available(platform);
    all_commands()
        .into_iter()
        .filter(|c| ai || !AI_COMMANDS.contains(&c.id()))
        .collect()
}

/// Every command Oblique has, AI or not.
fn all_commands() -> Vec<Command> {
    let file = |id, label, section| item(id, label).menu(MenuName::File).section(section);
    let view = |id, label, section| item(id, label).menu(MenuName::View).section(section);
    let layer = |id, label, section| item(id, label).domain("Layer").section(section);
    let text = |id, label| item(id, label).domain("Type").section(0);
    let select = |id, label| item(id, label).domain("Select").section(0);
    vec![
        file("file-import", "Import…", 4),
        file("file-export-png", "Export PNG…", 5),
        file("file-export-proof", "Export Proof…", 5),
        // The Page Setup group, after Export (menu standard decision 11).
        file("file-document-settings", "Document Settings…", 6),
        // After Undo and Redo, before Cut, Copy and Paste.
        item("edit-duplicate", "Duplicate")
            .menu(MenuName::Edit)
            .section(1),
        // The panels lead View, as the menu standard orders it. app-kit can only tick a check
        // item, not retitle it, so the title is fixed and the tick says whether it is shown.
        toggle("view-left-panel", "Show Left Panel")
            .menu(MenuName::View)
            .section(0),
        toggle("view-right-panel", "Show Right Panel")
            .menu(MenuName::View)
            .section(0),
        view("view-zoom-in", "Zoom In", 1),
        view("view-zoom-out", "Zoom Out", 1),
        view("view-fit", "Fit in Window", 2),
        view("view-actual", "Actual Size", 2),
        toggle("view-snap-layers", "Snap to Layers")
            .menu(MenuName::View)
            .section(3),
        toggle("view-selection-fill", "Show Selection Fill")
            .menu(MenuName::View)
            .section(3),
        // Epic 30: Add ▸ leads the Layer menu (menu standard §3), its items the generators, as
        // `<collection>.add:<kind>` named without a verb. A static list for now: the kind is the
        // op's name, and the webview enables the item once the sidecar has reported the op
        // (`useMenuCommands`). No accelerator.
        layer("layer.add:solid", "Solid Colour", 0)
            .submenu("Add")
            .disabled(),
        // Sketchbook story 1: a Python file that places points and lines. A script lives beside
        // the saved document, so the webview enables both once it has a path. No accelerator.
        layer("layer.add:script", "Script", 0)
            .submenu("Add")
            .disabled(),
        layer("layer.add:script-file", "Script from File…", 0)
            .submenu("Add")
            .disabled(),
        layer("layer-forward", "Bring Forward", 1),
        layer("layer-backward", "Send Backward", 1),
        layer("layer-front", "Bring to Front", 2),
        layer("layer-back", "Send to Back", 2),
        // Image-source.md: an infrequent action, no accelerator. Enabled only while an
        // unlocked image layer is selected; the webview says when (`useMenuSync`).
        layer("layer-replace-image", "Replace Image…", 3).disabled(),
        // Epic 17 story 5: a layer from the selected layer, so no accelerator. Enabled while a
        // layer that cooks is selected and the sidecar is up; the webview says when
        // (`useMenuCommands`). 8-bit only: the 16-bit writer waits in the sidecar for the `data`
        // layer type (architecture.md, reserved), the first thing that could use the extra bits.
        layer("layer-create-depth-map", "Create Depth Map", 4).disabled(),
        // Epic 20: Replace Font… (story 6) and Convert to Outlines (story 7).
        text("type-replace-font", "Replace Font…"),
        text("type-convert-outlines", "Convert to Outlines"),
        // Epic 26 story 2: Return on the canvas is the key, so no accelerator here (a bare
        // Return chord would swallow Return in text fields). Enabled only while a finished
        // marquee is up; the webview says when (`useMenuCommands`).
        select("select-save", "Save Selection").disabled(),
        // Epic 26 story 3: clears the marquee and the active selection, as Escape does on the
        // canvas. No accelerator (Cmd+D is Duplicate). Enabled while either is up.
        select("select-deselect", "Deselect").disabled(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_config_parses_and_has_every_file_slot_on() {
        let config = preset_app_kit::MenuConfig::parse(MENU_CONFIG).expect("menu.toml is valid");
        // app-kit's File is the only File Oblique has: New, Open…, Open Recent, Save, Save As…
        // and Revert, and Close with them.
        assert_eq!(config.file.document_slots_on().len(), 6);
        assert!(config.file.close);
        assert!(config.app.settings);
    }

    /// A chord with its modifiers in one order and `Option` spelt `Alt`, so two spellings of the
    /// same chord compare equal.
    fn canonical(chord: &str) -> String {
        let mut parts: Vec<String> = chord
            .split('+')
            .map(|p| match p {
                "Option" | "Opt" => "Alt".to_string(),
                "Cmd" | "Command" | "Super" => "CmdOrCtrl".to_string(),
                other => other.to_string(),
            })
            .collect();
        let key = parts.pop().expect("a chord has a key");
        let rank = |m: &str| {
            ["CmdOrCtrl", "Ctrl", "Alt", "Shift"]
                .iter()
                .position(|x| *x == m)
        };
        parts.sort_by_key(|m| rank(m).unwrap_or(usize::MAX));
        parts.push(key);
        parts.join("+")
    }

    #[test]
    fn a_chord_is_the_same_whatever_order_it_is_written_in() {
        assert_eq!(canonical("Alt+Shift+CmdOrCtrl+E"), "CmdOrCtrl+Alt+Shift+E");
        assert_eq!(
            canonical("Shift+CmdOrCtrl+S"),
            canonical("CmdOrCtrl+Shift+S")
        );
        assert_eq!(
            canonical("CmdOrCtrl+Option+P"),
            canonical("CmdOrCtrl+Alt+P")
        );
    }

    /// What app-kit and macOS bind in the menu bar before Oblique adds anything: Undo, Redo,
    /// New, Open…, Save, Save As…, Settings…, Quit, Hide, Hide Others, Minimise, Close (File's),
    /// Full Screen, Cut, Copy, Paste and Select All. (`Cmd+[` and `Cmd+]` are not here: app-kit
    /// 0.1.2's `BACK` and `FORWARD` are only constants, and nothing in the menu binds them.)
    const BUILT_IN: [&str; 17] = [
        "CmdOrCtrl+Z",
        "CmdOrCtrl+Shift+Z",
        "CmdOrCtrl+N",
        "CmdOrCtrl+O",
        "CmdOrCtrl+S",
        "CmdOrCtrl+Shift+S",
        "CmdOrCtrl+,",
        "CmdOrCtrl+Q",
        "CmdOrCtrl+H",
        "CmdOrCtrl+Alt+H",
        "CmdOrCtrl+M",
        "CmdOrCtrl+W",
        "CmdOrCtrl+Ctrl+F",
        "CmdOrCtrl+X",
        "CmdOrCtrl+C",
        "CmdOrCtrl+V",
        "CmdOrCtrl+A",
    ];

    #[test]
    fn no_two_commands_share_an_accelerator_or_an_id() {
        let table = commands(Platform::MacOs);
        let ids: Vec<&str> = table.iter().map(|c| c.id()).collect();
        for (n, id) in ids.iter().enumerate() {
            assert!(!ids[n + 1..].contains(id), "{id} twice");
        }
        let mut taken: Vec<String> = BUILT_IN.iter().map(|c| canonical(c)).collect();
        for (id, accelerator) in SHORTCUTS {
            assert!(ids.contains(id), "{id} has a shortcut but no command");
            let chord = canonical(accelerator);
            assert!(
                !taken.contains(&chord),
                "{id} takes {accelerator}, which is taken"
            );
            taken.push(chord);
        }
    }

    #[test]
    fn save_selection_has_no_accelerator() {
        // Return is a canvas key (Viewport.tsx); a menu accelerator on it would take Return
        // from text fields.
        assert!(SHORTCUTS.iter().all(|(id, _)| *id != "select-save"));
    }

    #[test]
    fn deselect_has_no_accelerator() {
        // Cmd+D is Duplicate; Escape on the canvas is the key.
        assert!(SHORTCUTS.iter().all(|(id, _)| *id != "select-deselect"));
    }

    #[test]
    fn import_is_shift_cmd_i_and_cmd_i_is_free() {
        let import = SHORTCUTS.iter().find(|(id, _)| *id == "file-import");
        assert_eq!(import.map(|(_, a)| *a), Some("CmdOrCtrl+Shift+I"));
        assert!(SHORTCUTS.iter().all(|(_, a)| canonical(a) != "CmdOrCtrl+I"));
    }

    #[test]
    fn document_settings_is_opt_cmd_p_in_the_page_setup_group_after_export() {
        let chord = SHORTCUTS
            .iter()
            .find(|(id, _)| *id == "file-document-settings");
        assert_eq!(chord.map(|(_, a)| *a), Some("CmdOrCtrl+Alt+P"));
        // Shift+Cmd+P stays Page Setup, so nothing here takes it.
        assert!(SHORTCUTS
            .iter()
            .all(|(_, a)| canonical(a) != "CmdOrCtrl+Shift+P"));
    }

    #[test]
    fn the_chords_follow_the_menu_standards_2026_10_08_decisions() {
        let chord = |id: &str| {
            SHORTCUTS
                .iter()
                .find(|(i, _)| *i == id)
                .map(|(_, a)| canonical(a))
        };
        assert_eq!(chord("view-actual").as_deref(), Some("CmdOrCtrl+Alt+0"));
        assert_eq!(chord("view-left-panel").as_deref(), Some("CmdOrCtrl+["));
        assert_eq!(chord("view-right-panel").as_deref(), Some("CmdOrCtrl+]"));
        assert_eq!(chord("layer-forward").as_deref(), Some("Alt+Up"));
        assert_eq!(chord("layer-backward").as_deref(), Some("Alt+Down"));
        assert_eq!(chord("layer-front").as_deref(), Some("Alt+Shift+Up"));
        assert_eq!(chord("layer-back").as_deref(), Some("Alt+Shift+Down"));
        // Cmd+1 to Cmd+9 are modes, family-wide, and nothing here takes them.
        for n in 1..=9 {
            let digit = format!("CmdOrCtrl+{n}");
            assert!(
                SHORTCUTS.iter().all(|(_, a)| canonical(a) != digit),
                "{digit} is bound"
            );
        }
    }

    #[test]
    fn every_id_the_webview_binds_is_still_on_the_table() {
        let table = commands(Platform::MacOs);
        let ids: Vec<&str> = table.iter().map(|c| c.id()).collect();
        for id in [
            "file-import",
            "file-export-png",
            "file-export-proof",
            "file-document-settings",
            "edit-duplicate",
            "view-zoom-in",
            "view-zoom-out",
            "view-fit",
            "view-actual",
            "view-snap-layers",
            "view-selection-fill",
            "view-left-panel",
            "view-right-panel",
            "layer.add:solid",
            "layer.add:script",
            "layer.add:script-file",
            "layer-forward",
            "layer-backward",
            "layer-front",
            "layer-back",
            "layer-replace-image",
            "layer-create-depth-map",
            "type-replace-font",
            "type-convert-outlines",
            "select-save",
            "select-deselect",
        ] {
            assert!(ids.contains(&id), "{id} is gone");
        }
    }

    fn ids(platform: Platform) -> Vec<String> {
        commands(platform)
            .iter()
            .map(|c| c.id().to_string())
            .collect()
    }

    #[test]
    fn with_ai_on_the_menu_has_the_depth_map() {
        let mac = ids(Platform::MacOs);
        for id in AI_COMMANDS {
            assert!(mac.iter().any(|m| m == id), "{id} is missing with AI on");
        }
        assert_eq!(mac.len(), all_commands().len());
    }

    #[test]
    fn with_ai_off_the_ai_items_are_gone_and_every_other_item_stays() {
        let everything = ids(Platform::MacOs);
        for platform in [Platform::Windows, Platform::Linux] {
            let off = ids(platform);
            for id in AI_COMMANDS {
                assert!(!off.iter().any(|m| m == id), "{id} is on {platform:?}");
            }
            // The rest, in the same order.
            let expected: Vec<&String> = everything
                .iter()
                .filter(|id| !AI_COMMANDS.contains(&id.as_str()))
                .collect();
            assert_eq!(off.iter().collect::<Vec<_>>(), expected);
            assert!(off.iter().any(|id| id == "file-import"));
            assert!(off.iter().any(|id| id == "type-convert-outlines"));
        }
    }

    #[test]
    fn every_ai_command_is_a_command_oblique_has() {
        let everything = ids(Platform::MacOs);
        for id in AI_COMMANDS {
            assert!(everything.iter().any(|m| m == id), "{id} is not a command");
        }
    }
}
