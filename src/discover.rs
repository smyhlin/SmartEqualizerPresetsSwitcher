use std::{fmt::Write, thread, time::Duration};

use slint::{ComponentHandle, ModelRc, SharedString, Timer, VecModel, Weak};

use crate::{
    autoeq::{
        self, AutoEqIndexEntry, AutoEqPresetKind, AutoEqPresetVariant, AutoEqProgressPayload,
        AutoEqProgressPhase, AutoEqProgressSource,
    },
    library,
    state::{extract_convolution_path, sanitize_import_name, AppError},
    Discover, DiscoveryRow, Library, MainWindow, State,
};

const RESULT_LIMIT: usize = 200;

pub(crate) fn bind(ui: &MainWindow, state: &State) {
    let view = ui.global::<Discover>();
    let weak = ui.as_weak();
    view.on_reload(move || {
        if let Some(ui) = weak.upgrade() {
            load_index(&ui, true);
        }
    });
    let weak = ui.as_weak();
    view.on_preview(move |row| {
        if let Some(ui) = weak.upgrade() {
            request_preview(&ui, row);
        }
    });
    let weak = ui.as_weak();
    view.on_copied(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_status("Copied AutoEQ preset to clipboard.".into());
        }
    });
    let weak = ui.as_weak();
    view.on_download(move || {
        if let Some(ui) = weak.upgrade() {
            download(&ui);
        }
    });
    let weak = ui.as_weak();
    let state = state.clone();
    view.on_import_preset(move || {
        if let Some(ui) = weak.upgrade() {
            import(&ui, &state);
        }
    });

    // Defer until the shell has done its initial library refresh.
    let weak = ui.as_weak();
    Timer::single_shot(Duration::ZERO, move || {
        if let Some(ui) = weak.upgrade() {
            load_index(&ui, false);
        }
    });
}

fn progress(weak: &Weak<MainWindow>, generation: Option<i32>, event: AutoEqProgressPayload) {
    let _ = weak.upgrade_in_event_loop(move |ui| {
        let view = ui.global::<Discover>();
        let origin = match event.source {
            Some(AutoEqProgressSource::Cache) => "Cache",
            Some(AutoEqProgressSource::Network) => "Network",
            Some(AutoEqProgressSource::StaleCache) => "Stale cache",
            None => "",
        };
        if let Some(generation) = generation {
            if view.get_generation() == generation && view.get_preview_loading() {
                match event.phase {
                    AutoEqProgressPhase::VariantUnavailable(kind) => {
                        match kind {
                            AutoEqPresetKind::Parametric => view.set_parametric_unavailable(true),
                            AutoEqPresetKind::Graphic => view.set_graphic_unavailable(true),
                        }
                        // Don't flash an error-like message before a successful Auto fallback.
                        return;
                    }
                    AutoEqProgressPhase::DownloadArchive => {
                        view.set_parametric_unavailable(false);
                        view.set_graphic_unavailable(false);
                    }
                    _ => {}
                }
                view.set_preview_message(event.message.into());
                view.set_preview_origin(origin.into());
            }
        } else if view.get_index_loading() {
            view.set_index_message(event.message.into());
            view.set_index_origin(origin.into());
        }
    });
}

struct SearchEntry {
    name: String,
    source: String,
    folded_name: String,
    folded_source: String,
}

impl From<AutoEqIndexEntry> for SearchEntry {
    fn from(entry: AutoEqIndexEntry) -> Self {
        Self {
            folded_name: entry.n.to_lowercase(),
            folded_source: entry.s.to_lowercase(),
            name: entry.n,
            source: entry.s,
        }
    }
}

fn search(index: &[SearchEntry], query: &str) -> (Vec<DiscoveryRow>, usize) {
    let term = query.trim().to_lowercase();
    let mut matches = index.iter().filter(|entry| {
        term.is_empty() || entry.folded_name.contains(&term) || entry.folded_source.contains(&term)
    });
    let rows: Vec<_> = matches
        .by_ref()
        .take(RESULT_LIMIT)
        .map(|entry| DiscoveryRow {
            name: entry.name.as_str().into(),
            source: entry.source.as_str().into(),
        })
        .collect();
    let count = if term.is_empty() {
        index.len()
    } else {
        rows.len() + matches.count()
    };
    (rows, count)
}

fn install_index(ui: &MainWindow, index: Vec<SearchEntry>) {
    let view = ui.global::<Discover>();
    let weak = ui.as_weak();
    // Replacing the callback drops the previous index; a failed refresh keeps it usable.
    view.on_filter(move |query| {
        let Some(ui) = weak.upgrade() else { return };
        let view = ui.global::<Discover>();
        let (rows, count) = search(&index, query.as_str());
        let selected = view.get_selection();
        let active = rows.iter().position(|row| *row == selected);
        view.set_active_row(active.map_or(-1, |index| index as i32));
        view.set_list_y(0.0);
        view.set_match_count(count as i32);
        view.set_results(ModelRc::new(VecModel::from(rows)));
    });
    view.invoke_filter(view.get_query());
}

