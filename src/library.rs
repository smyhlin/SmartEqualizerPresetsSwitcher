use std::{path::Path, thread};

use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::{
    commands,
    state::{extract_convolution_path, AppError, PresetLibrary},
    Library, LibraryAction, LibraryGroup, LibraryPreset, LibraryRow, MainWindow, State,
};

// The software renderer positions wrapped text with signed 16-bit physical
// coordinates. Keep oversized imports and pastes intact, outside TextEdit.
fn fits_editor(text: &str) -> bool {
    text.len() <= 16 * 1024
        && text
            .bytes()
            .filter(|&b| b == b'\n' || b == b'\r')
            .nth(300)
            .is_none()
}

pub(crate) fn bind(ui: &MainWindow, state: &State) {
    let view = ui.global::<Library>();
    view.on_fits_editor(|draft| fits_editor(&draft));
    let weak = ui.as_weak();
    view.on_search(move || {
        if let Some(ui) = weak.upgrade() {
            filter(&ui);
        }
    });
    let weak = ui.as_weak();
    view.on_edited(move || {
        if let Some(ui) = weak.upgrade() {
            update_wav(&ui);
        }
    });
    let weak = ui.as_weak();
    view.on_pick(move |group, name| {
        if let Some(ui) = weak.upgrade() {
            pick(&ui, group, &name);
        }
    });
    let (weak, backend) = (ui.as_weak(), state.clone());
    view.on_submit(move |group, creating, name, emoji| {
        if let Some(ui) = weak.upgrade() {
            submit(&ui, &backend, group, creating, name.trim(), emoji.trim());
        }
    });
    let (weak, backend) = (ui.as_weak(), state.clone());
    view.on_reorder(move |group, name, gap| {
        if let Some(ui) = weak.upgrade() {
            reorder(&ui, &backend, group, &name, gap);
        }
    });
    let (weak, backend) = (ui.as_weak(), state.clone());
    view.on_move_to(move |name, destination| {
        if let Some(ui) = weak.upgrade() {
            move_to(&ui, &backend, name.to_string(), destination.to_string());
        }
    });
    let (weak, backend) = (ui.as_weak(), state.clone());
    view.on_activate(move |name| {
        if let Some(ui) = weak.upgrade() {
            if pick(&ui, false, &name) {
                run(&ui, &backend, LibraryAction::Apply);
            }
        }
    });
    let (weak, backend) = (ui.as_weak(), state.clone());
    view.on_run(move |action| {
        if let Some(ui) = weak.upgrade() {
            run(&ui, &backend, action);
        }
    });
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(rows))
}

fn catalog(snapshot: &PresetLibrary) -> ModelRc<LibraryGroup> {
    let mut groups = Vec::with_capacity(snapshot.groups.len());
    for (position, group) in snapshot.groups.iter().enumerate() {
        let mut presets = Vec::with_capacity(group.presets.len());
        let mut playing = false;
        for (index, item) in group.presets.iter().enumerate() {
            let active = !snapshot.eq_disabled && group.active_preset.as_ref() == Some(&item.name);
            playing |= active;
            let wav = item.convolution.as_ref();
            let error = wav
                .and_then(|file| file.error.as_deref())
                .unwrap_or_default();
            let detail = if !error.is_empty() {
                "WAV unavailable"
            } else if active {
                "Active preset"
            } else if wav.is_some() {
                "Convolution"
            } else if item.content.trim().is_empty() {
                "Empty preset"
            } else {
                "Equalizer"
            };
            presets.push(LibraryPreset {
                row: LibraryRow {
                    name: item.name.as_str().into(),
                    detail: detail.into(),
                    emoji: SharedString::default(),
                    playing: active,
                    position: index as i32,
                },
                content: item.content.as_str().into(),
                wav: wav
                    .map(|file| file.wav_path.as_str())
                    .unwrap_or_default()
                    .into(),
                error: error.into(),
            });
        }
        let count = presets.len();
        groups.push(LibraryGroup {
            row: LibraryRow {
                name: group.name.as_str().into(),
                emoji: group.emoji.as_deref().unwrap_or_default().into(),
                detail: format!("{count} preset{}", if count == 1 { "" } else { "s" }).into(),
                playing,
                position: position as i32,
            },
            presets: model(presets),
        });
    }
    model(groups)
}

