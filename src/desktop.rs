use crate::{commands, library, logging::append_log_line, state::PresetLibrary, MainWindow, State};
use interprocess::local_socket::{
    prelude::*, GenericNamespaced, Listener, ListenerOptions, Stream,
};
use slint::{winit_030::WinitWindowAccessor, CloseRequestResponse, ComponentHandle};
use std::{
    cell::{Cell, OnceCell, RefCell},
    error::Error,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Read, Write},
    sync::mpsc,
    thread,
    time::Duration,
};

const TITLE: &str = "SmartEQPresetSwitcher";

// Match the desktop file and hicolor assets installed by scripts/build-linux.sh.
#[cfg(target_os = "linux")]
pub(crate) const APP_ID: &str = "com.myhli.smarteqpresetswitcher";
#[cfg(target_os = "linux")]
pub(crate) const ICON_NAME: &str = "com.myhli.smarteqpresetswitcher.studio";

struct Desktop {
    ui: slint::Weak<MainWindow>,
    tray: RefCell<Option<Box<dyn Tray>>>,
    tray_ready: Cell<bool>,
    jobs: mpsc::Sender<Job>,
}

thread_local! {
    static LISTENER: Cell<Option<Listener>> = const { Cell::new(None) };
    static DESKTOP: OnceCell<Desktop> = const { OnceCell::new() };
}

// Binding the namespace is the election. Linux abstract sockets and Windows first-pipe
// instances disappear with the owner, including after an unclean shutdown.
pub(crate) fn claim_instance() -> io::Result<bool> {
    let mut hash = DefaultHasher::new();
    dirs::config_dir().hash(&mut hash);
    let name = format!("{TITLE}-{:016x}", hash.finish()).to_ns_name::<GenericNamespaced>()?;
    match ListenerOptions::new().name(name.clone()).create_sync() {
        Ok(listener) => {
            LISTENER.set(Some(listener));
            Ok(true)
        }
        Err(bind_error) => {
            // Keep the client open until accept(), including when the first process is
            // still starting. Windows named pipes do not support read timeouts.
            let (tx, rx) = mpsc::channel();
            thread::Builder::new().spawn(move || {
                let ack = Stream::connect(name).and_then(|mut stream| stream.read_exact(&mut [0]));
                let _ = tx.send(ack);
            })?;
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Ok(())) => Ok(false),
                Ok(Err(error)) => Err(io::Error::new(bind_error.kind(), format!(
                    "Cannot claim the desktop ({bind_error}) or activate the running instance ({error})"
                ))),
                Err(_) => Err(io::Error::new(io::ErrorKind::TimedOut, "The running instance did not respond")),
            }
        }
    }
}

