// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The dictation hotkey, as a state machine fed one key event at a time.
//! It runs inside the low-level keyboard hook, so it decides there and then
//! whether Windows should pass each key on, and says what the app should do.
//!
//! How a press behaves follows the trigger style, as on the Mac:
//! - hold: record while held, transcribe on release.
//! - toggle: press to start, press again to finish.
//! - both: hold to talk, or double-tap for hands-free and press again to finish.
//!
//! The Windows-specific part is keeping the key's own job out of the way.
//! With "keep the hotkey" on, a lone modifier hotkey (Right Ctrl, Right Alt)
//! is held back from other apps, so a tap of Right Alt doesn't open a menu
//! bar and AltGr doesn't type a character. If another key follows before
//! you've said anything, it was a shortcut after all: the held-back key is
//! sent on first, then the other key, and the dictation is dropped. Win and
//! Alt released on their own after a dictation get a harmless key sent in
//! between, so Start and menu bars stay shut.
//!
//! Plain Rust with no Windows calls, so the tests run everywhere.

use crate::config::{mods, vk, Hotkey};
use std::collections::HashSet;

/// A press shorter than this is a tap, not a hold.
pub const TAP_MAX_MS: u32 = 250;
/// The second tap of a double-tap must come within this long.
pub const DOUBLE_TAP_MS: u32 = 350;

/// A key that does nothing, sent between a lone Win or Alt and its release
/// so Windows doesn't treat the release as "open Start" or "go to the menu
/// bar". 0xE8 is unassigned; AutoHotkey uses the same trick.
pub const MASK_VK: u32 = 0xE8;

/// What the app should do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Start,
    Finish,
    Cancel,
    /// A double-tap turned the running recording hands-free.
    HandsFree,
    /// Ctrl+Alt+Z: swap the last dictation for its raw transcript.
    SwapToRaw,
    /// The hotkey was pressed while dictation is paused.
    Paused,
}

/// A key to send, in order, before the hook returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inject {
    pub vk: u32,
    pub scan: u32,
    pub extended: bool,
    pub down: bool,
}

/// One event from the hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub vk: u32,
    pub scan: u32,
    pub extended: bool,
    pub down: bool,
    /// Milliseconds, from the event itself. Events can wait in the queue, so
    /// when they're handled says nothing about how long a key was held.
    pub time: u32,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Keep the event from every other app.
    pub swallow: bool,
    /// Keys to send in its place, in order.
    pub inject: Vec<Inject>,
    pub actions: Vec<Action>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Hold,
    Toggle,
    Both,
}