pub(crate) fn update(ui: &MainWindow, snapshot: &PresetLibrary) {
    let view = ui.global::<Library>();
    let groups = catalog(snapshot);
    let active = groups
        .iter()
        .find(|group| group.row.playing)
        .and_then(|group| {
            group
                .presets
                .iter()
                .find(|item| item.row.playing)
                .map(|item| format!("Active: {} / {}", group.row.name, item.row.name))
        });
    view.set_active_label(active.unwrap_or_else(|| "No active preset".into()).into());
    view.set_bypassed(snapshot.eq_disabled);
    view.set_config_path(snapshot.config_path.as_str().into());
    view.set_catalog(groups);
    // A tray refresh can race a rename/move. Let the worker commit the new
    // identity before resolving the selection against its refreshed snapshot.
    if !view.get_busy() {
        sync_selection(ui);
    }
}

fn selected_group(ui: &MainWindow) -> Option<LibraryGroup> {
    let view = ui.global::<Library>();
    let name = view.get_group();
    view.get_catalog()
        .iter()
        .find(|group| group.row.name == name)
}

fn sync_selection(ui: &MainWindow) {
    let view = ui.global::<Library>();
    let groups = view.get_catalog();
    let group = selected_group(ui)
        .or_else(|| groups.row_data(0))
        .unwrap_or_default();
    let previous = view.get_preset();
    let same_group = group.row.name == view.get_group();
    let item = group
        .presets
        .iter()
        .find(|item| same_group && item.row.name == previous)
        .or_else(|| group.presets.row_data(0))
        .unwrap_or_default();
    let preserve = same_group && previous == item.row.name && view.get_dirty();
    view.set_group(group.row.name.clone());
    view.set_emoji(group.row.emoji);
    view.set_preset(item.row.name);
    if !preserve {
        view.set_draft(item.content.clone());
    }
    view.set_saved(item.content);
    view.set_destinations(model(
        groups
            .iter()
            .map(|g| g.row.name)
            .filter(|name| *name != group.row.name)
            .collect(),
    ));
    update_wav(ui);
    filter(ui);
}

fn contains(text: &str, folded: &str) -> bool {
    if text.is_ascii() {
        return folded.is_empty()
            || text
                .as_bytes()
                .windows(folded.len())
                .any(|part| part.eq_ignore_ascii_case(folded.as_bytes()));
    }
    text.contains(folded) || text.to_lowercase().contains(folded)
}

fn matches_preset(item: &LibraryPreset, term: &str) -> bool {
    term.is_empty()
        || contains(&item.row.name, term)
        || contains(&item.content, term)
        || contains(&item.wav, term)
        || contains(&item.error, term)
}

fn filter(ui: &MainWindow) {
    let view = ui.global::<Library>();
    let group_term = view.get_group_query().trim().to_lowercase();
    let preset_term = view.get_preset_query().trim().to_lowercase();
    let selected = view.get_group();
    let preset = view.get_preset();
    let mut groups = Vec::new();
    let mut presets = Vec::new();
    let (mut group_index, mut preset_index) = (-1, -1);
    for group in view.get_catalog().iter() {
        let current = group.row.name == selected;
        if group_term.is_empty()
            || contains(&group.row.name, &group_term)
            || group
                .presets
                .iter()
                .any(|p| matches_preset(&p, &group_term))
        {
            if current {
                group_index = groups.len() as i32;
            }
            groups.push(group.row);
        }
        if current {
            for item in group
                .presets
                .iter()
                .filter(|p| matches_preset(p, &preset_term))
            {
                if item.row.name == preset {
                    preset_index = presets.len() as i32;
                }
                presets.push(item.row);
            }
        }
    }
    view.set_groups(model(groups));
    view.set_presets(model(presets));
    view.set_group_index(group_index);
    view.set_preset_index(preset_index);
}

fn update_wav(ui: &MainWindow) {
    let view = ui.global::<Library>();
    let path = extract_convolution_path(&view.get_draft()).unwrap_or_default();
    let error = if path.is_empty() {
        SharedString::default()
    } else {
        let preset = view.get_preset();
        selected_group(ui)
            .and_then(|group| {
                group
                    .presets
                    .iter()
                    .find(|p| p.row.name == preset && p.wav.as_str() == path)
            })
            .map(|item| item.error)
            .unwrap_or_default()
    };
    view.set_wav_path(path.into());
    view.set_wav_error(error);
}

