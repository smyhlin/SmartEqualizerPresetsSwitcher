//! Magnitude preview of the EQ in a draft, not a simulation of channel routing.

use crate::ResponsePlot;
use slint::{Color, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};
use std::f64::consts::{FRAC_1_SQRT_2, LN_2, PI};
use std::fmt::Write;
use std::str::SplitWhitespace;
use std::sync::LazyLock;

const SAMPLES: usize = 201;
const SAMPLE_RATE: f64 = 48_000.0;
// Recomputed while typing. Bound both the input scan and the number of DSP stages.
const MAX_BYTES: usize = 128 * 1024;
const MAX_COMMANDS: usize = 256;

type Curve = [f64; SAMPLES];

// GraphicEQ interpolates in log frequency; biquads use bilinear-prewarped frequency.
static GRID: LazyLock<[(f64, f64); SAMPLES]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let log_hz = 20.0_f64.log10() + 3.0 * i as f64 / (SAMPLES - 1) as f64;
        (log_hz, (PI * 10.0_f64.powf(log_hz) / SAMPLE_RATE).tan())
    })
});

pub(crate) fn plot(text: &str) -> ResponsePlot {
    let mut partial = text.len() > MAX_BYTES;
    let text = if partial {
        // Stop at a complete line, including when the byte limit bisects a UTF-8 character.
        let end = text.as_bytes()[..MAX_BYTES]
            .iter()
            .rposition(|&b| b == b'\n')
            .unwrap_or(0);
        &text[..end]
    } else {
        text
    };
    let mut gains = [0.0; SAMPLES];
    let mut filters = 0;
    let mut graphic_points = 0;
    let mut preamp: Option<f64> = None;
    let commands = text
        .trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|line| {
            let line = line.split('#').next()?.trim();
            if line.starts_with(';') || line.starts_with("//") {
                return None;
            }
            let (key, value) = line.split_once(':')?;
            Some((key.trim(), value.trim()))
        });
    for (i, (key, value)) in commands.enumerate() {
        if i == MAX_COMMANDS {
            partial = true;
            break;
        }
        if key.eq_ignore_ascii_case("preamp") {
            let mut words = value.split_whitespace();
            if let Some(db) = gain(&mut words).filter(|_| words.next().is_none()) {
                *preamp.get_or_insert(0.0) += db;
            } else {
                partial = true;
            }
        } else if key.eq_ignore_ascii_case("graphiceq") || key.eq_ignore_ascii_case("graphicq") {
            graphic_points += add_graphic(value, &mut gains, &mut partial);
        } else if is_filter(key) {
            let mut words = value.split_whitespace();
            let state = words.next().unwrap_or_default();
            if state.eq_ignore_ascii_case("off") {
                continue;
            }
            if state.eq_ignore_ascii_case("on") && add_filter(words, &mut gains).is_some() {
                filters += 1;
            } else {
                partial = true;
            }
        } else {
            partial = true;
        }
    }

    let mut summary = String::new();
    if filters > 0 {
        write!(
            summary,
            "{filters} filter{}",
            if filters == 1 { "" } else { "s" }
        )
        .unwrap();
    }
    if graphic_points > 0 {
        if filters > 0 {
            summary.push_str(" · GraphicEQ");
        } else {
            write!(
                summary,
                "GraphicEQ · {graphic_points} point{}",
                if graphic_points == 1 { "" } else { "s" }
            )
            .unwrap();
        }
    }
    if let Some(db) = preamp {
        if !summary.is_empty() {
            summary.push_str(" · ");
        }
        let sign = if db < 0.0 {
            "−"
        } else if db > 0.0 {
            "+"
        } else {
            ""
        };
        write!(summary, "{sign}{:.2}", db.abs()).unwrap();
        summary.truncate(summary.trim_end_matches('0').trim_end_matches('.').len());
        summary.push_str(" dB preamp");
    }
    if summary.is_empty() {
        return ResponsePlot {
            partial,
            summary: if partial {
                "No supported EQ"
            } else {
                "No active EQ"
            }
            .into(),
            ..Default::default()
        };
    }

    // Keep zero centered and expand in 6 dB increments instead of flattening
    // deep notches against the lower edge of the plot.
    let mut points = Vec::with_capacity(SAMPLES);
    let mut extent = 12.0_f64;
    for db in gains {
        let db = db + preamp.unwrap_or_default();
        extent = extent.max(db.abs());
        points.push(db as f32);
    }
    let limit = (extent / 6.0).ceil() * 6.0;
    ResponsePlot {
        limit: limit as i32,
        points: ModelRc::new(VecModel::from(points)),
        summary: summary.into(),
        partial,
    }
}