impl Style {
    pub fn from_name(name: &str) -> Style {
        match name {
            "hold" => Style::Hold,
            "toggle" => Style::Toggle,
            _ => Style::Both,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub hotkey: Hotkey,
    pub style: Style,
    pub escape_cancels: bool,
    /// Hold the hotkey back from other apps (the Mac's "Keep Fn").
    pub keep: bool,
}

/// What the hook knows that the machine doesn't, read fresh for each event.
#[derive(Clone, Copy, Debug, Default)]
pub struct World {
    pub paused: bool,
    /// The running recording has picked up speech, so keys pressed now are
    /// typing alongside a dictation, not a shortcut.
    pub heard_speech: bool,
    /// A dictation was just inserted into the app in front, so Ctrl+Alt+Z
    /// has something to swap. Otherwise the keys go to the app: Ctrl+Alt is
    /// AltGr on many layouts, and AltGr+Z types a letter.
    pub can_swap: bool,
}

pub struct Machine {
    pub config: Config,
    down: HashSet<u32>,
    trigger_down: bool,
    /// A recording started by this machine is running.
    active: bool,
    hands_free: bool,
    /// The running recording was started elsewhere (the pill's menu).
    started_elsewhere: bool,
    awaiting_second_tap: bool,
    tap_deadline: Option<u32>,
    pressed_at: u32,
    used_as_modifier: bool,
    /// The current press was refused or cancelled; ignore it until released.
    ignore_until_release: bool,
    /// Keys whose down was swallowed; their up is swallowed too.
    swallowed: HashSet<u32>,
    /// The held-back hotkey downs, to send on if a shortcut follows.
    held_back: Vec<Inject>,
    /// A key was swallowed or a dictation ran while Alt or Win was down, so
    /// their release needs the mask key.
    needs_mask: bool,
    /// Something else was pressed during this press of a paused hotkey.
    paused_chord: bool,
}

impl Machine {
    pub fn new(config: Config) -> Self {
        Machine {
            config,
            down: HashSet::new(),
            trigger_down: false,
            active: false,
            hands_free: false,
            started_elsewhere: false,
            awaiting_second_tap: false,
            tap_deadline: None,
            pressed_at: 0,
            used_as_modifier: false,
            ignore_until_release: false,
            swallowed: HashSet::new(),
            held_back: Vec::new(),
            needs_mask: false,
            paused_chord: false,
        }
    }

    pub fn set_config(&mut self, config: Config) {
        if config != self.config {
            self.config = config;
            self.held_back.clear();
            if self.trigger_down {
                self.trigger_down = false;
                self.ignore_until_release = true;
            }
        }
    }

    #[cfg(test)]
    pub fn is_active(&self) -> bool {
        self.active
    }

    #[cfg(test)]
    pub fn is_hands_free(&self) -> bool {
        self.hands_free
    }

    /// When `tick` should next be called, if a timer is running.
    pub fn deadline(&self) -> Option<u32> {
        self.tap_deadline
    }

    /// Keys the machine believes are down, for checking against the real
    /// keyboard when an up may have gone missing. Keys it swallowed are left
    /// out: Windows never recorded those as down, so the keyboard state
    /// would say they're up while they're still held.
    pub fn keys_to_verify(&self) -> Vec<u32> {
        self.down.iter().filter(|k| !self.swallowed.contains(k)).copied().collect()
    }

    pub fn is_down(&self, key: u32) -> bool {
        self.down.contains(&key)
    }

    /// A recording was started some other way and runs hands-free: the next
    /// press of the hotkey finishes it.
    pub fn recording_started_elsewhere(&mut self) {
        self.active = true;
        self.started_elsewhere = true;
    }

    /// The recording ended without the hotkey (auto-stop, an error, a menu).
    pub fn recording_ended(&mut self) {
        self.started_elsewhere = false;
        self.active = false;
        self.hands_free = false;
        self.awaiting_second_tap = false;
        self.tap_deadline = None;
        if self.trigger_down {
            self.ignore_until_release = true;
        }
    }

    /// Forget everything about keys, after the desktop was locked, the
    /// machine slept or the session was switched: whatever was down then
    /// may have come up where the hook couldn't see it.
    pub fn reset(&mut self) -> Vec<Action> {
        let was_active = self.active;
        *self = Machine::new(self.config);
        if was_active {
            vec![Action::Cancel]
        } else {
            vec![]
        }
    }

    /// A key the machine thought was down isn't. Treat it as released.
    pub fn forget_key(&mut self, key: u32, time: u32) -> Vec<Action> {
        if !self.down.contains(&key) {
            return vec![];
        }
        // The release went to a window the hook can't see, so there's
        // nothing to swallow or mask any more.
        self.swallowed.remove(&key);
        let out = self.handle(KeyEvent { vk: key, scan: 0, extended: false, down: false, time }, World::default());
        self.held_back.clear();
        out.actions
    }

    /// The double-tap window ran out.
    pub fn tick(&mut self, now: u32) -> Vec<Action> {
        let Some(deadline) = self.tap_deadline else { return vec![] };
        if now.wrapping_sub(deadline) as i32 >= 0 {
            self.tap_deadline = None;
            if self.awaiting_second_tap {
                // A single quick tap: nothing to dictate.
                return self.cancel();
            }
        }
        vec![]
    }

    pub fn handle(&mut self, e: KeyEvent, world: World) -> Outcome {
        let mut out = Outcome::default();
        let repeat = e.down && self.down.contains(&e.vk);
        if e.down {
            self.down.insert(e.vk);
        } else {
            self.down.remove(&e.vk);
        }

        if world.paused {
            return self.handle_paused(e, repeat, out);
        }

        // Releases of keys we swallowed stay swallowed.
        if !e.down && self.swallowed.remove(&e.vk) {
            out.swallow = true;
        }

        let hotkey = self.config.hotkey;
        let held_mods = self.modifiers_except(e.vk);

        // Esc cancels a recording. The hotkey's own modifiers don't count:
        // on the Mac Fn isn't a modifier, so Esc while holding it cancels,
        // and Right Ctrl held for dictation must work the same.
        let own = if self.trigger_down { self.hotkey_modifier_bits() } else { 0 };
        if e.down && e.vk == vk::ESCAPE && held_mods & !own == 0 && self.config.escape_cancels && self.active {
            self.swallow_down(&e, &mut out);
            out.actions.extend(self.cancel());
            return out;
        }

        // Ctrl+Alt+Z swaps the last dictation for what was heard.
        if e.down && e.vk == vk::Z && held_mods == mods::CTRL | mods::ALT && world.can_swap && !self.trigger_down {
            self.swallow_down(&e, &mut out);
            out.actions.push(Action::SwapToRaw);
            return out;
        }

        if hotkey.is_ctrl_win() {
            self.handle_ctrl_win(e, repeat, world, &mut out);
        } else if hotkey.is_modifier_only() {
            self.handle_lone_modifier(e, repeat, world, &mut out);
        } else {
            self.handle_combo(e, repeat, held_mods, &mut out);
        }

        // Alt or Win let go after something of ours happened while it was
        // held: put the mask key in front, or Windows opens Start or the
        // menu bar.
        if !e.down && matches!(e.vk, vk::LMENU | vk::RMENU | vk::LWIN | vk::RWIN) && self.needs_mask {
            if !self.any_down(&[vk::LMENU, vk::RMENU, vk::LWIN, vk::RWIN]) {
                self.needs_mask = false;
            }
            if !out.swallow {
                out.swallow = true;
                out.inject.push(Inject { vk: MASK_VK, scan: 0, extended: false, down: true });
                out.inject.push(Inject { vk: MASK_VK, scan: 0, extended: false, down: false });
                out.inject.push(Inject { vk: e.vk, scan: e.scan, extended: e.extended, down: false });
            }
        }
        out
    }

    fn handle_paused(&mut self, e: KeyEvent, repeat: bool, mut out: Outcome) -> Outcome {
        // Everything passes through untouched while paused. A lone press of
        // the hotkey still says why nothing happened.
        let hotkey = self.config.hotkey;
        if e.vk == hotkey.vk && !repeat {
            if e.down {
                self.paused_chord = self.modifiers_except(e.vk) != hotkey.modifiers;
            } else if !self.paused_chord {
                out.actions.push(Action::Paused);
            }
        } else if e.down && !repeat {
            self.paused_chord = true;
        }
        self.swallowed.remove(&e.vk);
        out
    }

    fn handle_lone_modifier(&mut self, e: KeyEvent, repeat: bool, world: World, out: &mut Outcome) {
        let hotkey = self.config.hotkey;
        // AltGr comes as a made-up Left Ctrl just before Right Alt. With
        // Right Alt as the hotkey, that Ctrl belongs to it.
        let altgr_ctrl = hotkey.vk == vk::RMENU && e.vk == vk::LCONTROL && e.scan == 0x21D;
        if e.vk == hotkey.vk || altgr_ctrl {
            if e.down {
                if self.config.keep {
                    self.swallowed.insert(e.vk);
                    out.swallow = true;
                    if !repeat {
                        self.held_back.push(Inject { vk: e.vk, scan: e.scan, extended: e.extended, down: true });
                    }
                }
                if !repeat && !altgr_ctrl {
                    self.set_trigger(true, e.time, out);
                }
            } else if !altgr_ctrl {
                self.held_back.clear();
                let did_something = self.press_did_something();
                self.set_trigger(false, e.time, out);
                if matches!(e.vk, vk::RMENU | vk::RWIN | vk::LWIN | vk::LMENU)
                    && !out.swallow
                    && (did_something || self.press_did_something())
                {
                    self.needs_mask = true;
                }
            }
            return;
        }
        if e.down && !repeat && self.trigger_down {
            self.other_key_during_press(e, world, out);
        }
    }

    fn handle_ctrl_win(&mut self, e: KeyEvent, repeat: bool, world: World, out: &mut Outcome) {
        let ctrl = self.any_down(&[vk::LCONTROL, vk::RCONTROL]);
        let win = self.any_down(&[vk::LWIN, vk::RWIN]);
        let part = matches!(e.vk, vk::LCONTROL | vk::RCONTROL | vk::LWIN | vk::RWIN);
        if part {
            if repeat {
                return;
            }
            let now_down = ctrl && win;
            if now_down != self.trigger_down {
                let did_something = self.press_did_something();
                self.set_trigger(now_down, e.time, out);
                if !now_down && (did_something || self.press_did_something()) {
                    // Win is still to be let go, or this is it: either way it
                    // must not open Start.
                    self.needs_mask = true;
                }
            }
            return;
        }
        if e.down && !repeat && self.trigger_down {
            self.other_key_during_press(e, world, out);
        }
    }

    fn handle_combo(&mut self, e: KeyEvent, repeat: bool, held_mods: u32, out: &mut Outcome) {
        let hotkey = self.config.hotkey;
        if e.vk == hotkey.vk {
            if e.down {
                if repeat {
                    // Auto-repeat of a key we're holding back.
                    if self.swallowed.contains(&e.vk) {
                        out.swallow = true;
                    }
                    return;
                }
                if held_mods == hotkey.modifiers {
                    self.swallow_down(&e, out);
                    self.set_trigger(true, e.time, out);
                }
            } else if self.trigger_down {
                self.set_trigger(false, e.time, out);
            }
            return;
        }
        // Letting go of a modifier before the key ends the press too.
        if !e.down && self.trigger_down {
            if let Some(bit) = Hotkey::modifier_bit(e.vk) {
                if hotkey.modifiers & bit != 0 && self.modifiers_except(u32::MAX) & bit == 0 {
                    self.set_trigger(false, e.time, out);
                }
            }
        }
        if e.down && !repeat && self.trigger_down && !self.hands_free && !Hotkey::is_modifier_key(e.vk) {
            self.used_as_modifier = true;
        }
    }

    /// A key that isn't the hotkey went down while it was held.
    fn other_key_during_press(&mut self, e: KeyEvent, world: World, out: &mut Outcome) {
        if self.hands_free || self.ignore_until_release {
            self.replay_held_back(e, out);
            return;
        }
        if self.active && world.heard_speech && Hotkey::is_modifier_key(e.vk) {
            // Shift or Alt brushed mid-sentence isn't a shortcut yet. A
            // real key after it is, and cancels as on the Mac, where any
            // key pressed while the hotkey is held throws the dictation away.
            return;
        }
        // A shortcut, not a dictation.
        self.used_as_modifier = true;
        if self.active {
            out.actions.extend(self.cancel());
        }
        self.ignore_until_release = true;
        self.replay_held_back(e, out);
    }

    /// Send the hotkey downs held back so far, then this key, so the app
    /// gets the shortcut it was meant to.
    fn replay_held_back(&mut self, e: KeyEvent, out: &mut Outcome) {
        if self.held_back.is_empty() {
            return;
        }
        for key in self.held_back.drain(..) {
            self.swallowed.remove(&key.vk);
            out.inject.push(key);
        }
        out.inject.push(Inject { vk: e.vk, scan: e.scan, extended: e.extended, down: true });
        out.swallow = true;
    }

    fn swallow_down(&mut self, e: &KeyEvent, out: &mut Outcome) {
        out.swallow = true;
        self.swallowed.insert(e.vk);
        if self.any_down(&[vk::LMENU, vk::RMENU, vk::LWIN, vk::RWIN]) {
            self.needs_mask = true;
        }
    }

    fn press_did_something(&self) -> bool {
        self.active || self.ignore_until_release || self.awaiting_second_tap || self.hands_free || self.used_as_modifier
    }

    fn any_down(&self, keys: &[u32]) -> bool {
        keys.iter().any(|k| self.down.contains(k))
    }

    /// Modifier bits held, not counting `except`.
    /// The modifier bits the hotkey itself holds down.
    fn hotkey_modifier_bits(&self) -> u32 {
        let hotkey = self.config.hotkey;
        if hotkey.is_ctrl_win() {
            mods::CTRL | mods::WIN
        } else if hotkey.is_modifier_only() {
            Hotkey::modifier_bit(hotkey.vk).unwrap_or(0)
        } else {
            hotkey.modifiers
        }
    }

    fn modifiers_except(&self, except: u32) -> u32 {
        self.down.iter().filter(|&&k| k != except).filter_map(|&k| Hotkey::modifier_bit(k)).fold(0, |a, b| a | b)
    }

    // The trigger logic below follows HotkeyMonitor.swift line for line.

    fn set_trigger(&mut self, down: bool, time: u32, out: &mut Outcome) {
        if down == self.trigger_down {
            return;
        }
        self.trigger_down = down;
        let actions = if down { self.pressed(time) } else { self.released(time) };
        out.actions.extend(actions);
    }

    fn pressed(&mut self, time: u32) -> Vec<Action> {
        self.used_as_modifier = false;
        self.ignore_until_release = false;
        if self.started_elsewhere {
            self.started_elsewhere = false;
            self.ignore_until_release = true;
            return self.finish();
        }
        match self.config.style {
            Style::Toggle => {
                if self.active {
                    self.finish()
                } else {
                    self.begin()
                }
            }
            Style::Hold => {
                self.pressed_at = time;
                self.begin()
            }
            Style::Both => {
                if self.hands_free {
                    self.finish()
                } else if self.awaiting_second_tap {
                    // Double-tap: the recording is already running from the first tap.
                    self.awaiting_second_tap = false;
                    self.tap_deadline = None;
                    self.hands_free = true;
                    vec![Action::HandsFree]
                } else {
                    self.pressed_at = time;
                    self.begin()
                }
            }
        }
    }

    fn released(&mut self, time: u32) -> Vec<Action> {
        if self.ignore_until_release {
            self.ignore_until_release = false;
            return vec![];
        }
        if !self.active {
            return vec![];
        }
        match self.config.style {
            Style::Toggle => vec![],
            Style::Hold => {
                if self.used_as_modifier {
                    self.cancel()
                } else {
                    self.finish()
                }
            }
            Style::Both => {
                if self.hands_free {
                    vec![]
                } else if self.used_as_modifier {
                    self.cancel()
                } else if time.wrapping_sub(self.pressed_at) >= TAP_MAX_MS {
                    self.finish()
                } else {
                    // A quick tap: wait to see whether it's the first half of a double-tap.
                    self.awaiting_second_tap = true;
                    self.tap_deadline = Some(time.wrapping_add(DOUBLE_TAP_MS));
                    vec![]
                }
            }
        }
    }

    fn begin(&mut self) -> Vec<Action> {
        self.active = true;
        vec![Action::Start]
    }

    fn finish(&mut self) -> Vec<Action> {
        self.active = false;
        self.hands_free = false;
        vec![Action::Finish]
    }

    fn cancel(&mut self) -> Vec<Action> {
        let was_active = self.active;
        self.recording_ended();
        if was_active {
            vec![Action::Cancel]
        } else {
            vec![]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: u32 = 0x43;

    fn machine(hotkey: Hotkey, style: Style, keep: bool) -> Machine {
        Machine::new(Config { hotkey, style, escape_cancels: true, keep })
    }

    fn key(m: &mut Machine, code: u32, down: bool, time: u32) -> Outcome {
        m.handle(KeyEvent { vk: code, scan: 0, extended: false, down, time }, World::default())
    }

    fn key_in(m: &mut Machine, code: u32, down: bool, time: u32, world: World) -> Outcome {
        m.handle(KeyEvent { vk: code, scan: 0, extended: false, down, time }, world)
    }

    #[test]
    fn hold_records_while_held() {
        let mut m = machine(Hotkey::RIGHT_CTRL, Style::Both, true);
        let down = key(&mut m, vk::RCONTROL, true, 0);
        assert!(down.swallow, "the key is held back from the app");
        assert_eq!(down.actions, vec![Action::Start]);
        // Auto-repeat while held does nothing but stays swallowed.
        let repeat = key(&mut m, vk::RCONTROL, true, 30);
        assert!(repeat.swallow && repeat.actions.is_empty());
        let up = key(&mut m, vk::RCONTROL, false, 900);
        assert!(up.swallow);
        assert_eq!(up.actions, vec![Action::Finish]);
    }

    #[test]
    fn a_single_tap_cancels_after_the_double_tap_window() {
        let mut m = machine(Hotkey::RIGHT_CTRL, Style::Both, true);
        key(&mut m, vk::RCONTROL, true, 0);
        assert!(key(&mut m, vk::RCONTROL, false, 100).actions.is_empty());
        assert_eq!(m.deadline(), Some(100 + DOUBLE_TAP_MS));
        assert!(m.tick(200).is_empty());
        assert_eq!(m.tick(500), vec![Action::Cancel]);
        assert!(!m.is_active());
    }

    #[test]
    fn double_tap_goes_hands_free_and_a_press_finishes() {
        let mut m = machine(Hotkey::RIGHT_CTRL, Style::Both, true);
        assert_eq!(key(&mut m, vk::RCONTROL, true, 0).actions, vec![Action::Start]);
        key(&mut m, vk::RCONTROL, false, 100);
        assert_eq!(key(&mut m, vk::RCONTROL, true, 250).actions, vec![Action::HandsFree]);
        assert!(m.deadline().is_none());
        assert!(key(&mut m, vk::RCONTROL, false, 300).actions.is_empty());
        assert!(m.is_hands_free());
        // Other keys while hands-free are just typing.
        let typed = key(&mut m, C, true, 1000);
        assert!(!typed.swallow && typed.actions.is_empty());
        key(&mut m, C, false, 1050);
        assert_eq!(key(&mut m, vk::RCONTROL, true, 5000).actions, vec![Action::Finish]);
        assert!(key(&mut m, vk::RCONTROL, false, 5100).actions.is_empty());
    }

    #[test]
    fn a_shortcut_is_passed_on_and_cancels() {
        let mut m = machine(Hotkey::RIGHT_CTRL, Style::Both, true);
        key(&mut m, vk::RCONTROL, true, 0);
        let c = key(&mut m, C, true, 80);
        assert_eq!(c.actions, vec![Action::Cancel]);
        assert!(c.swallow);
        // The app gets Right Ctrl, then C, in that order.
        assert_eq!(c.inject.iter().map(|k| (k.vk, k.down)).collect::<Vec<_>>(), vec![(vk::RCONTROL, true), (C, true)]);
        let c_up = key(&mut m, C, false, 120);
        assert!(!c_up.swallow);
        // The app saw Right Ctrl go down, so it must see it come up.
        let up = key(&mut m, vk::RCONTROL, false, 200);
        assert!(!up.swallow && up.actions.is_empty());
    }

    #[test]
    fn a_modifier_after_speech_keeps_the_dictation() {
        let mut m = machine(Hotkey::RIGHT_CTRL, Style::Both, true);
        key(&mut m, vk::RCONTROL, true, 0);
        let world = World { heard_speech: true, ..Default::default() };
        let shift = key_in(&mut m, vk::LSHIFT, true, 1500, world);
        assert!(shift.actions.is_empty() && !shift.swallow);
        assert_eq!(key(&mut m, vk::RCONTROL, false, 3000).actions, vec![Action::Finish]);
    }

    #[test]
    fn a_key_after_speech_cancels_as_on_the_mac() {
        let mut m = machine(Hotkey::RIGHT_CTRL, Style::Both, true);
        assert_eq!(key(&mut m, vk::RCONTROL, true, 0).actions, vec![Action::Start]);
        let world = World { heard_speech: true, ..Default::default() };
        let c = key_in(&mut m, 0x43, true, 1500, world);
        assert_eq!(c.actions, vec![Action::Cancel]);
        // Letting go afterwards neither finishes nor starts anything.
        key_in(&mut m, 0x43, false, 1550, world);
        assert!(key_in(&mut m, vk::RCONTROL, false, 3000, world).actions.is_empty());
    }

    #[test]
    fn without_keep_nothing_is_swallowed() {
        let mut m = machine(Hotkey::RIGHT_CTRL, Style::Hold, false);
        let down = key(&mut m, vk::RCONTROL, true, 0);
        assert!(!down.swallow);
        assert_eq!(down.actions, vec![Action::Start]);
        let c = key(&mut m, C, true, 50);
        assert!(c.inject.is_empty() && !c.swallow);
        assert_eq!(c.actions, vec![Action::Cancel]);
    }

    #[test]
    fn right_alt_without_keep_gets_masked_on_release() {
        let mut m = machine(Hotkey::RIGHT_ALT, Style::Hold, false);
        key(&mut m, vk::RMENU, true, 0);
        let up = key(&mut m, vk::RMENU, false, 800);
        assert_eq!(up.actions, vec![Action::Finish]);
        assert!(up.swallow);
        assert_eq!(
            up.inject.iter().map(|k| (k.vk, k.down)).collect::<Vec<_>>(),
            vec![(MASK_VK, true), (MASK_VK, false), (vk::RMENU, false)]
        );
    }

    #[test]
    fn altgr_ctrl_is_held_back_with_right_alt() {
        let mut m = machine(Hotkey::RIGHT_ALT, Style::Hold, true);
        let fake_ctrl = m.handle(KeyEvent { vk: vk::LCONTROL, scan: 0x21D, extended: false, down: true, time: 0 }, World::default());
        assert!(fake_ctrl.swallow && fake_ctrl.actions.is_empty());
        let alt = key(&mut m, vk::RMENU, true, 0);
        assert!(alt.swallow);
        assert_eq!(alt.actions, vec![Action::Start]);
        // AltGr+E on a European layout: both held-back keys go out first.
        let e = key(&mut m, 0x45, true, 60);
        assert_eq!(e.inject.iter().map(|k| k.vk).collect::<Vec<_>>(), vec![vk::LCONTROL, vk::RMENU, 0x45]);
    }

    #[test]
    fn ctrl_win_starts_with_both_and_masks_win() {
        let mut m = machine(Hotkey::CTRL_WIN, Style::Hold, true);
        assert!(key(&mut m, vk::LCONTROL, true, 0).actions.is_empty());
        let win = key(&mut m, vk::LWIN, true, 10);
        assert_eq!(win.actions, vec![Action::Start]);
        assert!(!win.swallow);
        assert_eq!(key(&mut m, vk::LCONTROL, false, 900).actions, vec![Action::Finish]);
        let win_up = key(&mut m, vk::LWIN, false, 950);
        assert!(win_up.swallow);
        assert_eq!(win_up.inject.first().map(|k| k.vk), Some(MASK_VK));
    }

    #[test]
    fn combo_hotkey_is_swallowed_and_releasing_a_modifier_ends_it() {
        let mut m = machine(Hotkey::CONTROL_SPACE, Style::Hold, true);
        key(&mut m, vk::LCONTROL, true, 0);
        let space = key(&mut m, vk::SPACE, true, 10);
        assert!(space.swallow);
        assert_eq!(space.actions, vec![Action::Start]);
        assert!(key(&mut m, vk::SPACE, true, 40).swallow, "auto-repeat stays swallowed");
        assert_eq!(key(&mut m, vk::LCONTROL, false, 900).actions, vec![Action::Finish]);
        assert!(key(&mut m, vk::SPACE, false, 950).swallow);
        // Space alone is just a space.
        assert!(!key(&mut m, vk::SPACE, true, 2000).swallow);
    }

    #[test]
    fn escape_cancels_and_is_swallowed_only_while_recording() {
        let mut m = machine(Hotkey::RIGHT_CTRL, Style::Both, true);
        assert!(!key(&mut m, vk::ESCAPE, true, 0).swallow);
        key(&mut m, vk::ESCAPE, false, 10);
        key(&mut m, vk::RCONTROL, true, 100);
        key(&mut m, vk::RCONTROL, false, 200);
        key(&mut m, vk::RCONTROL, true, 300);
        key(&mut m, vk::RCONTROL, false, 350);
        assert!(m.is_hands_free());
        let esc = key(&mut m, vk::ESCAPE, true, 1000);
        assert!(esc.swallow);
        assert_eq!(esc.actions, vec![Action::Cancel]);
        assert!(key(&mut m, vk::ESCAPE, false, 1050).swallow);
    }

    #[test]
    fn escape_cancels_while_the_hotkey_is_held() {
        // Before speech, and after: either way Esc cancels, and neither the
        // Esc nor the held Right Ctrl reaches the app (Ctrl+Esc opens Start).
        for heard_speech in [false, true] {
            let mut m = machine(Hotkey::RIGHT_CTRL, Style::Both, true);
            let world = World { heard_speech, ..Default::default() };
            assert_eq!(key_in(&mut m, vk::RCONTROL, true, 0, world).actions, vec![Action::Start]);
            let esc = key_in(&mut m, vk::ESCAPE, true, 1000, world);
            assert_eq!(esc.actions, vec![Action::Cancel], "heard speech: {heard_speech}");
            assert!(esc.swallow && esc.inject.is_empty());
            assert!(key_in(&mut m, vk::ESCAPE, false, 1050, world).swallow);
            let up = key_in(&mut m, vk::RCONTROL, false, 1100, world);
            assert!(up.actions.is_empty() && up.swallow);
        }
        // Ctrl+Space held: Ctrl is part of the hotkey.
        let mut m = machine(Hotkey::CONTROL_SPACE, Style::Both, true);
        key(&mut m, vk::LCONTROL, true, 0);
        assert_eq!(key(&mut m, vk::SPACE, true, 10).actions, vec![Action::Start]);
        assert_eq!(key(&mut m, vk::ESCAPE, true, 500).actions, vec![Action::Cancel]);
    }

    #[test]
    fn toggle_style() {
        let mut m = machine(Hotkey::RIGHT_CTRL, Style::Toggle, true);
        assert_eq!(key(&mut m, vk::RCONTROL, true, 0).actions, vec![Action::Start]);
        assert!(key(&mut m, vk::RCONTROL, false, 50).actions.is_empty());
        assert_eq!(key(&mut m, vk::RCONTROL, true, 3000).actions, vec![Action::Finish]);
    }

    #[test]
    fn paused_passes_everything_and_says_so_on_a_lone_press() {
        let mut m = machine(Hotkey::RIGHT_CTRL, Style::Both, true);
        let paused = World { paused: true, ..Default::default() };
        assert!(!key_in(&mut m, vk::RCONTROL, true, 0, paused).swallow);
        assert_eq!(key_in(&mut m, vk::RCONTROL, false, 100, paused).actions, vec![Action::Paused]);
        key_in(&mut m, vk::RCONTROL, true, 200, paused);
        key_in(&mut m, C, true, 250, paused);
        key_in(&mut m, C, false, 260, paused);
        assert!(key_in(&mut m, vk::RCONTROL, false, 300, paused).actions.is_empty());
    }

    #[test]
    fn swap_to_raw_only_when_there_is_something_to_swap() {
        let mut m = machine(Hotkey::RIGHT_CTRL, Style::Both, true);
        let swap = World { can_swap: true, ..Default::default() };
        key(&mut m, vk::LCONTROL, true, 0);
        key(&mut m, vk::LMENU, true, 5);
        // AltGr+Z on a Polish keyboard types ż: left alone.
        assert!(!key(&mut m, vk::Z, true, 10).swallow);
        key(&mut m, vk::Z, false, 20);
        let z = key_in(&mut m, vk::Z, true, 30, swap);
        assert!(z.swallow);
        assert_eq!(z.actions, vec![Action::SwapToRaw]);
        assert!(key(&mut m, vk::Z, false, 40).swallow);
        key(&mut m, vk::LCONTROL, false, 50);
        // Alt let go after a swallowed key: masked, or the menu bar opens.
        let alt = key(&mut m, vk::LMENU, false, 60);
        assert_eq!(alt.inject.first().map(|k| k.vk), Some(MASK_VK));
    }

    #[test]
    fn a_lost_release_is_recovered() {
        let mut m = machine(Hotkey::RIGHT_CTRL, Style::Hold, true);
        key(&mut m, vk::RCONTROL, true, 0);
        // Win+L locked the desktop before the key came up.
        assert_eq!(m.forget_key(vk::RCONTROL, 2000), vec![Action::Finish]);
        assert!(m.keys_to_verify().is_empty());
        assert_eq!(key(&mut m, vk::RCONTROL, true, 5000).actions, vec![Action::Start]);
        assert_eq!(m.reset(), vec![Action::Cancel]);
    }

    #[test]
    fn swallowed_keys_are_not_checked_against_the_keyboard() {
        let mut m = machine(Hotkey::RIGHT_CTRL, Style::Hold, true);
        key(&mut m, vk::LSHIFT, true, 0);
        key(&mut m, vk::RCONTROL, true, 10);
        // Windows never saw Right Ctrl go down, so it can't be asked about it.
        assert_eq!(m.keys_to_verify(), vec![vk::LSHIFT]);
    }

    #[test]
    fn a_refused_start_waits_for_release() {
        let mut m = machine(Hotkey::RIGHT_CTRL, Style::Hold, true);
        key(&mut m, vk::RCONTROL, true, 0);
        // The app couldn't start (no microphone).
        m.recording_ended();
        assert!(key(&mut m, vk::RCONTROL, false, 500).actions.is_empty());
        assert_eq!(key(&mut m, vk::RCONTROL, true, 900).actions, vec![Action::Start]);
    }
}