fn listen() -> io::Result<()> {
    let listener = LISTENER.take().expect("desktop instance was not claimed");
    thread::Builder::new()
        .name("activation".into())
        .spawn(move || {
            for connection in listener.incoming() {
                match connection {
                    Ok(mut client) => {
                        post(Action::Show);
                        let _ = client.write_all(&[1]);
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => {
                        append_log_line("ERROR", format!("Activation listener stopped: {error}"));
                        post(Action::Show);
                        break;
                    }
                }
            }
        })?;
    Ok(())
}

fn tray_mode(args: impl IntoIterator<Item = impl AsRef<str>>) -> bool {
    args.into_iter()
        .fold(false, |mode, arg| match arg.as_ref() {
            "--gui" => false,
            "--tray" | "--minimized" | "--background" => true,
            _ => mode,
        })
}

fn tray_enabled() -> bool {
    !std::env::var("SMART_EQ_DISABLE_TRAY").is_ok_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

pub(crate) fn run(state: State) -> Result<(), Box<dyn Error>> {
    #[cfg(target_os = "linux")]
    {
        use slint::winit_030::winit::platform::{
            wayland::WindowAttributesExtWayland, x11::WindowAttributesExtX11,
        };

        slint::BackendSelector::new()
            .backend_name("winit".into())
            .with_winit_window_attributes_hook(|attributes| {
                let attributes = WindowAttributesExtWayland::with_name(attributes, APP_ID, APP_ID);
                WindowAttributesExtX11::with_name(attributes, APP_ID, APP_ID)
            })
            .select()?;
    }
    let ui = MainWindow::new()?;
    #[cfg(target_os = "windows")]
    fit_first_window(&ui);
    let (jobs, receiver) = mpsc::channel();
    let desktop = Desktop {
        ui: ui.as_weak(),
        tray: RefCell::new(None),
        tray_ready: Cell::new(false),
        jobs,
    };
    DESKTOP.with(|slot| slot.set(desktop).map_err(|_| "Desktop already initialized"))?;
    listen()?;

    let mut background = tray_mode(std::env::args().skip(1));
    if tray_enabled() {
        let worker_state = state.clone();
        let tray = thread::Builder::new()
            .name("tray-actions".into())
            .spawn(move || {
                for job in receiver {
                    perform(&worker_state, job);
                }
            })
            .map_err(Box::<dyn Error>::from)
            .and_then(|_| start_tray());
        match tray {
            Ok(tray) => with_desktop(|desktop| *desktop.tray.borrow_mut() = Some(tray)),
            Err(error) => {
                background = false;
                warn(&ui, format!("System tray unavailable: {error}"));
            }
        }
    } else {
        background = false;
        append_log_line("INFO", "System tray disabled by SMART_EQ_DISABLE_TRAY.");
    }

    ui.window().on_close_requested(|| {
        let mut response = CloseRequestResponse::KeepWindowShown;
        with_desktop(|desktop| {
            if desktop.tray_ready.get() {
                response = CloseRequestResponse::HideWindow;
            } else if let Some(ui) = desktop.ui.upgrade() {
                exit(&ui);
            }
        });
        response
    });
    crate::bind(&ui, &state);
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    let _hotkey = register_hotkey().map_err(|error| {
        warn(&ui, format!("Ctrl+Alt+E unavailable: {error}"));
    });
    if background {
        // A slow or non-responsive status notifier must not strand a hidden app.
        slint::Timer::single_shot(Duration::from_secs(5), || {
            with_desktop(|desktop| {
                if !desktop.tray_ready.get() {
                    if let Some(ui) = desktop.ui.upgrade() {
                        show(&ui);
                    }
                }
            });
        });
    } else {
        ui.show()?;
    }
    let result = slint::run_event_loop_until_quit();
    with_desktop(|desktop| drop(desktop.tray.take()));
    result?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn fit_first_window(ui: &MainWindow) {
    use slint::winit_030::{
        winit::{dpi::PhysicalPosition, event::WindowEvent},
        EventResult,
    };

    // A tray-first launch may start at winit's 800x600 rather than Slint's
    // preferred size. Fit once on first activation and respect later resizes.
    let preferred = slint::LogicalSize::new(ui.get_launch_width(), ui.get_launch_height());
    let mut first = true;
    ui.window().on_winit_window_event(move |window, event| {
        if first && matches!(event, WindowEvent::RedrawRequested) && window.is_visible() {
            first = false;
            let needs_fit = window.with_winit_window(|native| {
                native.current_monitor().is_some_and(|monitor| {
                    let screen = monitor.size();
                    let frame = native.outer_size();
                    let client = native.inner_size();
                    let scale = native.scale_factor();
                    let size = preferred.to_physical(scale as f32);
                    let width = size.width + frame.width.saturating_sub(client.width);
                    let height = size.height + frame.height.saturating_sub(client.height);
                    // Leave clearance for the Windows taskbar and non-client borders.
                    let margin = (scale * 80.0).ceil() as u32;
                    if width + margin > screen.width || height + margin > screen.height {
                        return true;
                    }
                    if client.width != size.width || client.height != size.height {
                        window.set_size(size);
                    }
                    let origin = monitor.position();
                    native.set_outer_position(PhysicalPosition::new(
                        origin.x + ((screen.width - width) / 2) as i32,
                        origin.y + ((screen.height - height) / 2) as i32,
                    ));
                    false
                })
            });
            if needs_fit == Some(true) {
                window.set_maximized(true);
            }
        }
        EventResult::Propagate
    });
}

fn with_desktop(f: impl FnOnce(&Desktop)) {
    DESKTOP.with(|slot| {
        if let Some(desktop) = slot.get() {
            f(desktop);
        }
    });
}

fn on_ui(f: impl FnOnce(&Desktop, &MainWindow) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        with_desktop(|desktop| {
            if let Some(ui) = desktop.ui.upgrade() {
                f(desktop, &ui);
            }
        });
    });
}

fn warn(ui: &MainWindow, message: String) {
    append_log_line("WARN", &message);
    ui.set_status(message.into());
}

fn show(ui: &MainWindow) {
    if let Err(error) = ui.show() {
        warn(ui, format!("Cannot show the window: {error}"));
        return;
    }
    ui.window().set_minimized(false);
    // Wayland may decline focus stealing; visibility does not depend on focus.
    let _ = ui
        .window()
        .with_winit_window(|window| window.focus_window());
}

fn exit(ui: &MainWindow) {
    if library::approve_discard(ui) {
        if let Err(error) = slint::quit_event_loop() {
            warn(ui, format!("Cannot quit: {error}"));
        }
    } else {
        show(ui);
    }
}

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
fn register_hotkey() -> Result<global_hotkey::GlobalHotKeyManager, Box<dyn Error>> {
    use global_hotkey::{
        hotkey::{Code, HotKey, Modifiers},
        GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
    };
    #[cfg(target_os = "linux")]
    if std::env::var_os("DISPLAY").is_none_or(|display| display.is_empty()) {
        return Err("global shortcuts require X11 or XWayland".into());
    }
    let manager = GlobalHotKeyManager::new()?;
    let key = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyE);
    manager.register(key)?;
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        if event.id() == key.id() && event.state() == HotKeyState::Pressed {
            post(Action::Toggle);
        }
    }));
    Ok(manager)
}

