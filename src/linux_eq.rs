//! Linux system equalizer integration.
//!
//! Linux does not have Equalizer APO.  The native system-wide path is
//! PipeWire's filter-chain module with the builtin `param_eq` filter.
//! `param_eq` can load AutoEQ/SquigLink parametric files with `Filter:`
//! lines, and it can also be configured with an inline list of biquad
//! filters.  For GraphicEQ-only AutoEQ entries we therefore synthesize a
//! conservative 31-band parametric approximation so the system EQ path is
//! still usable instead of stopping at "export only".

use std::path::{Path, PathBuf};

use crate::state::{write_text_file_atomically, AppError, AppState, APP_FOLDER_NAME};

const PIPEWIRE_CONF_NAME: &str = "99-smart-eq-preset-switcher-parametric-eq.conf";
pub(crate) const EQ_SINK_NAME: &str = "smart-eq-preset-switcher.eq";

pub(crate) fn eq_sink_id(dump: &[u8]) -> Result<Option<u32>, serde_json::Error> {
    // wpctl takes the global Node id, not object.serial or a Pulse sink index.
    let objects: Vec<serde_json::Value> = serde_json::from_slice(dump)?;
    Ok(objects.iter().find_map(|object| {
        let props = &object["info"]["props"];
        if object["type"] != "PipeWire:Interface:Node"
            || props["node.name"] != EQ_SINK_NAME
            || props["media.class"] != "Audio/Sink"
        {
            return None;
        }
        u32::try_from(object["id"].as_u64()?).ok()
    }))
}

pub(crate) fn inspected_default_is_eq(inspect: &str) -> bool {
    inspect.lines().any(|line| {
        let Some((key, value)) = line.split_once('=') else {
            return false;
        };
        key.trim_start().trim_start_matches('*').trim() == "node.name"
            && value.trim().trim_matches('"') == EQ_SINK_NAME
    })
}

const STANDARD_GRAPHIC_BANDS: [f64; 31] = [
    20.0, 25.0, 31.5, 40.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0, 400.0,
    500.0, 630.0, 800.0, 1000.0, 1250.0, 1600.0, 2000.0, 2500.0, 3150.0, 4000.0, 5000.0, 6300.0,
    8000.0, 10000.0, 12500.0, 16000.0, 20000.0,
];

fn pipewire_string(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

const PARAMETRIC_FILE: &str = "active-parametric-eq.txt";

pub(crate) fn pipewire_config_path(root: &Path) -> PathBuf {
    root.join("pipewire/pipewire.conf.d")
        .join(PIPEWIRE_CONF_NAME)
}

// A raw export or a flat shadow alone is not a PipeWire installation.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Export {
    LocalOnly,
    Bypass,
    FilterChain,
    UnsupportedWithGraph,
}

impl Export {
    pub(crate) fn check_supported(&self) -> Result<(), AppError> {
        if *self == Self::UnsupportedWithGraph {
            return Err(AppError::Message(
                "Preset exported for manual use. PipeWire needs Filter or GraphicEQ lines; a flat bypass was written instead.".into(),
            ));
        }
        Ok(())
    }
}

fn write_soft_bypass_at(base_dir: &Path) -> Result<(), AppError> {
    // Keep the graph and every other export: removing the sink can mute
    // applications that are already routed to it.
    write_text_file_atomically(&base_dir.join(PARAMETRIC_FILE), "Preamp: -0.1 dB\n")
}

pub(crate) fn write_soft_bypass() -> Result<(), AppError> {
    let root = dirs::config_dir().ok_or(AppError::AppDataUnavailable)?;
    write_soft_bypass_at(&root.join(APP_FOLDER_NAME).join("linux-eq"))
}

fn has_parametric_filter_lines(content: &str) -> bool {
    content.lines().any(|line| {
        let Some((key, _)) = line.split_once(':') else {
            return false;
        };
        let mut words = key.split_whitespace();
        words
            .next()
            .is_some_and(|word| word.eq_ignore_ascii_case("filter"))
            && words
                .next()
                .is_none_or(|index| index.parse::<usize>().is_ok())
            && words.next().is_none()
    })
}