fn load_index(ui: &MainWindow, force: bool) {
    let view = ui.global::<Discover>();
    if view.get_index_loading() {
        return;
    }
    view.set_index_loading(true);
    view.set_index_error(false);
    view.set_index_origin(SharedString::default());
    view.set_index_message("Preparing AutoEQ index…".into());
    let weak = ui.as_weak();
    thread::spawn(move || {
        let result = autoeq::load_index(&|event| progress(&weak, None, event), force)
            .map(|entries| entries.into_iter().map(SearchEntry::from).collect());
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let view = ui.global::<Discover>();
            view.set_index_loading(false);
            match result {
                Ok(index) => install_index(&ui, index),
                Err(error) => {
                    view.set_index_error(true);
                    view.set_index_message(error.to_string().into());
                }
            }
        });
    });
}

fn request_preview(ui: &MainWindow, row: DiscoveryRow) {
    let view = ui.global::<Discover>();
    view.set_generation(view.get_generation().wrapping_add(1));
    // Keep a known absence when switching to the other format on the same entry.
    let changed = row != view.get_selection();
    if changed || view.get_variant() != 2 {
        view.set_parametric_unavailable(false);
    }
    if changed || view.get_variant() != 1 {
        view.set_graphic_unavailable(false);
    }
    view.set_selection(row);
    view.set_content(SharedString::default());
    view.set_summary(SharedString::default());
    view.set_preset_name(SharedString::default());
    view.set_preview_error(false);
    view.set_preview_origin(SharedString::default());
    view.set_preview_message("Preparing AutoEQ preset…".into());
    // One archive writer at a time. While busy, retain only the latest requested row/variant.
    if !view.get_preview_loading() {
        load_preview(ui);
    }
}

fn load_preview(ui: &MainWindow) {
    let view = ui.global::<Discover>();
    view.set_preview_loading(true);
    let generation = view.get_generation();
    let row = view.get_selection();
    let name = row.name.to_string();
    let source = row.source.to_string();
    let variant = match view.get_variant() {
        1 => AutoEqPresetVariant::Parametric,
        2 => AutoEqPresetVariant::Graphic,
        _ => AutoEqPresetVariant::Auto,
    };
    let weak = ui.as_weak();
    thread::spawn(move || {
        let result = autoeq::get_preset_variant(
            &|event| progress(&weak, Some(generation), event),
            &name,
            &source,
            variant,
        )
        .and_then(|content| {
            if content.trim().is_empty() {
                return Err(AppError::Message("This AutoEQ preset is empty.".into()));
            }
            let (kind, summary) = analyze(&content);
            let base = sanitize_import_name(&format!("{name} ({source}) {kind}"));
            Ok((content, summary, base))
        });
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let view = ui.global::<Discover>();
            if generation != view.get_generation() {
                load_preview(&ui);
                return;
            }
            view.set_preview_loading(false);
            match result {
                Ok((content, summary, base)) => {
                    view.set_summary(summary.into());
                    view.set_preset_name(base.into());
                    view.set_content(content.into());
                }
                Err(error) => {
                    view.set_preview_error(true);
                    view.set_preview_message(error.to_string().into());
                }
            }
        });
    });
}

fn analyze(content: &str) -> (&'static str, String) {
    let mut graphic = false;
    let mut filters = 0;
    let mut tags = [
        ("Preamp", false),
        ("Include", false),
        ("Device", false),
        ("Channel", false),
    ];
    for line in content.lines() {
        let Some((key, _)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        if key.eq_ignore_ascii_case("GraphicEQ") {
            graphic = true;
        } else if let Some((prefix, number)) = key.split_once(char::is_whitespace) {
            if prefix.eq_ignore_ascii_case("Filter")
                && number.trim().bytes().all(|c| c.is_ascii_digit())
            {
                filters += 1;
            }
        } else if let Some((_, present)) = tags
            .iter_mut()
            .find(|(tag, _)| key.eq_ignore_ascii_case(tag))
        {
            *present = true;
        }
    }
    let convolution = extract_convolution_path(content).is_some();
    let kind = if graphic {
        "GraphicEQ"
    } else if filters > 0 {
        "ParametricEQ"
    } else if convolution {
        "Convolution"
    } else if tags[1..].iter().any(|(_, present)| *present) {
        "Config"
    } else {
        "AutoEQ"
    };
    let mut summary = kind.to_owned();
    if filters > 0 {
        write!(
            summary,
            "  ·  {filters} filter{}",
            if filters == 1 { "" } else { "s" }
        )
        .expect("writing into a String cannot fail");
    }
    for (tag, present) in tags {
        if present {
            summary.push_str("  ·  ");
            summary.push_str(tag);
        }
    }
    if convolution && kind != "Convolution" {
        summary.push_str("  ·  Convolution");
    }
    (kind, summary)
}

fn download(ui: &MainWindow) {
    let view = ui.global::<Discover>();
    if !view.get_ready() || view.get_saving() {
        return;
    }
    view.set_saving(true);
    let file_name = format!("{}.txt", view.get_preset_name());
    let content = view.get_content().to_string();
    let weak = ui.as_weak();
    thread::spawn(move || {
        let status = rfd::FileDialog::new()
            .set_title("Save AutoEQ preset")
            .add_filter("Equalizer preset", &["txt"])
            .set_file_name(file_name)
            .save_file()
            .map(|path| match std::fs::write(&path, content) {
                Ok(()) => format!("Saved {}", path.display()),
                Err(error) => format!("Could not save {}: {error}", path.display()),
            });
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.global::<Discover>().set_saving(false);
            if let Some(status) = status {
                ui.set_status(status.into());
            }
        });
    });
}

