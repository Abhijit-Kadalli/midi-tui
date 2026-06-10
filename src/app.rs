use crate::audio::AudioEngine;
use crate::midi::{MidiManager, MidiRecordEvent, keyboard_key_to_note};
use crate::sequencer::Sequencer;
use crate::synth::{InstrumentType, SynthEngine, Waveform};
use crate::ui::visualizers::Sparkle;
use crate::ui::{
    ActiveTab, ModalState, mixer::MixerFocusField, piano_roll::PianoRollState,
    synth_editor::SynthFocusField,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use std::fs;
use std::sync::Arc;

pub struct App {
    pub active_tab: ActiveTab,
    pub sequencer: Sequencer,
    pub audio_engine: AudioEngine,
    pub midi_manager: MidiManager,

    // View states
    pub piano_roll_state: PianoRollState,
    pub focused_synth_field: SynthFocusField,
    pub focused_mixer_field: MixerFocusField,
    pub focused_mixer_track: usize,
    pub selected_device_idx: usize,
    pub modal_state: ModalState,
    pub sparkles: Vec<Sparkle>,

    // Recording helper states
    pub recording_rx: std::sync::mpsc::Receiver<MidiRecordEvent>,
    pub recording_tx: std::sync::mpsc::Sender<MidiRecordEvent>,
    pub active_recorded_notes: std::collections::HashMap<(u8, usize), (u32, u8)>, // (note, track_idx) -> (start_tick, velocity)
    pub active_virtual_keys: std::collections::HashMap<u8, (std::time::Instant, usize)>, // note -> (last_press_time, track_idx)
    pub last_midi_check: std::time::Instant,
}

impl App {
    pub fn new() -> Result<Self, anyhow::Error> {
        let audio_engine = AudioEngine::new()?;
        let midi_manager = MidiManager::new();

        let (recording_tx, recording_rx) = std::sync::mpsc::channel();

        let app = Self {
            active_tab: ActiveTab::Sequencer,
            sequencer: Sequencer::new(),
            audio_engine,
            midi_manager,
            piano_roll_state: PianoRollState::default(),
            focused_synth_field: SynthFocusField::InstrumentType,
            focused_mixer_field: MixerFocusField::TrackVolume,
            focused_mixer_track: 0,
            selected_device_idx: 0,
            modal_state: ModalState {
                show_save: false,
                save_input: String::new(),
                show_load: false,
                load_files: Vec::new(),
                load_selected_idx: 0,
                toast_message: None,
                toast_expires: None,
            },
            sparkles: Vec::new(),
            recording_rx,
            recording_tx,
            active_recorded_notes: std::collections::HashMap::new(),
            active_virtual_keys: std::collections::HashMap::new(),
            last_midi_check: std::time::Instant::now(),
        };
        app.midi_manager.is_recording.store(
            app.sequencer.is_recording,
            std::sync::atomic::Ordering::Relaxed,
        );
        Ok(app)
    }

    pub fn update_midi_connection(&mut self) {
        if self.last_midi_check.elapsed() >= std::time::Duration::from_secs(1) {
            self.last_midi_check = std::time::Instant::now();
            let synth = Arc::clone(&self.audio_engine.synth);
            self.midi_manager.check_connection(&synth);
        }
    }

    pub fn trigger_toast(&mut self, msg: &str) {
        self.modal_state.toast_message = Some(msg.to_string());
        self.modal_state.toast_expires =
            Some(std::time::Instant::now() + std::time::Duration::from_millis(1500));
    }

    pub fn trigger_key_press(&mut self, key_event: KeyEvent) -> bool {
        // --- MODAL HANDLING INPUT ---
        if self.modal_state.show_save {
            match key_event.code {
                KeyCode::Enter => {
                    self.save_project();
                }
                KeyCode::Esc => {
                    self.modal_state.show_save = false;
                }
                KeyCode::Char(c) => {
                    self.modal_state.save_input.push(c);
                }
                KeyCode::Backspace => {
                    self.modal_state.save_input.pop();
                }
                _ => {}
            }
            return false; // key consumed
        }

        if self.modal_state.show_load {
            match key_event.code {
                KeyCode::Up => {
                    if !self.modal_state.load_files.is_empty() {
                        if self.modal_state.load_selected_idx > 0 {
                            self.modal_state.load_selected_idx -= 1;
                        } else {
                            self.modal_state.load_selected_idx =
                                self.modal_state.load_files.len() - 1;
                        }
                    }
                }
                KeyCode::Down => {
                    if !self.modal_state.load_files.is_empty() {
                        self.modal_state.load_selected_idx = (self.modal_state.load_selected_idx
                            + 1)
                            % self.modal_state.load_files.len();
                    }
                }
                KeyCode::Enter => {
                    self.load_project();
                }
                KeyCode::Esc => {
                    self.modal_state.show_load = false;
                }
                _ => {}
            }
            return false; // key consumed
        }

        // --- GLOBAL KEYBINDINGS ---
        // Tab switching: 1 to 5 keys
        if key_event.modifiers.is_empty() {
            match key_event.code {
                KeyCode::Char('1') => {
                    self.active_tab = ActiveTab::Sequencer;
                    return false;
                }
                KeyCode::Char('2') => {
                    self.active_tab = ActiveTab::SynthEditor;
                    return false;
                }
                KeyCode::Char('3') => {
                    self.active_tab = ActiveTab::Mixer;
                    return false;
                }
                KeyCode::Char('4') => {
                    self.midi_manager.refresh_ports();
                    self.active_tab = ActiveTab::Devices;
                    return false;
                }
                KeyCode::Char('5') => {
                    self.active_tab = ActiveTab::Help;
                    return false;
                }
                _ => {}
            }
        }

        // Global transport bindings
        match key_event.code {
            KeyCode::Char('q') => {
                return true; // request app exit
            }
            KeyCode::Char(' ') => {
                if self.active_tab != ActiveTab::Sequencer {
                    self.toggle_play();
                } else {
                    let cursor_pitch = self.piano_roll_state.cursor_pitch;
                    let cursor_tick = self.piano_roll_state.cursor_tick;
                    let track_idx = self.piano_roll_state.active_track_idx;
                    self.toggle_or_add_note(track_idx, cursor_pitch, cursor_tick, true);
                }
                return false;
            }
            KeyCode::Char('P') => {
                self.toggle_play();
                return false;
            }
            KeyCode::Char('p') => {
                if self.active_tab != ActiveTab::Sequencer
                    && self.active_tab != ActiveTab::SynthEditor
                {
                    self.toggle_play();
                    return false;
                }
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                if self.active_tab != ActiveTab::Devices {
                    self.toggle_record();
                    return false;
                }
            }
            KeyCode::Char('e') if key_event.modifiers.contains(KeyModifiers::CONTROL) => {
                self.export_midi();
                return false;
            }
            KeyCode::Char('s') if key_event.modifiers.contains(KeyModifiers::CONTROL) => {
                self.modal_state.show_save = true;
                self.modal_state.save_input = String::new();
                return false;
            }
            KeyCode::Char('o') if key_event.modifiers.contains(KeyModifiers::CONTROL) => {
                self.open_load_modal();
                return false;
            }
            _ => {}
        }

        // --- OFFLINE COMPUTER VIRTUAL PIANO KEYS PLAYING ---
        if (self.active_tab == ActiveTab::Sequencer || self.active_tab == ActiveTab::SynthEditor)
            && let KeyCode::Char(c) = key_event.code
            && let Some(note) = keyboard_key_to_note(c)
        {
            let track_idx = self.piano_roll_state.active_track_idx;

            // Update active virtual key repeat timestamp
            if let Some((last_press, _)) = self.active_virtual_keys.get_mut(&note) {
                *last_press = std::time::Instant::now();
            } else {
                // First press: Audio note trigger
                self.audio_engine
                    .synth
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .note_on(track_idx, note, 0.8);

                // If recording, register note-on event
                if self.sequencer.is_recording && self.sequencer.is_playing {
                    self.active_recorded_notes
                        .insert((note, track_idx), (self.sequencer.current_tick, 100));
                    let _ = self.recording_tx.send(MidiRecordEvent::NoteOn {
                        note,
                        velocity: 100,
                        track_idx,
                    });
                }

                self.active_virtual_keys
                    .insert(note, (std::time::Instant::now(), track_idx));
            }

            return false;
        }

        // --- TAB-SPECIFIC INPUT HANDLERS ---
        match self.active_tab {
            ActiveTab::Sequencer => self.handle_piano_roll_input(key_event),
            ActiveTab::SynthEditor => self.handle_synth_input(key_event),
            ActiveTab::Mixer => self.handle_mixer_input(key_event),
            ActiveTab::Devices => self.handle_device_input(key_event),
            ActiveTab::Help => {}
        }

        false
    }

    fn toggle_play(&mut self) {
        self.sequencer.is_playing = !self.sequencer.is_playing;
        if !self.sequencer.is_playing {
            if self.sequencer.is_recording {
                self.flush_pending_recorded_notes();
            }
            self.audio_engine
                .synth
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .all_notes_off();
            self.sequencer.is_recording = false;
        } else {
            self.sequencer
                .trigger_current_tick_notes(&self.audio_engine.synth);
        }
        self.midi_manager.is_recording.store(
            self.sequencer.is_recording,
            std::sync::atomic::Ordering::Relaxed,
        );
        self.trigger_toast(if self.sequencer.is_playing {
            "▶ PLAYBACK STARTED"
        } else {
            "■ PLAYBACK STOPPED"
        });
    }

    fn toggle_record(&mut self) {
        self.sequencer.is_recording = !self.sequencer.is_recording;
        if self.sequencer.is_recording {
            self.sequencer.is_playing = true; // Auto start playing
            self.active_recorded_notes.clear();
            self.sequencer
                .trigger_current_tick_notes(&self.audio_engine.synth);
        } else {
            self.flush_pending_recorded_notes();
        }
        self.midi_manager.is_recording.store(
            self.sequencer.is_recording,
            std::sync::atomic::Ordering::Relaxed,
        );
        self.trigger_toast(if self.sequencer.is_recording {
            "● RECORDING ARMED"
        } else {
            "○ RECORDING MUTED"
        });
    }
    pub fn process_recording_events(&mut self) {
        // Dequeue and process MIDI events recorded on the fly
        while let Ok(event) = self.recording_rx.try_recv() {
            match event {
                MidiRecordEvent::NoteOn {
                    note,
                    velocity,
                    track_idx,
                } => {
                    if self.sequencer.is_recording && self.sequencer.is_playing {
                        self.active_recorded_notes
                            .insert((note, track_idx), (self.sequencer.current_tick, velocity));
                    }
                }
                MidiRecordEvent::NoteOff { note, track_idx } => {
                    if let Some((start_tick, velocity)) =
                        self.active_recorded_notes.remove(&(note, track_idx))
                    {
                        // Calculate duration, correctly accounting for loop wrap-around
                        let duration = if self.sequencer.current_tick >= start_tick {
                            self.sequencer.current_tick - start_tick
                        } else {
                            (self.sequencer.max_ticks - start_tick) + self.sequencer.current_tick
                        };
                        let duration = duration.max(1);
                        self.sequencer
                            .add_note(track_idx, note, start_tick, duration, velocity);
                    }
                }
                MidiRecordEvent::ControlChange { controller, value } => {
                    let _ = (controller, value);
                }
            }
        }
    }

    pub fn tick_virtual_keys(&mut self) {
        let now = std::time::Instant::now();
        let timeout = std::time::Duration::from_millis(600); // timeout for key repeats (600ms exceeds typical OS repeat delays)

        let mut keys_to_remove = Vec::new();

        for (&note, (last_press, track_idx)) in self.active_virtual_keys.iter() {
            if now.duration_since(*last_press) > timeout {
                keys_to_remove.push((note, *track_idx));
            }
        }

        for (note, track_idx) in keys_to_remove {
            self.active_virtual_keys.remove(&note);
            self.audio_engine
                .synth
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .note_off(track_idx, note);
            if self.sequencer.is_recording && self.sequencer.is_playing {
                let _ = self
                    .recording_tx
                    .send(MidiRecordEvent::NoteOff { note, track_idx });
            }
        }
    }

    // Piano roll interactive navigation and editing
    fn handle_piano_roll_input(&mut self, key_event: KeyEvent) {
        let snap = self.sequencer.snap_division;

        match key_event.code {
            KeyCode::Up => {
                // Shift transposes selected note pitch, normal arrow moves cursor
                if key_event.modifiers.contains(KeyModifiers::SHIFT) {
                    if let Some(note_idx) = self.piano_roll_state.selected_note_idx {
                        let active_track =
                            &mut self.sequencer.tracks[self.piano_roll_state.active_track_idx];
                        if let Some(note) = active_track.notes.get_mut(note_idx)
                            && note.pitch < 127
                        {
                            note.pitch += 1;
                            self.piano_roll_state.cursor_pitch = note.pitch;
                        }
                    }
                } else if self.piano_roll_state.cursor_pitch < 127 {
                    self.piano_roll_state.cursor_pitch += 1;
                }
            }
            KeyCode::Down => {
                if key_event.modifiers.contains(KeyModifiers::SHIFT) {
                    if let Some(note_idx) = self.piano_roll_state.selected_note_idx {
                        let active_track =
                            &mut self.sequencer.tracks[self.piano_roll_state.active_track_idx];
                        if let Some(note) = active_track.notes.get_mut(note_idx)
                            && note.pitch > 0
                        {
                            note.pitch -= 1;
                            self.piano_roll_state.cursor_pitch = note.pitch;
                        }
                    }
                } else if self.piano_roll_state.cursor_pitch > 0 {
                    self.piano_roll_state.cursor_pitch -= 1;
                }
            }
            KeyCode::Left => {
                if key_event.modifiers.contains(KeyModifiers::SHIFT) {
                    // Shrink selected note duration
                    if let Some(note_idx) = self.piano_roll_state.selected_note_idx {
                        let active_track =
                            &mut self.sequencer.tracks[self.piano_roll_state.active_track_idx];
                        if let Some(note) = active_track.notes.get_mut(note_idx)
                            && note.duration_ticks > snap
                        {
                            note.duration_ticks -= snap;
                        }
                    }
                } else if self.piano_roll_state.cursor_tick >= snap {
                    self.piano_roll_state.cursor_tick -= snap;
                } else {
                    self.piano_roll_state.cursor_tick = 0;
                }
            }
            KeyCode::Right => {
                if key_event.modifiers.contains(KeyModifiers::SHIFT) {
                    // Grow selected note duration
                    if let Some(note_idx) = self.piano_roll_state.selected_note_idx {
                        let active_track =
                            &mut self.sequencer.tracks[self.piano_roll_state.active_track_idx];
                        if let Some(note) = active_track.notes.get_mut(note_idx) {
                            note.duration_ticks += snap;
                        }
                    }
                } else if self.piano_roll_state.cursor_tick + snap < self.sequencer.max_ticks {
                    self.piano_roll_state.cursor_tick += snap;
                }
            }
            KeyCode::Delete | KeyCode::Backspace => {
                let pitch = self.piano_roll_state.cursor_pitch;
                let tick = self.piano_roll_state.cursor_tick;
                let removed = self.sequencer.remove_note_at(
                    self.piano_roll_state.active_track_idx,
                    pitch,
                    tick,
                );
                if removed {
                    self.piano_roll_state.selected_note_idx = None;
                }
            }
            KeyCode::Tab => {
                // Cycles active track editor
                self.piano_roll_state.active_track_idx =
                    (self.piano_roll_state.active_track_idx + 1) % crate::config::NUM_TRACKS;
            }
            KeyCode::BackTab => {
                if self.piano_roll_state.active_track_idx > 0 {
                    self.piano_roll_state.active_track_idx -= 1;
                } else {
                    self.piano_roll_state.active_track_idx = 3;
                }
            }
            KeyCode::Char('+') | KeyCode::Char('=') => {
                // Adjust snapped grid size default note length
                self.piano_roll_state.note_duration_default += 1;
                self.trigger_toast(
                    format!(
                        "DEFAULT NOTE LENGTH: {} TICKS",
                        self.piano_roll_state.note_duration_default
                    )
                    .as_str(),
                );
            }
            KeyCode::Char('-') | KeyCode::Char('_') => {
                if self.piano_roll_state.note_duration_default > 1 {
                    self.piano_roll_state.note_duration_default -= 1;
                    self.trigger_toast(
                        format!(
                            "DEFAULT NOTE LENGTH: {} TICKS",
                            self.piano_roll_state.note_duration_default
                        )
                        .as_str(),
                    );
                }
            }
            KeyCode::Char('[') => {
                let snaps = [1, 2, 4, 8, 16];
                let current = self.sequencer.snap_division;
                if let Some(pos) = snaps.iter().position(|&x| x == current)
                    && pos < snaps.len() - 1
                {
                    self.sequencer.snap_division = snaps[pos + 1];
                    self.piano_roll_state.cursor_tick = (self.piano_roll_state.cursor_tick
                        / self.sequencer.snap_division)
                        * self.sequencer.snap_division;
                    let msg = format!("GRID SNAP: {}", self.sequencer.snap_label());
                    self.trigger_toast(&msg);
                }
            }
            KeyCode::Char(']') => {
                let snaps = [1, 2, 4, 8, 16];
                let current = self.sequencer.snap_division;
                if let Some(pos) = snaps.iter().position(|&x| x == current)
                    && pos > 0
                {
                    self.sequencer.snap_division = snaps[pos - 1];
                    self.piano_roll_state.cursor_tick = (self.piano_roll_state.cursor_tick
                        / self.sequencer.snap_division)
                        * self.sequencer.snap_division;
                    let msg = format!("GRID SNAP: {}", self.sequencer.snap_label());
                    self.trigger_toast(&msg);
                }
            }
            KeyCode::Char('>') | KeyCode::Char('.') => {
                self.sequencer.bpm = (self.sequencer.bpm + 1.0).min(999.0);
                self.trigger_toast(format!("TEMPO: {:.0} BPM", self.sequencer.bpm).as_str());
            }
            KeyCode::Char('<') | KeyCode::Char(',') => {
                self.sequencer.bpm = (self.sequencer.bpm - 1.0).max(20.0);
                self.trigger_toast(format!("TEMPO: {:.0} BPM", self.sequencer.bpm).as_str());
            }
            KeyCode::Char('z') | KeyCode::Char('Z') => {
                let snap = self.sequencer.snap_division;
                if self.sequencer.loop_start >= snap {
                    self.sequencer.loop_start -= snap;
                } else {
                    self.sequencer.loop_start = 0;
                }
                self.trigger_toast(format!("LOOP START: {}", self.sequencer.loop_start).as_str());
            }
            KeyCode::Char('x') | KeyCode::Char('X') => {
                let snap = self.sequencer.snap_division;
                if self.sequencer.loop_start + snap < self.sequencer.loop_end {
                    self.sequencer.loop_start += snap;
                }
                self.trigger_toast(format!("LOOP START: {}", self.sequencer.loop_start).as_str());
            }
            KeyCode::Char('c') | KeyCode::Char('C') => {
                let snap = self.sequencer.snap_division;
                if self.sequencer.loop_end > self.sequencer.loop_start + snap {
                    self.sequencer.loop_end -= snap;
                }
                self.trigger_toast(format!("LOOP END: {}", self.sequencer.loop_end).as_str());
            }
            KeyCode::Char('v') | KeyCode::Char('V') => {
                let snap = self.sequencer.snap_division;
                if self.sequencer.loop_end + snap <= self.sequencer.max_ticks {
                    self.sequencer.loop_end += snap;
                }
                self.trigger_toast(format!("LOOP END: {}", self.sequencer.loop_end).as_str());
            }
            _ => {}
        }

        // Highlight selected note under the cursor (if any exists)
        let pitch = self.piano_roll_state.cursor_pitch;
        let tick = self.piano_roll_state.cursor_tick;
        let active_track = &self.sequencer.tracks[self.piano_roll_state.active_track_idx];
        self.piano_roll_state.selected_note_idx = active_track.notes.iter().position(|n| {
            n.pitch == pitch && n.start_tick <= tick && tick < n.start_tick + n.duration_ticks
        });
    }

    // Mouse grid click processing
    pub fn handle_mouse_click(&mut self, mouse: MouseEvent) {
        if self.active_tab != ActiveTab::Sequencer {
            return;
        }
        // L2: Prevent mouse interactions while modals are active
        if self.modal_state.show_save || self.modal_state.show_load {
            return;
        }

        let area = self.piano_roll_state.grid_rendered_area;
        if area.width == 0 || area.height == 0 {
            return;
        }

        // Check if mouse event is click inside the grid coordinates
        let m_col = mouse.column;
        let m_row = mouse.row;

        if m_col > area.x
            && m_col < area.x + area.width - 1
            && m_row > area.y
            && m_row < area.y + area.height - 1
        {
            // Map character grid coordinates using safe i32 math [H6]
            let clicked_x = (m_col as i32 - area.x as i32 - 1).max(0) as u32;
            let clicked_y = (m_row as i32 - area.y as i32 - 1).max(0);

            let grid_height = area.height as i32 - 2;

            let tick = self.piano_roll_state.scroll_tick + clicked_x;
            let pitch_val = self.piano_roll_state.scroll_pitch as i32 + grid_height - 1 - clicked_y;
            let pitch = pitch_val.clamp(0, 127) as u8;

            if tick >= self.sequencer.max_ticks {
                return;
            }

            self.piano_roll_state.cursor_tick = tick;
            self.piano_roll_state.cursor_pitch = pitch;

            let track_idx = self.piano_roll_state.active_track_idx;

            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    self.toggle_or_add_note(track_idx, pitch, tick, false);

                    // Highlight selection
                    let active_track = &self.sequencer.tracks[track_idx];
                    self.piano_roll_state.selected_note_idx =
                        active_track.notes.iter().position(|n| {
                            n.pitch == pitch
                                && n.start_tick <= tick
                                && tick < n.start_tick + n.duration_ticks
                        });
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    // Right-click deletes
                    self.sequencer.remove_note_at(track_idx, pitch, tick);
                    self.piano_roll_state.selected_note_idx = None;
                }
                _ => {}
            }
        }
    }

    // Synthesizer knob/parameter editor controls
    fn handle_synth_input(&mut self, key_event: KeyEvent) {
        let track_idx = self.piano_roll_state.active_track_idx;
        let focused_field = self.focused_synth_field;

        match key_event.code {
            KeyCode::Tab => {
                let inst_type = {
                    let synth_locked = self
                        .audio_engine
                        .synth
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    synth_locked.instruments[track_idx].inst_type
                };
                self.focused_synth_field = self.focused_synth_field.next_active(inst_type);
            }
            KeyCode::BackTab => {
                let inst_type = {
                    let synth_locked = self
                        .audio_engine
                        .synth
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    synth_locked.instruments[track_idx].inst_type
                };
                self.focused_synth_field = self.focused_synth_field.prev_active(inst_type);
            }
            KeyCode::Right | KeyCode::Up => {
                let toast = {
                    let mut synth_locked = self
                        .audio_engine
                        .synth
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let inst = synth_locked.instruments[track_idx].clone();
                    Self::adjust_synth_field(
                        focused_field,
                        &mut synth_locked,
                        &inst,
                        track_idx,
                        1.0,
                    )
                };
                // Make sure focused field is active if type changed
                if focused_field == SynthFocusField::InstrumentType {
                    let new_type = {
                        let synth_locked = self
                            .audio_engine
                            .synth
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        synth_locked.instruments[track_idx].inst_type
                    };
                    if !self.focused_synth_field.is_active_for(new_type) {
                        self.focused_synth_field = self.focused_synth_field.next_active(new_type);
                    }
                }
                if let Some(msg) = toast {
                    self.trigger_toast(&msg);
                }
            }
            KeyCode::Left | KeyCode::Down => {
                let toast = {
                    let mut synth_locked = self
                        .audio_engine
                        .synth
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let inst = synth_locked.instruments[track_idx].clone();
                    Self::adjust_synth_field(
                        focused_field,
                        &mut synth_locked,
                        &inst,
                        track_idx,
                        -1.0,
                    )
                };
                // Make sure focused field is active if type changed
                if focused_field == SynthFocusField::InstrumentType {
                    let new_type = {
                        let synth_locked = self
                            .audio_engine
                            .synth
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        synth_locked.instruments[track_idx].inst_type
                    };
                    if !self.focused_synth_field.is_active_for(new_type) {
                        self.focused_synth_field = self.focused_synth_field.next_active(new_type);
                    }
                }
                if let Some(msg) = toast {
                    self.trigger_toast(&msg);
                }
            }
            _ => {}
        }
    }

    fn adjust_synth_field(
        focused_field: SynthFocusField,
        synth: &mut SynthEngine,
        inst: &crate::synth::InstrumentConfig,
        track_idx: usize,
        direction: f32,
    ) -> Option<String> {
        match focused_field {
            SynthFocusField::InstrumentType => {
                let types = [
                    InstrumentType::Subtractive,
                    InstrumentType::Fm,
                    InstrumentType::Plucked,
                    InstrumentType::Drum,
                    InstrumentType::Additive,
                    InstrumentType::Supersaw,
                ];
                let cur_idx = types.iter().position(|&t| t == inst.inst_type).unwrap_or(0);
                let next_idx = if direction > 0.0 {
                    (cur_idx + 1) % types.len()
                } else if cur_idx == 0 {
                    types.len() - 1
                } else {
                    cur_idx - 1
                };

                // Swap instrument engine type
                let next_type = types[next_idx];
                let mut new_config = crate::synth::InstrumentConfig::new(&inst.name, next_type);
                new_config.volume = inst.volume;
                new_config.pan = inst.pan;
                new_config.mute = inst.mute;
                new_config.solo = inst.solo;
                synth.instruments[track_idx] = new_config;
                Some(format!("TRACK ENGINE MOUNTED: {:?}", next_type))
            }
            SynthFocusField::Waveform => {
                if inst.inst_type == InstrumentType::Subtractive {
                    let waves = [
                        Waveform::Sine,
                        Waveform::Square,
                        Waveform::Saw,
                        Waveform::Triangle,
                    ];
                    let cur_idx = waves.iter().position(|&w| w == inst.waveform).unwrap_or(0);
                    let next_idx = if direction > 0.0 {
                        (cur_idx + 1) % waves.len()
                    } else if cur_idx == 0 {
                        waves.len() - 1
                    } else {
                        cur_idx - 1
                    };
                    synth.set_waveform(track_idx, waves[next_idx]);
                }
                None
            }
            SynthFocusField::Attack => {
                let mut adsr = inst.adsr;
                adsr.attack = (adsr.attack + direction * 0.05).clamp(0.001, 2.0);
                synth.update_adsr(track_idx, adsr);
                None
            }
            SynthFocusField::Decay => {
                let mut adsr = inst.adsr;
                adsr.decay = (adsr.decay + direction * 0.05).clamp(0.001, 2.0);
                synth.update_adsr(track_idx, adsr);
                None
            }
            SynthFocusField::Sustain => {
                let mut adsr = inst.adsr;
                adsr.sustain = (adsr.sustain + direction * 0.05).clamp(0.0, 1.0);
                synth.update_adsr(track_idx, adsr);
                None
            }
            SynthFocusField::Release => {
                let mut adsr = inst.adsr;
                adsr.release = (adsr.release + direction * 0.05).clamp(0.001, 3.0);
                synth.update_adsr(track_idx, adsr);
                None
            }
            SynthFocusField::FmRatio => {
                if inst.inst_type == InstrumentType::Fm
                    || inst.inst_type == InstrumentType::Additive
                    || inst.inst_type == InstrumentType::Supersaw
                {
                    let (min, max, step) = match inst.inst_type {
                        InstrumentType::Fm => (0.25, 8.0, 0.25),
                        InstrumentType::Additive => (0.25, 4.0, 0.1),
                        InstrumentType::Supersaw => (0.0, 1.0, 0.05),
                        _ => (0.0, 1.0, 0.1),
                    };
                    let val = (inst.fm_ratio + direction * step).clamp(min, max);
                    synth.instruments[track_idx].fm_ratio = val;
                }
                None
            }
            SynthFocusField::FmIndex => {
                if inst.inst_type == InstrumentType::Fm
                    || inst.inst_type == InstrumentType::Additive
                    || inst.inst_type == InstrumentType::Supersaw
                {
                    let (min, max, step) = match inst.inst_type {
                        InstrumentType::Fm => (0.0, 20.0, 0.5),
                        InstrumentType::Additive => (0.0, 20.0, 0.5),
                        InstrumentType::Supersaw => (2.0, 6.0, 1.0),
                        _ => (0.0, 1.0, 0.1),
                    };
                    let val = (inst.fm_index + direction * step).clamp(min, max);
                    synth.instruments[track_idx].fm_index = val;
                }
                None
            }
            SynthFocusField::FilterCutoff => {
                let val = (synth.filter_cutoff + direction * 100.0).clamp(50.0, 8000.0);
                synth.update_filter(val, synth.filter_resonance);
                None
            }
            SynthFocusField::FilterResonance => {
                let val = (synth.filter_resonance + direction * 0.1).clamp(0.1, 5.0);
                synth.update_filter(synth.filter_cutoff, val);
                None
            }
            SynthFocusField::DelayTime => {
                let val = (synth.delay_time + direction * 0.05).clamp(0.05, 1.0);
                synth.delay_time = val;
                None
            }
            SynthFocusField::DelayFeedback => {
                let val = (synth.delay_feedback + direction * 0.05).clamp(0.0, 0.95);
                synth.delay_feedback = val;
                None
            }
        }
    }

    // Mixer strip controls
    fn handle_mixer_input(&mut self, key_event: KeyEvent) {
        let mut synth_locked = self
            .audio_engine
            .synth
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let track_idx = self.focused_mixer_track;

        match key_event.code {
            KeyCode::Tab => {
                self.focused_mixer_track =
                    (self.focused_mixer_track + 1) % crate::config::NUM_TRACKS;
            }
            KeyCode::BackTab => {
                if self.focused_mixer_track > 0 {
                    self.focused_mixer_track -= 1;
                } else {
                    self.focused_mixer_track = 3;
                }
            }
            KeyCode::Up => {
                self.focused_mixer_field = MixerFocusField::TrackVolume;
            }
            KeyCode::Down => {
                self.focused_mixer_field = MixerFocusField::TrackPan;
            }
            KeyCode::Left => {
                let mut inst = synth_locked.instruments[track_idx].clone();
                match self.focused_mixer_field {
                    MixerFocusField::TrackVolume => {
                        inst.volume = (inst.volume - 0.05).clamp(0.0, 1.2);
                    }
                    MixerFocusField::TrackPan => {
                        inst.pan = (inst.pan - 0.1).clamp(-1.0, 1.0);
                    }
                }
                synth_locked.instruments[track_idx].volume = inst.volume;
                synth_locked.instruments[track_idx].pan = inst.pan;
            }
            KeyCode::Right => {
                let mut inst = synth_locked.instruments[track_idx].clone();
                match self.focused_mixer_field {
                    MixerFocusField::TrackVolume => {
                        inst.volume = (inst.volume + 0.05).clamp(0.0, 1.2);
                    }
                    MixerFocusField::TrackPan => {
                        inst.pan = (inst.pan + 0.1).clamp(-1.0, 1.0);
                    }
                }
                synth_locked.instruments[track_idx].volume = inst.volume;
                synth_locked.instruments[track_idx].pan = inst.pan;
            }
            KeyCode::Char('m') | KeyCode::Char('M') => {
                let mut inst = synth_locked.instruments[track_idx].clone();
                inst.mute = !inst.mute;
                synth_locked.instruments[track_idx].mute = inst.mute;
                drop(synth_locked);
                self.trigger_toast(if inst.mute {
                    "TRACK MUTED"
                } else {
                    "TRACK UNMUTED"
                });
            }
            KeyCode::Char('s') | KeyCode::Char('S') => {
                let mut inst = synth_locked.instruments[track_idx].clone();
                inst.solo = !inst.solo;
                synth_locked.instruments[track_idx].solo = inst.solo;
                drop(synth_locked);
                self.trigger_toast(if inst.solo {
                    "TRACK SOLO ACTIVE"
                } else {
                    "TRACK SOLO INACTIVE"
                });
            }
            _ => {}
        }
    }

    // Devices port selection manager controls
    fn handle_device_input(&mut self, key_event: KeyEvent) {
        match key_event.code {
            KeyCode::Up => {
                if !self.midi_manager.ports.is_empty() {
                    if self.selected_device_idx > 0 {
                        self.selected_device_idx -= 1;
                    } else {
                        self.selected_device_idx = self.midi_manager.ports.len() - 1;
                    }
                }
            }
            KeyCode::Down => {
                if !self.midi_manager.ports.is_empty() {
                    self.selected_device_idx =
                        (self.selected_device_idx + 1) % self.midi_manager.ports.len();
                }
            }
            KeyCode::Enter => {
                if !self.midi_manager.ports.is_empty() {
                    if self.midi_manager.is_connected()
                        && self.midi_manager.selected_port_idx == Some(self.selected_device_idx)
                    {
                        self.midi_manager.disconnect();
                        self.trigger_toast("✗ MIDI DEVICE DISCONNECTED");
                    } else {
                        let synth_clone = Arc::clone(&self.audio_engine.synth);
                        let sender = self.recording_tx.clone();
                        match self.midi_manager.connect(
                            self.selected_device_idx,
                            synth_clone,
                            sender,
                        ) {
                            Ok(_) => {
                                let name = self
                                    .midi_manager
                                    .connected_port_name
                                    .clone()
                                    .unwrap_or("Midi Port".to_string());
                                self.trigger_toast(format!("✔ CONNECTED: {}", name).as_str());
                            }
                            Err(e) => {
                                self.trigger_toast(format!("ERROR: {}", e).as_str());
                            }
                        }
                    }
                }
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.midi_manager.refresh_ports();
                if self.midi_manager.ports.is_empty() {
                    self.selected_device_idx = 0;
                } else if self.selected_device_idx >= self.midi_manager.ports.len() {
                    self.selected_device_idx = self.midi_manager.ports.len() - 1;
                }
                self.trigger_toast("⚡ SCANNING FOR MIDI CONTROLLERS...");
            }
            _ => {}
        }
    }

    // --- SAVE AND LOAD PROCEDURES ---
    fn save_project(&mut self) {
        if self.modal_state.save_input.is_empty() {
            return;
        }

        let mut filename = self.modal_state.save_input.trim().to_string();
        if !filename.ends_with(".json") {
            filename.push_str(".json");
        }

        // Aggregate DAW parameters for storage
        #[derive(serde::Serialize)]
        struct ProjectState {
            sequencer: Sequencer,
            synth_filter_cutoff: f32,
            synth_filter_resonance: f32,
            synth_delay_time: f32,
            synth_delay_feedback: f32,
            instruments: Vec<crate::synth::InstrumentConfig>,
        }

        let synth_locked = self
            .audio_engine
            .synth
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let state = ProjectState {
            sequencer: self.sequencer.clone(),
            synth_filter_cutoff: synth_locked.filter_cutoff,
            synth_filter_resonance: synth_locked.filter_resonance,
            synth_delay_time: synth_locked.delay_time,
            synth_delay_feedback: synth_locked.delay_feedback,
            instruments: synth_locked.instruments.clone(),
        };
        drop(synth_locked);

        match serde_json::to_string_pretty(&state) {
            Ok(json) => {
                if let Err(e) = fs::write(&filename, json) {
                    self.trigger_toast(format!("FS ERROR: {:?}", e).as_str());
                } else {
                    self.modal_state.show_save = false;
                    self.trigger_toast(format!("✔ SAVED: {}", filename).as_str());
                }
            }
            Err(e) => {
                self.trigger_toast(format!("SERIALIZE ERROR: {:?}", e).as_str());
            }
        }
    }

    fn open_load_modal(&mut self) {
        // Scan directory for .json files
        let mut json_files = Vec::new();
        if let Ok(entries) = fs::read_dir(".") {
            for e in entries.flatten() {
                let path = e.path();
                if path.is_file()
                    && path.extension().is_some_and(|ext| ext == "json")
                    && let Some(name) = path.file_name().and_then(|n| n.to_str())
                {
                    json_files.push(name.to_string());
                }
            }
        }

        self.modal_state.load_files = json_files;
        self.modal_state.load_selected_idx = 0;
        self.modal_state.show_load = true;
    }

    fn load_project(&mut self) {
        if self.modal_state.load_files.is_empty() {
            return;
        }

        let filename = &self.modal_state.load_files[self.modal_state.load_selected_idx];

        #[derive(serde::Deserialize)]
        struct ProjectState {
            sequencer: Sequencer,
            synth_filter_cutoff: f32,
            synth_filter_resonance: f32,
            synth_delay_time: f32,
            synth_delay_feedback: f32,
            instruments: Vec<crate::synth::InstrumentConfig>,
        }

        match fs::read_to_string(filename) {
            Ok(content) => {
                match serde_json::from_str::<ProjectState>(&content) {
                    Ok(state) => {
                        let mut loaded_state = state;

                        // 1. Validate tracks and instruments size (must have at least NUM_TRACKS)
                        if loaded_state.sequencer.tracks.len() < crate::config::NUM_TRACKS
                            || loaded_state.instruments.len() < crate::config::NUM_TRACKS
                        {
                            self.trigger_toast(&format!(
                                "PARSE ERROR: Need >= {} tracks & instruments",
                                crate::config::NUM_TRACKS
                            ));
                            return;
                        }
                        loaded_state
                            .sequencer
                            .tracks
                            .truncate(crate::config::NUM_TRACKS);
                        loaded_state.instruments.truncate(crate::config::NUM_TRACKS);

                        // 2. Validate BPM
                        if !loaded_state.sequencer.bpm.is_finite()
                            || loaded_state.sequencer.bpm < 20.0
                        {
                            loaded_state.sequencer.bpm = 120.0;
                        } else if loaded_state.sequencer.bpm > 999.0 {
                            loaded_state.sequencer.bpm = 999.0;
                        }

                        // 3. Validate loop bounds and ticks
                        if loaded_state.sequencer.max_ticks == 0 {
                            loaded_state.sequencer.max_ticks = 64;
                        }
                        loaded_state.sequencer.current_tick = loaded_state
                            .sequencer
                            .current_tick
                            .min(loaded_state.sequencer.max_ticks.saturating_sub(1));
                        if loaded_state.sequencer.loop_end == 0
                            || loaded_state.sequencer.loop_end > loaded_state.sequencer.max_ticks
                        {
                            loaded_state.sequencer.loop_end = loaded_state.sequencer.max_ticks;
                        }
                        if loaded_state.sequencer.loop_start >= loaded_state.sequencer.loop_end {
                            loaded_state.sequencer.loop_start = 0;
                        }
                        if loaded_state.sequencer.ticks_per_beat == 0 {
                            loaded_state.sequencer.ticks_per_beat = 4;
                        }
                        if loaded_state.sequencer.snap_division == 0 {
                            loaded_state.sequencer.snap_division = 1;
                        }

                        // 4. Validate and clamp DSP parameters
                        loaded_state.synth_filter_cutoff =
                            loaded_state.synth_filter_cutoff.clamp(20.0, 20000.0);
                        loaded_state.synth_filter_resonance =
                            loaded_state.synth_filter_resonance.clamp(0.1, 10.0);
                        loaded_state.synth_delay_time =
                            loaded_state.synth_delay_time.clamp(0.0, 2.0);
                        loaded_state.synth_delay_feedback =
                            loaded_state.synth_delay_feedback.clamp(0.0, 0.95);

                        // Apply states
                        self.sequencer = loaded_state.sequencer;

                        let mut synth_locked = self
                            .audio_engine
                            .synth
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        synth_locked.instruments = loaded_state.instruments;
                        synth_locked.update_filter(
                            loaded_state.synth_filter_cutoff,
                            loaded_state.synth_filter_resonance,
                        );
                        synth_locked.delay_time = loaded_state.synth_delay_time;
                        synth_locked.delay_feedback = loaded_state.synth_delay_feedback;
                        // Avoid jumping clicks by initializing current/prev delay samples
                        let sample_rate = synth_locked.sample_rate;
                        let delay_s =
                            (loaded_state.synth_delay_time * sample_rate).round() as usize;
                        synth_locked.current_delay_samples = delay_s;
                        synth_locked.prev_delay_samples = delay_s;
                        synth_locked.delay_crossfade_counter = 0;
                        drop(synth_locked);

                        // Reset selection/active indices if out of bounds
                        if self.piano_roll_state.active_track_idx >= crate::config::NUM_TRACKS {
                            self.piano_roll_state.active_track_idx = 0;
                        }

                        self.modal_state.show_load = false;
                        self.trigger_toast(format!("✔ LOADED: {}", filename).as_str());
                    }
                    Err(e) => {
                        self.trigger_toast(format!("PARSE ERROR: {:?}", e).as_str());
                    }
                }
            }
            Err(e) => {
                self.trigger_toast(format!("FS ERROR: {:?}", e).as_str());
            }
        }
    }

    // Export track note sequencer data to Standard MIDI File format
    fn export_midi(&mut self) {
        let export_name = "midi-tui-export.mid";
        match self.sequencer.export_to_midi(export_name) {
            Ok(_) => {
                self.trigger_toast(format!("✔ EXPORTED MIDI: {}", export_name).as_str());
            }
            Err(e) => {
                self.trigger_toast(format!("EXPORT ERROR: {:?}", e).as_str());
            }
        }
    }

    fn toggle_or_add_note(
        &mut self,
        track_idx: usize,
        pitch: u8,
        tick: u32,
        remove_if_exists: bool,
    ) {
        let note_exists = self.sequencer.tracks[track_idx].notes.iter().any(|n| {
            n.pitch == pitch && n.start_tick <= tick && tick < n.start_tick + n.duration_ticks
        });

        if note_exists {
            if remove_if_exists {
                self.sequencer.remove_note_at(track_idx, pitch, tick);
            }
        } else {
            self.sequencer.add_note(
                track_idx,
                pitch,
                tick,
                self.piano_roll_state.note_duration_default,
                100,
            );
            // Trigger synthetic sound preview
            self.audio_engine
                .synth
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .note_on(track_idx, pitch, 0.8);
            // Add to active_virtual_keys for auto-release after 250ms
            self.active_virtual_keys
                .insert(pitch, (std::time::Instant::now(), track_idx));
        }
    }

    fn flush_pending_recorded_notes(&mut self) {
        let current_tick = self.sequencer.current_tick;
        let max_ticks = self.sequencer.max_ticks;
        let mut notes_to_add = Vec::new();

        for (&(note, track_idx), &(start_tick, velocity)) in self.active_recorded_notes.iter() {
            let duration = if current_tick >= start_tick {
                current_tick - start_tick
            } else {
                (max_ticks - start_tick) + current_tick
            };
            let duration = duration.max(1);
            notes_to_add.push((track_idx, note, start_tick, duration, velocity));
        }

        for (track_idx, note, start_tick, duration, velocity) in notes_to_add {
            self.sequencer
                .add_note(track_idx, note, start_tick, duration, velocity);
        }

        self.active_recorded_notes.clear();
    }

    pub fn clear_dead_voices(&mut self) {
        if let Ok(mut synth) = self.audio_engine.synth.try_lock()
            && !synth.dead_voices.is_empty()
        {
            synth.dead_voices.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_app_new() {
        let app = App::new();
        assert!(app.is_ok());
    }

    #[test]
    fn test_load_project_validation() {
        let mut app = App::new().unwrap();
        // Write a temporary malformed JSON file
        let malformed_json = r#"
        {
            "sequencer": {
                "tracks": [],
                "bpm": -5.0,
                "current_tick": 1000,
                "max_ticks": 0,
                "loop_start": 0,
                "loop_end": 0,
                "is_playing": false,
                "is_recording": false,
                "ticks_per_beat": 0,
                "snap_division": 0
            },
            "synth_filter_cutoff": -50.0,
            "synth_filter_resonance": 100.0,
            "synth_delay_time": 5.0,
            "synth_delay_feedback": 1.5,
            "instruments": []
        }
        "#;

        let temp_filename = "temp_test_malformed_project.json";
        fs::write(temp_filename, malformed_json).unwrap();

        // Setup modal load select
        app.modal_state.load_files = vec![temp_filename.to_string()];
        app.modal_state.load_selected_idx = 0;

        // Load project, this should validate and clamp inputs rather than panicking
        app.load_project();

        // Clean up
        let _ = fs::remove_file(temp_filename);

        // Verify that the load safely rejected the malformed structure
        assert_eq!(app.sequencer.tracks.len(), crate::config::NUM_TRACKS);
        assert_eq!(app.sequencer.bpm, 120.0); // remains original defaults
    }

    #[test]
    fn test_tempo_accuracy_tick_duration() {
        let mut app = App::new().unwrap();

        // At 120 BPM with 4 ticks per beat:
        // secs_per_tick = 60.0 / (120.0 * 4) = 0.125s (125ms)
        app.sequencer.bpm = 120.0;
        app.sequencer.ticks_per_beat = 4;
        let duration = app.sequencer.tick_duration();
        assert_eq!(duration.as_millis(), 125);

        // At 60 BPM with 4 ticks per beat:
        // secs_per_tick = 60.0 / (60.0 * 4) = 0.250s (250ms)
        app.sequencer.bpm = 60.0;
        let duration = app.sequencer.tick_duration();
        assert_eq!(duration.as_millis(), 250);
    }
}