fn parse_graphic_eq_points(content: &str) -> Vec<(f64, f64)> {
    let mut points = Vec::new();

    for line in content.lines() {
        let Some((command, payload)) = line.split_once(':') else {
            continue;
        };

        let command = command.trim();
        if !command.eq_ignore_ascii_case("graphiceq") && !command.eq_ignore_ascii_case("graphicq") {
            continue;
        }

        for pair in payload.split(';') {
            let mut parts = pair.split_whitespace();
            let Some(freq_raw) = parts.next() else {
                continue;
            };
            let Some(gain_raw) = parts.next() else {
                continue;
            };
            let freq_raw = freq_raw.trim_end_matches("Hz");
            let gain_raw = gain_raw.trim_end_matches("dB");

            let Ok(freq) = freq_raw.parse::<f64>() else {
                continue;
            };
            let Ok(gain) = gain_raw.parse::<f64>() else {
                continue;
            };

            if freq.is_finite() && gain.is_finite() && freq > 0.0 {
                points.push((freq, gain));
            }
        }
    }

    points.sort_by(|left, right| {
        left.0
            .partial_cmp(&right.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    points.dedup_by(|left, right| (left.0 - right.0).abs() < 0.001);
    points
}

fn interpolate_gain(points: &[(f64, f64)], freq: f64) -> f64 {
    if points.is_empty() {
        return 0.0;
    }

    if freq <= points[0].0 {
        return points[0].1;
    }

    if freq >= points[points.len() - 1].0 {
        return points[points.len() - 1].1;
    }

    let target = freq.log10();

    for window in points.windows(2) {
        let (f0, g0) = window[0];
        let (f1, g1) = window[1];

        if freq >= f0 && freq <= f1 {
            let x0 = f0.log10();
            let x1 = f1.log10();
            if (x1 - x0).abs() < f64::EPSILON {
                return g0;
            }
            let ratio = (target - x0) / (x1 - x0);
            return g0 + (g1 - g0) * ratio;
        }
    }

    0.0
}

fn format_frequency(freq: f64) -> String {
    if (freq.fract()).abs() < 0.001 {
        format!("{freq:.0}")
    } else {
        format!("{freq:.1}")
    }
}

fn graphic_eq_to_parametric_config(points: &[(f64, f64)]) -> Option<String> {
    if points.is_empty() {
        return None;
    }

    let mut gains: Vec<(f64, f64)> = STANDARD_GRAPHIC_BANDS
        .iter()
        .map(|freq| (*freq, interpolate_gain(points, *freq)))
        .filter(|(_, gain)| gain.abs() >= 0.05)
        .collect();

    if gains.is_empty() {
        gains.push((1000.0, 0.0));
    }

    let max_positive_gain = gains.iter().map(|(_, gain)| *gain).fold(0.0_f64, f64::max);
    let preamp = if max_positive_gain > 0.0 {
        -max_positive_gain
    } else {
        0.0
    };

    let mut output = String::new();
    output.push_str("# Converted from GraphicEQ by SmartEQPresetSwitcher.\n");
    output.push_str("# Approximation: 31 one-third-octave peaking filters, Q 4.318.\n");
    output.push_str(format!("Preamp: {:.1} dB\n", preamp).as_str());

    for (index, (freq, gain)) in gains.iter().enumerate() {
        output.push_str(
            format!(
                "Filter {}: ON PK Fc {} Hz Gain {:.1} dB Q 4.318\n",
                index + 1,
                format_frequency(*freq),
                gain
            )
            .as_str(),
        );
    }

    Some(output)
}

fn write_pipewire_filter_chain_config(
    pipewire_conf: &Path,
    parametric_config_path: &Path,
) -> Result<(), AppError> {
    let active_file = pipewire_string(parametric_config_path.to_string_lossy().as_ref());
    let config = format!(
        r#"# Autogenerated by SmartEQPresetSwitcher.
# Restart PipeWire or log out/in after first setup:
#   systemctl --user restart pipewire pipewire-pulse wireplumber
#
# This creates a virtual sink backed by PipeWire filter-chain and the builtin
# param_eq filter. Route audio to "SmartEQPresetSwitcher EQ" in your desktop
# sound settings, or find its sink ID with wpctl status and run:
#   wpctl set-default <sink-ID>

context.modules = [
  {{
    name = libpipewire-module-filter-chain
    args = {{
      node.description = "SmartEQPresetSwitcher EQ"
      media.name = "SmartEQPresetSwitcher EQ"
      filter.graph = {{
        nodes = [
          {{
            type = builtin
            name = eq
            label = param_eq
            config = {{
              filename = "{active_file}"
            }}
          }}
        ]
      }}
      capture.props = {{
        node.name = "{EQ_SINK_NAME}"
        node.description = "SmartEQPresetSwitcher EQ"
        media.class = "Audio/Sink"
        audio.channels = 2
        audio.position = [ FL FR ]
      }}
      playback.props = {{
        node.passive = true
        audio.channels = 2
        audio.position = [ FL FR ]
      }}
    }}
  }}
]
"#
    );
    write_text_file_atomically(pipewire_conf, &config)
}

/// Exports the currently active preset into Linux EQ files and writes a
/// PipeWire filter-chain setup file when the active preset can be represented
/// as parametric EQ. Native `Filter:` presets are used directly; GraphicEQ-only
/// presets are converted to a 31-band parametric approximation.
pub fn export_active_preset(state: &AppState) -> Result<(), AppError> {
    export_for_reload(state)?.check_supported()
}

pub(crate) fn export_for_reload(state: &AppState) -> Result<Export, AppError> {
    let root = dirs::config_dir().ok_or(AppError::AppDataUnavailable)?;
    export_at(state, &root)
}

fn export_at(state: &AppState, root: &Path) -> Result<Export, AppError> {
    let base_dir = root.join(APP_FOLDER_NAME).join("linux-eq");
    let pipewire_conf = pipewire_config_path(root);
    let guard = state.lock()?;
    if guard.is_eq_disabled() {
        write_soft_bypass_at(&base_dir)?;
        return Ok(if pipewire_conf.try_exists()? {
            Export::Bypass
        } else {
            Export::LocalOnly
        });
    }
    let Some(content) = guard.active_preset_content()? else {
        return Ok(Export::LocalOnly);
    };

    let parametric_out = base_dir.join(PARAMETRIC_FILE);
    let graphic_out = base_dir.join("active-graphiceq-converted-parametric.txt");
    write_text_file_atomically(&base_dir.join("active-equalizerapo.txt"), &content)?;

    if has_parametric_filter_lines(&content) {
        write_text_file_atomically(&parametric_out, &content)?;
        let _ = std::fs::remove_file(graphic_out);
    } else if let Some(converted) =
        graphic_eq_to_parametric_config(&parse_graphic_eq_points(&content))
    {
        write_text_file_atomically(&parametric_out, &converted)?;
        write_text_file_atomically(&graphic_out, &converted)?;
    } else {
        // Keep unsupported directives available to manual EQ tools. An
        // existing graph must not keep processing the previous preset.
        if pipewire_conf.try_exists()? {
            write_soft_bypass_at(&base_dir)?;
            return Ok(Export::UnsupportedWithGraph);
        }
        return Ok(Export::LocalOnly);
    }
    write_pipewire_filter_chain_config(&pipewire_conf, &parametric_out)?;
    Ok(Export::FilterChain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn resolves_only_live_eq_sink_node_id() {
        let dump = br#"[
            {"id":3,"type":"PipeWire:Interface:Port","info":{"props":{"node.name":"smart-eq-preset-switcher.eq","media.class":"Audio/Sink"}}},
            {"id":4,"type":"PipeWire:Interface:Node","info":{"props":{"node.name":"smart-eq-preset-switcher.eq","media.class":"Stream/Output/Audio"}}},
            {"id":5,"type":"PipeWire:Interface:Node","info":{"props":{"node.name":"smart-eq-preset-switcher.eq.2","media.class":"Audio/Sink"}}},
            {"id":64,"type":"PipeWire:Interface:Node","info":{"props":{"node.name":"smart-eq-preset-switcher.eq","media.class":"Audio/Sink","object.serial":819}}}
        ]"#;
        assert_eq!(eq_sink_id(dump).unwrap(), Some(64));
        assert_eq!(eq_sink_id(b"[]").unwrap(), None);
        assert!(eq_sink_id(b"broken").is_err());
    }

    #[test]
    fn verifies_exact_default_node_not_description_or_variant() {
        assert!(inspected_default_is_eq(
            "id 64, type PipeWire:Interface:Node\n  * node.name = \"smart-eq-preset-switcher.eq\""
        ));
        assert!(!inspected_default_is_eq(
            "node.description = \"smart-eq-preset-switcher.eq\"\nnode.name = \"smart-eq-preset-switcher.eq.2\""
        ));
    }

    #[test]
    fn bypass_survives_restart_and_preserves_graph_and_exports() -> Result<(), AppError> {
        let root = tempfile::tempdir()?;
        let app_dir = root.path().join(APP_FOLDER_NAME);
        let exports = app_dir.join("linux-eq");
        let state = AppState::load_from_dir(app_dir.clone())?;
        {
            let mut guard = state.lock()?;
            guard.create_group("Speakers")?;
            guard.create_preset("Speakers", "Bass", Some("GraphicEQ: 20 4; 20000 0".into()))?;
            guard.apply_preset("Speakers", "Bass")?;
        }
        assert_eq!(export_at(&state, root.path())?, Export::FilterChain);
        let conf = pipewire_config_path(root.path());
        let raw = exports.join("active-equalizerapo.txt");
        let converted = exports.join("active-graphiceq-converted-parametric.txt");
        let parametric = exports.join(PARAMETRIC_FILE);
        let graph = fs::read(&conf)?;
        let curve = fs::read_to_string(&converted)?;
        assert!(curve.contains("Filter 1: ON PK Fc 20 Hz Gain 4.0 dB"));

        state.lock()?.set_eq_disabled(true)?;
        let restored = AppState::load_from_dir(app_dir)?;
        assert_eq!(export_at(&restored, root.path())?, Export::Bypass);
        assert_eq!(fs::read_to_string(&parametric)?, "Preamp: -0.1 dB\n");
        assert_eq!(fs::read(conf)?, graph);
        assert_eq!(fs::read_to_string(raw)?, "GraphicEQ: 20 4; 20000 0");
        assert_eq!(fs::read_to_string(converted)?, curve);

        restored.lock()?.apply_preset("Speakers", "Bass")?;
        assert_eq!(export_at(&restored, root.path())?, Export::FilterChain);
        assert_eq!(fs::read_to_string(parametric)?, curve);
        Ok(())
    }

    #[test]
    fn raw_preset_bypass_and_reapply_stay_local() -> Result<(), AppError> {
        let root = tempfile::tempdir()?;
        let app_dir = root.path().join(APP_FOLDER_NAME);
        let exports = app_dir.join("linux-eq");
        let state = AppState::load_from_dir(app_dir.clone())?;
        let file = root.path().join("Studio.txt");
        fs::write(&file, "Preamp: -4 dB\n")?;
        {
            let mut guard = state.lock()?;
            guard.create_group("Devices")?;
            guard.import_presets("Devices", &[file.to_string_lossy().into_owned()])?;
            guard.apply_preset("Devices", "Studio")?;
        }
        assert_eq!(export_at(&state, root.path())?, Export::LocalOnly);
        state.lock()?.set_eq_disabled(true)?;
        assert_eq!(export_at(&state, root.path())?, Export::LocalOnly);
        let restored = AppState::load_from_dir(app_dir)?;
        let snapshot = restored.lock()?.snapshot()?;
        assert!(snapshot.eq_disabled);
        assert!(snapshot.groups[0].active_preset.is_none());
        assert_eq!(
            fs::read_to_string(exports.join(PARAMETRIC_FILE))?,
            "Preamp: -0.1 dB\n"
        );
        assert_eq!(
            fs::read_to_string(exports.join("active-equalizerapo.txt"))?,
            "Preamp: -4 dB\n"
        );
        restored.lock()?.apply_preset("Devices", "Studio")?;
        assert_eq!(export_at(&restored, root.path())?, Export::LocalOnly);
        assert!(!restored.lock()?.is_eq_disabled());
        assert!(!root.path().join("pipewire").exists());
        Ok(())
    }

    #[test]
    fn first_bypass_creates_only_the_flat_shadow() -> Result<(), AppError> {
        let root = tempfile::tempdir()?;
        let app_dir = root.path().join(APP_FOLDER_NAME);
        let state = AppState::load_from_dir(app_dir.clone())?;
        state.lock()?.set_eq_disabled(true)?;
        export_at(&state, root.path())?;
        assert_eq!(
            fs::read_to_string(app_dir.join("linux-eq").join(PARAMETRIC_FILE))?,
            "Preamp: -0.1 dB\n"
        );
        assert!(!root.path().join("pipewire").exists());
        Ok(())
    }
}
