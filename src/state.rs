use std::{
    collections::HashMap,
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
#[cfg(target_os = "windows")]
use std::process::Command;
use tempfile::NamedTempFile;
use thiserror::Error;
// The Windows registry is only available on the Windows platform.
#[cfg(target_os = "windows")]
use winreg::{
    enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_64KEY},
    RegKey,
};

use crate::logging::append_app_log;
#[cfg(target_os = "windows")]
use crate::logging::append_log_line;

pub const APP_FOLDER_NAME: &str = "SmartEQPresetSwitcher";
const LEGACY_APP_FOLDER_NAME: &str = "SmartEqualizerAPO";
#[cfg(target_os = "windows")]
pub const REGISTRY_KEY_PATH: &str = r"SOFTWARE\EqualizerAPO";
#[cfg(target_os = "windows")]
pub const REGISTRY_VALUE_NAME: &str = "ConfigPath";
#[cfg(target_os = "windows")]
pub const REGISTRY_INSTALL_PATH_VALUE_NAME: &str = "InstallPath";
const MANAGED_CONFIG_DIR_NAME: &str = "SmartEQPresetSwitcher";
const MANAGED_ACTIVE_PRESET_FILE_NAME: &str = "active-preset.txt";
const MANAGED_BLOCK_START: &str = "# >>> SmartEQPresetSwitcher >>>";
const MANAGED_BLOCK_END: &str = "# <<< SmartEQPresetSwitcher <<<";