#[derive(Clone)]
enum Action {
    Show,
    Toggle,
    Manage,
    About,
    Exit,
    Run(Job),
}

#[derive(Clone)]
enum Job {
    Apply(String, String),
    Bypass,
    Autorun,
}

fn post(action: Action) {
    on_ui(move |desktop, ui| dispatch(desktop, ui, action));
}

fn dispatch(desktop: &Desktop, ui: &MainWindow, action: Action) {
    match action {
        Action::Show => show(ui),
        Action::Toggle if ui.window().is_visible() && !ui.window().is_minimized() => {
            if desktop.tray_ready.get() {
                if let Err(error) = ui.hide() {
                    warn(ui, format!("Cannot hide the window: {error}"));
                }
            } else {
                ui.window().set_minimized(true);
            }
        }
        Action::Toggle => show(ui),
        Action::Manage | Action::About => {
            ui.set_page(if matches!(action, Action::About) {
                3
            } else {
                0
            });
            show(ui);
        }
        Action::Exit => exit(ui),
        Action::Run(job) => {
            if desktop.jobs.send(job).is_err() {
                warn(
                    ui,
                    "Tray actions are unavailable. Use the preset library instead.".into(),
                );
                show(ui);
            }
        }
    }
}

// Serialize tray actions so repeated selections cannot interleave service restarts.
fn perform(state: &State, job: Job) {
    let result = match job {
        Job::Apply(group, name) => {
            commands::apply_preset(state, group, name).map(|_| "Preset applied.")
        }
        Job::Bypass => commands::disable_eq(state).map(|_| "EQ bypassed."),
        Job::Autorun => commands::get_autorun_enabled()
            .and_then(|enabled| commands::set_autorun_enabled(!enabled))
            .map(|enabled| {
                if enabled {
                    "Startup enabled."
                } else {
                    "Startup disabled."
                }
            }),
    };
    let state = state.clone();
    on_ui(move |_, ui| {
        // Even a failed operation can have changed persistent state or toggled a native checkmark.
        if let Ok(message) = &result {
            ui.set_status((*message).into());
        }
        crate::refresh(ui, &state);
        if let Err(error) = result {
            warn(ui, format!("Tray action failed: {error}"));
            show(ui);
        }
    });
}