// The backend moves managed WAVs along with the preset. Retarget only the
// original directive, never comments or a manually changed draft reference.
fn relocated_draft(draft: &str, before: &str, after: &str) -> Option<String> {
    let old = extract_convolution_path(before)?;
    let new = extract_convolution_path(after)?;
    if old == new || extract_convolution_path(draft)? != old {
        return None;
    }
    let mut offset = 0;
    for line in draft.split_inclusive('\n') {
        if extract_convolution_path(line).as_ref() == Some(&old) {
            let start = offset + line.find(&old)?;
            let mut updated = draft.to_owned();
            updated.replace_range(start..start + old.len(), &new);
            return Some(updated);
        }
        offset += line.len();
    }
    None
}

fn ask(title: &str, question: &str) -> bool {
    MessageDialog::new()
        .set_level(MessageLevel::Warning)
        .set_title(title)
        .set_description(question)
        .set_buttons(MessageButtons::YesNo)
        .show()
        == MessageDialogResult::Yes
}

// Approval alone must not change the editor: a picker or worker may still fail.
pub(crate) fn approve_discard(ui: &MainWindow) -> bool {
    let view = ui.global::<Library>();
    !view.get_busy()
        && (!view.get_dirty()
            || ask(
                "Unsaved edits",
                &format!("Discard unsaved changes to “{}”?", view.get_preset()),
            ))
}

pub(crate) fn discard_draft(ui: &MainWindow) {
    let view = ui.global::<Library>();
    if view.get_dirty() {
        view.set_draft(view.get_saved());
        update_wav(ui);
    }
}

pub(crate) fn select(ui: &MainWindow, group: &str, preset: &str) -> bool {
    let view = ui.global::<Library>();
    // The write may have succeeded but the refresh failed, or the item moved.
    if view.get_busy()
        || !view.get_catalog().iter().any(|entry| {
            entry.row.name == group
                && (preset.is_empty() || entry.presets.iter().any(|p| p.row.name == preset))
        })
    {
        return false;
    }
    discard_draft(ui);
    view.set_group_query(SharedString::default());
    view.set_preset_query(SharedString::default());
    view.set_group(group.into());
    view.set_preset(preset.into());
    sync_selection(ui);
    true
}

fn pick(ui: &MainWindow, group: bool, name: &str) -> bool {
    let view = ui.global::<Library>();
    let selected = if group {
        view.get_group()
    } else {
        view.get_preset()
    };
    if selected.as_str() == name {
        return !view.get_busy();
    }
    if !approve_discard(ui) {
        return false;
    }
    discard_draft(ui);
    if group {
        view.set_group(name.into());
        view.set_preset(SharedString::default());
        view.set_preset_query(SharedString::default());
    } else {
        view.set_preset(name.into());
    }
    sync_selection(ui);
    true
}

// Selection changes only commit on success. In particular a cancelled picker or a
// failed create must not discard a draft even after the user agreed to switch.
enum Change {
    Cancelled,
    Notice,
    Refresh,
    ReloadDraft,
    Select(String, String),
    Follow(String, String, Option<AppError>),
}

type ChangeResult = Result<Change, AppError>;

// Live-config writes happen after files have been moved. If that final step
// fails, follow the new identity only if the old one genuinely disappeared.
fn follow(
    state: &State,
    result: Result<(), AppError>,
    source: (&str, &str),
    group: String,
    preset: String,
) -> ChangeResult {
    if let Err(error) = result {
        let Ok(snapshot) = commands::load_presets(state) else {
            return Err(error);
        };
        let exists = |group: &str, name: &str| {
            snapshot.groups.iter().any(|g| {
                g.name == group && (name.is_empty() || g.presets.iter().any(|p| p.name == name))
            })
        };
        if exists(source.0, source.1) || !exists(&group, &preset) {
            return Err(error);
        }
        return Ok(Change::Follow(group, preset, Some(error)));
    }
    Ok(Change::Follow(group, preset, None))
}