#[derive(Debug, Error)]
pub enum AppError {
    #[error("The per-user configuration directory is unavailable on this system.")]
    AppDataUnavailable,
    #[error("A concurrent operation failed because the app state lock was poisoned.")]
    StatePoisoned,
    #[error("Group '{0}' was not found.")]
    GroupNotFound(String),
    #[error("Preset '{name}' was not found in group '{group}'.")]
    PresetNotFound { group: String, name: String },
    #[error("'{0}' already exists.")]
    AlreadyExists(String),
    #[error("'{0}' is not a valid Windows file name.")]
    InvalidName(String),
    #[error("The Equalizer APO config path registry entry is missing.")]
    RegistryValueMissing,
    #[error("Administrator privileges were declined. Please accept the UAC prompt, or run the application as administrator.")]
    ElevationDeclined,
    #[error("{0}")]
    Message(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Reqwest(#[from] reqwest::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PresetLibrary {
    pub app_data_dir: String,
    pub config_path: String,
    pub default_config_path: String,
    #[serde(default)]
    pub installed_config_path: Option<String>,
    pub groups: Vec<PresetGroup>,
    pub needs_config_migration: bool,
    pub config_path_prompted: bool,
    #[serde(default)]
    pub eq_disabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PresetGroup {
    pub name: String,
    pub order: usize,
    pub emoji: Option<String>,
    pub active_preset: Option<String>,
    pub presets: Vec<PresetItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PresetItem {
    pub name: String,
    pub order: usize,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub convolution: Option<PresetConvolution>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PresetConvolution {
    pub wav_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wav_base64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PresetsMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_path: Option<PathBuf>,
    #[serde(default)]
    pub config_path_prompted: bool,
    #[serde(default)]
    pub eq_disabled: bool,
    #[serde(default)]
    pub groups: Vec<GroupMetadata>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GroupMetadata {
    pub name: String,
    pub order: usize,
    #[serde(default)]
    pub emoji: Option<String>,
    pub active_preset: Option<String>,
    #[serde(default)]
    pub presets: Vec<PresetMetadata>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PresetMetadata {
    pub name: String,
    pub order: usize,
}

#[derive(Debug)]
pub struct AppState {
    inner: Mutex<AppStateInner>,
}

#[derive(Debug)]
pub struct AppStateInner {
    app_data_dir: PathBuf,
    presets_dir: PathBuf,
    metadata_path: PathBuf,
    default_config_path: PathBuf,
    current_config_path: PathBuf,
    detected_install_config_path: Option<PathBuf>,
    metadata: PresetsMetadata,
}

impl AppState {
    pub fn initialize() -> Result<Self, AppError> {
        let state = Self::load()?;
        {
            let inner = state.lock()?;
            #[cfg(target_os = "linux")]
            if inner.is_eq_disabled() {
                crate::linux_eq::write_soft_bypass()?;
            }
            if inner.is_config_path_writable()? {
                inner.write_boot_config()?;
            }
        }
        Ok(state)
    }

    pub(crate) fn load() -> Result<Self, AppError> {
        let config_root = dirs::config_dir().ok_or(AppError::AppDataUnavailable)?;
        let app_data_dir = config_root.join(APP_FOLDER_NAME);
        migrate_legacy_app_data_dir(&config_root, &app_data_dir)?;
        let state = Self::load_from_dir(app_data_dir)?;
        #[cfg(target_os = "windows")]
        state.lock()?.refresh_runtime_paths();
        Ok(state)
    }

    pub(crate) fn load_from_dir(app_data_dir: PathBuf) -> Result<Self, AppError> {
        let presets_dir = app_data_dir.join("presets");
        let metadata_path = app_data_dir.join("presets.json");
        let default_config_path = app_data_dir.join("config");

        fs::create_dir_all(&presets_dir)?;
        fs::create_dir_all(&default_config_path)?;

        let metadata = load_metadata(&metadata_path)?;
        // Windows always resolves ConfigPath from the registry in load().
        #[cfg(target_os = "windows")]
        let current_config_path = default_config_path.clone();
        #[cfg(not(target_os = "windows"))]
        let current_config_path = metadata
            .config_path
            .as_deref()
            .map(validate_and_normalize_path)
            .transpose()?
            .unwrap_or_else(|| default_config_path.clone());

        let mut inner = AppStateInner {
            app_data_dir,
            presets_dir,
            metadata_path,
            default_config_path,
            current_config_path,
            detected_install_config_path: None,
            metadata,
        };

        inner.sync_metadata_with_disk()?;
        let legacy_presets = inner
            .app_data_dir
            .with_file_name(LEGACY_APP_FOLDER_NAME)
            .join("presets");
        for group in &inner.metadata.groups {
            inner.relocate_group_convolutions(group, &legacy_presets.join(&group.name))?;
        }
        inner.persist_metadata()?;

        Ok(Self {
            inner: Mutex::new(inner),
        })
    }

    pub fn lock(&self) -> Result<MutexGuard<'_, AppStateInner>, AppError> {
        self.inner.lock().map_err(|_| AppError::StatePoisoned)
    }
}

impl AppStateInner {
    pub fn snapshot(&mut self) -> Result<PresetLibrary, AppError> {
        #[cfg(target_os = "windows")]
        self.refresh_runtime_paths();
        self.sync_metadata_with_disk()?;

        let groups = self
            .metadata
            .groups
            .iter()
            .enumerate()
            .map(|(group_index, group)| {
                let presets = group
                    .presets
                    .iter()
                    .enumerate()
                    .map(|(preset_index, preset)| {
                        let content =
                            fs::read_to_string(self.preset_path(&group.name, &preset.name))?;
                        let convolution = self.build_convolution_state(&content);
                        Ok(PresetItem {
                            name: preset.name.clone(),
                            order: preset_index,
                            content,
                            convolution,
                        })
                    })
                    .collect::<Result<Vec<_>, AppError>>()?;

                Ok(PresetGroup {
                    name: group.name.clone(),
                    order: group_index,
                    emoji: group.emoji.clone(),
                    active_preset: group.active_preset.clone(),
                    presets,
                })
            })
            .collect::<Result<Vec<_>, AppError>>()?;

        Ok(PresetLibrary {
            app_data_dir: path_to_string(&self.app_data_dir),
            config_path: path_to_string(&self.current_config_path),
            default_config_path: path_to_string(&self.default_config_path),
            installed_config_path: self
                .detected_install_config_path
                .as_ref()
                .map(|path| path_to_string(path)),
            groups,
            needs_config_migration: !self.is_config_path_writable()?,
            config_path_prompted: self.metadata.config_path_prompted,
            eq_disabled: self.metadata.eq_disabled,
        })
    }

    #[cfg(target_os = "windows")]
    fn refresh_runtime_paths(&mut self) {
        self.detected_install_config_path = detect_installed_config_path();
        self.current_config_path = read_registry_config_path()
            .ok()
            .or_else(|| self.detected_install_config_path.clone())
            .unwrap_or_else(|| self.default_config_path.clone());
    }

    fn build_convolution_state(&self, content: &str) -> Option<PresetConvolution> {
        let wav_path = extract_convolution_path(content)?;
        let resolved_path = self.resolve_convolution_reference(Path::new(wav_path.as_str()));
        let mut convolution = PresetConvolution {
            wav_path,
            wav_base64: None,
            error: None,
        };

        // Only a backup needs the WAV payload, not every UI or tray refresh.
        if !resolved_path.is_file() {
            convolution.error = Some(format!(
                "The file or folder does not exist: {}",
                resolved_path.display()
            ));
        }

        Some(convolution)
    }

    fn relocate_group_convolutions(
        &self,
        group: &GroupMetadata,
        previous_dir: &Path,
    ) -> Result<(), AppError> {
        for preset in &group.presets {
            let wav = self.preset_convolution_path(&group.name, &preset.name);
            if !wav.is_file() {
                continue;
            }
            let path = self.preset_path(&group.name, &preset.name);
            let content = fs::read_to_string(&path)?;
            let previous_wav = previous_dir.join(format!("{}.wav", preset.name));
            if extract_convolution_path(&content).as_deref().map(Path::new)
                == Some(previous_wav.as_path())
            {
                write_text_file_atomically(&path, &replace_convolution_path(&content, &wav))?;
            }
        }
        Ok(())
    }

    fn resolve_convolution_reference(&self, wav_path: &Path) -> PathBuf {
        if wav_path.is_absolute() {
            wav_path.to_path_buf()
        } else {
            self.current_config_path.join(wav_path)
        }
    }

    fn preset_convolution_path(&self, group_name: &str, preset_name: &str) -> PathBuf {
        self.group_path(group_name)
            .join(format!("{preset_name}.wav"))
    }

    pub fn get_config_path(&self) -> String {
        path_to_string(&self.current_config_path)
    }

    pub fn default_config_path_string(&self) -> String {
        path_to_string(&self.default_config_path)
    }

    pub fn mark_config_path_prompted(&mut self, prompted: bool) -> Result<(), AppError> {
        self.metadata.config_path_prompted = prompted;
        self.persist_metadata()
    }

    pub fn should_prompt_for_config_migration(&self) -> Result<bool, AppError> {
        Ok(!self.metadata.config_path_prompted
            && self.current_config_path != self.default_config_path
            && !self.is_config_path_writable()?)
    }

    pub fn set_config_path(&mut self, new_path: PathBuf) -> Result<(), AppError> {
        let normalized_path = validate_and_normalize_path(&new_path)?;
        ensure_directory(&normalized_path)?;

        #[cfg(target_os = "windows")]
        {
            match write_registry_config_path(&normalized_path) {
                Ok(()) => {}
                Err(error)
                    if error.kind() == std::io::ErrorKind::PermissionDenied
                        || error.kind() == std::io::ErrorKind::Other =>
                {
                    // The registry write failed due to insufficient
                    // privileges.  Attempt to run the helper with
                    // elevation.  If that fails the error will be
                    // propagated.
                    run_elevated_registry_helper(&normalized_path)?;
                }
                Err(error) => return Err(error.into()),
            }

            // Re-read the registry and normalize both paths for comparison.
            let actual_config_path = normalize_path(&read_registry_config_path()?);
            let expected_path = normalize_path(&normalized_path);

            if actual_config_path != expected_path {
                // The registry value differs from the requested path.
                // Update our local state to match and surface an
                // informative error.  This prevents silent
                // inconsistencies when another process changes the
                // registry between our write and read.
                self.current_config_path = actual_config_path.clone();
                return Err(AppError::Message(format!(
                    "Equalizer APO ConfigPath was updated to '{}', but the requested path was '{}'. This may indicate another process modified the registry.",
                    path_to_string(&actual_config_path),
                    path_to_string(&normalized_path),
                )));
            }

            // If the paths match, update our local state and write
            // out the active configuration to disk.
            self.current_config_path = actual_config_path;
            self.write_active_config()
        }

        #[cfg(not(target_os = "windows"))]
        {
            let previous = std::mem::replace(&mut self.current_config_path, normalized_path);
            if let Err(error) = self.write_active_config() {
                self.current_config_path = previous;
                return Err(error);
            }
            let saved_path = self
                .metadata
                .config_path
                .replace(self.current_config_path.clone());
            if let Err(error) = self.persist_metadata() {
                self.current_config_path = previous;
                self.metadata.config_path = saved_path;
                return Err(error);
            }
            Ok(())
        }
    }

    pub fn create_group(&mut self, name: &str) -> Result<(), AppError> {
        let valid_name = validate_name(name)?;
        if self.group_index(&valid_name).is_some() {
            return Err(AppError::AlreadyExists(valid_name));
        }

        ensure_directory(&self.group_path(&valid_name))?;
        self.metadata.groups.push(GroupMetadata {
            name: valid_name,
            order: self.metadata.groups.len(),
            emoji: None,
            active_preset: None,
            presets: Vec::new(),
        });
        self.persist_metadata()
    }

    pub fn rename_group(&mut self, old_name: &str, new_name: &str) -> Result<(), AppError> {
        let new_name = validate_name(new_name)?;
        let group_index = self
            .group_index(old_name)
            .ok_or_else(|| AppError::GroupNotFound(old_name.to_string()))?;
        if self.group_index(&new_name).is_some() {
            return Err(AppError::AlreadyExists(new_name));
        }

        let previous_dir = self.group_path(old_name);
        fs::rename(&previous_dir, self.group_path(&new_name))?;
        self.metadata.groups[group_index].name = new_name;
        self.relocate_group_convolutions(&self.metadata.groups[group_index], &previous_dir)?;
        self.persist_metadata()?;
        self.write_active_config()
    }

    pub fn set_group_emoji(
        &mut self,
        group_name: &str,
        emoji: Option<String>,
    ) -> Result<(), AppError> {
        let group_index = self
            .group_index(group_name)
            .ok_or_else(|| AppError::GroupNotFound(group_name.to_string()))?;

        let normalized_emoji = emoji.and_then(|value| {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        });

        self.metadata.groups[group_index].emoji = normalized_emoji;
        self.persist_metadata()
    }

    pub fn delete_group(&mut self, name: &str) -> Result<(), AppError> {
        let group_index = self
            .group_index(name)
            .ok_or_else(|| AppError::GroupNotFound(name.to_string()))?;
        let group_path = self.group_path(name);
        if group_path.exists() {
            fs::remove_dir_all(group_path)?;
        }

        self.metadata.groups.remove(group_index);
        self.persist_metadata()?;
        self.write_active_config()
    }

    pub fn reorder_groups(&mut self, ordered_names: &[String]) -> Result<(), AppError> {
        let positions: HashMap<_, _> = ordered_names
            .iter()
            .enumerate()
            .map(|(index, name)| (name.as_str(), index))
            .collect();
        let groups = &mut self.metadata.groups;
        if ordered_names.len() != groups.len()
            || positions.len() != groups.len()
            || groups
                .iter()
                .any(|group| !positions.contains_key(group.name.as_str()))
        {
            return Err(AppError::Message(
                "The supplied group order does not match the existing groups.".to_string(),
            ));
        }

        groups.sort_unstable_by_key(|group| positions[group.name.as_str()]);
        self.persist_metadata()
    }

    pub fn create_preset(
        &mut self,
        group_name: &str,
        preset_name: &str,
        content: Option<String>,
    ) -> Result<(), AppError> {
        let preset_name = validate_name(preset_name)?;
        let group_index = self
            .group_index(group_name)
            .ok_or_else(|| AppError::GroupNotFound(group_name.to_string()))?;

        if self.preset_index(group_index, &preset_name).is_some() {
            return Err(AppError::AlreadyExists(format!(
                "{group_name}/{preset_name}"
            )));
        }

        let order = self.metadata.groups[group_index].presets.len();
        write_text_file_atomically(
            &self.preset_path(group_name, &preset_name),
            content.unwrap_or_default().as_str(),
        )?;

        self.metadata.groups[group_index]
            .presets
            .push(PresetMetadata {
                name: preset_name,
                order,
            });
        self.persist_metadata()
    }

    pub fn save_preset(
        &mut self,
        group_name: &str,
        preset_name: &str,
        content: &str,
    ) -> Result<(), AppError> {
        let preset_name = validate_name(preset_name)?;
        let group_index = self
            .group_index(group_name)
            .ok_or_else(|| AppError::GroupNotFound(group_name.to_string()))?;

        let active_before_change = self.metadata.groups[group_index].active_preset.as_deref()
            == Some(preset_name.as_str());
        let order = self.metadata.groups[group_index].presets.len();
        write_text_file_atomically(&self.preset_path(group_name, &preset_name), content)?;
        if self.preset_index(group_index, &preset_name).is_none() {
            self.metadata.groups[group_index]
                .presets
                .push(PresetMetadata {
                    name: preset_name,
                    order,
                });
        }

        self.persist_metadata()?;
        if active_before_change {
            self.write_active_config()?;
        }
        Ok(())
    }

    pub fn rename_preset(
        &mut self,
        group_name: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<(), AppError> {
        let new_name = validate_name(new_name)?;
        let group_index = self
            .group_index(group_name)
            .ok_or_else(|| AppError::GroupNotFound(group_name.to_string()))?;
        let preset_index =
            self.preset_index(group_index, old_name)
                .ok_or_else(|| AppError::PresetNotFound {
                    group: group_name.to_string(),
                    name: old_name.to_string(),
                })?;

        if self.preset_index(group_index, &new_name).is_some() {
            return Err(AppError::AlreadyExists(format!("{group_name}/{new_name}")));
        }

        self.relocate_preset_files(group_name, old_name, group_name, &new_name)?;
        self.metadata.groups[group_index].presets[preset_index].name = new_name.clone();
        if self.metadata.groups[group_index].active_preset.as_deref() == Some(old_name) {
            self.metadata.groups[group_index].active_preset = Some(new_name);
        }

        self.persist_metadata()?;
        self.write_active_config()
    }

    pub fn delete_preset(&mut self, group_name: &str, preset_name: &str) -> Result<(), AppError> {
        let group_index = self
            .group_index(group_name)
            .ok_or_else(|| AppError::GroupNotFound(group_name.to_string()))?;
        let preset_index = self.preset_index(group_index, preset_name).ok_or_else(|| {
            AppError::PresetNotFound {
                group: group_name.to_string(),
                name: preset_name.to_string(),
            }
        })?;

        let preset_path = self.preset_path(group_name, preset_name);
        let convolution_path = self.preset_convolution_path(group_name, preset_name);
        if preset_path.exists() {
            fs::remove_file(preset_path)?;
        }
        if convolution_path.exists() {
            fs::remove_file(convolution_path)?;
        }

        self.metadata.groups[group_index]
            .presets
            .remove(preset_index);
        if self.metadata.groups[group_index].active_preset.as_deref() == Some(preset_name) {
            self.metadata.groups[group_index].active_preset = None;
        }

        self.persist_metadata()?;
        self.write_active_config()
    }

    fn relocate_preset_files(
        &self,
        old_group: &str,
        old_name: &str,
        new_group: &str,
        new_name: &str,
    ) -> Result<(), AppError> {
        let source = self.preset_path(old_group, old_name);
        let destination = self.preset_path(new_group, new_name);
        let old_wav = self.preset_convolution_path(old_group, old_name);
        let new_wav = self.preset_convolution_path(new_group, new_name);
        if destination.try_exists()? || new_wav.try_exists()? {
            return Err(AppError::AlreadyExists(format!("{new_group}/{new_name}")));
        }

        if !old_wav.try_exists()? {
            fs::rename(source, destination)?;
            return Ok(());
        }

        let content = fs::read_to_string(&source)?;
        // A user can edit out the directive or point it at an external
        // response while the old managed WAV is still on disk.
        let updated = if extract_convolution_path(&content).as_deref().map(Path::new)
            == Some(old_wav.as_path())
        {
            replace_convolution_path(&content, &new_wav)
        } else {
            content
        };
        fs::rename(&old_wav, &new_wav)?;
        if let Err(error) = write_text_file_atomically(&destination, &updated) {
            fs::rename(new_wav, old_wav)?;
            return Err(error);
        }
        if let Err(error) = fs::remove_file(&source) {
            fs::rename(new_wav, old_wav)?;
            fs::remove_file(destination)?;
            return Err(error.into());
        }
        Ok(())
    }

    pub fn move_preset(
        &mut self,
        old_group_name: &str,
        new_group_name: &str,
        preset_name: &str,
        target_index: Option<usize>,
    ) -> Result<(), AppError> {
        let old_group_index = self
            .group_index(old_group_name)
            .ok_or_else(|| AppError::GroupNotFound(old_group_name.to_string()))?;
        let new_group_index = self
            .group_index(new_group_name)
            .ok_or_else(|| AppError::GroupNotFound(new_group_name.to_string()))?;
        let preset_index = self
            .preset_index(old_group_index, preset_name)
            .ok_or_else(|| AppError::PresetNotFound {
                group: old_group_name.to_string(),
                name: preset_name.to_string(),
            })?;

        let moving_groups = old_group_index != new_group_index;
        let was_active = self.metadata.groups[old_group_index]
            .active_preset
            .as_deref()
            == Some(preset_name);
        if moving_groups {
            self.relocate_preset_files(old_group_name, preset_name, new_group_name, preset_name)?;
            if was_active {
                let active = self.metadata.groups[old_group_index].active_preset.take();
                self.metadata.groups[new_group_index].active_preset = active;
            }
        }

        // target_index denotes the final zero-based position, not a gap
        // in the pre-removal list. Moving down one row must move the item.
        let preset = self.metadata.groups[old_group_index]
            .presets
            .remove(preset_index);
        let destination = &mut self.metadata.groups[new_group_index].presets;
        let index = target_index
            .unwrap_or(destination.len())
            .min(destination.len());
        destination.insert(index, preset);
        self.persist_metadata()?;
        if moving_groups && was_active {
            self.write_active_config()?;
        }
        Ok(())
    }

    pub fn export_app_settings(&mut self, destination: &Path) -> Result<(), AppError> {
        let mut snapshot = self.snapshot()?;
        populate_backup_convolution_bytes(&mut snapshot, &self.current_config_path);
        let payload = serde_json::to_string_pretty(&snapshot)?;
        write_text_file_atomically(destination, payload.as_str())
    }

    pub fn import_app_settings(&mut self, source: &Path) -> Result<(), AppError> {
        let payload = fs::read_to_string(source)?;
        let imported: PresetLibrary = serde_json::from_str(&payload)?;
        let imported_config_path = imported.config_path.trim();
        if imported_config_path.is_empty() {
            return Err(AppError::Message(
                "The imported backup is missing a config path.".to_string(),
            ));
        }

        let imported_config_path = validate_and_normalize_path(Path::new(imported_config_path))?;
        let mut rebuilt_groups = Vec::with_capacity(imported.groups.len());
        for (group_order, group) in imported.groups.iter().enumerate() {
            let group_name = validate_name(&group.name)?;
            let normalized_emoji = group.emoji.as_ref().and_then(|value| {
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            });

            let mut rebuilt_presets = Vec::with_capacity(group.presets.len());
            for (preset_order, preset) in group.presets.iter().enumerate() {
                let preset_name = validate_name(&preset.name)?;
                rebuilt_presets.push(PresetMetadata {
                    name: preset_name,
                    order: preset_order,
                });
            }

            let active_preset = group.active_preset.as_ref().and_then(|value| {
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return None;
                }

                if rebuilt_presets.iter().any(|preset| preset.name == trimmed) {
                    Some(trimmed.to_string())
                } else {
                    None
                }
            });

            rebuilt_groups.push(GroupMetadata {
                name: group_name,
                order: group_order,
                emoji: normalized_emoji,
                active_preset,
                presets: rebuilt_presets,
            });
        }

        // Validate and build the entire replacement before touching the
        // current library. A failed import must not delete a previous backup.
        let workspace = tempfile::tempdir_in(&self.app_data_dir)?;
        let staging_dir = workspace.path().join("new");
        let backup_dir = workspace.path().join("previous");
        fs::create_dir(&staging_dir)?;

        for (group, metadata) in imported.groups.iter().zip(&rebuilt_groups) {
            let group_dir = staging_dir.join(&metadata.name);
            fs::create_dir(&group_dir)?;

            for (preset, item) in group.presets.iter().zip(&metadata.presets) {
                let preset_name = &item.name;
                let preset_path = group_dir.join(format!("{preset_name}.txt"));
                if preset_path.try_exists()? {
                    return Err(AppError::AlreadyExists(format!(
                        "{}/{preset_name}",
                        metadata.name
                    )));
                }
                let mut content_to_write = std::borrow::Cow::Borrowed(preset.content.as_str());

                if let Some(convolution) = preset.convolution.as_ref() {
                    let mut restored_bytes: Option<Vec<u8>> = None;
                    if let Some(wav_base64) = convolution.wav_base64.as_ref() {
                        restored_bytes = Some(STANDARD.decode(wav_base64).map_err(|error| {
                            AppError::Message(format!(
                                "Invalid WAV data for '{}/{preset_name}': {error}",
                                metadata.name
                            ))
                        })?);
                    }

                    if restored_bytes.is_none() && !convolution.wav_path.trim().is_empty() {
                        let imported_reference = resolve_import_convolution_reference(
                            &imported.config_path,
                            Path::new(convolution.wav_path.as_str()),
                        );
                        if imported_reference.exists() && imported_reference.is_file() {
                            restored_bytes = fs::read(imported_reference).ok();
                        }
                    }

                    if let Some(bytes) = restored_bytes {
                        let staged_convolution_path = group_dir.join(format!("{preset_name}.wav"));
                        write_binary_file_atomically(&staged_convolution_path, bytes.as_slice())?;
                        let convolution_path =
                            self.preset_convolution_path(&metadata.name, preset_name);
                        content_to_write = std::borrow::Cow::Owned(replace_convolution_path(
                            &content_to_write,
                            &convolution_path,
                        ));
                    }
                }

                write_text_file_atomically(&preset_path, &content_to_write)?;
            }
        }

        ensure_directory(&imported_config_path)?;
        fs::rename(&self.presets_dir, &backup_dir)?;
        let previous_metadata = std::mem::take(&mut self.metadata);
        self.metadata = PresetsMetadata {
            config_path: previous_metadata.config_path.clone(),
            groups: rebuilt_groups,
            config_path_prompted: imported.config_path_prompted,
            eq_disabled: imported.eq_disabled,
        };
        let previous_path = self.current_config_path.clone();
        let result = (|| {
            fs::rename(&staging_dir, &self.presets_dir)?;
            self.persist_metadata()?;
            // Restoring to the same path needs no registry change (and
            // works even on Windows machines without APO installed).
            if imported_config_path == previous_path {
                self.write_active_config()
            } else {
                self.set_config_path(imported_config_path)
            }
        })();
        if let Err(error) = result {
            self.metadata = previous_metadata;
            let rollback = (|| -> Result<(), AppError> {
                if self.presets_dir.try_exists()? {
                    fs::rename(&self.presets_dir, &staging_dir)?;
                }
                fs::rename(&backup_dir, &self.presets_dir)?;
                self.persist_metadata()?;
                if self.current_config_path != previous_path {
                    self.set_config_path(previous_path)?;
                }
                Ok(())
            })();
            if let Err(restore_error) = rollback {
                let recovery = workspace.keep();
                return Err(AppError::Message(format!(
                    "Import failed: {error}. Could not fully restore the previous library: {restore_error}. Recovery folder: {}",
                    recovery.display()
                )));
            }
            return Err(error);
        }
        Ok(())
    }

    pub fn apply_preset(&mut self, group_name: &str, preset_name: &str) -> Result<(), AppError> {
        let group_index = self
            .group_index(group_name)
            .ok_or_else(|| AppError::GroupNotFound(group_name.to_string()))?;
        if self.preset_index(group_index, preset_name).is_none() {
            return Err(AppError::PresetNotFound {
                group: group_name.to_string(),
                name: preset_name.to_string(),
            });
        }

        self.update_selection(Some((group_index, preset_name.to_string())), false)
    }

    pub fn import_presets(&mut self, group_name: &str, paths: &[String]) -> Result<(), AppError> {
        let group_index = self
            .group_index(group_name)
            .ok_or_else(|| AppError::GroupNotFound(group_name.to_string()))?;

        for raw_path in paths {
            let file_path = PathBuf::from(raw_path);
            let base_name = file_path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .map(sanitize_import_name)
                .unwrap_or_else(|| "Imported Preset".to_string());
            let unique_name = self.unique_preset_name(group_index, &base_name);
            let content = match file_path
                .extension()
                .and_then(|extension| extension.to_str())
                .map(|value| value.to_ascii_lowercase())
                .as_deref()
            {
                Some("wav") => {
                    let convolution_path = self.preset_convolution_path(group_name, &unique_name);
                    let bytes = fs::read(&file_path)?;
                    write_binary_file_atomically(&convolution_path, bytes.as_slice())?;
                    build_convolution_preset_content(&convolution_path)
                }
                _ => fs::read_to_string(&file_path)?,
            };
            write_text_file_atomically(
                &self.preset_path(group_name, &unique_name),
                content.as_str(),
            )?;

            let order = self.metadata.groups[group_index].presets.len();
            self.metadata.groups[group_index]
                .presets
                .push(PresetMetadata {
                    name: unique_name,
                    order,
                });
        }

        self.persist_metadata()
    }

    pub fn attach_convolution_wav(
        &mut self,
        group_name: &str,
        preset_name: &str,
        content: &str,
        source_path: &Path,
    ) -> Result<(), AppError> {
        let group_index = self
            .group_index(group_name)
            .ok_or_else(|| AppError::GroupNotFound(group_name.to_string()))?;
        if self.preset_index(group_index, preset_name).is_none() {
            return Err(AppError::PresetNotFound {
                group: group_name.to_string(),
                name: preset_name.to_string(),
            });
        }

        let normalized_source = normalize_path(source_path);
        if !normalized_source.exists() || !normalized_source.is_file() {
            return Err(AppError::Message(format!(
                "The file or folder does not exist: {}",
                normalized_source.display()
            )));
        }

        let convolution_path = self.preset_convolution_path(group_name, preset_name);
        let source_matches_target = normalize_path(&convolution_path) == normalized_source;
        if !source_matches_target {
            let bytes = fs::read(&normalized_source)?;
            write_binary_file_atomically(&convolution_path, bytes.as_slice())?;
        }

        let updated_content = replace_convolution_path(content, &convolution_path);
        write_text_file_atomically(
            &self.preset_path(group_name, preset_name),
            updated_content.as_str(),
        )?;
        self.persist_metadata()?;
        self.write_active_config()
    }

    pub fn remove_convolution_wav(
        &mut self,
        group_name: &str,
        preset_name: &str,
        content: &str,
    ) -> Result<(), AppError> {
        let group_index = self
            .group_index(group_name)
            .ok_or_else(|| AppError::GroupNotFound(group_name.to_string()))?;
        if self.preset_index(group_index, preset_name).is_none() {
            return Err(AppError::PresetNotFound {
                group: group_name.to_string(),
                name: preset_name.to_string(),
            });
        }

        let convolution_path = self.preset_convolution_path(group_name, preset_name);
        let updated_content = remove_convolution_path(content);
        if convolution_path.exists() {
            fs::remove_file(convolution_path)?;
        }
        write_text_file_atomically(
            &self.preset_path(group_name, preset_name),
            updated_content.as_str(),
        )?;
        self.persist_metadata()?;
        self.write_active_config()
    }

    pub fn export_preset(
        &self,
        group_name: &str,
        preset_name: &str,
        destination: &Path,
    ) -> Result<(), AppError> {
        let group_index = self
            .group_index(group_name)
            .ok_or_else(|| AppError::GroupNotFound(group_name.to_string()))?;
        if self.preset_index(group_index, preset_name).is_none() {
            return Err(AppError::PresetNotFound {
                group: group_name.to_string(),
                name: preset_name.to_string(),
            });
        }

        let content = fs::read_to_string(self.preset_path(group_name, preset_name))?;
        write_text_file_atomically(destination, content.as_str())
    }

    fn sync_metadata_with_disk(&mut self) -> Result<(), AppError> {
        let mut ordered_groups = Vec::new();
        let disk_group_names = list_group_names(&self.presets_dir)?;

        for group in &self.metadata.groups {
            if disk_group_names.contains(&group.name) {
                ordered_groups.push(group.name.clone());
            }
        }
        for group_name in disk_group_names {
            if !ordered_groups.contains(&group_name) {
                ordered_groups.push(group_name);
            }
        }

        let mut rebuilt_groups = Vec::new();
        for (group_order, group_name) in ordered_groups.iter().enumerate() {
            let old_group = self
                .metadata
                .groups
                .iter()
                .find(|group| group.name == *group_name);
            let disk_presets = list_preset_names(&self.group_path(group_name))?;
            let mut ordered_presets = Vec::new();

            if let Some(old_group) = old_group {
                for preset in &old_group.presets {
                    if disk_presets.contains(&preset.name) {
                        ordered_presets.push(preset.name.clone());
                    }
                }
            }
            for preset_name in disk_presets {
                if !ordered_presets.contains(&preset_name) {
                    ordered_presets.push(preset_name);
                }
            }

            let active_preset = old_group
                .and_then(|group| group.active_preset.clone())
                .filter(|active| ordered_presets.contains(active));
            let emoji = old_group.and_then(|group| group.emoji.clone());

            rebuilt_groups.push(GroupMetadata {
                name: group_name.clone(),
                order: group_order,
                emoji,
                active_preset,
                presets: ordered_presets
                    .into_iter()
                    .enumerate()
                    .map(|(preset_order, preset_name)| PresetMetadata {
                        name: preset_name,
                        order: preset_order,
                    })
                    .collect(),
            });
        }

        self.metadata.groups = rebuilt_groups;
        self.normalize_single_active_selection();
        Ok(())
    }

    fn persist_metadata(&mut self) -> Result<(), AppError> {
        self.normalize_single_active_selection();
        self.reindex_orders();
        let payload = serde_json::to_string_pretty(&self.metadata)?;
        write_text_file_atomically(&self.metadata_path, payload.as_str())
    }

    fn reindex_orders(&mut self) {
        for (group_order, group) in self.metadata.groups.iter_mut().enumerate() {
            group.order = group_order;
            for (preset_order, preset) in group.presets.iter_mut().enumerate() {
                preset.order = preset_order;
            }
        }
    }

    fn write_active_config(&self) -> Result<(), AppError> {
        self.sync_live_config(true)
    }

    pub(crate) fn write_boot_config(&self) -> Result<(), AppError> {
        self.sync_live_config(false)
    }

    fn sync_live_config(&self, allow_elevation: bool) -> Result<(), AppError> {
        let config_txt_path = self.current_config_path.join("config.txt");
        let managed_preset_path = self.managed_live_preset_path();
        let managed_preset_payload = self.build_managed_preset_payload()?;
        // The live root contains only our include so APO defaults cannot stack
        // with the selected preset, including when migrating legacy markers.
        let include = Path::new(MANAGED_CONFIG_DIR_NAME).join(MANAGED_ACTIVE_PRESET_FILE_NAME);
        let updated_config = format!(
            "{MANAGED_BLOCK_START}\r\nInclude: {}\r\n{MANAGED_BLOCK_END}\r\n",
            include.display()
        );

        let result = write_live_config_files_direct(
            &config_txt_path,
            &updated_config,
            &managed_preset_path,
            &managed_preset_payload,
        );
        if !allow_elevation {
            return result;
        }
        #[cfg(target_os = "windows")]
        if matches!(&result, Err(AppError::Io(error)) if error.kind() == std::io::ErrorKind::PermissionDenied)
        {
            return run_elevated_live_config_helper(
                &self.app_data_dir,
                &config_txt_path,
                &updated_config,
                &managed_preset_path,
                &managed_preset_payload,
            );
        }
        result
    }

    fn is_config_path_writable(&self) -> Result<bool, AppError> {
        is_directory_writable(&self.current_config_path)
    }

    fn group_index(&self, name: &str) -> Option<usize> {
        self.metadata
            .groups
            .iter()
            .position(|group| group.name == name)
    }

    fn preset_index(&self, group_index: usize, name: &str) -> Option<usize> {
        self.metadata.groups[group_index]
            .presets
            .iter()
            .position(|preset| preset.name == name)
    }

    fn group_path(&self, group_name: &str) -> PathBuf {
        self.presets_dir.join(group_name)
    }

    fn preset_path(&self, group_name: &str, preset_name: &str) -> PathBuf {
        self.group_path(group_name)
            .join(format!("{preset_name}.txt"))
    }

    fn unique_preset_name(&self, group_index: usize, base_name: &str) -> String {
        if self.preset_index(group_index, base_name).is_none() {
            return base_name.to_string();
        }

        let mut suffix = 2usize;
        loop {
            let candidate = format!("{base_name} {suffix}");
            if self.preset_index(group_index, &candidate).is_none() {
                return candidate;
            }
            suffix += 1;
        }
    }

    fn normalize_single_active_selection(&mut self) {
        let mut active_seen = self.metadata.eq_disabled;
        for group in &mut self.metadata.groups {
            if group.active_preset.is_some() {
                if active_seen {
                    group.active_preset = None;
                } else {
                    active_seen = true;
                }
            }
        }
    }

    pub fn is_eq_disabled(&self) -> bool {
        self.metadata.eq_disabled
    }

    pub fn set_eq_disabled(&mut self, disabled: bool) -> Result<(), AppError> {
        if !disabled && !self.metadata.eq_disabled {
            return Ok(());
        }
        self.update_selection(None, disabled)
    }

    fn update_selection(
        &mut self,
        selection: Option<(usize, String)>,
        disabled: bool,
    ) -> Result<(), AppError> {
        let previous = self
            .metadata
            .groups
            .iter_mut()
            .enumerate()
            .find_map(|(i, group)| group.active_preset.take().map(|preset| (i, preset)));
        let was_disabled = self.metadata.eq_disabled;
        self.metadata.eq_disabled = disabled;
        if let Some((index, preset)) = selection {
            self.metadata.groups[index].active_preset = Some(preset);
        }
        // A declined UAC prompt must not leave the UI reporting a successful
        // bypass while Equalizer APO still reads the previous preset.
        let live_write = self.write_active_config();
        let restore_live = live_write.is_ok();
        if let Err(error) = live_write.and_then(|()| self.persist_metadata()) {
            self.metadata.eq_disabled = was_disabled;
            for group in &mut self.metadata.groups {
                group.active_preset = None;
            }
            if let Some((index, preset)) = previous {
                self.metadata.groups[index].active_preset = Some(preset);
            }
            if restore_live {
                self.write_active_config()?;
            }
            return Err(error);
        }
        Ok(())
    }

    fn active_selection(&self) -> Option<(&str, &str)> {
        self.metadata.groups.iter().find_map(|group| {
            group
                .active_preset
                .as_deref()
                .map(|preset| (group.name.as_str(), preset))
        })
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn active_preset_content(&self) -> Result<Option<String>, AppError> {
        self.active_selection()
            .map(|(group, preset)| fs::read_to_string(self.preset_path(group, preset)))
            .transpose()
            .map_err(AppError::from)
    }

    fn managed_live_directory(&self) -> PathBuf {
        self.current_config_path.join(MANAGED_CONFIG_DIR_NAME)
    }

    fn managed_live_preset_path(&self) -> PathBuf {
        self.managed_live_directory()
            .join(MANAGED_ACTIVE_PRESET_FILE_NAME)
    }

    fn build_managed_preset_payload(&self) -> Result<String, AppError> {
        let payload = if let Some((group_name, preset_name)) = self.active_selection() {
            let active_path = self.preset_path(group_name, preset_name);
            if active_path.exists() {
                let preset_content = fs::read_to_string(active_path)?;
                format!(
                    "# Generated by SmartEQPresetSwitcher\r\n# Active preset: {} / {}\r\n\r\n{}",
                    group_name,
                    preset_name,
                    normalize_windows_newlines(preset_content.as_str()),
                )
            } else {
                "# Generated by SmartEQPresetSwitcher\r\n# No active preset selected.\r\n"
                    .to_string()
            }
        } else {
            "# Generated by SmartEQPresetSwitcher\r\n# No active preset selected.\r\n".to_string()
        };

        Ok(ensure_trailing_newline(payload.as_str()))
    }
}

pub fn try_handle_cli_mode() -> Option<i32> {
    let mut args = env::args().skip(1);
    let command = args.next()?;
    match command.as_str() {
        #[cfg(target_os = "windows")]
        "--elevated-set-config-path" => {
            let Some(path) = args.next() else {
                return Some(1);
            };

            let exit_code = match write_registry_config_path(Path::new(&path)) {
                Ok(()) => 0,
                Err(error) => {
                    append_log_line("ERROR", error.to_string());
                    1
                }
            };
            Some(exit_code)
        }
        #[cfg(target_os = "windows")]
        "--elevated-write-live-config" => {
            let Some(staged_config_path) = args.next() else {
                return Some(1);
            };
            let Some(config_txt_path) = args.next() else {
                return Some(1);
            };
            let Some(staged_preset_path) = args.next() else {
                return Some(1);
            };
            let Some(managed_preset_path) = args.next() else {
                return Some(1);
            };

            let exit_code = match write_elevated_live_config(
                Path::new(&staged_config_path),
                Path::new(&config_txt_path),
                Path::new(&staged_preset_path),
                Path::new(&managed_preset_path),
            ) {
                Ok(()) => 0,
                Err(error) => {
                    append_log_line("ERROR", error.to_string());
                    1
                }
            };
            Some(exit_code)
        }
        #[cfg(not(target_os = "windows"))]
        "--elevated-set-config-path" | "--elevated-write-live-config" => Some(1),
        _ => None,
    }
}

fn migrate_legacy_app_data_dir(config_root: &Path, app_data_dir: &Path) -> Result<(), AppError> {
    let legacy_dir = config_root.join(LEGACY_APP_FOLDER_NAME);
    // Startup logging can create the new directory before state is loaded.
    if !legacy_dir.is_dir()
        || app_data_dir.join("presets.json").exists()
        || app_data_dir.join("presets").exists()
    {
        return Ok(());
    }

    match fs::rename(&legacy_dir, app_data_dir) {
        Ok(()) => {
            append_app_log(
                app_data_dir,
                "INFO",
                format!(
                    "Migrated legacy app data from '{}' to '{}'.",
                    legacy_dir.display(),
                    app_data_dir.display()
                ),
            );
            Ok(())
        }
        Err(rename_error) => {
            append_app_log(
                app_data_dir,
                "WARN",
                format!(
                    "Unable to rename legacy app data directory, trying recursive copy instead: {rename_error}"
                ),
            );
            copy_dir_recursive(&legacy_dir, app_data_dir)?;
            Ok(())
        }
    }
}

fn copy_dir_recursive(source: &Path, target: &Path) -> Result<(), AppError> {
    ensure_directory(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let source_path = entry.path();
        let target_path = target.join(entry.file_name());
        if source_path.is_dir() {
            copy_dir_recursive(&source_path, &target_path)?;
        } else if !target_path.try_exists()? {
            fs::copy(&source_path, &target_path)?;
        }
    }
    Ok(())
}

fn load_metadata(metadata_path: &Path) -> Result<PresetsMetadata, AppError> {
    if !metadata_path.exists() {
        return Ok(PresetsMetadata::default());
    }

    let payload = fs::read_to_string(metadata_path)?;
    Ok(serde_json::from_str(&payload)?)
}

#[cfg(target_os = "windows")]
fn read_registry_config_path() -> Result<PathBuf, AppError> {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let key = hklm.open_subkey_with_flags(REGISTRY_KEY_PATH, KEY_READ | KEY_WOW64_64KEY)?;
    let value: String = key
        .get_value(REGISTRY_VALUE_NAME)
        .map_err(|_| AppError::RegistryValueMissing)?;
    Ok(PathBuf::from(value))
}

#[cfg(target_os = "windows")]
fn detect_installed_config_path() -> Option<PathBuf> {
    let install_path = detect_installed_install_path()?;
    let config_path = install_path.join("config");
    config_path.exists().then_some(config_path)
}

#[cfg(target_os = "windows")]
pub(crate) fn detect_installed_install_path() -> Option<PathBuf> {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let key = hklm
        .open_subkey_with_flags(REGISTRY_KEY_PATH, KEY_READ | KEY_WOW64_64KEY)
        .ok()?;
    let install_path: String = key.get_value(REGISTRY_INSTALL_PATH_VALUE_NAME).ok()?;
    Some(PathBuf::from(install_path))
}

#[cfg(target_os = "windows")]
fn write_registry_config_path(path: &Path) -> Result<(), std::io::Error> {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let key = hklm.open_subkey_with_flags(REGISTRY_KEY_PATH, KEY_SET_VALUE | KEY_WOW64_64KEY)?;
    key.set_value(REGISTRY_VALUE_NAME, &path_to_string(path))?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn run_elevated_registry_helper(path: &Path) -> Result<(), AppError> {
    run_elevated_cli(&[
        "--elevated-set-config-path".to_string(),
        path_to_string(path),
    ])
}

#[cfg(target_os = "windows")]
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(target_os = "windows")]
fn run_elevated_live_config_helper(
    app_data_dir: &Path,
    config_txt_path: &Path,
    config_txt_content: &str,
    managed_preset_path: &Path,
    managed_preset_content: &str,
) -> Result<(), AppError> {
    let token = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let staged_config_path = app_data_dir.join(format!("live-config-{token}.txt"));
    let staged_preset_path = app_data_dir.join(format!("live-preset-{token}.txt"));

    write_text_file_atomically(&staged_config_path, config_txt_content)?;
    write_text_file_atomically(&staged_preset_path, managed_preset_content)?;

    let result = run_elevated_cli(&[
        "--elevated-write-live-config".to_string(),
        path_to_string(&staged_config_path),
        path_to_string(config_txt_path),
        path_to_string(&staged_preset_path),
        path_to_string(managed_preset_path),
    ]);

    let _ = fs::remove_file(staged_config_path);
    let _ = fs::remove_file(staged_preset_path);
    result
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn classify_elevation_failure(
    exit_code: Option<i32>,
    stdout: &str,
    stderr: &str,
    fallback_message: String,
) -> AppError {
    if is_user_declined_elevation(exit_code, stdout, stderr) {
        return AppError::ElevationDeclined;
    }

    if let Some(message) = combine_shell_output(stdout, stderr) {
        return AppError::Message(message);
    }

    AppError::Message(fallback_message)
}

#[cfg(target_os = "windows")]
pub(crate) fn run_elevated_process(file_path: &Path, arguments: &[String]) -> Result<(), AppError> {
    let escaped_arguments = arguments
        .iter()
        .map(|value| format!("'\"{}\"'", escape_for_powershell(value)))
        .collect::<Vec<_>>()
        .join(", ");
    let command = format!(
        "$process = Start-Process -FilePath '{}' -ArgumentList @({}) -Verb RunAs -Wait -PassThru -ErrorAction Stop; exit $process.ExitCode",
        escape_for_powershell(file_path.as_os_str().to_string_lossy().as_ref()),
        escaped_arguments,
    );

    // Try PowerShell 7+ first (pwsh.exe), then fall back to Windows PowerShell (powershell.exe)
    let shells = ["pwsh.exe", "powershell.exe"];
    let mut last_error: Option<std::io::Error> = None;

    for shell in shells {
        let result = Command::new(shell)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                command.as_str(),
            ])
            .output();

        match result {
            Ok(output) if output.status.success() => return Ok(()),
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
                let fallback_message = format!(
                    "The elevated PowerShell command '{}' exited with code {}.",
                    file_path.display(),
                    output
                        .status
                        .code()
                        .map_or_else(|| "unknown".to_string(), |code| code.to_string())
                );
                return Err(classify_elevation_failure(
                    output.status.code(),
                    stdout.as_str(),
                    stderr.as_str(),
                    fallback_message,
                ));
            }
            Err(error) => {
                last_error = Some(error);
                // Continue to next shell
            }
        }
    }

    // If we get here, both shells failed
    Err(last_error.map_or_else(
        || AppError::Message("Unable to start an elevated PowerShell shell.".to_string()),
        |error| error.into(),
    ))
}

#[cfg(target_os = "windows")]
fn run_elevated_cli(arguments: &[String]) -> Result<(), AppError> {
    let current_exe = env::current_exe()?;
    run_elevated_process(current_exe.as_path(), arguments)
}

#[cfg(target_os = "windows")]
fn write_elevated_live_config(
    staged_config_path: &Path,
    config_txt_path: &Path,
    staged_preset_path: &Path,
    managed_preset_path: &Path,
) -> Result<(), AppError> {
    let config_content = fs::read_to_string(staged_config_path)?;
    let preset_content = fs::read_to_string(staged_preset_path)?;
    write_live_config_files_direct(
        config_txt_path,
        config_content.as_str(),
        managed_preset_path,
        preset_content.as_str(),
    )
}

fn list_group_names(presets_dir: &Path) -> Result<Vec<String>, AppError> {
    let mut names = fs::read_dir(presets_dir)?
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect::<Vec<_>>();
    names.sort_unstable();
    Ok(names)
}

fn list_preset_names(group_dir: &Path) -> Result<Vec<String>, AppError> {
    if !group_dir.exists() {
        return Ok(Vec::new());
    }

    let mut names = fs::read_dir(group_dir)?
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().and_then(|ext| ext.to_str()) == Some("txt"))
        .filter_map(|entry| {
            entry
                .path()
                .file_stem()
                .and_then(|stem| stem.to_str())
                .map(|value| value.to_string())
        })
        .collect::<Vec<_>>();
    names.sort_unstable();
    Ok(names)
}

fn validate_name(name: &str) -> Result<String, AppError> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.ends_with('.') || trimmed.chars().any(char::is_control) {
        return Err(AppError::InvalidName(name.to_string()));
    }

    let invalid = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
    if trimmed
        .chars()
        .any(|character| invalid.contains(&character))
    {
        return Err(AppError::InvalidName(trimmed.to_string()));
    }

    let reserved = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if reserved.iter().any(|reserved_name| {
        reserved_name.eq_ignore_ascii_case(trimmed.split('.').next().unwrap_or_default())
    }) {
        return Err(AppError::InvalidName(trimmed.to_string()));
    }

    Ok(trimmed.to_string())
}

pub(crate) fn sanitize_import_name(name: &str) -> String {
    let cleaned = name
        .chars()
        .map(|character| match character {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => ' ',
            other => other,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    let name = cleaned.trim_end_matches(['.', ' ']);
    if name.is_empty() {
        "Imported Preset".to_string()
    } else if validate_name(name).is_err() {
        format!("Imported {name}")
    } else {
        name.to_string()
    }
}

fn format_convolution_path(path: &Path) -> String {
    path_to_string(path).replace('"', "\\\"")
}

fn is_convolution_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    let Some((key, _)) = trimmed.split_once(':') else {
        return false;
    };

    key.trim().eq_ignore_ascii_case("Convolution")
}

pub(crate) fn extract_convolution_path(content: &str) -> Option<String> {
    content.lines().find_map(|line| {
        if !is_convolution_line(line) {
            return None;
        }

        let (_, value) = line.trim_start().split_once(':')?;
        let trimmed = strip_wrapping_quotes(value);
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    })
}

fn replace_convolution_path(content: &str, wav_path: &Path) -> String {
    let normalized = normalize_windows_newlines(content);
    let replacement = format!("Convolution: \"{}\"", format_convolution_path(wav_path));
    let mut lines = Vec::new();
    let mut replaced = false;

    for line in normalized.split("\r\n") {
        if !replaced && is_convolution_line(line) {
            let indent_len = line.len().saturating_sub(line.trim_start().len());
            let indent = &line[..indent_len];
            lines.push(format!("{indent}{replacement}"));
            replaced = true;
        } else {
            lines.push(line.to_string());
        }
    }

    if !replaced {
        let mut appended = normalized;
        if !appended.is_empty() && !appended.ends_with("\r\n") {
            appended.push_str("\r\n");
        }
        appended.push_str(&replacement);
        appended.push_str("\r\n");
        return appended;
    }

    let joined = lines.join("\r\n");
    if joined.is_empty() {
        joined
    } else {
        ensure_trailing_newline(joined.as_str())
    }
}

fn remove_convolution_path(content: &str) -> String {
    let normalized = normalize_windows_newlines(content);
    let lines = normalized
        .split("\r\n")
        .filter(|line| !is_convolution_line(line))
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    let joined = lines.join("\r\n");
    if joined.is_empty() {
        joined
    } else {
        ensure_trailing_newline(joined.as_str())
    }
}

fn strip_wrapping_quotes(value: &str) -> String {
    let trimmed = value.trim();

    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len().saturating_sub(1)]
            .trim()
            .to_string()
    } else {
        trimmed.to_string()
    }
}

fn build_convolution_preset_content(wav_path: &Path) -> String {
    format!("Convolution: \"{}\"\r\n", format_convolution_path(wav_path))
}

fn populate_backup_convolution_bytes(snapshot: &mut PresetLibrary, current_config_path: &Path) {
    for group in &mut snapshot.groups {
        for preset in &mut group.presets {
            let Some(convolution) = preset.convolution.as_mut() else {
                continue;
            };

            if convolution.error.is_some() || convolution.wav_base64.is_some() {
                continue;
            }

            if convolution.wav_path.trim().is_empty() {
                continue;
            }

            let referenced_path = Path::new(convolution.wav_path.as_str());
            let resolved_path = if referenced_path.is_absolute() {
                referenced_path.to_path_buf()
            } else {
                current_config_path.join(referenced_path)
            };

            match fs::read(&resolved_path) {
                Ok(bytes) => {
                    convolution.wav_base64 = Some(STANDARD.encode(bytes));
                }
                Err(error) => {
                    convolution.error = Some(error.to_string());
                }
            }
        }
    }
}

fn resolve_import_convolution_reference(config_path: &str, wav_path: &Path) -> PathBuf {
    if wav_path.is_absolute() {
        wav_path.to_path_buf()
    } else {
        PathBuf::from(config_path).join(wav_path)
    }
}

fn write_binary_file_atomically(path: &Path, bytes: &[u8]) -> Result<(), AppError> {
    if let Some(parent) = path.parent() {
        ensure_directory(parent)?;
    }

    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    let mut file = NamedTempFile::new_in(directory)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn ensure_directory(path: &Path) -> Result<(), AppError> {
    fs::create_dir_all(path)?;
    Ok(())
}

/// Validates and normalizes a config path to prevent issues
fn validate_and_normalize_path(path: &Path) -> Result<PathBuf, AppError> {
    // Must be an absolute path
    if !path.is_absolute() {
        return Err(AppError::Message(
            "Config path must be an absolute path.".to_string(),
        ));
    }

    let normalized = normalize_path(path);
    #[cfg(target_os = "windows")]
    if normalized
        .to_string_lossy()
        .contains(['<', '>', '|', '?', '*'])
    {
        return Err(AppError::Message(
            "Config path contains invalid characters".to_string(),
        ));
    }

    Ok(normalized)
}

/// Normalizes a path by removing trailing separators and standardizing format
fn normalize_path(path: &Path) -> PathBuf {
    path.components().collect()
}

fn write_live_config_files_direct(
    config_txt_path: &Path,
    config_txt_content: &str,
    managed_preset_path: &Path,
    managed_preset_content: &str,
) -> Result<(), AppError> {
    write_text_file_atomically(config_txt_path, config_txt_content)?;
    write_text_file_atomically(managed_preset_path, managed_preset_content)
}

fn is_directory_writable(path: &Path) -> Result<bool, AppError> {
    if let Err(error) = fs::create_dir_all(path) {
        return if error.kind() == std::io::ErrorKind::PermissionDenied {
            Ok(false)
        } else {
            Err(error.into())
        };
    }

    match NamedTempFile::new_in(path) {
        Ok(probe) => {
            probe.close()?;
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => Ok(false),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn write_text_file_atomically(path: &Path, content: &str) -> Result<(), AppError> {
    write_binary_file_atomically(path, content.as_bytes())
}

fn path_to_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn normalize_windows_newlines(value: &str) -> String {
    value
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n")
}

fn ensure_trailing_newline(value: &str) -> String {
    let normalized = normalize_windows_newlines(value);
    if normalized.ends_with("\r\n") {
        normalized
    } else {
        format!("{normalized}\r\n")
    }
}

#[cfg(target_os = "windows")]
fn escape_for_powershell(value: &str) -> String {
    value.replace('\'', "''")
}

#[cfg(any(target_os = "windows", test))]
fn combine_shell_output(stdout: &str, stderr: &str) -> Option<String> {
    let mut parts = Vec::new();
    let stderr = stderr.trim();
    if !stderr.is_empty() {
        parts.push(stderr.to_string());
    }

    let stdout = stdout.trim();
    if !stdout.is_empty() {
        parts.push(stdout.to_string());
    }

    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n"))
    }
}

#[cfg(any(target_os = "windows", test))]
fn is_user_declined_elevation(exit_code: Option<i32>, stdout: &str, stderr: &str) -> bool {
    if exit_code == Some(1223) {
        return true;
    }

    let combined = format!("{stderr}\n{stdout}").to_ascii_lowercase();
    combined.contains("canceled by the user")
        || combined.contains("cancelled by the user")
        || combined.contains("operation was canceled")
        || combined.contains("operation was cancelled")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_library_migrates_even_after_startup_creates_logs() -> Result<(), AppError> {
        let root = tempfile::tempdir()?;
        let old = root.path().join(LEGACY_APP_FOLDER_NAME);
        let new = root.path().join(APP_FOLDER_NAME);
        let group = old.join("presets/Studio");
        fs::create_dir_all(&group)?;
        fs::create_dir_all(old.join("presets/Car"))?;
        let wav = group.join("Room.wav");
        fs::write(&wav, [0, 1, 255])?;
        fs::write(
            group.join("Room.txt"),
            build_convolution_preset_content(&wav),
        )?;
        fs::write(group.join("Bass.txt"), "Preamp: -3 dB")?;
        fs::write(
            old.join("presets.json"),
            r#"{"groups":[
                {"name":"Studio","order":0,"emoji":"\u266b","active_preset":"Room",
                 "presets":[{"name":"Room","order":0},{"name":"Bass","order":1}]},
                {"name":"Car","order":1,"active_preset":null}
            ]}"#,
        )?;
        append_app_log(&new, "INFO", "startup");
        migrate_legacy_app_data_dir(root.path(), &new)?;
        let state = AppState::load_from_dir(new.clone())?;
        let guard = state.lock()?;
        let group = &guard.metadata.groups[0];
        assert_eq!(group.name, "Studio");
        assert_eq!(group.emoji.as_deref(), Some("\u{266b}"));
        assert_eq!(group.presets[0].name, "Room");
        assert_eq!(guard.active_selection(), Some(("Studio", "Room")));
        let content = fs::read_to_string(new.join("presets/Studio/Room.txt"))?;
        let relocated = new.join("presets/Studio/Room.wav");
        assert_eq!(
            extract_convolution_path(&content),
            Some(path_to_string(&relocated))
        );
        assert_eq!(fs::read(relocated)?, [0, 1, 255]);
        Ok(())
    }

    #[test]
    fn bypass_replaces_live_eq_and_survives_boot_until_apply() -> Result<(), AppError> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join(APP_FOLDER_NAME);
        let state = AppState::load_from_dir(dir.clone())?;
        let mut guard = state.lock()?;
        guard.create_group("Speakers")?;
        guard.create_preset("Speakers", "Room", Some("Preamp: -4 dB".into()))?;
        guard.apply_preset("Speakers", "Room")?;
        let live = guard.managed_live_preset_path();
        assert!(fs::read_to_string(&live)?.contains("Preamp: -4 dB"));
        guard.set_eq_disabled(true)?;
        assert!(!fs::read_to_string(&live)?.contains("Preamp:"));
        let config = fs::read_to_string(dir.join("config/config.txt"))?;
        assert!(config.contains(&format!(
            "Include: {}",
            Path::new(MANAGED_CONFIG_DIR_NAME)
                .join(MANAGED_ACTIVE_PRESET_FILE_NAME)
                .display()
        )));
        drop(guard);

        fs::write(&live, "Preamp: -8 dB")?;
        let restarted = AppState::load_from_dir(dir)?;
        let mut guard = restarted.lock()?;
        assert!(guard.is_eq_disabled());
        assert_eq!(guard.active_selection(), None);
        guard.write_boot_config()?;
        assert!(!fs::read_to_string(&live)?.contains("Preamp:"));
        guard.apply_preset("Speakers", "Room")?;
        assert!(!guard.is_eq_disabled());
        assert!(fs::read_to_string(live)?.contains("Preamp: -4 dB"));
        Ok(())
    }

    #[test]
    fn rejected_live_bypass_keeps_the_previous_selection() -> Result<(), AppError> {
        let root = tempfile::tempdir()?;
        let state = AppState::load_from_dir(root.path().join(APP_FOLDER_NAME))?;
        let mut guard = state.lock()?;
        guard.create_group("Speakers")?;
        guard.create_preset("Speakers", "Room", Some("Preamp: -4 dB".into()))?;
        guard.apply_preset("Speakers", "Room")?;
        // A regular file in place of the directory fails deterministically,
        // without changing permissions or invoking the elevation helper.
        let blocked = root.path().join("blocked");
        fs::write(&blocked, "not a directory")?;
        guard.current_config_path = blocked;
        assert!(guard.set_eq_disabled(true).is_err());
        assert_eq!(guard.active_selection(), Some(("Speakers", "Room")));
        assert!(!guard.is_eq_disabled());
        let saved = load_metadata(&guard.metadata_path)?;
        assert_eq!(saved.groups[0].active_preset.as_deref(), Some("Room"));
        assert!(!saved.eq_disabled);
        Ok(())
    }

    #[test]
    fn indexed_moves_use_final_positions_and_keep_active_convolutions() -> Result<(), AppError> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join(APP_FOLDER_NAME);
        let state = AppState::load_from_dir(dir.clone())?;
        let mut guard = state.lock()?;
        guard.create_group("Desk")?;
        guard.create_group("Travel")?;
        for name in ["First", "Second", "Third"] {
            guard.create_preset("Desk", name, None)?;
        }
        guard.move_preset("Desk", "Desk", "First", Some(1))?;
        let disk = load_metadata(&guard.metadata_path)?;
        assert_eq!(disk.groups[0].presets[1].name, "First");
        assert_eq!(disk.groups[0].presets[1].order, 1);
        guard.move_preset("Desk", "Desk", "Third", Some(0))?;
        guard.create_preset("Travel", "Existing", None)?;
        let wav = root.path().join("source.wav");
        fs::write(&wav, [4, 8, 15, 16])?;
        guard.attach_convolution_wav("Desk", "First", "", &wav)?;
        guard.apply_preset("Desk", "First")?;
        guard.move_preset("Desk", "Travel", "First", Some(0))?;
        guard.reorder_groups(&["Travel".into(), "Desk".into()])?;
        drop(guard);

        let restarted = AppState::load_from_dir(dir)?;
        let guard = restarted.lock()?;
        assert_eq!(guard.metadata.groups[0].presets[0].name, "First");
        assert_eq!(guard.metadata.groups[1].presets[0].name, "Third");
        assert_eq!(guard.active_selection(), Some(("Travel", "First")));
        let relocated = guard.preset_convolution_path("Travel", "First");
        let live = fs::read_to_string(guard.managed_live_preset_path())?;
        assert_eq!(
            extract_convolution_path(&live),
            Some(path_to_string(&relocated))
        );
        assert_eq!(fs::read(relocated)?, [4, 8, 15, 16]);
        Ok(())
    }

    #[test]
    fn rejected_move_and_invalid_order_leave_both_groups_intact() -> Result<(), AppError> {
        let root = tempfile::tempdir()?;
        let state = AppState::load_from_dir(root.path().to_owned())?;
        let mut guard = state.lock()?;
        for name in ["A", "B"] {
            guard.create_group(name)?;
            guard.create_preset(name, "Same", Some(name.into()))?;
        }
        guard.apply_preset("A", "Same")?;
        assert!(matches!(
            guard.move_preset("A", "B", "Same", Some(0)),
            Err(AppError::AlreadyExists(_))
        ));
        assert!(guard.reorder_groups(&["A".into(), "A".into()]).is_err());
        assert_eq!(guard.active_selection(), Some(("A", "Same")));
        for group in &guard.metadata.groups {
            assert_eq!(group.presets[0].name, "Same");
            assert_eq!(
                fs::read_to_string(guard.preset_path(&group.name, "Same"))?,
                group.name
            );
        }
        Ok(())
    }

    #[test]
    fn failed_restore_keeps_existing_library_and_selection() -> Result<(), AppError> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join(APP_FOLDER_NAME);
        let state = AppState::load_from_dir(dir.clone())?;
        let mut guard = state.lock()?;
        guard.create_group("Studio")?;
        guard.create_preset("Studio", "Room", Some("Preamp: -3 dB".into()))?;
        guard.apply_preset("Studio", "Room")?;

        let backup = root.path().join("backup.json");
        let imported = PresetLibrary {
            config_path: guard.get_config_path(),
            eq_disabled: true,
            ..PresetLibrary::default()
        };
        fs::write(&backup, serde_json::to_vec(&imported)?)?;
        // Force a failure after staging by blocking the managed subdirectory.
        let managed = guard.managed_live_directory();
        fs::rename(&managed, root.path().join("saved-live"))?;
        fs::write(&managed, "not a directory")?;
        assert!(guard.import_app_settings(&backup).is_err());
        assert_eq!(guard.active_selection(), Some(("Studio", "Room")));
        drop(guard);

        let restored = AppState::load_from_dir(dir)?;
        let guard = restored.lock()?;
        assert_eq!(guard.active_selection(), Some(("Studio", "Room")));
        assert!(!guard.is_eq_disabled());
        assert_eq!(
            fs::read_to_string(guard.preset_path("Studio", "Room"))?,
            "Preamp: -3 dB"
        );
        Ok(())
    }

