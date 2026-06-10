mod app;
mod audio;
mod config;
mod midi;
mod sequencer;
mod synth;
mod ui;

use crate::app::App;
use crate::ui::draw_main_ui;
use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::prelude::*;
use std::io;
use std::time::{Duration, Instant};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Setup terminal
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    // Set panic hook to ensure terminal raw mode is disabled on panics
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        let _ = disable_raw_mode();
        let mut out = io::stdout();
        let _ = execute!(out, LeaveAlternateScreen, DisableMouseCapture);
        original_hook(panic_info);
    }));

    let run_result = run(&mut terminal);

    // Restore terminal
    let _ = disable_raw_mode();
    let _ = execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    );
    let _ = terminal.show_cursor();

    match run_result {
        Ok(_) => Ok(()),
        Err(e) => {
            eprintln!("Application Error: {:?}", e);
            std::process::exit(1);
        }
    }
}

fn run(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
) -> Result<(), Box<dyn std::error::Error>> {
    // Create App state
    let mut app = App::new()?;

    let mut last_tick = Instant::now();
    let mut last_seq_tick = Instant::now();
    let render_interval = Duration::from_millis(16); // ~60 FPS update rate

    'main_loop: loop {
        // Render main TUI Frame
        terminal.draw(|f| {
            draw_main_ui(
                f,
                &app.sequencer,
                &app.audio_engine.synth,
                &app.midi_manager,
                &app.audio_engine.visualizer_buf,
                app.active_tab,
                &mut app.piano_roll_state,
                app.focused_synth_field,
                app.focused_mixer_field,
                app.focused_mixer_track,
                app.selected_device_idx,
                &mut app.modal_state,
                &mut app.sparkles,
            );
        })?;

        // 1. Precise sequencer playback playhead calculations
        if app.sequencer.is_playing {
            let seq_tick_duration = app.sequencer.tick_duration();
            let elapsed = last_seq_tick.elapsed();

            if elapsed >= seq_tick_duration {
                // Multi-ticking if thread slept too long to prevent latency drag
                let ticks_to_advance = (elapsed.as_micros() / seq_tick_duration.as_micros()) as u32;
                let ticks_run = ticks_to_advance.min(4);
                for _ in 0..ticks_run {
                    app.sequencer.advance_tick(&app.audio_engine.synth);
                }
                // Carry over the remainder to prevent tempo drift (H1)
                last_seq_tick += seq_tick_duration * ticks_run;
                // Resync if the scheduler lags too far behind
                if last_seq_tick.elapsed() > seq_tick_duration * 2 {
                    last_seq_tick = Instant::now();
                }
            }
        } else {
            // Keep playback timer sync updated
            last_seq_tick = Instant::now();
        }

        // 2. Process real-time live recording input queues
        app.process_recording_events();

        // 3. Process active virtual QWERTY keys hold/release debounce ticks
        app.tick_virtual_keys();

        // Check MIDI connection status periodically
        app.update_midi_connection();

        // Clear any deferred dead voices to run their destructors on the main thread
        app.clear_dead_voices();

        // 4. Process asynchronous terminal keyboard/mouse inputs
        let timeout = render_interval
            .checked_sub(last_tick.elapsed())
            .unwrap_or(Duration::from_millis(1));

        if event::poll(timeout)? {
            let mut first = true;
            while first || event::poll(Duration::ZERO)? {
                first = false;
                match event::read()? {
                    Event::Key(key) => {
                        // Trigger key presses, if it returns true, request exit
                        if app.trigger_key_press(key) {
                            break 'main_loop;
                        }
                    }
                    Event::Mouse(mouse) => {
                        app.handle_mouse_click(mouse);
                    }
                    _ => {}
                }
            }
        }

        last_tick = Instant::now();
    }

    Ok(())
}