fn perform(
    ui: &MainWindow,
    state: &State,
    message: impl Into<String>,
    job: impl FnOnce(&State) -> ChangeResult + Send + 'static,
) {
    let view = ui.global::<Library>();
    if view.get_busy() {
        return;
    }
    view.set_busy(true);
    let weak = ui.as_weak();
    let state = state.clone();
    let message = message.into();
    thread::spawn(move || {
        let result = job(&state);
        if let Err(error) = &result {
            crate::logging::append_log_line("ERROR", error.to_string());
        }
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let view = ui.global::<Library>();
            view.set_busy(false);
            match result {
                Ok(Change::Cancelled) => sync_selection(&ui),
                Ok(Change::Notice) => {
                    sync_selection(&ui);
                    ui.set_status(message.into());
                }
                Ok(Change::Select(group, preset)) => {
                    ui.set_status(message.into());
                    crate::refresh(&ui, &state);
                    select(&ui, &group, &preset);
                }
                Ok(change) => {
                    let previous = (matches!(&change, Change::Follow(..)) && view.get_dirty())
                        .then(|| view.get_saved());
                    let message = match &change {
                        Change::Follow(_, _, Some(error)) => {
                            crate::logging::append_log_line("ERROR", error.to_string());
                            error.to_string()
                        }
                        _ => message,
                    };
                    match change {
                        Change::Follow(group, preset, _) => {
                            view.set_group(group.into());
                            view.set_preset(preset.into());
                            view.set_group_query(SharedString::default());
                            view.set_preset_query(SharedString::default());
                        }
                        Change::ReloadDraft => view.set_saved(view.get_draft()),
                        _ => {}
                    }
                    ui.set_status(message.into());
                    crate::refresh(&ui, &state);
                    if let Some(before) = previous {
                        if let Some(draft) =
                            relocated_draft(&view.get_draft(), &before, &view.get_saved())
                        {
                            view.set_draft(draft.into());
                            update_wav(&ui);
                        }
                    }
                }
                Err(error) => {
                    // A multi-step action may have saved, imported some files or
                    // disabled EQ before a later step failed. Reconcile with disk.
                    ui.set_status(error.to_string().into());
                    crate::refresh(&ui, &state);
                }
            }
        });
    });
}

fn submit(ui: &MainWindow, state: &State, is_group: bool, creating: bool, name: &str, emoji: &str) {
    let view = ui.global::<Library>();
    if name.is_empty() {
        ui.set_status("Enter a name.".into());
        return;
    }
    if creating && !approve_discard(ui) {
        return;
    }
    let group = view.get_group().to_string();
    let preset = view.get_preset().to_string();
    let name = name.to_owned();
    let message = if creating {
        format!("Created {name}.")
    } else {
        format!("Updated {name}.")
    };
    if is_group {
        let update_emoji = if creating {
            !emoji.is_empty()
        } else {
            view.get_emoji().as_str() != emoji
        };
        if !creating && name == group && !update_emoji {
            return;
        }
        let emoji = (!emoji.is_empty()).then(|| emoji.to_owned());
        perform(ui, state, message, move |state| {
            let result = (|| {
                if creating {
                    commands::create_group(state, name.clone())?;
                } else if name != group {
                    commands::rename_group(state, group.clone(), name.clone())?;
                }
                if update_emoji {
                    commands::set_group_emoji(state, name.clone(), emoji)?;
                }
                Ok(())
            })();
            if creating {
                result?;
                Ok(Change::Select(name, String::new()))
            } else if name == group {
                result?;
                Ok(Change::Refresh)
            } else {
                follow(state, result, (&group, ""), name, preset)
            }
        });
    } else if creating {
        perform(ui, state, message, move |state| {
            commands::create_preset(state, group.clone(), name.clone(), None)?;
            Ok(Change::Select(group, name))
        });
    } else if preset != name {
        perform(ui, state, message, move |state| {
            let result =
                commands::rename_preset(state, group.clone(), preset.clone(), name.clone());
            follow(
                state,
                result.map(drop),
                (&group, &preset),
                group.clone(),
                name,
            )
        });
    }
}

