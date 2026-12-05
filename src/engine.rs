//! The heart of the program, with no Win32 in it: a state machine fed the
//! keys as the low-level hook sees them, which keeps what was typed since
//! the caret last moved, recognises the gesture (two taps of Shift, a
//! press of Pause) and says what to do: let the key through or swallow
//! it, switch the layout, replace the last word on the screen with the
//! same keys read in the other layout. Pure, so that every path is under
//! tests with made-up layouts.
//!
//! What is on the screen is tracked as a list of [`Typed`] keys, each
//! knowing which character it gives in either layout of the pair and which
//! of the two is shown now. The gesture flips the last word to the other
//! layout; repeated, it flips the word back (the keys know what they typed
//! and what they show, so the gesture is a plain toggle of the last word).

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

use crate::lang::{Confidence, Judge, Lang};

/// Virtual-key codes the machine knows by number.
#[allow(dead_code)]
pub mod vk {
    pub const BACK: u16 = 0x08;
    pub const TAB: u16 = 0x09;
    pub const RETURN: u16 = 0x0D;
    pub const SHIFT: u16 = 0x10;
    pub const CONTROL: u16 = 0x11;
    pub const MENU: u16 = 0x12;
    pub const PAUSE: u16 = 0x13;
    pub const CAPITAL: u16 = 0x14;
    pub const ESCAPE: u16 = 0x1B;
    pub const SPACE: u16 = 0x20;
    pub const PRIOR: u16 = 0x21;
    pub const NEXT: u16 = 0x22;
    pub const END: u16 = 0x23;
    pub const HOME: u16 = 0x24;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    pub const INSERT: u16 = 0x2D;
    pub const DELETE: u16 = 0x2E;
    pub const Z: u16 = 0x5A;
    pub const LWIN: u16 = 0x5B;
    pub const RWIN: u16 = 0x5C;
    pub const NUMLOCK: u16 = 0x90;
    pub const SCROLL: u16 = 0x91;
    pub const LSHIFT: u16 = 0xA0;
    pub const RSHIFT: u16 = 0xA1;
    pub const LCONTROL: u16 = 0xA2;
    pub const RCONTROL: u16 = 0xA3;
    pub const LMENU: u16 = 0xA4;
    pub const RMENU: u16 = 0xA5;
}

/// How the conversion is asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    /// Shift pressed and released twice in a row, nothing else between.
    #[default]
    DoubleShift,
    /// The same with Ctrl.
    DoubleCtrl,
    /// Pause/Break (Punto Switcher's key).
    Pause,
    /// No gesture: the program only shows the layout and follows the rules.
    Off,
}

impl Trigger {
    pub const ALL: [Trigger; 4] = [
        Trigger::DoubleShift,
        Trigger::DoubleCtrl,
        Trigger::Pause,
        Trigger::Off,
    ];
}

/// What the machine is set to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub trigger: Trigger,
    /// Caps Lock switches the layout; Shift+Caps Lock is the real Caps Lock.
    pub caps_lock_switch: bool,
    /// A tap: the key held no longer than this, in milliseconds.
    pub tap_ms: u64,
    /// Two taps make the gesture when the second starts within this of
    /// the first's release.
    pub gap_ms: u64,
    /// The language of each layout of the pair; `None` for a pair with a
    /// language the program has no table for: the gesture then flips
    /// every key of the word, with no choice of what to keep as typed.
    pub langs: Option<[Lang; 2]>,
    /// The automatic switch (`lang::choose` decides) and how sure it must
    /// be; `None`: off (always so without `langs`).
    pub auto: Option<Confidence>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            trigger: Trigger::DoubleShift,
            caps_lock_switch: false,
            tap_ms: 250,
            gap_ms: 350,
            langs: None,
            auto: None,
        }
    }
}

/// Signs a word is left alone for by the automatic switch when they are
/// signs in both layouts: a path, an address, code. Not at an end where
/// the other layout makes them a word's sign (`ghbdtn/` is `привет.`).
const NOT_A_WORD: &str = "/\\@:#&=%+_~^|<>{}()[]*$`\"";
/// At most this many signs at each end of a word are tried as kept.
const MAX_KEPT: usize = 3;
/// At most this many short words before a word converted are converted
/// with it (`z yt pyfk` → `я не знал`).
const MAX_COMPANIONS: usize = 3;
/// This many lessons are remembered, the oldest forgotten first.
pub const MAX_LESSONS: usize = 2000;

/// What the user has shown about a word by correcting a conversion. The
/// engine keeps them in memory; the UI saves them, if asked to, in a file
/// only this Windows user can read (`learned.rs`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lesson {
    /// The word as typed, in lower case: its letters without the signs
    /// typed at its ends for [`LessonKind::Leave`] and
    /// [`LessonKind::Convert`], the whole word for [`LessonKind::Ending`].
    pub word: String,
    /// What the conversion makes of it (for `Leave`, what it is not to
    /// become), in lower case: for the list in the window.
    pub shown: String,
    pub kind: LessonKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LessonKind {
    /// Right as typed: an automatic conversion of it was put back (the
    /// gesture, Ctrl+Z right after it). Not converted by itself again.
    Leave,
    /// Typed in the wrong layout: the gesture converted it after the
    /// automatic switch had left it. Converted by itself from now on.
    Convert,
    /// The end of the word was corrected after a conversion: this many
    /// keys at its end are kept as typed.
    Ending(usize),
}

impl LessonKind {
    fn is_ending(self) -> bool {
        matches!(self, LessonKind::Ending(_))
    }
}

/// A conversion just made, watched for its correction: Ctrl+Z right after
/// an automatic one, or Backspace over the word's last key and another key
/// typed in its place (a sign for the letter its key gave, `делаю` →
/// `дела.`, or a letter for the sign kept).
#[derive(Clone, Debug)]
struct Watch {
    /// Where the word ends in the line.
    end: usize,
    /// Its keys as the conversion left them.
    keys: Vec<Typed>,
    /// The keys kept as typed at its end.
    tail: usize,
    /// Converted by the automatic switch.
    auto: bool,
    /// The word's last key, once Backspace has taken it.
    popped: Option<Typed>,
}

/// A key as the hook saw it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub vk: u16,
    pub down: bool,
    /// Milliseconds, any monotonic origin (`KBDLLHOOKSTRUCT::time`).
    pub time: u64,
    /// The character this key puts on the screen in each layout of the
    /// pair with the modifiers as they are now; `None` for a key that
    /// types nothing (or something no single character stands for).
    pub chars: [Option<char>; 2],
    /// Which layout of the pair the window is in; `None` for a layout
    /// outside the pair (nothing is tracked then).
    pub layout: Option<u8>,
}

/// What the machine asks the hook thread to do, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Put the foreground window into this layout of the pair.
    SwitchLayout(u8),
    /// The other layout of the pair than the window is in now.
    ToggleLayout,
    /// Nothing typed: convert the selected text if there is one (the
    /// hook thread reads it), else the layout alone.
    ConvertSelection,
    /// Erase this many characters before the caret and type `text`.
    Replace { backspaces: usize, text: String },
    /// For the window's list: what was on the screen and what is now.
    Converted { from: String, to: String },
}

/// The machine's answer to a key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    /// The key is not to reach the window.
    pub swallow: bool,
    pub effects: Vec<Effect>,
}

/// A key on the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Typed {
    chars: [Option<char>; 2],
    /// The layout it was typed in.
    typed: u8,
    /// The layout its character is shown in now.
    shown: u8,
    /// Flipped by the automatic switch (so the gesture putting it back
    /// is a correction to remember).
    auto: bool,
    /// Flipped with the word after it, as a short word before it (`vs`
    /// before `ult`): put back with it.
    companion: bool,
}

impl Typed {
    fn char_in(&self, layout: u8) -> char {
        // A key with no character in the other layout keeps its own.
        self.chars[layout as usize]
            .or(self.chars[self.typed as usize])
            .unwrap_or(' ')
    }

    fn on_screen(&self) -> char {
        self.char_in(self.shown)
    }

    fn is_space(&self) -> bool {
        self.chars[self.typed as usize] == Some(' ')
    }

    /// A sign in both layouts of the pair (a slash, a bracket, a colon),
    /// so that it was meant as typed whatever the layout. A hyphen and an
    /// underscore join the parts of a word and are not counted; nor is a
    /// key that is a letter in one layout (`[` → `х`, `'` → `э`).
    fn is_sign(&self) -> bool {
        self.chars.iter().all(|c| {
            c.is_some_and(|c| {
                !c.is_alphanumeric() && !c.is_whitespace() && c != '-' && c != '_'
            })
        })
    }

