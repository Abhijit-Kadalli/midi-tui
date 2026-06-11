use crate::audio::VisualizerBuffer;
use crate::config::*;
use crate::synth::SynthEngine;
use rand::Rng;
use ratatui::prelude::*;
use ratatui::widgets::*;
use std::sync::{Arc, Mutex};

fn interpolate_rgb(c1: (u8, u8, u8), c2: (u8, u8, u8), t: f32) -> (u8, u8, u8) {
    let t = t.clamp(0.0, 1.0);
    (
        ((c1.0 as f32) + (c2.0 as f32 - c1.0 as f32) * t) as u8,
        ((c1.1 as f32) + (c2.1 as f32 - c1.1 as f32) * t) as u8,
        ((c1.2 as f32) + (c2.2 as f32 - c1.2 as f32) * t) as u8,
    )
}

fn get_cyberpunk_color(v: f32) -> Color {
    // Gradient levels:
    // 0.0 -> COLOR_BASE (30, 30, 46) - Silence
    // 0.2 -> COLOR_BLUE (137, 180, 250) - Low energy
    // 0.5 -> COLOR_MAUVE (203, 166, 247) - Medium energy
    // 0.8 -> COLOR_PEACH (250, 179, 135) - High energy
    // 1.0 -> Color::Rgb(255, 255, 255) - White peak
    let rgb = if v <= 0.2 {
        let t = v / 0.2;
        interpolate_rgb((30, 30, 46), (137, 180, 250), t)
    } else if v <= 0.5 {
        let t = (v - 0.2) / 0.3;
        interpolate_rgb((137, 180, 250), (203, 166, 247), t)
    } else if v <= 0.8 {
        let t = (v - 0.5) / 0.3;
        interpolate_rgb((203, 166, 247), (250, 179, 135), t)
    } else {
        let t = (v - 0.8) / 0.2;
        interpolate_rgb((250, 179, 135), (255, 255, 255), t)
    };
    Color::Rgb(rgb.0, rgb.1, rgb.2)
}

fn get_log_binned_magnitudes(magnitudes: &[f32], num_cols: usize, sample_rate: f32) -> Vec<f32> {
    let mut cols = vec![0.0; num_cols];
    let n = magnitudes.len(); // 256

    let min_f = 25.0f32;
    let max_f = sample_rate / 2.0; // Nyquist limit

    let log_min = min_f.ln();
    let log_max = max_f.ln();
    let step = (log_max - log_min) / (num_cols as f32);

    for i in 0..num_cols {
        let f_start = (log_min + (i as f32) * step).exp();
        let f_end = (log_min + ((i + 1) as f32) * step).exp();

        let bin_start = ((f_start * (n * 2) as f32) / sample_rate).floor() as usize;
        let bin_end = ((f_end * (n * 2) as f32) / sample_rate).ceil() as usize;

        let bin_start = bin_start.clamp(0, n - 1);
        let bin_end = bin_end.clamp(bin_start + 1, n);

        let mut max_val = 0.0f32;
        for bin in bin_start..bin_end {
            if magnitudes[bin] > max_val {
                max_val = magnitudes[bin];
            }
        }
        cols[i] = max_val;
    }
    cols
}

pub fn draw_stft_visualizer(f: &mut Frame, area: Rect, vis_buf: &Arc<Mutex<VisualizerBuffer>>) {
    let width = area.width as usize;
    let height = (area.height as usize).saturating_sub(2);
    if width <= 2 || height == 0 {
        return;
    }

    let inner_width = width - 2;
    let inner_height = height;

    // Each row of terminal height represents two steps of history using half-block representation
    let history_len = inner_height * 2;

    let fft_history = {
        let mut buf = vis_buf.lock().unwrap_or_else(|e| e.into_inner());
        buf.get_fft_history(history_len)
    };

    let sample_rate = 44100.0; // Default output target sample rate

    // Construct the colors for the 2D grid
    // Row 0 is the top pixel (newest), row history_len - 1 is the bottom pixel (oldest)
    let mut grid_colors = vec![vec![COLOR_BASE; inner_width]; history_len];

    for t in 0..history_len {
        if t >= fft_history.len() {
            break;
        }
        let magnitudes = &fft_history[t];
        let binned = get_log_binned_magnitudes(magnitudes, inner_width, sample_rate);

        for col in 0..inner_width {
            let mag = binned[col];
            // Convert to dB with noise floor at -50 dB
            let db = 20.0 * (mag + 1e-5).log10();
            let normalized = ((db + 50.0) / 50.0).clamp(0.0, 1.0);
            grid_colors[t][col] = get_cyberpunk_color(normalized);
        }
    }

    // Render using half-blocks '▄'
    let mut lines = Vec::with_capacity(inner_height);
    for row in 0..inner_height {
        let mut spans = Vec::with_capacity(inner_width);
        for col in 0..inner_width {
            // Top half-pixel is maps to history row (row * 2)
            // Bottom half-pixel maps to history row (row * 2 + 1)
            let top_color = grid_colors[row * 2][col];
            let bottom_color = grid_colors[row * 2 + 1][col];

            spans.push(Span::styled(
                "▄",
                Style::default().fg(bottom_color).bg(top_color),
            ));
        }
        lines.push(Line::from(spans));
    }

    let stft_widget = Paragraph::new(lines).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(COLOR_SURFACE0))
            .title(Span::styled(
                " Real-Time STFT Spectrogram ",
                Style::default().fg(COLOR_MAUVE).bold(),
            )),
    );

    f.render_widget(stft_widget, area);
}