// A Slint software Path can blend its entire antialiased edge again on each
// partial cursor repaint. Rasterize once per curve, size or theme instead.
pub(crate) fn trace(curve: ResponsePlot, w: f32, h: f32, stroke: f32, ink: Color) -> Image {
    use tiny_skia::{LineJoin, Paint, PathBuilder, PixmapMut, Stroke, Transform};

    let width = w.round() as u32;
    let height = h.round() as u32;
    if width == 0 || height == 0 || curve.points.row_count() < 2 {
        return Image::default();
    }
    let mut path = PathBuilder::new();
    let step = (w - stroke) / (curve.points.row_count() - 1) as f32;
    let scale = (h - stroke) / (2.0 * curve.limit as f32);
    for (i, db) in curve.points.iter().enumerate() {
        let x = stroke / 2.0 + i as f32 * step;
        let y = h / 2.0 - db * scale;
        if i == 0 {
            path.move_to(x, y);
        } else {
            path.line_to(x, y);
        }
    }
    let Some(path) = path.finish() else {
        return Image::default();
    };
    let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    let Some(mut canvas) = PixmapMut::from_bytes(pixels.make_mut_bytes(), width, height) else {
        return Image::default();
    };
    let mut paint = Paint::default();
    paint.set_color_rgba8(ink.red(), ink.green(), ink.blue(), ink.alpha());
    let style = Stroke {
        width: stroke,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    canvas.stroke_path(&path, &paint, &style, Transform::identity(), None);
    Image::from_rgba8_premultiplied(pixels)
}

fn is_filter(key: &str) -> bool {
    let mut words = key.split_whitespace();
    words
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case("filter"))
        && words
            .next()
            .is_none_or(|index| index.parse::<usize>().is_ok())
        && words.next().is_none()
}

fn expect(words: &mut SplitWhitespace<'_>, keyword: &str) -> Option<()> {
    words.next()?.eq_ignore_ascii_case(keyword).then_some(())
}

// Accept both "80 Hz" and "80Hz". GraphicEQ normally omits the units.
fn number(words: &mut SplitWhitespace<'_>, unit: &str, required: bool) -> Option<f64> {
    let token = words.next()?;
    let split = token.len().saturating_sub(unit.len());
    let raw = if token.get(split..)?.eq_ignore_ascii_case(unit) {
        &token[..split]
    } else {
        if required
            || words
                .clone()
                .next()
                .is_some_and(|word| word.eq_ignore_ascii_case(unit))
        {
            expect(words, unit)?;
        }
        token
    };
    raw.parse::<f64>().ok().filter(|n| n.is_finite())
}

fn gain(words: &mut SplitWhitespace<'_>) -> Option<f64> {
    number(words, "dB", true).filter(|db| db.abs() <= 240.0)
}

#[derive(Clone, Copy)]
enum Kind {
    Peak,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
}

fn add_filter(mut words: SplitWhitespace<'_>, gains: &mut Curve) -> Option<()> {
    use Kind::*;
    let name = words.next()?;
    let kind = if name.eq_ignore_ascii_case("PK") || name.eq_ignore_ascii_case("PEQ") {
        Peak
    } else if name.eq_ignore_ascii_case("LS") || name.eq_ignore_ascii_case("LSC") {
        LowShelf
    } else if name.eq_ignore_ascii_case("HS") || name.eq_ignore_ascii_case("HSC") {
        HighShelf
    } else if name.eq_ignore_ascii_case("LP") || name.eq_ignore_ascii_case("LPQ") {
        LowPass
    } else if name.eq_ignore_ascii_case("HP") || name.eq_ignore_ascii_case("HPQ") {
        HighPass
    } else {
        return None;
    };
    expect(&mut words, "Fc")?;
    let hz = number(&mut words, "Hz", true).filter(|f| (0.001..SAMPLE_RATE / 2.0).contains(f))?;
    let omega = 2.0 * PI * hz / SAMPLE_RATE;
    let a = match kind {
        LowPass | HighPass => 1.0,
        _ => {
            expect(&mut words, "Gain")?;
            10.0_f64.powf(gain(&mut words)? / 40.0)
        }
    };
    let q = match words.next() {
        Some(key) if key.eq_ignore_ascii_case("Q") => words.next()?.parse::<f64>().ok()?,
        Some(key) if key.eq_ignore_ascii_case("BW") => {
            expect(&mut words, "Oct")?;
            let octaves = words.next()?.parse::<f64>().ok()?;
            0.5 / (LN_2 * 0.5 * octaves * omega / omega.sin()).sinh()
        }
        None if !matches!(kind, Peak) => FRAC_1_SQRT_2,
        _ => return None,
    };
    // Reject unfinished or extreme draft values before squaring ratios and taking logs.
    if words.next().is_some() || !(1e-6..=1e6).contains(&q) {
        return None;
    }

    // Squared magnitudes of the RBJ biquads in s = j tan(w/2) / tan(w0/2).
    // This form avoids subtracting nearly equal cosine terms at low frequencies.
    let center = (omega * 0.5).tan();
    for (db, &(_, warped)) in gains.iter_mut().zip(GRID.iter()) {
        let r2 = (warped / center).powi(2);
        let damping = r2 / (q * q);
        let power = match kind {
            Peak => {
                let delta = (1.0 - r2).powi(2);
                (delta + damping * a * a) / (delta + damping / (a * a))
            }
            LowShelf | HighShelf => {
                let low = (a - r2).powi(2) + a * damping;
                let high = (1.0 - a * r2).powi(2) + a * damping;
                a * a
                    * if matches!(kind, LowShelf) {
                        low / high
                    } else {
                        high / low
                    }
            }
            LowPass | HighPass => {
                let numerator = if matches!(kind, LowPass) {
                    1.0
                } else {
                    r2 * r2
                };
                numerator / ((1.0 - r2).powi(2) + damping)
            }
        };
        *db += 10.0 * power.log10();
    }
    Some(())
}