    /// A sign in the layout it was typed in, whatever it is in the other
    /// (`"` typed in the Latin layout, `Э` in the Cyrillic one).
    fn typed_as_sign(&self) -> bool {
        self.chars[self.typed as usize].is_some_and(|c| !c.is_alphanumeric() && !c.is_whitespace())
    }
}

/// One tap of a modifier that is being watched for the gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Tap {
    vk: u16,
    down_at: u64,
}

/// Longest line kept; older keys are forgotten first.
const MAX_LINE: usize = 200;

#[derive(Debug)]
pub struct Engine {
    config: Config,
    enabled: bool,
    /// Keys typed since the last reset, in order, spaces included.
    line: VecDeque<Typed>,
    /// Keys held now, by virtual key.
    held: Vec<u16>,
    /// A tap in progress or just finished, waiting for its twin.
    tap: Option<Tap>,
    /// The first of two taps, finished, waiting for the second.
    first_tap_up: Option<(u16, u64)>,
    /// The automatic switch holds off: a password field, a terminal.
    auto_blocked: bool,
    /// What the user has shown about words, oldest first.
    lessons: Vec<Lesson>,
    /// `lessons` changed since [`Engine::take_lessons_changed`].
    lessons_changed: bool,
    /// The conversion just made, watched for its correction.
    watch: Option<Watch>,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new(Config::default())
    }
}

impl Engine {
    pub fn new(config: Config) -> Self {
        Engine {
            config,
            enabled: true,
            line: VecDeque::new(),
            held: Vec::new(),
            tap: None,
            first_tap_up: None,
            auto_blocked: false,
            lessons: Vec::new(),
            lessons_changed: false,
            watch: None,
        }
    }

    /// What the user has shown about the word with these letters:
    /// `Leave` or `Convert`.
    fn lesson(&self, core: &str) -> Option<LessonKind> {
        self.lessons
            .iter()
            .find(|l| l.word == core && !l.kind.is_ending())
            .map(|l| l.kind)
    }

    /// How many keys to keep as typed at the end of the word.
    fn ending(&self, word: &str) -> Option<usize> {
        self.lessons.iter().find(|l| l.word == word).and_then(|l| match l.kind {
            LessonKind::Ending(tail) => Some(tail),
            _ => None,
        })
    }

    /// Remember a lesson, in place of an earlier one of its sort about the
    /// word.
    fn learn(&mut self, word: String, shown: String, kind: LessonKind) {
        self.lessons
            .retain(|l| !(l.word == word && l.kind.is_ending() == kind.is_ending()));
        if self.lessons.len() >= MAX_LESSONS {
            self.lessons.remove(0);
        }
        self.lessons.push(Lesson { word, shown, kind });
        self.lessons_changed = true;
    }

    /// What has been learned, oldest first.
    pub fn lessons(&self) -> &[Lesson] {
        &self.lessons
    }

    /// Whether the lessons changed since the last call (by a correction or
    /// [`Engine::forget`]; not by [`Engine::set_lessons`]).
    pub fn take_lessons_changed(&mut self) -> bool {
        std::mem::take(&mut self.lessons_changed)
    }

    /// Lessons read back from the file, in place of any learned.
    pub fn set_lessons(&mut self, mut lessons: Vec<Lesson>) {
        let extra = lessons.len().saturating_sub(MAX_LESSONS);
        lessons.drain(..extra);
        self.lessons = lessons;
    }

    /// Forget a lesson; all of them for `None`.
    pub fn forget(&mut self, lesson: Option<&Lesson>) {
        match lesson {
            Some(lesson) => self.lessons.retain(|l| l != lesson),
            None => self.lessons.clear(),
        }
        self.lessons_changed = true;
    }

    /// The automatic switch holds off while this is set (a password
    /// field, a terminal); the gesture still works.
    pub fn set_auto_blocked(&mut self, blocked: bool) {
        self.auto_blocked = blocked;
    }

    pub fn set_config(&mut self, config: Config) {
        if self.config != config {
            self.config = config;
            self.reset();
        }
    }