// Spark/particle structure for physical keyboard note events
#[derive(Clone)]
pub struct Sparkle {
    pub x: u16,
    pub y: f32, // y rises up
    pub char_glyph: char,
    pub lifetime: f32, // fades out
}

pub fn draw_keyboard_visualizer(
    f: &mut Frame,
    area: Rect,
    synth: &Arc<Mutex<SynthEngine>>,
    sparkles: &mut Vec<Sparkle>,
) {
    let synth_locked = synth.lock().unwrap_or_else(|e| e.into_inner());

    // Map midi note range C3 (48) to B5 (83) - 3 full octaves (36 keys)
    // White keys count: 3 octaves * 7 = 21 white keys.
    // White keys notes:
    // Octave 3: 48 (C3), 50 (D3), 52 (E3), 53 (F3), 55 (G3), 57 (A3), 59 (B3)
    // Octave 4: 60 (C4), 62 (D4), 64 (E4), 65 (F4), 67 (G4), 69 (A4), 71 (B4)
    // Octave 5: 72 (C5), 74 (D5), 76 (E5), 77 (F5), 79 (G5), 81 (A5), 83 (B5)

    let white_keys = [
        48, 50, 52, 53, 55, 57, 59, 60, 62, 64, 65, 67, 69, 71, 72, 74, 76, 77, 79, 81, 83,
    ];

    let black_keys = [
        (49, 1),  // C#3
        (51, 2),  // D#3
        (54, 4),  // F#3
        (56, 5),  // G#3
        (58, 6),  // A#3
        (61, 8),  // C#4
        (63, 9),  // D#4
        (66, 11), // F#4
        (68, 12), // G#4
        (70, 13), // A#4
        (73, 15), // C#5
        (75, 16), // D#5
        (78, 18), // F#5
        (80, 19), // G#5
        (82, 20), // A#5
    ];

    let start_x = area.x;
    let start_y = area.y;
    let width = area.width;
    let height = area.height.max(4); // Need at least 4 lines for keyboard

    // Guard against underflow on small terminals (minimum 42 columns required for 21 keys of width 2)
    if width < 42 {
        let msg = " [Terminal too narrow for keyboard visualizer] ";
        let msg_len = msg.len() as u16;
        if width >= msg_len && area.height >= 1 {
            let msg_x = start_x + (width - msg_len) / 2;
            let msg_y = start_y + area.height / 2;
            f.render_widget(
                Paragraph::new(msg)
                    .alignment(Alignment::Center)
                    .style(Style::default().fg(COLOR_SUBTEXT).italic()),
                Rect {
                    x: msg_x,
                    y: msg_y,
                    width: msg_len,
                    height: 1,
                },
            );
        }
        return;
    }

    // Calculate layout: 21 white keys.
    // Each white key is `key_width` characters wide
    let key_width = (width / 21).clamp(2, 5);
    let total_kbd_width = key_width * 21;
    let offset_x = start_x + (width - total_kbd_width) / 2;

    // Tick sparkles lifetime and y position
    let mut rng = rand::thread_rng();
    for sparkle in sparkles.iter_mut() {
        sparkle.y -= 0.15; // float upwards
        sparkle.lifetime -= 0.05;
        // Float horizontal drift slightly
        if rng.gen_bool(0.3) {
            if rng.gen_bool(0.5) {
                sparkle.x = sparkle.x.saturating_add(1);
            } else {
                sparkle.x = sparkle.x.saturating_sub(1);
            }
        }
    }
    sparkles.retain(|s| s.lifetime > 0.0 && s.y >= start_y as f32);

    // Trigger new sparkles from currently active synth voices
    for voice in &synth_locked.voices {
        if !voice.envelope.is_idle() && voice.note >= 48 && voice.note <= 83 {
            // Find key's visual position to emit sparkles
            let note = voice.note;
            let mut key_x = offset_x;

            if let Some(pos) = white_keys.iter().position(|&k| k == note) {
                key_x += pos as u16 * key_width + key_width / 2;
            } else if let Some(idx) = black_keys.iter().position(|&(k, _)| k == note) {
                let (_, w_pos) = black_keys[idx];
                key_x += w_pos as u16 * key_width;
            }

            if rng.gen_bool(0.12) {
                // limit spawn rate
                let glyphs = ['*', '+', 'o', '°', '✧', '♦'];
                let glyph = glyphs[rng.gen_range(0..glyphs.len())];
                sparkles.push(Sparkle {
                    x: key_x,
                    y: (start_y + height - 2) as f32,
                    char_glyph: glyph,
                    lifetime: 1.0,
                });
            }
        }
    }

    // 1. Render White Keys (Base layers)
    for y_offset in 0..height - 1 {
        let draw_y = start_y + y_offset;
        for (i, &note) in white_keys.iter().enumerate() {
            let key_x_start = offset_x + i as u16 * key_width;

            // Check if active
            let is_active = synth_locked
                .voices
                .iter()
                .any(|v| v.note == note && !v.envelope.is_idle());

            let style = if is_active {
                Style::default().bg(COLOR_GREEN).fg(COLOR_BASE)
            } else {
                Style::default()
                    .bg(Color::Rgb(240, 240, 240))
                    .fg(Color::Rgb(80, 80, 80))
            };

            for x_offset in 0..key_width - 1 {
                let char_to_draw = if y_offset == height - 2 && x_offset == key_width / 2 {
                    // Draw a label for the starting notes of octaves
                    if note == 48 {
                        '3'
                    } else if note == 60 {
                        '4'
                    } else if note == 72 {
                        '5'
                    } else {
                        ' '
                    }
                } else {
                    ' '
                };

                f.buffer_mut()
                    .get_mut(key_x_start + x_offset, draw_y)
                    .set_char(char_to_draw)
                    .set_style(style);
            }

            // Draw dark separator line between white keys
            for y_sep in 0..height - 1 {
                f.buffer_mut()
                    .get_mut(key_x_start + key_width - 1, start_y + y_sep)
                    .set_char('│')
                    .set_style(Style::default().bg(COLOR_BASE).fg(COLOR_SURFACE0));
            }
        }
    }

    // 2. Render Black Keys (Overlay on top of white keys, occupying top half)
    let black_key_height = (height - 1) * 2 / 3; // Occupy top 66%
    for y_offset in 0..black_key_height {
        let draw_y = start_y + y_offset;
        for &(note, w_idx) in &black_keys {
            let key_x_center = offset_x + w_idx as u16 * key_width;

            let is_active = synth_locked
                .voices
                .iter()
                .any(|v| v.note == note && !v.envelope.is_idle());

            let style = if is_active {
                Style::default().bg(COLOR_MAUVE).fg(COLOR_BASE)
            } else {
                Style::default().bg(COLOR_SURFACE0).fg(COLOR_TEXT)
            };

            // Black key is 1 or 2 characters wide depending on white key width
            let bk_width = (key_width / 2).max(1);
            let start_bk = key_x_center - bk_width / 2;

            for x_offset in 0..bk_width {
                f.buffer_mut()
                    .get_mut(start_bk + x_offset, draw_y)
                    .set_char('█')
                    .set_style(style);
            }
        }
    }

    // 3. Render Floating Sparkles/Particles
    for sparkle in sparkles {
        let s_x = sparkle.x;
        let s_y = sparkle.y.round() as u16;

        if s_x >= start_x && s_x < start_x + width && s_y >= start_y && s_y < start_y + height - 1 {
            let mut style = Style::default().fg(COLOR_YELLOW).bold();
            // Fade particles out based on lifetime
            if sparkle.lifetime < 0.3 {
                style = style.fg(COLOR_SUBTEXT);
            } else if sparkle.lifetime < 0.6 {
                style = style.fg(COLOR_TEAL);
            }

            f.buffer_mut()
                .get_mut(s_x, s_y)
                .set_char(sparkle.char_glyph)
                .set_style(style);
        }
    }

    // Render title block
    let kbd_block = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(COLOR_SURFACE0))
        .title(Span::styled(
            " Polyphonic Keyboard Visualizer ",
            Style::default().fg(COLOR_MAUVE).bold(),
        ));

    f.render_widget(kbd_block, area);
}