// Drag hit testing yields a gap in the filtered, pre-removal list. Moving down
// inserts after the preceding visible row; moving up inserts before the next.
fn drop_position(rows: &ModelRc<LibraryRow>, name: &str, gap: i32) -> Option<(usize, usize)> {
    let gap = usize::try_from(gap).ok()?;
    let from = rows.iter().position(|row| row.name.as_str() == name)?;
    let to = if gap > from { gap - 1 } else { gap };
    if from == to {
        return None;
    }
    Some((
        rows.row_data(from)?.position as usize,
        rows.row_data(to)?.position as usize,
    ))
}

fn reorder(ui: &MainWindow, state: &State, is_group: bool, name: &str, gap: i32) {
    let view = ui.global::<Library>();
    let rows = if is_group {
        view.get_groups()
    } else {
        view.get_presets()
    };
    let Some((from, to)) = drop_position(&rows, name, gap) else {
        return;
    };
    let message = format!("Reordered {name}.");
    if is_group {
        let mut order: Vec<_> = view
            .get_catalog()
            .iter()
            .map(|g| g.row.name.to_string())
            .collect();
        let moved = order.remove(from);
        order.insert(to, moved);
        perform(ui, state, message, move |state| {
            commands::reorder_groups(state, order)?;
            Ok(Change::Refresh)
        });
    } else {
        let group = view.get_group().to_string();
        let name = name.to_owned();
        perform(ui, state, message, move |state| {
            commands::move_preset(state, group.clone(), group, name, Some(to))?;
            Ok(Change::Refresh)
        });
    }
}

fn move_to(ui: &MainWindow, state: &State, name: String, target: String) {
    let view = ui.global::<Library>();
    let source = view.get_group().to_string();
    if source == target {
        return;
    }
    let follow = view.get_preset().as_str() == name;
    perform(
        ui,
        state,
        format!("Moved {name} to {target}."),
        move |state| {
            let result =
                commands::move_preset(state, source.clone(), target.clone(), name.clone(), None);
            if follow {
                self::follow(
                    state,
                    result.map(drop),
                    (&source, &name),
                    target,
                    name.clone(),
                )
            } else {
                result?;
                Ok(Change::Refresh)
            }
        },
    );
}