    /// Off, the machine lets every key through and keeps nothing (a
    /// window the rules exclude, a password field, the program paused).
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.reset();
        }
    }

    /// Forget the keys noted as held that are up now (`down` says which
    /// are down): their release went where the hook does not see it (the
    /// lock screen after Win+L, Ctrl+Alt+Del, an elevated window), and a
    /// key left held would keep every Shift from being a tap alone, and
    /// every letter a shortcut, until it is pressed again.
    pub fn forget_released(&mut self, down: impl Fn(u16) -> bool) {
        self.held.retain(|&v| down(v));
    }

    /// Forget the line: the caret moved (a click, the focus changed).
    pub fn reset(&mut self) {
        self.line.clear();
        self.tap = None;
        self.first_tap_up = None;
        self.watch = None;
    }

    /// What is on the screen since the last reset, as the machine sees it.
    pub fn screen(&self) -> String {
        self.line.iter().map(Typed::on_screen).collect()
    }

    /// A key seen by the hook; what to do with it.
    pub fn key(&mut self, key: Key) -> Verdict {
        let mut verdict = Verdict::default();
        // A down of a key already held is auto-repeat.
        let repeat = key.down && self.held.contains(&key.vk);
        self.track_held(key);
        if !self.enabled {
            return verdict;
        }
        if self.config.caps_lock_switch && key.vk == vk::CAPITAL && !self.shift_held() {
            // Caps Lock turns into the layout switch; with Shift it stays
            // itself (the key goes on, Windows toggles the lock).
            verdict.swallow = true;
            if key.down && !repeat {
                verdict.effects.push(Effect::ToggleLayout);
            }
            return verdict;
        }
        if self.config.trigger == Trigger::Pause && key.vk == vk::PAUSE {
            verdict.swallow = true;
            if key.down && !repeat {
                self.gesture(&mut verdict);
            }
            return verdict;
        }
        if self.watch_taps(key, &mut verdict) {
            return verdict;
        }
        if key.down {
            self.typed(key, &mut verdict);
        }
        verdict
    }

    /// Keep `held` in step.
    fn track_held(&mut self, key: Key) {
        if key.down {
            if !self.held.contains(&key.vk) {
                self.held.push(key.vk);
            }
        } else {
            self.held.retain(|&v| v != key.vk);
        }
    }

    fn shift_held(&self) -> bool {
        self.held
            .iter()
            .any(|&v| matches!(v, vk::SHIFT | vk::LSHIFT | vk::RSHIFT))
    }

    fn ctrl_held(&self) -> bool {
        self.held
            .iter()
            .any(|&v| matches!(v, vk::CONTROL | vk::LCONTROL | vk::RCONTROL))
    }

    fn alt_or_win_held(&self) -> bool {
        self.held
            .iter()
            .any(|&v| matches!(v, vk::MENU | vk::LMENU | vk::RMENU | vk::LWIN | vk::RWIN))
    }

    /// The keys the configured double tap is made of.
    fn tap_keys(&self) -> &'static [u16] {
        match self.config.trigger {
            Trigger::DoubleShift => &[vk::LSHIFT, vk::RSHIFT, vk::SHIFT],
            Trigger::DoubleCtrl => &[vk::LCONTROL, vk::RCONTROL, vk::CONTROL],
            Trigger::Pause | Trigger::Off => &[],
        }
    }

    /// Follow the taps of the gesture's key. True when the key was one of
    /// them (it goes on to the window in any case: a Shift alone does
    /// nothing there).
    fn watch_taps(&mut self, key: Key, verdict: &mut Verdict) -> bool {
        let keys = self.tap_keys();
        if !keys.contains(&key.vk) {
            // Any other key breaks a tap and the wait for the second.
            self.tap = None;
            self.first_tap_up = None;
            return false;
        }
        if key.down {
            let alone = self.held.iter().all(|&v| v == key.vk);
            match self.first_tap_up {
                // The second tap starts in time, with nothing else held.
                Some((_, up)) if alone && key.time.saturating_sub(up) <= self.config.gap_ms => {
                    self.tap = Some(Tap {
                        vk: key.vk,
                        down_at: key.time,
                    });
                }
                _ => {
                    self.first_tap_up = None;
                    self.tap = if alone {
                        Some(Tap {
                            vk: key.vk,
                            down_at: key.time,
                        })
                    } else {
                        None
                    };
                }
            }
            return true;
        }
        // Up.
        let Some(tap) = self.tap.take() else {
            self.first_tap_up = None;
            return true;
        };
        if tap.vk != key.vk || key.time.saturating_sub(tap.down_at) > self.config.tap_ms {
            self.first_tap_up = None;
            return true;
        }
        if self.first_tap_up.take().is_some() {
            // The second tap finished: the gesture.
            self.gesture(verdict);
        } else {
            self.first_tap_up = Some((key.vk, key.time));
        }
        true
    }

    /// A character key (or a control key) went down.
    fn typed(&mut self, key: Key, verdict: &mut Verdict) {
        if self.tap_keys().contains(&key.vk) {
            return;
        }
        match key.vk {
            vk::SHIFT | vk::LSHIFT | vk::RSHIFT | vk::CAPITAL | vk::NUMLOCK | vk::SCROLL => return,
            vk::CONTROL
            | vk::LCONTROL
            | vk::RCONTROL
            | vk::MENU
            | vk::LMENU
            | vk::RMENU
            | vk::LWIN
            | vk::RWIN => {
                return;
            }
            _ => {}
        }
        if self.alt_or_win_held() {
            // A shortcut: whatever it did, the line is no longer known.
            self.reset();
            return;
        }
        if self.ctrl_held() {
            // Ctrl+Z right after an automatic conversion takes it back:
            // the word was right as typed.
            if key.vk == vk::Z
                && let Some(w) = self.watch.take()
                && w.auto
                && w.popped.is_none()
            {
                self.learn(core_as_typed(&w.keys), core_shown(&w.keys), LessonKind::Leave);
            }
            self.watch = None;
            if key.vk == vk::BACK {
                // Ctrl+Backspace deletes the word before the caret.
                while self.line.back().is_some_and(Typed::is_space) {
                    self.line.pop_back();
                }
                while self.line.back().is_some_and(|t| !t.is_space()) {
                    self.line.pop_back();
                }
            } else {
                self.reset();
            }
            return;
        }
        match key.vk {
            vk::BACK => {
                let popped = self.line.pop_back();
                // Backspace over the spaces after a conversion, then its
                // last key, is the start of a correction; any further is not.
                if let Some(w) = &mut self.watch {
                    let len = self.line.len();
                    if len + 1 == w.end && w.popped.is_none() {
                        w.popped = popped;
                    } else if len < w.end {
                        self.watch = None;
                    }
                }
                return;
            }
            vk::RETURN
            | vk::TAB
            | vk::ESCAPE
            | vk::PRIOR
            | vk::NEXT
            | vk::END
            | vk::HOME
            | vk::LEFT
            | vk::UP
            | vk::RIGHT
            | vk::DOWN
            | vk::INSERT
            | vk::DELETE => {
                self.reset();
                return;
            }
            _ => {}
        }
        let Some(layout) = key.layout else {
            self.reset();
            return;
        };
        if key.chars[layout as usize].is_none() {
            // A function key, a dead key: the screen is no longer known.
            self.reset();
            return;
        }
        if let Some(w) = self.watch.take()
            && let Some(popped) = w.popped
            && self.line.len() + 1 == w.end
        {
            self.correct_ending(&w, popped, key.chars[layout as usize].unwrap_or(' '));
        }
        if self.line.len() >= MAX_LINE {
            self.line.pop_front();
        }
        self.line.push_back(Typed {
            chars: key.chars,
            typed: layout,
            shown: layout,
            auto: false,
            companion: false,
        });
        if key.chars[layout as usize] == Some(' ') {
            self.auto_check(layout, verdict);
        }
    }

    /// A space was typed: the word before it, if it reads as one typed in
    /// the wrong layout, is converted as the gesture would convert it,
    /// the space with it (it reaches the window before the replacement).
    fn auto_check(&mut self, layout: u8, verdict: &mut Verdict) {
        let Some(confidence) = self.config.auto else {
            return;
        };
        if self.auto_blocked {
            return;
        }
        let other = 1 - layout;
        let end = self.line.len() - 1;
        let word_len = self
            .line
            .iter()
            .rev()
            .skip(1)
            .take_while(|t| !t.is_space())
            .count();
        let start = end - word_len;
        if start == end || !self.untouched(start, end, layout) {
            return;
        }
        // Letters put back once are left alone whatever signs stand by;
        // those converted by hand after this switch left them are converted.
        let core = self.core_as_typed(start, end);
        let judge = match self.lesson(&core) {
            Some(LessonKind::Leave) => return,
            Some(_) => Judge::Gesture,
            None => Judge::Auto(confidence),
        };
        let Some((lead, tail)) = self.choose(start, end, layout, judge) else {
            return;
        };
        let from = self.screen();
        for t in self.line.range_mut(start + lead..end - tail) {
            t.shown = other;
            t.auto = true;
            t.companion = false;
        }
        self.flip_companions(start, layout, true);
        self.emit_difference(&from, verdict);
        verdict.effects.push(Effect::SwitchLayout(other));
        self.watch = Some(self.watch_for(start, end, tail, true));
    }

    /// A watch over the conversion of the word `start..end` just made.
    fn watch_for(&self, start: usize, end: usize, tail: usize, auto: bool) -> Watch {
        Watch {
            end,
            keys: self.keys(start, end),
            tail,
            auto,
            popped: None,
        }
    }

    /// The keys `start..end` of the line.
    fn keys(&self, start: usize, end: usize) -> Vec<Typed> {
        self.line.range(start..end).copied().collect()
    }

    /// The last key of the word converted (`popped`, taken by Backspace)
    /// was replaced by a key giving `typed`: a sign for the letter a sign's
    /// key gave (`ltkf.` → `делаю`, corrected to `дела.`), the end is to be
    /// kept as typed one key more next time; a letter for a sign kept
    /// (`pyf.` → `зна.`, corrected to `знаю`), one key less.
    fn correct_ending(&mut self, watch: &Watch, popped: Typed, typed: char) {
        if !popped.typed_as_sign() {
            return;
        }
        let is_sign = !typed.is_alphanumeric() && !typed.is_whitespace();
        let tail = if popped.shown != popped.typed && is_sign {
            watch.tail + 1
        } else if popped.shown == popped.typed && typed.is_alphanumeric() && watch.tail > 0 {
            watch.tail - 1
        } else {
            return;
        };
        let keys = &watch.keys;
        let n = keys.len();
        if tail >= n {
            return;
        }
        let word: String = keys.iter().map(|t| t.char_in(t.typed)).collect();
        let shown: String = keys
            .iter()
            .enumerate()
            .map(|(i, t)| {
                if i >= n - tail {
                    t.char_in(t.typed)
                } else if i >= n - watch.tail {
                    t.char_in(1 - t.typed)
                } else {
                    t.on_screen()
                }
            })
            .collect();
        self.learn(word.to_lowercase(), shown.to_lowercase(), LessonKind::Ending(tail));
    }

    /// The word `start..end` may be judged by the automatic switch: typed
    /// in `layout` as it stands, nothing flipped, every key with a
    /// character in the other layout too, no digit, no sign of a path, an
    /// address or code (but a sign at an end that the other layout makes
    /// a word's sign was typed blind with it).
    fn untouched(&self, start: usize, end: usize, layout: u8) -> bool {
        let other = 1 - layout;
        let word = self.line.range(start..end);
        if word.clone().any(|t| {
            t.typed != layout
                || t.shown != layout
                || t.auto
                || t.chars[other as usize].is_none()
                || t.char_in(layout).is_ascii_digit()
        }) {
            return false;
        }
        word.enumerate().all(|(i, t)| {
            let o = t.char_in(other);
            let edge = (i == 0 && crate::lang::is_lead(o)) || (i == end - start - 1 && crate::lang::is_tail(o));
            !(t.is_sign() && NOT_A_WORD.contains(t.char_in(layout))) || edge
        })
    }

    /// The word just before `end` with spaces between: its keys, `None`
    /// at the start of the line or when no space stands before `end`.
    fn word_before(&self, end: usize) -> Option<(usize, usize)> {
        let spaces = self.line.range(..end).rev().take_while(|t| t.is_space()).count();
        if spaces == 0 {
            return None;
        }
        let word_end = end - spaces;
        let len = self.line.range(..word_end).rev().take_while(|t| !t.is_space()).count();
        (len > 0).then_some((word_end - len, word_end))
    }

    /// The word at `start`, typed in `layout`, was flipped: the short words
    /// just before it, typed in the same layout and too short to have been
    /// judged alone (fewer than `lang::MIN_LETTERS` letters), are flipped
    /// with it while they read as words of the list in the other layout
    /// (`vs ult` → `мы где`), nearest first, `MAX_COMPANIONS` at most.
    fn flip_companions(&mut self, start: usize, layout: u8, auto: bool) {
        if self.config.langs.is_none() {
            return;
        }
        let other = 1 - layout;
        let mut end = start;
        for _ in 0..MAX_COMPANIONS {
            let Some((s, e)) = self.word_before(end) else {
                return;
            };
            let core = self.core_as_typed(s, e);
            if !self.untouched(s, e, layout)
                || core.chars().count() >= crate::lang::MIN_LETTERS
                || self.lesson(&core) == Some(LessonKind::Leave)
            {
                return;
            }
            let Some((lead, tail)) = self.choose(s, e, layout, Judge::Companion) else {
                return;
            };
            for t in self.line.range_mut(s + lead..e - tail) {
                t.shown = other;
                t.auto = auto;
                t.companion = true;
            }
            end = s;
        }
    }

    /// The short words flipped with the word at `start` go back as typed
    /// with it.
    fn put_back_companions(&mut self, start: usize) {
        let mut end = start;
        for _ in 0..MAX_COMPANIONS {
            let Some((s, e)) = self.word_before(end) else {
                return;
            };
            if !self.line.range(s..e).any(|t| t.companion) {
                return;
            }
            for t in self.line.range_mut(s..e) {
                t.shown = t.typed;
                t.auto = false;
                t.companion = false;
            }
            end = s;
        }
    }

    /// The letters of the word `start..end` as typed, without the signs
    /// typed at its ends, in lower case: what a lesson is kept by.
    fn core_as_typed(&self, start: usize, end: usize) -> String {
        core_as_typed(&self.keys(start, end))
    }

    /// The readings of the word `start..end` (typed in one layout, shown
    /// as typed) in the other layout: how many keys at its start and at
    /// its end stay as typed, and the price of that. All flipped first;
    /// then the signs typed at either end kept (`ghbdtn,` → `привет,`),
    /// each run tried at every length, so `dct[,` keeps the comma alone
    /// and gives `всех,`. Some key always flips.
    fn readings(&self, start: usize, end: usize) -> Vec<(usize, usize, f32)> {
        let len = end - start;
        let word = self.line.range(start..end);
        let lead = word.clone().take_while(|t| t.typed_as_sign()).count();
        let tail = word.clone().rev().take_while(|t| t.typed_as_sign()).count();
        // Keeping signs whose keys give a letter in the other layout costs
        // more than keeping signs that are signs there too.
        let price = |keys: std::ops::Range<usize>| {
            let mut kept = self.line.range(start + keys.start..start + keys.end).peekable();
            if kept.peek().is_none() {
                0.0
            } else if kept.any(|t| t.chars[1 - t.typed as usize].is_some_and(char::is_alphanumeric)) {
                crate::lang::KEEP
            } else {
                crate::lang::KEEP_SIGN
            }
        };
        let mut out = Vec::new();
        for a in 0..=lead.min(MAX_KEPT) {
            for b in 0..=tail.min(MAX_KEPT) {
                if a + b < len {
                    out.push((a, b, price(0..a) + price(len - b..len)));
                }
            }
        }
        out
    }

    /// Which reading of the word `start..end`, typed in `layout`, to show
    /// in the other one: the keys kept as typed at its start and its end.
    /// For the gesture the best word, else all flipped; for the automatic
    /// switch and a companion `None` when the word is right as typed.
    fn choose(&self, start: usize, end: usize, layout: u8, judge: Judge) -> Option<(usize, usize)> {
        let Some(langs) = self.config.langs else {
            return (judge == Judge::Gesture).then_some((0, 0));
        };
        let other = 1 - layout;
        let readings = self.readings(start, end);
        let texts: Vec<(String, f32)> = readings
            .iter()
            .map(|&(lead, tail, price)| {
                let text = self
                    .line
                    .range(start..end)
                    .enumerate()
                    .map(|(i, t)| {
                        let kept = i < lead || i >= end - start - tail;
                        t.char_in(if kept { layout } else { other })
                    })
                    .collect();
                (text, price)
            })
            .collect();
        let typed: String = self.line.range(start..end).map(|t| t.char_in(layout)).collect();
        let (lead, tail) =
            match crate::lang::choose(&typed, langs[layout as usize], &texts, langs[other as usize], judge) {
                Some(i) => (readings[i].0, readings[i].1),
                None if judge == Judge::Gesture => (0, 0),
                None => return None,
            };
        // An end the user corrected before is kept as corrected.
        let word = typed.to_lowercase();
        match self.ending(&word) {
            Some(t) if judge != Judge::Companion => readings
                .iter()
                .find(|r| r.1 == t && (r.0 == lead || r.0 == 0))
                .map(|r| (r.0, r.1))
                .or(Some((lead, tail))),
            _ => Some((lead, tail)),
        }
    }

    /// The gesture: flip the last word to the other layout, and the short
    /// words before it that were typed blind with it; a word flipped
    /// already goes back as typed, and they with it.
    fn gesture(&mut self, verdict: &mut Verdict) {
        // The last word: the non-space keys before the trailing spaces.
        let trailing = self.line.iter().rev().take_while(|t| t.is_space()).count();
        let run_len = self
            .line
            .iter()
            .rev()
            .skip(trailing)
            .take_while(|t| !t.is_space())
            .count();
        if run_len == 0 {
            // Nothing typed: the selection, or the layout alone.
            verdict.effects.push(Effect::ConvertSelection);
            return;
        }
        // A sign before the letters (`word/ghbdtn`, `/ghbdtn`) was meant
        // as typed and ends the word: what stands before it is left alone.
        // Signs after the letters (`ghbdtn/`) were typed blind with the
        // word and flip with it (`привет.`).
        let run_start = self.line.len() - trailing - run_len;
        let run = self.line.range(run_start..run_start + run_len);
        let trailing_signs = run.clone().rev().take_while(|t| t.is_sign()).count();
        let last_sign = run
            .clone()
            .rev()
            .skip(trailing_signs)
            .position(|t| t.is_sign())
            .map(|p| run_len - trailing_signs - p);
        let start = run_start + last_sign.unwrap_or(0);
        let end = self.line.len() - trailing;
        let from = self.screen();
        let word = self.line.range(start..end);
        let layout = self.line[start].typed;
        if word.clone().all(|t| t.typed == layout && t.shown == layout) {
            // As typed, in one layout: the reading that makes a word, the
            // signs typed by sight at its ends kept as they are.
            let to = 1 - layout;
            let (lead, tail) = self.choose(start, end, layout, Judge::Gesture).unwrap_or((0, 0));
            for (i, t) in self.line.iter_mut().enumerate().skip(start) {
                let kept = i < start + lead || (end - tail..end).contains(&i);
                t.shown = if kept { t.typed } else { to };
                t.auto = false;
                t.companion = false;
            }
            // Short words before it typed blind with it.
            self.flip_companions(start, layout, false);
            self.emit_difference(&from, verdict);
            verdict.effects.push(Effect::SwitchLayout(to));
            // A word long enough for the automatic switch to judge, which
            // it left (or would have): converted by itself from now on.
            let keys = self.keys(start, end);
            let core = core_as_typed(&keys);
            if !self.auto_blocked && core.chars().count() >= crate::lang::MIN_LETTERS {
                self.learn(core, core_shown(&keys), LessonKind::Convert);
            }
            self.watch = Some(self.watch_for(start, end, tail, false));
            return;
        }
        // Flipped before (or typed partly in each layout): every key goes
        // to the other layout than the last one flipped shows, so a word
        // converted goes back as typed, and one typed on after the gesture
        // flips as a whole.
        let last = word
            .clone()
            .rev()
            .find(|t| t.shown != t.typed)
            .unwrap_or(&self.line[end - 1]);
        let to = 1 - last.shown;
        // An automatic conversion put back by hand: the word was right as
        // typed, and is not to be converted again. One by the gesture put
        // back: it was a slip, and what it taught is forgotten.
        let (any, back, auto) = word
            .filter(|t| t.shown != t.typed)
            .fold((false, true, true), |(_, back, auto), t| {
                (true, back && t.typed == to, auto && t.auto)
            });
        if any && back {
            let keys = self.keys(start, end);
            let core = core_as_typed(&keys);
            if auto {
                self.learn(core, core_shown(&keys), LessonKind::Leave);
            } else if self.lesson(&core) == Some(LessonKind::Convert) {
                self.lessons.retain(|l| !(l.word == core && l.kind == LessonKind::Convert));
                self.lessons_changed = true;
            }
        }
        self.watch = None;
        for t in self.line.iter_mut().skip(start) {
            t.shown = to;
            t.auto = false;
            t.companion = false;
        }
        self.put_back_companions(start);
        self.emit_difference(&from, verdict);
        verdict.effects.push(Effect::SwitchLayout(to));
    }

    /// Replace what differs between `from` and the screen now: the common
    /// start stays, the rest is erased and typed again.
    fn emit_difference(&self, from: &str, verdict: &mut Verdict) {
        let to = self.screen();
        let from_chars: Vec<char> = from.chars().collect();
        let to_chars: Vec<char> = to.chars().collect();
        let common = from_chars
            .iter()
            .zip(&to_chars)
            .take_while(|(a, b)| a == b)
            .count();
        let backspaces = from_chars.len() - common;
        let text: String = to_chars[common..].iter().collect();
        if backspaces == 0 && text.is_empty() {
            return;
        }
        verdict.effects.push(Effect::Replace { backspaces, text });
        verdict.effects.push(Effect::Converted {
            from: from_chars[common..]
                .iter()
                .collect::<String>()
                .trim()
                .to_owned(),
            to: to_chars[common..]
                .iter()
                .collect::<String>()
                .trim()
                .to_owned(),
        });
    }
}