// Only labels and stable names cross the tray boundary, never preset or WAV contents.
enum Entry {
    Branch(String, Vec<Entry>),
    Label(String),
    Preset {
        group: String,
        name: String,
        checked: bool,
    },
    Command(&'static str, Action),
    Autorun,
    Separator,
}

fn menu(snapshot: &PresetLibrary) -> Vec<Entry> {
    let mut groups = Vec::with_capacity(snapshot.groups.len() + 1);
    let active = snapshot
        .groups
        .iter()
        .find_map(|group| group.active_preset.as_deref());
    groups.push(Entry::Label(if snapshot.groups.is_empty() {
        "No presets available".into()
    } else if snapshot.eq_disabled {
        "EQ: Bypassed".into()
    } else {
        format!("Active: {}", active.unwrap_or("None"))
    }));
    for group in &snapshot.groups {
        let label = match group
            .emoji
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(emoji) => format!("{emoji} {}", group.name),
            None => group.name.clone(),
        };
        let items = if group.presets.is_empty() {
            vec![Entry::Label("No presets yet".into())]
        } else {
            group
                .presets
                .iter()
                .map(|preset| Entry::Preset {
                    group: group.name.clone(),
                    name: preset.name.clone(),
                    checked: !snapshot.eq_disabled
                        && group.active_preset.as_deref() == Some(preset.name.as_str()),
                })
                .collect()
        };
        groups.push(Entry::Branch(label, items));
    }
    vec![
        Entry::Branch("Presets".into(), groups),
        Entry::Command("Manage Presets…", Action::Manage),
        Entry::Autorun,
        if snapshot.eq_disabled {
            Entry::Label("EQ: Bypassed".into())
        } else {
            Entry::Command("Bypass EQ", Action::Run(Job::Bypass))
        },
        Entry::Separator,
        Entry::Command("About…", Action::About),
        Entry::Command("Exit", Action::Exit),
    ]
}

trait Tray {
    fn replace(&mut self, menu: Vec<Entry>) -> Result<(), Box<dyn Error>>;
    fn set_autorun(&mut self, enabled: bool);
}