fn run(ui: &MainWindow, state: &State, action: LibraryAction) {
    let view = ui.global::<Library>();
    if view.get_busy() {
        return;
    }
    let group = view.get_group().to_string();
    let name = view.get_preset().to_string();
    match action {
        LibraryAction::Revert => {
            if approve_discard(ui) {
                discard_draft(ui);
                ui.set_status("Reverted to saved text.".into());
            }
        }
        LibraryAction::DeleteGroup | LibraryAction::DeletePreset => {
            let all = action == LibraryAction::DeleteGroup;
            let what = if all {
                format!("group “{group}” and all its presets")
            } else {
                format!("preset “{name}”")
            };
            let warning = if view.get_dirty() {
                " Unsaved changes will be lost."
            } else {
                ""
            };
            if ask(
                "Confirm deletion",
                &format!("Permanently delete {what}?{warning}"),
            ) {
                perform(ui, state, format!("Deleted {what}."), move |state| {
                    if all {
                        commands::delete_group(state, group)?;
                    } else {
                        commands::delete_preset(state, group, name)?;
                    }
                    Ok(Change::Refresh)
                });
            }
        }
        LibraryAction::ImportFiles => {
            perform(ui, state, "Imported preset files.", move |state| {
                let Some(paths) = FileDialog::new()
                    .add_filter("EQ presets and WAV files", &["txt", "wav"])
                    .pick_files()
                    .filter(|files| !files.is_empty())
                else {
                    return Ok(Change::Cancelled);
                };
                let paths = paths
                    .into_iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                let target = if group.is_empty() {
                    let imported = String::from("Imported");
                    commands::create_group(state, imported.clone())?;
                    imported
                } else {
                    group
                };
                commands::import_presets(state, target, paths)?;
                Ok(Change::Refresh)
            });
        }
        LibraryAction::ExportFile => {
            let draft = view.get_dirty().then(|| view.get_draft().to_string());
            perform(ui, state, format!("Exported {name}."), move |state| {
                let Some(path) = FileDialog::new()
                    .set_file_name(format!("{name}.txt"))
                    .add_filter("EQ preset", &["txt"])
                    .save_file()
                else {
                    return Ok(Change::Cancelled);
                };
                if let Some(content) = draft {
                    crate::state::write_text_file_atomically(&path, &content)?;
                } else {
                    commands::export_preset(
                        state,
                        group,
                        name,
                        path.to_string_lossy().into_owned(),
                    )?;
                }
                Ok(Change::Notice)
            });
        }
        LibraryAction::Save | LibraryAction::Apply => {
            let apply = action == LibraryAction::Apply;
            let draft = view.get_dirty().then(|| view.get_draft().to_string());
            let message = if apply {
                format!("Applied {name}.")
            } else {
                format!("Saved {name}.")
            };
            perform(ui, state, message, move |state| {
                if let Some(content) = draft {
                    commands::save_preset(state, group.clone(), name.clone(), content)?;
                }
                if apply {
                    commands::apply_preset(state, group, name)?;
                }
                Ok(Change::ReloadDraft)
            });
        }
        LibraryAction::Bypass => {
            perform(
                ui,
                state,
                "EQ bypassed. Apply a preset to enable it again.",
                move |state| {
                    commands::disable_eq(state)?;
                    Ok(Change::Refresh)
                },
            );
        }
        LibraryAction::AttachWav | LibraryAction::RemoveWav => {
            let attach = action == LibraryAction::AttachWav;
            let content = view.get_draft().to_string();
            let message = if attach {
                "Saved preset with convolution WAV."
            } else {
                "Saved preset without convolution."
            };
            perform(ui, state, message, move |state| {
                if attach {
                    let Some(path) = FileDialog::new()
                        .add_filter("Convolution WAV", &["wav"])
                        .pick_file()
                    else {
                        return Ok(Change::Cancelled);
                    };
                    commands::attach_convolution_wav(
                        state,
                        group,
                        name,
                        content,
                        path.to_string_lossy().into_owned(),
                    )?;
                } else {
                    commands::remove_convolution_wav(state, group, name, content)?;
                }
                Ok(Change::ReloadDraft)
            });
        }
        LibraryAction::RevealWav => {
            let path =
                Path::new(view.get_config_path().as_str()).join(view.get_wav_path().as_str());
            perform(
                ui,
                state,
                format!("Convolution: {}", path.display()),
                move |_| {
                    commands::reveal_path_in_explorer(path.to_string_lossy().into_owned())?;
                    Ok(Change::Notice)
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaps_resolve_against_unfiltered_positions_after_removal() {
        let rows = model(
            [("A", 0), ("C", 2), ("F", 5)]
                .into_iter()
                .map(|(name, position)| LibraryRow {
                    name: name.into(),
                    position,
                    ..Default::default()
                })
                .collect(),
        );
        assert_eq!(drop_position(&rows, "A", 2), Some((0, 2)));
        assert_eq!(drop_position(&rows, "A", 3), Some((0, 5)));
        assert_eq!(drop_position(&rows, "F", 1), Some((5, 2)));
        assert_eq!(drop_position(&rows, "C", 1), None);
        assert_eq!(drop_position(&rows, "C", 2), None);
    }

    #[test]
    fn moving_a_dirty_preset_retargets_only_its_managed_directive() {
        let before = "Convolution: \"old.wav\"";
        let after = "Convolution: \"renamed.wav\"";
        let draft = "# old.wav\r\nPreamp: -5 dB\r\n  Convolution: \"old.wav\"\r\n";
        assert_eq!(
            relocated_draft(draft, before, after).as_deref(),
            Some("# old.wav\r\nPreamp: -5 dB\r\n  Convolution: \"renamed.wav\"\r\n")
        );
        assert_eq!(relocated_draft("Convolution: new.wav", before, after), None);
        assert_eq!(relocated_draft("Preamp: -5 dB", before, after), None);
    }

    #[test]
    fn search_includes_convolution_errors_and_content() {
        let preset = LibraryPreset {
            content: "Preamp: -3 dB".into(),
            wav: "Salle Écho.wav".into(),
            error: "File unavailable".into(),
            ..Default::default()
        };
        assert!(matches_preset(&preset, "preamp"));
        assert!(matches_preset(&preset, "écho"));
        assert!(matches_preset(&preset, "unavailable"));
        assert!(!matches_preset(&preset, "headphones"));
    }
}