    // ConfigPath is registry-backed on Windows. Never touch a real registry
    // or installed Equalizer APO directory in a data round-trip test.
    #[cfg(not(target_os = "windows"))]
    #[test]
    fn backup_restores_bypass_custom_config_and_embedded_wav() -> Result<(), AppError> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join(APP_FOLDER_NAME);
        let custom = root.path().join("custom config");
        let backup = root.path().join("backup.json");
        let source = root.path().join("Impulse.wav");
        fs::write(&source, [0, 255, 42])?;
        let state = AppState::load_from_dir(dir.clone())?;
        let mut guard = state.lock()?;
        guard.set_config_path(custom.clone())?;
        assert_eq!(guard.snapshot()?.config_path, path_to_string(&custom));
        guard.create_group("Desk")?;
        guard.import_presets("Desk", &[path_to_string(&source)])?;
        guard.set_eq_disabled(true)?;
        guard.export_app_settings(&backup)?;
        guard.apply_preset("Desk", "Impulse")?;
        guard.delete_group("Desk")?;
        fs::remove_file(&source)?;
        guard.set_config_path(root.path().join("other"))?;
        guard.import_app_settings(&backup)?;
        drop(guard);

        let restored = AppState::load_from_dir(dir)?;
        let mut guard = restored.lock()?;
        let snapshot = guard.snapshot()?;
        assert!(snapshot.eq_disabled);
        assert_eq!(snapshot.groups[0].active_preset, None);
        assert_eq!(snapshot.config_path, path_to_string(&custom));
        let wav = guard.preset_convolution_path("Desk", "Impulse");
        assert_eq!(fs::read(&wav)?, [0, 255, 42]);
        assert_eq!(
            extract_convolution_path(&snapshot.groups[0].presets[0].content),
            Some(path_to_string(&wav))
        );
        Ok(())
    }

    #[test]
    fn classify_elevation_failure_should_preserve_stderr() {
        let error = classify_elevation_failure(
            Some(1),
            "",
            "Start-Process failed with an unexpected error.",
            "fallback".to_string(),
        );

        match error {
            AppError::Message(message) => {
                assert_eq!(message, "Start-Process failed with an unexpected error.");
            }
            other => panic!("expected message error, got {other:?}"),
        }
    }

    #[test]
    fn classify_elevation_failure_should_treat_cancelled_prompt_as_declined() {
        let error = classify_elevation_failure(
            Some(1),
            "",
            "The operation was canceled by the user.",
            "fallback".to_string(),
        );

        assert!(matches!(error, AppError::ElevationDeclined));
    }
}