fn unique_name<'a>(base: &str, existing: impl Iterator<Item = &'a str> + Clone) -> String {
    let taken = |candidate: &str| {
        existing
            .clone()
            .any(|name| name.eq_ignore_ascii_case(candidate))
    };
    let mut name = base.to_owned();
    let mut suffix = 2;
    while taken(&name) {
        name = format!("{base} {suffix}");
        suffix += 1;
    }
    name
}

fn create_import(
    state: &State,
    mut group: String,
    mut name: String,
    content: String,
) -> Result<(String, String), AppError> {
    // Resolve collisions and create the group/preset under the same library lock.
    let mut library = state.lock()?;
    let snapshot = library.snapshot()?;
    if group.is_empty() {
        group = unique_name("Imported", snapshot.groups.iter().map(|g| g.name.as_str()));
        library.create_group(&group)?;
    } else {
        let target = snapshot
            .groups
            .iter()
            .find(|g| g.name == group)
            .ok_or_else(|| AppError::GroupNotFound(group.clone()))?;
        name = unique_name(&name, target.presets.iter().map(|p| p.name.as_str()));
    }
    library.create_preset(&group, &name, Some(content))?;
    Ok((group, name))
}

fn import(ui: &MainWindow, state: &State) {
    let view = ui.global::<Discover>();
    if !view.get_ready() || view.get_importing() || !library::approve_discard(ui) {
        return;
    }
    view.set_importing(true);
    let generation = view.get_generation();
    let editor = ui.global::<Library>();
    let approved_group = editor.get_group();
    let approved_preset = editor.get_preset();
    let approved_draft = editor.get_draft();
    let name = view.get_preset_name().to_string();
    let content = view.get_content().to_string();
    let weak = ui.as_weak();
    let state = state.clone();
    thread::spawn(move || {
        let result = create_import(&state, approved_group.to_string(), name, content);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let view = ui.global::<Discover>();
            view.set_importing(false);
            match &result {
                Ok((group, name)) => ui.set_status(format!("Imported {name} into {group}.").into()),
                Err(error) => ui.set_status(format!("AutoEQ import failed: {error}").into()),
            }
            // Check approval before refresh can auto-select the first imported preset.
            let editor = ui.global::<Library>();
            let follow = ui.get_page() == 1
                && view.get_generation() == generation
                && editor.get_group() == approved_group
                && editor.get_preset() == approved_preset
                && editor.get_draft() == approved_draft;
            // The group can already exist even if writing its first preset failed.
            crate::refresh(&ui, &state);
            if let Ok((group, name)) = result {
                if follow && library::select(&ui, &group, &name) {
                    ui.set_page(0);
                }
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_the_whole_index_before_capping_results() {
        let entries: Vec<_> = (0..=RESULT_LIMIT)
            .map(|i| {
                SearchEntry::from(AutoEqIndexEntry {
                    n: format!("Model {i}"),
                    s: if i == RESULT_LIMIT {
                        "MÉASURED"
                    } else {
                        "Other"
                    }
                    .into(),
                    i: i as u32,
                    r: 0,
                })
            })
            .collect();
        let (rows, count) = search(&entries, "MODEL");
        assert_eq!((rows.len(), count), (RESULT_LIMIT, RESULT_LIMIT + 1));
        let (rows, count) = search(&entries, "  méasured  ");
        assert_eq!(count, 1);
        assert_eq!(rows[0].name.as_str(), format!("Model {RESULT_LIMIT}"));
    }

    #[test]
    fn labels_auto_target_by_actual_content_and_ignores_comments() {
        let (kind, summary) = analyze("# GraphicEQ: 1 0\r\n preamp : -4 dB\r\nfilter  2: ON PK\nFilter X: ignored\nInclude: eq.txt\nConvolution: \"room.wav\"");
        assert_eq!(kind, "ParametricEQ");
        assert_eq!(
            summary,
            "ParametricEQ  ·  1 filter  ·  Preamp  ·  Include  ·  Convolution"
        );
        assert_eq!(analyze("Filter 1: ON PK\nGRAPHICEQ: 20 0").0, "GraphicEQ");
    }

    #[test]
    fn imports_fill_first_unused_suffix_without_overwriting_case_variants() {
        let existing = ["imported", "Imported 2", "Imported 4"];
        assert_eq!(unique_name("Imported", existing.into_iter()), "Imported 3");
    }
}