fn graphic_point(pair: &str) -> Option<(f64, f64)> {
    let mut words = pair.split_whitespace();
    let hz = number(&mut words, "Hz", false)?;
    let db = number(&mut words, "dB", false)?;
    (hz > 0.0 && db.abs() <= 240.0 && words.next().is_none()).then(|| (hz.log10(), db))
}

fn add_graphic(value: &str, gains: &mut Curve, partial: &mut bool) -> usize {
    let mut points = Vec::new();
    for pair in value.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(point) = graphic_point(pair) {
            points.push(point);
        } else {
            *partial = true;
        }
    }
    if points.is_empty() {
        *partial = true;
        return 0;
    }
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    points.dedup_by(|a, b| a.0 == b.0);
    let mut left = 0;
    for (db, &(x, _)) in gains.iter_mut().zip(GRID.iter()) {
        while left + 1 < points.len() && points[left + 1].0 <= x {
            left += 1;
        }
        let (x0, y0) = points[left];
        *db += match points.get(left + 1) {
            Some(&(x1, y1)) if x > x0 => y0 + (y1 - y0) * (x - x0) / (x1 - x0),
            _ => y0,
        };
    }
    points.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(plot: &ResponsePlot, index: usize) -> f32 {
        plot.points.row_data(index).unwrap()
    }

    #[test]
    fn routing_is_partial_but_supported_filters_still_combine() {
        let result = plot(
            "Copy: LFE=0.5*L+0.5*R\n\
             Filter 1: ON HPQ Fc 35 Hz Q 0.70\n\
             Filter 2: ON LS Fc 80 Hz Gain 3.5 dB Q 0.70\n\
             Filter 3: ON PK Fc 55 Hz Gain 2.0 dB Q 1.00",
        );
        assert!(result.partial);
        assert_eq!(result.summary, "3 filters");
        assert!(at(&result, 0) < -6.0);
        assert!(at(&result, 29) > 3.0);
        assert!(at(&result, 200).abs() < 0.01);
    }

    #[test]
    fn graphic_interpolates_log_hz_and_expands_scale_for_extremes() {
        let result = plot("Preamp: -2 dB\nGraphicEQ: 20000 22; 20 -18; 20 0;\nPreamp: -1 dB");
        assert!(!result.partial);
        assert_eq!(at(&result, 0), -21.0);
        assert_eq!(at(&result, 100), -1.0);
        assert_eq!(at(&result, 200), 19.0);
        assert_eq!(result.limit, 24);
    }

    #[test]
    fn shelves_peak_and_pass_filters_have_expected_center_gains() {
        for (params, expected) in [
            ("HP Fc 20 Hz", -3.0103),
            ("LP Fc 20 Hz", -3.0103),
            ("LPQ Fc 20 Hz Q 0.5", -6.0206),
            ("HS Fc 20 Hz Gain 6 dB", 3.0),
            ("LSC Fc 20 Hz Gain -8 dB Q 0.7", -4.0),
            ("PK Fc 20 Hz Gain 6 dB Q 1", 6.0),
        ] {
            let result = plot(&format!("filter: on {params} # comment"));
            assert!(!result.partial);
            assert!((at(&result, 0) - expected).abs() < 0.001, "{params}");
        }
    }

    #[test]
    fn oversized_drafts_stop_at_a_complete_line() {
        let mut draft = String::from("Preamp: 3 dB\nPreamp: -5 dB");
        draft.push_str(&" ".repeat(MAX_BYTES - draft.len() - 1));
        draft.push_str("é\nPreamp: 2 dB");
        let result = plot(&draft);
        assert!(result.partial);
        assert_eq!(at(&result, 100), 3.0);
    }

    #[test]
    fn ignored_and_invalid_drafts_do_not_imply_a_flat_response() {
        let inactive = plot("# Preamp: 6 dB\nFilter 1: OFF HP Fc 500 Hz");
        assert!(!inactive.partial);
        assert_eq!(inactive.points.row_count(), 0);
        let invalid = plot(
            "Preamp: NaN dB\n\
             Filter: ON PK Fc 50 Hz Gain 3 dB Q 0\n\
             Filter: ON LP Fc 24000 Hz\n\
             GraphicEQ: inf 0; 60 -inf; 0 1",
        );
        assert!(invalid.partial);
        assert_eq!(invalid.points.row_count(), 0);
    }
}