/// The keys of a word without the signs typed at its ends (all of them
/// when it is signs alone).
fn core_of(keys: &[Typed]) -> &[Typed] {
    let lead = keys.iter().take_while(|t| t.typed_as_sign()).count();
    let tail = keys.iter().rev().take_while(|t| t.typed_as_sign()).count();
    if lead + tail < keys.len() {
        &keys[lead..keys.len() - tail]
    } else {
        keys
    }
}

/// The letters of a word as typed, without the signs typed at its ends,
/// in lower case: what a lesson is kept by.
fn core_as_typed(keys: &[Typed]) -> String {
    let core: String = core_of(keys).iter().map(|t| t.char_in(t.typed)).collect();
    core.to_lowercase()
}

/// The same letters as they are on the screen, in lower case.
fn core_shown(keys: &[Typed]) -> String {
    let core: String = core_of(keys).iter().map(Typed::on_screen).collect();
    core.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up pair of layouts: layout 0 is Latin, layout 1 gives what
    /// the same key gives in ЙЦУКЕН, plain and with Shift. A character
    /// names the key that types it in the Latin layout, else in the
    /// Cyrillic one.
    fn chars_of(c: char) -> [Option<char>; 2] {
        const EN: &str = "`qwertyuiop[]asdfghjkl;'zxcvbnm,./~QWERTYUIOP{}ASDFGHJKL:\"ZXCVBNM<>?@#$^&";
        const RU: &str = "ёйцукенгшщзхъфывапролджэячсмитьбю.ЁЙЦУКЕНГШЩЗХЪФЫВАПРОЛДЖЭЯЧСМИТЬБЮ,\"№;:?";
        let (en, ru): (Vec<char>, Vec<char>) = (EN.chars().collect(), RU.chars().collect());
        if let Some(i) = en.iter().position(|&e| e == c) {
            return [Some(c), Some(ru[i])];
        }
        if let Some(i) = ru.iter().position(|&r| r == c) {
            return [Some(en[i]), Some(c)];
        }
        // A space, a digit, a sign on a key that gives it in both.
        [Some(c), Some(c)]
    }

    struct Typer {
        engine: Engine,
        time: u64,
        layout: u8,
    }

    impl Typer {
        fn new(config: Config) -> Self {
            Typer {
                engine: Engine::new(config),
                time: 1000,
                layout: 0,
            }
        }

        fn press(&mut self, vk: u16, hold: u64) -> Vec<Effect> {
            let down = self.engine.key(Key {
                vk,
                down: true,
                time: self.time,
                chars: [None, None],
                layout: Some(self.layout),
            });
            self.time += hold;
            let up = self.engine.key(Key {
                vk,
                down: false,
                time: self.time,
                chars: [None, None],
                layout: Some(self.layout),
            });
            down.effects.into_iter().chain(up.effects).collect()
        }

        /// Type text with the keys of `layout` 0 (Latin letters name the
        /// keys), each key 40 ms apart; the effects, in order.
        fn type_text(&mut self, text: &str) -> Vec<Effect> {
            let mut effects = Vec::new();
            for c in text.chars() {
                let vk = if c == ' ' {
                    vk::SPACE
                } else {
                    0x100 + c as u16
                };
                let chars = chars_of(c);
                let down = self.engine.key(Key {
                    vk,
                    down: true,
                    time: self.time,
                    chars,
                    layout: Some(self.layout),
                });
                effects.extend(down.effects);
                self.engine.key(Key {
                    vk,
                    down: false,
                    time: self.time + 20,
                    chars,
                    layout: Some(self.layout),
                });
                self.time += 40;
            }
            effects
        }

        fn wait(&mut self, ms: u64) {
            self.time += ms;
        }

        fn double_shift(&mut self) -> Vec<Effect> {
            let mut effects = self.press(vk::LSHIFT, 60);
            self.time += 80;
            effects.extend(self.press(vk::LSHIFT, 60));
            effects
        }
    }

    fn replace(effects: &[Effect]) -> Option<(usize, String)> {
        effects.iter().find_map(|e| match e {
            Effect::Replace { backspaces, text } => Some((*backspaces, text.clone())),
            _ => None,
        })
    }

    #[test]
    fn double_shift_converts_the_last_word_and_switches() {
        let mut t = Typer::new(Config::default());
        t.type_text("ghbdtn rfr ltkf");
        assert_eq!(t.engine.screen(), "ghbdtn rfr ltkf");
        let effects = t.double_shift();
        assert_eq!(replace(&effects), Some((4, "дела".to_owned())));
        assert!(effects.contains(&Effect::SwitchLayout(1)));
        assert!(effects.contains(&Effect::Converted {
            from: "ltkf".into(),
            to: "дела".into()
        }));
        assert_eq!(t.engine.screen(), "ghbdtn rfr дела");
    }

    #[test]
    fn the_gesture_repeated_puts_the_word_back_and_leaves_the_rest() {
        let mut t = Typer::new(Config::default());
        t.type_text("ghbdtn rfr ltkf");
        t.double_shift();
        let effects = t.double_shift();
        assert_eq!(replace(&effects), Some((4, "ltkf".to_owned())));
        assert!(effects.contains(&Effect::SwitchLayout(0)));
        assert_eq!(t.engine.screen(), "ghbdtn rfr ltkf");
        // And forth again.
        let effects = t.double_shift();
        assert_eq!(replace(&effects), Some((4, "дела".to_owned())));
        assert!(effects.contains(&Effect::SwitchLayout(1)));
    }

    #[test]
    fn a_word_typed_on_after_the_gesture_flips_as_a_whole() {
        let mut t = Typer::new(Config::default());
        t.type_text("ghb");
        t.double_shift();
        assert_eq!(t.engine.screen(), "при");
        // The layout is now 1: the rest of the word is typed there.
        t.layout = 1;
        t.type_text("мун");
        assert_eq!(t.engine.screen(), "примун");
        let effects = t.double_shift();
        assert_eq!(replace(&effects), Some((6, "ghbvey".to_owned())));
        assert!(effects.contains(&Effect::SwitchLayout(0)));
        t.layout = 0;
        let effects = t.double_shift();
        assert_eq!(replace(&effects), Some((6, "примун".to_owned())));
    }

    #[test]
    fn one_word_goes_back_on_the_second_press() {
        let mut t = Typer::new(Config::default());
        t.type_text("ghbdtn");
        t.double_shift();
        let effects = t.double_shift();
        assert_eq!(replace(&effects), Some((6, "ghbdtn".to_owned())));
        assert!(effects.contains(&Effect::SwitchLayout(0)));
    }

    #[test]
    fn a_late_repeat_puts_the_word_back_too() {
        let mut t = Typer::new(Config::default());
        t.type_text("ghbdtn rfr");
        t.double_shift();
        assert_eq!(t.engine.screen(), "ghbdtn как");
        t.wait(10_000);
        let effects = t.double_shift();
        assert_eq!(replace(&effects), Some((3, "rfr".to_owned())));
        assert_eq!(t.engine.screen(), "ghbdtn rfr");
    }

    #[test]
    fn trailing_spaces_belong_to_no_word() {
        let mut t = Typer::new(Config::default());
        t.type_text("ghbdtn  ");
        let effects = t.double_shift();
        assert_eq!(replace(&effects), Some((8, "привет  ".to_owned())));
        assert_eq!(t.engine.screen(), "привет  ");
    }

    #[test]
    fn a_sign_before_the_letters_ends_the_word() {
        // The slash was meant: what stands before it stays Latin.
        let mut t = Typer::new(Config::default());
        t.type_text("word/ghbdtn");
        let effects = t.double_shift();
        assert_eq!(replace(&effects), Some((6, "привет".to_owned())));
        assert_eq!(t.engine.screen(), "word/привет");
        let effects = t.double_shift();
        assert_eq!(replace(&effects), Some((6, "ghbdtn".to_owned())));
        assert_eq!(t.engine.screen(), "word/ghbdtn");
        // A sign at the start, a bracket, a chain of signs.
        for (typed, shown) in [
            ("/ghbdtn", "/привет"),
            ("(ghbdtn", "(привет"),
            ("@user/ghbdtn", "@user/привет"),
            ("v2/ghbdtn", "v2/привет"),
        ] {
            let mut t = Typer::new(Config::default());
            t.type_text(typed);
            t.double_shift();
            assert_eq!(t.engine.screen(), shown, "{typed}");
        }
    }

    #[test]
    fn signs_after_the_letters_flip_with_the_word() {
        // `ghbdtn/` was typed blind as `привет.`.
        let mut t = Typer::new(Config::default());
        t.type_text("ghbdtn/");
        let effects = t.double_shift();
        assert_eq!(replace(&effects), Some((7, "привет.".to_owned())));
        assert_eq!(t.engine.screen(), "привет.");
        // Signs alone flip too, as any word.
        let mut t = Typer::new(Config::default());
        t.type_text("//");
        t.double_shift();
        assert_eq!(t.engine.screen(), "..");
    }

    /// The gesture with the languages of the pair known.
    fn with_langs() -> Config {
        Config {
            langs: Some([Lang::En, Lang::Ru]),
            ..Config::default()
        }
    }

    #[test]
    fn the_gesture_keeps_a_sign_typed_by_sight_when_that_makes_a_word() {
        for (typed, shown) in [
            // The sign typed by sight, the letters blind.
            ("ghbdtn,", "привет,"),
            ("ghbdtn.", "привет."),
            ("\"ghbdtn\"", "\"привет\""),
            ("dct[,", "всех,"),
            // Every key typed blind: the signs flip with the letters.
            ("ghbdtn?", "привет,"),
            ("ghbdtn/", "привет."),
            // A letter on a sign's key.
            (",snm", "быть"),
            ("pyf.", "знаю"),
            ("ltkf.", "делаю"),
            ("[jhjij", "хорошо"),
            ("\"nj", "Это"),
            ("vj;tn", "может"),
            ("word/,snm", "word/быть"),
        ] {
            let mut t = Typer::new(with_langs());
            t.type_text(typed);
            t.double_shift();
            assert_eq!(t.engine.screen(), shown, "{typed}");
            // And back as typed.
            t.double_shift();
            assert_eq!(t.engine.screen(), typed, "{typed}");
        }
        // English typed in the Cyrillic layout, the comma by sight.
        let mut t = Typer::new(with_langs());
        t.layout = 1;
        // The Cyrillic comma is on the key of `?`.
        t.type_text("руддщ?");
        assert_eq!(t.engine.screen(), "руддщ,");
        t.double_shift();
        assert_eq!(t.engine.screen(), "hello,");
        // Without the languages every key flips.
        let mut t = Typer::new(Config::default());
        t.type_text("ghbdtn,");
        t.double_shift();
        assert_eq!(t.engine.screen(), "приветб");
        // Signs alone are no word: they flip.
        let mut t = Typer::new(with_langs());
        t.type_text("//");
        t.double_shift();
        assert_eq!(t.engine.screen(), "..");
    }

    #[test]
    fn a_hyphen_an_underscore_and_a_letter_key_join_a_word() {
        let mut t = Typer::new(Config::default());
        t.type_text("rnj-yb,elm");
        t.double_shift();
        assert_eq!(t.engine.screen(), "кто-нибудь");
        // `'` is э in the other layout: a word may start with it.
        let mut t = Typer::new(Config::default());
        t.type_text("'nj");
        t.double_shift();
        assert_eq!(t.engine.screen(), "это");
        // An identifier typed in the Cyrillic layout.
        let mut t = Typer::new(Config::default());
        t.layout = 1;
        t.type_text("ьн_мфк");
        assert_eq!(t.engine.screen(), "ьн_мфк");
        t.double_shift();
        assert_eq!(t.engine.screen(), "my_var");
    }

    #[test]
    fn nothing_typed_goes_for_the_selection() {
        let mut t = Typer::new(Config::default());
        let effects = t.double_shift();
        assert_eq!(effects, vec![Effect::ConvertSelection]);
        t.type_text("   ");
        assert_eq!(t.double_shift(), vec![Effect::ConvertSelection]);
    }

    #[test]
    fn typing_in_the_other_layout_converts_to_latin() {
        let mut t = Typer::new(Config::default());
        t.layout = 1;
        t.type_text("зкштеа");
        assert_eq!(t.engine.screen(), "зкштеа");
        let effects = t.double_shift();
        assert_eq!(replace(&effects), Some((6, "printf".to_owned())));
        assert!(effects.contains(&Effect::SwitchLayout(0)));
    }

    #[test]
    fn a_key_whose_release_was_missed_is_forgotten() {
        let mut t = Typer::new(Config::default());
        // Win+L: the lock screen takes the releases.
        for vk in [0x5B, 0x14C] {
            t.engine.key(Key {
                vk,
                down: true,
                time: t.time,
                chars: [None, None],
                layout: Some(0),
            });
        }
        t.wait(5000);
        t.type_text("ghbdtn");
        assert!(replace(&t.double_shift()).is_none());
        // The keyboard says nothing is down: the gesture works again.
        t.engine.forget_released(|_| false);
        t.type_text("ghbdtn");
        assert_eq!(replace(&t.double_shift()), Some((6, "привет".to_string())));
    }

    #[test]
    fn a_slow_tap_or_a_key_between_is_no_gesture() {
        let mut t = Typer::new(Config::default());
        t.type_text("ghbdtn");
        assert!(t.press(vk::LSHIFT, 400).is_empty());
        t.wait(50);
        assert!(t.press(vk::LSHIFT, 60).is_empty());
        // Too long between the taps.
        t.press(vk::LSHIFT, 60);
        t.wait(600);
        assert!(t.press(vk::LSHIFT, 60).is_empty());
        // A letter between them.
        t.press(vk::LSHIFT, 60);
        t.type_text("a");
        assert!(t.press(vk::LSHIFT, 60).is_empty());
        // Shift held with a letter is not a tap.
        t.engine.key(Key {
            vk: vk::LSHIFT,
            down: true,
            time: t.time,
            chars: [None, None],
            layout: Some(0),
        });
        t.time += 30;
        t.type_text("A");
        t.time += 30;
        t.engine.key(Key {
            vk: vk::LSHIFT,
            down: false,
            time: t.time,
            chars: [None, None],
            layout: Some(0),
        });
        t.wait(50);
        assert!(t.press(vk::LSHIFT, 60).is_empty());
        assert_eq!(t.engine.screen(), "ghbdtnaA");
    }

    #[test]
    fn backspace_and_navigation_keep_the_screen_right() {
        let mut t = Typer::new(Config::default());
        t.type_text("ghbdtn");
        t.press(vk::BACK, 20);
        t.press(vk::BACK, 20);
        assert_eq!(t.engine.screen(), "ghbd");
        t.press(vk::LEFT, 20);
        assert_eq!(t.engine.screen(), "");
        t.type_text("rfr ltkf");
        // Ctrl+Backspace removes the word.
        t.engine.key(Key {
            vk: vk::LCONTROL,
            down: true,
            time: t.time,
            chars: [None, None],
            layout: Some(0),
        });
        t.press(vk::BACK, 20);
        t.engine.key(Key {
            vk: vk::LCONTROL,
            down: false,
            time: t.time,
            chars: [None, None],
            layout: Some(0),
        });
        assert_eq!(t.engine.screen(), "rfr ");
        // A shortcut: nothing is known any more.
        t.engine.key(Key {
            vk: vk::LCONTROL,
            down: true,
            time: t.time,
            chars: [None, None],
            layout: Some(0),
        });
        t.type_text("v");
        t.engine.key(Key {
            vk: vk::LCONTROL,
            down: false,
            time: t.time,
            chars: [None, None],
            layout: Some(0),
        });
        assert_eq!(t.engine.screen(), "");
    }

    #[test]
    fn caps_lock_switches_and_is_swallowed() {
        let mut t = Typer::new(Config {
            caps_lock_switch: true,
            ..Config::default()
        });
        let down = t.engine.key(Key {
            vk: vk::CAPITAL,
            down: true,
            time: 0,
            chars: [None, None],
            layout: Some(0),
        });
        assert_eq!(
            down,
            Verdict {
                swallow: true,
                effects: vec![Effect::ToggleLayout]
            }
        );
        let up = t.engine.key(Key {
            vk: vk::CAPITAL,
            down: false,
            time: 10,
            chars: [None, None],
            layout: Some(0),
        });
        assert_eq!(
            up,
            Verdict {
                swallow: true,
                effects: vec![]
            }
        );
        // With Shift it is the real Caps Lock.
        t.engine.key(Key {
            vk: vk::LSHIFT,
            down: true,
            time: 20,
            chars: [None, None],
            layout: Some(0),
        });
        let down = t.engine.key(Key {
            vk: vk::CAPITAL,
            down: true,
            time: 30,
            chars: [None, None],
            layout: Some(0),
        });
        assert_eq!(down, Verdict::default());
    }

    #[test]
    fn pause_key_is_the_gesture_when_chosen() {
        let mut t = Typer::new(Config {
            trigger: Trigger::Pause,
            ..Config::default()
        });
        t.type_text("ghbdtn");
        let down = t.engine.key(Key {
            vk: vk::PAUSE,
            down: true,
            time: t.time,
            chars: [None, None],
            layout: Some(0),
        });
        assert!(down.swallow);
        assert_eq!(replace(&down.effects), Some((6, "привет".to_owned())));
        // Two Shifts do nothing now.
        assert!(t.double_shift().is_empty());
    }

    #[test]
    fn disabled_engine_passes_everything() {
        let mut t = Typer::new(Config {
            caps_lock_switch: true,
            ..Config::default()
        });
        t.engine.set_enabled(false);
        t.type_text("ghbdtn");
        assert_eq!(t.engine.screen(), "");
        assert!(t.double_shift().is_empty());
        let down = t.engine.key(Key {
            vk: vk::CAPITAL,
            down: true,
            time: t.time,
            chars: [None, None],
            layout: Some(0),
        });
        assert_eq!(down, Verdict::default());
    }

    #[test]
    fn a_layout_outside_the_pair_tracks_nothing() {
        let mut t = Typer::new(Config::default());
        t.type_text("ghb");
        t.engine.key(Key {
            vk: 0x141,
            down: true,
            time: t.time,
            chars: [Some('a'), Some('ф')],
            layout: None,
        });
        assert_eq!(t.engine.screen(), "");
    }

    #[test]
    fn the_line_is_capped() {
        let mut t = Typer::new(Config::default());
        for _ in 0..30 {
            t.type_text("ghbdtnrfr ");
        }
        assert_eq!(t.engine.line.len(), MAX_LINE);
    }

    fn auto_config() -> Config {
        Config {
            auto: Some(Confidence::Normal),
            ..with_langs()
        }
    }

    #[test]
    fn a_word_typed_in_the_wrong_layout_is_converted_at_the_space() {
        let mut t = Typer::new(auto_config());
        assert!(replace(&t.type_text("ghbdtn")).is_none());
        let effects = t.type_text(" ");
        assert_eq!(replace(&effects), Some((7, "привет ".to_owned())));
        assert!(effects.contains(&Effect::SwitchLayout(1)));
        assert!(effects.contains(&Effect::Converted {
            from: "ghbdtn".into(),
            to: "привет".into()
        }));
        assert_eq!(t.engine.screen(), "привет ");
        // And the other way round.
        t.layout = 1;
        let effects = t.type_text("зкштеа ");
        assert_eq!(replace(&effects), Some((7, "printf ".to_owned())));
        assert!(effects.contains(&Effect::SwitchLayout(0)));
    }

    #[test]
    fn words_typed_right_short_ones_and_code_are_left_alone() {
        let mut t = Typer::new(auto_config());
        assert!(replace(&t.type_text("hello world ")).is_none());
        assert!(replace(&t.type_text("gh ")).is_none());
        assert!(replace(&t.type_text("ghb1 ")).is_none());
        assert!(replace(&t.type_text("c/ghbdtn ")).is_none());
        assert_eq!(t.engine.screen(), "hello world gh ghb1 c/ghbdtn ");
        // Off: nothing is converted.
        let mut t = Typer::new(Config::default());
        assert!(replace(&t.type_text("ghbdtn ")).is_none());
        // Blocked (a password field): nothing either.
        let mut t = Typer::new(auto_config());
        t.engine.set_auto_blocked(true);
        assert!(replace(&t.type_text("ghbdtn ")).is_none());
        t.engine.set_auto_blocked(false);
        assert!(replace(&t.type_text("ghbdtn ")).is_some());
    }

    #[test]
    fn the_gesture_puts_an_automatic_conversion_back_and_remembers_it() {
        let mut t = Typer::new(auto_config());
        t.type_text("ghbdtn ");
        assert_eq!(t.engine.screen(), "привет ");
        let effects = t.double_shift();
        assert_eq!(replace(&effects), Some((7, "ghbdtn ".to_owned())));
        assert!(effects.contains(&Effect::SwitchLayout(0)));
        // The word is now one to leave: typed again, it stays.
        t.layout = 0;
        assert!(replace(&t.type_text("Ghbdtn ")).is_none());
        // Another word is still converted.
        assert!(replace(&t.type_text("rfr ")).is_some());
    }

    #[test]
    fn a_sign_after_a_word_does_not_make_it_wrong() {
        // `here.` is no `рукую`, `then,` no `ерутб`.
        let mut t = Typer::new(auto_config());
        for word in ["here. ", "then, ", "little. ", "more, ", "it. ", "(hello) "] {
            assert!(replace(&t.type_text(word)).is_none(), "{word}");
        }
        assert_eq!(t.engine.screen(), "here. then, little. more, it. (hello) ");
        // Nor in the Cyrillic layout.
        let mut t = Typer::new(auto_config());
        t.layout = 1;
        assert!(replace(&t.type_text("привет? как/ ")).is_none());
    }

    #[test]
    fn the_automatic_switch_chooses_what_to_keep_of_the_signs() {
        for (typed, shown) in [
            // Typed blind, the signs with the letters.
            ("ghbdtn? ", "привет, "),
            ("ghbdtn/ ", "привет. "),
            ("(ghbdtn) ", "(привет) "),
            // The sign by sight.
            ("ghbdtn, ", "привет, "),
            // Letters on signs' keys.
            (",eltn ", "будет "),
            ("pyf. ", "знаю "),
            ("ltkf. ", "делаю "),
            ("[jhjij ", "хорошо "),
            ("\"nj ", "Это "),
        ] {
            let mut t = Typer::new(auto_config());
            let effects = t.type_text(typed);
            assert!(effects.contains(&Effect::SwitchLayout(1)), "{typed}");
            assert_eq!(t.engine.screen(), shown, "{typed}");
            // Put back by the gesture, and remembered.
            t.double_shift();
            assert_eq!(t.engine.screen(), typed, "{typed}");
            t.layout = 0;
            assert!(replace(&t.type_text(typed)).is_none(), "{typed}");
        }
        // A path, an address: left alone.
        let mut t = Typer::new(auto_config());
        for word in ["c/ghbdtn ", "/ghbdtn ", "ghbdtn\\ ", "user@ghbdtn "] {
            assert!(replace(&t.type_text(word)).is_none(), "{word}");
        }
    }

    #[test]
    fn short_words_before_a_word_converted_go_with_it() {
        for (typed, shown) in [
            ("vs ult ", "мы где "),
            ("z yt pyf. ", "я не знаю "),
            ("f z pyfk ", "а я знал "),
            // In the Cyrillic layout.
            ("шы ше пщщв ", "is it good "),
        ] {
            let mut t = Typer::new(auto_config());
            if typed.starts_with('ш') {
                t.layout = 1;
            }
            let effects = t.type_text(typed);
            assert_eq!(t.engine.screen(), shown, "{typed}");
            assert_eq!(effects.iter().filter(|e| matches!(e, Effect::Replace { .. })).count(), 1, "{typed}");
            // Put back with the word, and the word remembered.
            t.double_shift();
            assert_eq!(t.engine.screen(), typed, "{typed}");
        }
        // Short words typed right are left alone, and so is one that is no
        // word in the other layout (`ok` reads `щл`).
        let mut t = Typer::new(auto_config());
        t.type_text("is it here ");
        assert_eq!(t.engine.screen(), "is it here ");
        let mut t = Typer::new(auto_config());
        t.type_text("ok cgfcb,j ");
        assert_eq!(t.engine.screen(), "ok спасибо ");
        let mut t = Typer::new(auto_config());
        t.type_text("a ghbdtn ");
        assert_eq!(t.engine.screen(), "a привет ");
        // A word before a sign, a word judged alone, or one already
        // flipped, ends the walk.
        let mut t = Typer::new(auto_config());
        t.type_text("vs ntcn/ult ");
        assert_eq!(t.engine.screen(), "vs ntcn/ult ");
        let mut t = Typer::new(auto_config());
        t.type_text("vs ghbdtn vs ult ");
        assert_eq!(t.engine.screen(), "мы привет мы где ");
    }

    #[test]
    fn the_gesture_takes_the_short_words_before_too() {
        let mut t = Typer::new(with_langs());
        t.type_text("vs ult");
        t.double_shift();
        assert_eq!(t.engine.screen(), "мы где");
        t.double_shift();
        assert_eq!(t.engine.screen(), "vs ult");
        // Without the languages, the last word alone.
        let mut t = Typer::new(Config::default());
        t.type_text("vs ult");
        t.double_shift();
        assert_eq!(t.engine.screen(), "vs где");
    }

    #[test]
    fn a_word_flipped_by_the_gesture_is_not_judged_again() {
        let mut t = Typer::new(auto_config());
        t.type_text("hello");
        t.double_shift();
        assert_eq!(t.engine.screen(), "руддщ");
        t.layout = 1;
        assert!(replace(&t.type_text(" ")).is_none());
    }

    /// Press `vk` with Ctrl held.
    fn with_ctrl(t: &mut Typer, vk: u16) {
        let layout = Some(t.layout);
        let ctrl = |down, time| Key {
            vk: vk::LCONTROL,
            down,
            time,
            chars: [None, None],
            layout,
        };
        t.engine.key(ctrl(true, t.time));
        t.press(vk, 20);
        t.engine.key(ctrl(false, t.time));
    }

    #[test]
    fn a_word_converted_by_hand_is_converted_by_itself_next_time() {
        let mut t = Typer::new(auto_config());
        // `тут` typed blind: too close to English for the automatic switch.
        assert!(replace(&t.type_text("nen ")).is_none());
        t.double_shift();
        assert_eq!(t.engine.screen(), "тут ");
        t.layout = 0;
        let effects = t.type_text("nen ");
        assert!(effects.contains(&Effect::SwitchLayout(1)));
        assert_eq!(t.engine.screen(), "тут тут ");
        // Put back, it is a word to leave alone again.
        t.double_shift();
        assert!(replace(&t.type_text("nen ")).is_none());
        // A slip of the gesture taken back at once teaches nothing.
        let mut t = Typer::new(auto_config());
        t.type_text("here");
        t.double_shift();
        t.double_shift();
        assert_eq!(t.engine.screen(), "here");
        assert!(replace(&t.type_text(" here ")).is_none());
        // Nor does one in a password field.
        let mut t = Typer::new(auto_config());
        t.engine.set_auto_blocked(true);
        t.type_text("nen");
        t.double_shift();
        t.engine.set_auto_blocked(false);
        assert!(replace(&t.type_text(" nen ")).is_none());
    }

    #[test]
    fn ctrl_z_right_after_an_automatic_conversion_leaves_the_word_alone() {
        let mut t = Typer::new(auto_config());
        t.type_text("ghbdtn ");
        assert_eq!(t.engine.screen(), "привет ");
        with_ctrl(&mut t, vk::Z);
        assert!(replace(&t.type_text("ghbdtn ")).is_none());
        // Not once something else was typed.
        let mut t = Typer::new(auto_config());
        t.type_text("ghbdtn ");
        t.layout = 1;
        t.type_text("rfr");
        with_ctrl(&mut t, vk::Z);
        t.layout = 0;
        assert!(replace(&t.type_text("ghbdtn ")).is_some());
    }

    #[test]
    fn an_end_corrected_by_hand_is_converted_so_next_time() {
        let mut t = Typer::new(auto_config());
        t.type_text("ltkf. ");
        assert_eq!(t.engine.screen(), "делаю ");
        // `дела.` was meant: the space and `ю` erased, a period typed.
        t.press(vk::BACK, 20);
        t.press(vk::BACK, 20);
        t.layout = 1;
        t.type_text("/ ");
        assert_eq!(t.engine.screen(), "дела. ");
        t.layout = 0;
        t.type_text("ltkf. ");
        assert_eq!(t.engine.screen(), "дела. дела. ");
        // And the other way: a sign kept where the letter was meant.
        let mut t = Typer::new(auto_config());
        t.type_text("ghbdtn, ");
        assert_eq!(t.engine.screen(), "привет, ");
        t.press(vk::BACK, 20);
        t.press(vk::BACK, 20);
        t.layout = 1;
        t.type_text(", ");
        assert_eq!(t.engine.screen(), "приветб ");
        t.layout = 0;
        t.type_text("ghbdtn, ");
        assert_eq!(t.engine.screen(), "приветб приветб ");
        // Erased further than the last key: a word rewritten, no lesson.
        let mut t = Typer::new(auto_config());
        t.type_text("ltkf. ");
        for _ in 0..3 {
            t.press(vk::BACK, 20);
        }
        t.layout = 1;
        t.type_text("/ ");
        assert_eq!(t.engine.screen(), "дел. ");
        t.layout = 0;
        t.type_text("ltkf. ");
        assert_eq!(t.engine.screen(), "дел. делаю ");
        // After the gesture as well.
        let mut t = Typer::new(with_langs());
        t.type_text("ltkf.");
        t.double_shift();
        assert_eq!(t.engine.screen(), "делаю");
        t.press(vk::BACK, 20);
        t.layout = 1;
        t.type_text("/ ");
        t.layout = 0;
        t.type_text("ltkf.");
        t.double_shift();
        assert_eq!(t.engine.screen(), "дела. дела.");
    }

    #[test]
    fn lessons_are_listed_carried_over_and_forgotten() {
        let mut t = Typer::new(auto_config());
        t.type_text("ghbdtn ");
        t.double_shift();
        t.layout = 0;
        t.type_text("ltkf.");
        t.double_shift();
        t.press(vk::BACK, 20);
        t.layout = 1;
        t.type_text("/");
        assert!(t.engine.take_lessons_changed());
        assert!(!t.engine.take_lessons_changed());
        let lesson = |word: &str, shown: &str, kind| Lesson {
            word: word.into(),
            shown: shown.into(),
            kind,
        };
        let learned = t.engine.lessons().to_vec();
        assert_eq!(
            learned,
            [
                lesson("ghbdtn", "привет", LessonKind::Leave),
                lesson("ltkf", "дела", LessonKind::Convert),
                lesson("ltkf.", "дела.", LessonKind::Ending(1)),
            ]
        );
        // In a new run, read back.
        let mut t = Typer::new(auto_config());
        t.engine.set_lessons(learned.clone());
        assert!(!t.engine.take_lessons_changed());
        assert!(replace(&t.type_text("ghbdtn ")).is_none());
        assert_eq!(replace(&t.type_text("ltkf. ")), Some((6, "дела. ".to_owned())));
        // Forgotten one by one, and all.
        t.engine.forget(Some(&learned[0]));
        assert!(t.engine.take_lessons_changed());
        t.layout = 0;
        assert!(replace(&t.type_text("ghbdtn ")).is_some());
        t.engine.forget(None);
        t.layout = 0;
        assert_eq!(replace(&t.type_text("ltkf. ")), Some((6, "делаю ".to_owned())));
        // Read back, the newest are kept.
        let many = (0..MAX_LESSONS + 5)
            .map(|i| lesson(&format!("w{i}"), "", LessonKind::Leave))
            .collect();
        t.engine.set_lessons(many);
        assert_eq!(t.engine.lessons().len(), MAX_LESSONS);
        assert_eq!(t.engine.lessons()[0].word, "w5");
    }
}