fn start_tray() -> Result<Box<dyn Tray>, Box<dyn Error>> {
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    {
        let icon = image::load_from_memory(include_bytes!("../icons/icon.png"))?
            .thumbnail(64, 64)
            .into_rgba8();
        native::start(icon)
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    Err("This platform has no supported system tray".into())
}

pub(crate) fn update(snapshot: &PresetLibrary) {
    with_desktop(|desktop| {
        if let Some(tray) = desktop.tray.borrow_mut().as_mut() {
            if let Err(error) = tray.replace(menu(snapshot)) {
                append_log_line("WARN", format!("Cannot update the system tray: {error}"));
            }
        }
    });
}

pub(crate) fn set_autorun(enabled: bool) {
    with_desktop(|desktop| {
        if let Some(tray) = desktop.tray.borrow_mut().as_mut() {
            tray.set_autorun(enabled);
        }
    });
}

#[cfg(target_os = "linux")]
mod native {
    use super::*;
    use ksni::{
        blocking::TrayMethods,
        menu::{CheckmarkItem, MenuItem, StandardItem, SubMenu},
    };

    enum Change {
        Menu(Vec<Entry>),
        Autorun(bool),
    }

    struct Notifier {
        icon_name: &'static str,
        icon: ksni::Icon,
        entries: Vec<Entry>,
        autorun: Option<bool>,
    }

    fn offline(reason: String) {
        on_ui(move |desktop, ui| {
            desktop.tray_ready.set(false);
            warn(ui, format!("System tray unavailable: {reason}"));
            show(ui);
        });
    }

    impl ksni::Tray for Notifier {
        fn id(&self) -> String {
            APP_ID.into()
        }
        fn title(&self) -> String {
            TITLE.into()
        }
        fn icon_name(&self) -> String {
            self.icon_name.into()
        }
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            vec![self.icon.clone()]
        }
        fn activate(&mut self, _: i32, _: i32) {
            post(Action::Show);
        }
        fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
            offline(format!("{reason:?}"));
            true
        }
        fn watcher_online(&self) {
            on_ui(|desktop, _| desktop.tray_ready.set(true));
        }
        fn menu(&self) -> Vec<MenuItem<Self>> {
            self.entries.iter().map(|entry| self.item(entry)).collect()
        }
    }

    impl Notifier {
        fn item(&self, entry: &Entry) -> MenuItem<Self> {
            // Underscores are mnemonics in the D-Bus menu protocol.
            match entry {
                Entry::Branch(label, items) => SubMenu {
                    label: label.replace('_', "__"),
                    submenu: items.iter().map(|item| self.item(item)).collect(),
                    ..Default::default()
                }
                .into(),
                Entry::Label(label) => StandardItem {
                    label: label.replace('_', "__"),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
                Entry::Preset {
                    group,
                    name,
                    checked,
                } => {
                    let job = Job::Apply(group.clone(), name.clone());
                    CheckmarkItem {
                        label: name.replace('_', "__"),
                        checked: *checked,
                        activate: Box::new(move |_| post(Action::Run(job.clone()))),
                        ..Default::default()
                    }
                    .into()
                }
                Entry::Command(label, action) => {
                    let action = action.clone();
                    StandardItem {
                        label: (*label).into(),
                        activate: Box::new(move |_| post(action.clone())),
                        ..Default::default()
                    }
                    .into()
                }
                Entry::Autorun => CheckmarkItem {
                    label: "Start with login".into(),
                    enabled: self.autorun.is_some(),
                    checked: self.autorun.unwrap_or_default(),
                    activate: Box::new(|_| post(Action::Run(Job::Autorun))),
                    ..Default::default()
                }
                .into(),
                Entry::Separator => MenuItem::Separator,
            }
        }
    }

    // Neither D-Bus registration nor blocking Handle::update runs on the Slint thread.
    pub(super) fn start(icon: image::RgbaImage) -> Result<Box<dyn Tray>, Box<dyn Error>> {
        let (width, height) = icon.dimensions();
        let mut data = icon.into_raw();
        for pixel in data.chunks_exact_mut(4) {
            pixel.rotate_right(1); // RGBA to SNI's network-order ARGB
        }
        // Some hosts ignore IconPixmap if given an unresolvable IconName.
        // Standalone AppImages and source builds need the embedded pixels.
        let installed = std::path::Path::new("/usr/share/icons/hicolor/512x512/apps")
            .join(format!("{ICON_NAME}.png"))
            .is_file();
        let notifier = Notifier {
            icon_name: if installed { ICON_NAME } else { "" },
            icon: ksni::Icon {
                width: width as i32,
                height: height as i32,
                data,
            },
            entries: menu(&PresetLibrary::default()),
            autorun: None,
        };
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("status-notifier".into())
            .spawn(move || {
                let handle = match notifier.spawn() {
                    Ok(handle) => handle,
                    Err(error) => {
                        on_ui(|desktop, _| drop(desktop.tray.take()));
                        return offline(error.to_string());
                    }
                };
                on_ui(|desktop, _| desktop.tray_ready.set(true));
                for change in rx {
                    let updated = handle.update(move |tray| match change {
                        Change::Menu(entries) => tray.entries = entries,
                        Change::Autorun(enabled) => tray.autorun = Some(enabled),
                    });
                    if updated.is_none() {
                        return offline("Status notifier stopped".into());
                    }
                }
                handle.shutdown().wait();
            })?;
        Ok(Box::new(tx))
    }

    impl Tray for mpsc::Sender<Change> {
        fn replace(&mut self, entries: Vec<Entry>) -> Result<(), Box<dyn Error>> {
            self.send(Change::Menu(entries))?;
            Ok(())
        }
        fn set_autorun(&mut self, enabled: bool) {
            let _ = self.send(Change::Autorun(enabled));
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
mod native {
    use super::*;
    use std::collections::HashMap;
    use tray_icon::{
        menu::{
            self as menus, CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuId, MenuItem,
            PredefinedMenuItem, Submenu,
        },
        Icon, MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };

    thread_local! {
        static TARGETS: RefCell<HashMap<MenuId, Action>> = RefCell::new(HashMap::new());
    }

    struct NativeTray {
        icon: TrayIcon,
        autorun: CheckMenuItem,
    }

    pub(super) fn start(image: image::RgbaImage) -> Result<Box<dyn Tray>, Box<dyn Error>> {
        let (width, height) = image.dimensions();
        let icon = Icon::from_rgba(image.into_raw(), width, height)?;
        let mut tray = NativeTray {
            icon: TrayIconBuilder::new()
                .with_icon(icon)
                .with_menu_on_left_click(false)
                .build()?,
            autorun: CheckMenuItem::new("Start with login", false, false, None),
        };
        // Windows may create the message window even when Explorer rejected
        // registration. A failed tooltip update means there is no usable icon yet.
        tray.icon.set_tooltip(Some(TITLE))?;
        tray.replace(menu(&PresetLibrary::default()))?;
        MenuEvent::set_event_handler(Some(|event: MenuEvent| {
            on_ui(move |desktop, ui| {
                let target = TARGETS.with_borrow(|targets| targets.get(event.id()).cloned());
                if let Some(action) = target {
                    dispatch(desktop, ui, action);
                }
            });
        }));
        TrayIconEvent::set_event_handler(Some(|event: TrayIconEvent| {
            if matches!(
                event,
                TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            ) {
                post(Action::Show);
            }
        }));
        with_desktop(|desktop| desktop.tray_ready.set(true));
        Ok(Box::new(tray))
    }

    impl NativeTray {
        fn append(
            &self,
            entries: Vec<Entry>,
            targets: &mut HashMap<MenuId, Action>,
            append: &dyn Fn(&dyn IsMenuItem) -> menus::Result<()>,
        ) -> menus::Result<()> {
            for entry in entries {
                match entry {
                    Entry::Branch(label, items) => {
                        let branch = Submenu::new(label.replace('&', "&&"), true);
                        self.append(items, targets, &|item| branch.append(item))?;
                        append(&branch)?;
                    }
                    Entry::Label(label) => {
                        append(&MenuItem::new(label.replace('&', "&&"), false, None))?
                    }
                    Entry::Preset {
                        group,
                        name,
                        checked,
                    } => {
                        let item = CheckMenuItem::new(name.replace('&', "&&"), true, checked, None);
                        targets.insert(item.id().clone(), Action::Run(Job::Apply(group, name)));
                        append(&item)?;
                    }
                    Entry::Command(label, action) => {
                        let item = MenuItem::new(label, true, None);
                        targets.insert(item.id().clone(), action);
                        append(&item)?;
                    }
                    Entry::Autorun => {
                        targets.insert(self.autorun.id().clone(), Action::Run(Job::Autorun));
                        append(&self.autorun)?;
                    }
                    Entry::Separator => append(&PredefinedMenuItem::separator())?,
                }
            }
            Ok(())
        }
    }

    impl Tray for NativeTray {
        fn replace(&mut self, entries: Vec<Entry>) -> Result<(), Box<dyn Error>> {
            let menu = Menu::new();
            let mut targets = HashMap::new();
            self.append(entries, &mut targets, &|item| menu.append(item))?;
            self.icon.set_menu(Some(Box::new(menu)));
            TARGETS.set(targets);
            Ok(())
        }
        fn set_autorun(&mut self, enabled: bool) {
            self.autorun.set_checked(enabled);
            self.autorun.set_enabled(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{PresetGroup, PresetItem};

    #[test]
    fn last_explicit_startup_mode_wins() {
        assert!(!tray_mode(["--background", "--gui"]));
        assert!(tray_mode(["--gui", "--minimized", "--other"]));
    }

    #[test]
    fn same_name_in_different_groups_is_checked_only_in_its_active_group() {
        let mut library = PresetLibrary::default();
        for group in [" A & B", "A_B"] {
            library.groups.push(PresetGroup {
                name: group.into(),
                presets: vec![PresetItem {
                    name: "Bass".into(),
                    ..Default::default()
                }],
                ..Default::default()
            });
        }
        library.groups[1].active_preset = Some("Bass".into());
        let checked_groups = |snapshot: &PresetLibrary| {
            let entries = menu(snapshot);
            let Entry::Branch(_, groups) = &entries[0] else {
                panic!("missing preset menu")
            };
            groups
                .iter()
                .filter_map(|entry| match entry {
                    Entry::Branch(_, items) => match &items[0] {
                        Entry::Preset {
                            group,
                            checked: true,
                            ..
                        } => Some(group.clone()),
                        _ => None,
                    },
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(checked_groups(&library), ["A_B"]);
        library.eq_disabled = true;
        assert!(checked_groups(&library).is_empty());
    }
}
