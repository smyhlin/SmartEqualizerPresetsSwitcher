pub mod autoeq;
pub mod autorun;
pub mod commands;
#[cfg(target_os = "linux")]
pub mod linux_eq;
pub mod logging;
pub mod state;
pub mod tui;

mod desktop;
mod discover;
mod library;
mod response;
mod settings;

slint::include_modules!();

pub(crate) type State = std::sync::Arc<state::AppState>;

pub(crate) fn bind(ui: &MainWindow, state: &State) {
    use slint::ComponentHandle;

    #[cfg(not(target_os = "windows"))]
    ui.global::<Studio>().set_mono(
        if cfg!(target_os = "macos") {
            "Menlo"
        } else {
            "DejaVu Sans Mono"
        }
        .into(),
    );
    ui.global::<Analysis>()
        .on_plot(|text, width, height| response::plot(&text, width, height));
    library::bind(ui, state);
    discover::bind(ui, state);
    settings::bind(ui, state);
    refresh(ui, state);
}

pub(crate) fn refresh(ui: &MainWindow, state: &State) {
    match commands::load_presets(state) {
        Ok(snapshot) => {
            library::update(ui, &snapshot);
            settings::refresh(ui, state);
            desktop::update(&snapshot);
        }
        Err(error) => {
            logging::append_log_line("ERROR", format!("Cannot refresh presets: {error}"));
            ui.set_status(error.to_string().into());
        }
    }
}

pub fn log_process_error(message: impl AsRef<str>) {
    logging::append_log_line("ERROR", message);
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    // Even initialization can write presets.json and the live APO config. Redirect
    // repeat launches before touching either file, not merely before showing UI.
    if !desktop::claim_instance()? {
        return Ok(());
    }
    let state = State::new(state::AppState::initialize()?);
    desktop::run(state)?;
    Ok(())
}
