//! What is really switched on, and when that last changed.
//!
//! One background probe reads every setting from where it actually lives — the
//! running game, the config files, the registry, the driver — and the history
//! file remembers the answers, so the app can say "this was on until 9 Dec".

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptId {
    Cpu,
    Game,
    Windowed,
    Gpu,
}

impl OptId {
    pub const ALL: [OptId; 4] = [OptId::Cpu, OptId::Game, OptId::Windowed, OptId::Gpu];

    pub fn key(self) -> &'static str {
        match self {
            OptId::Cpu => "cpu",
            OptId::Game => "game",
            OptId::Windowed => "windowed",
            OptId::Gpu => "gpu",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            OptId::Cpu => "CPU cores",
            OptId::Game => "Game graphics",
            OptId::Windowed => "Windowed mode",
            OptId::Gpu => "NVIDIA profile",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    On,
    /// The affinity shortcut is in place; it takes effect at the next launch.
    Ready,
    Off,
    /// Could not be read. Never treated as off.
    Unknown,
}

/// One probe's answers. A setting this PC does not have is simply absent.
#[derive(Debug, Clone)]
pub struct Board {
    pub states: Vec<(OptId, State)>,
    pub running: bool,
    pub directx: Option<u8>,
    /// When this app first applied each setting, read off its undo files. Seeds
    /// the history for settings applied before the history file existed.
    applied_at: Vec<(OptId, i64)>,
}

/// What a probe needs to know, copied out of the app so it can run on a thread.
pub struct ProbeInput {
    pub launcher: Option<PathBuf>,
    pub mask_hex: String,
    pub steam: bool,
    pub nvidia: bool,
    pub physical_cores: usize,
}

#[cfg(windows)]
pub fn probe(input: &ProbeInput) -> Board {
    let game = bdo_launch::read_process_affinity_with_pid(bdo_launch::GAME_EXE);
    let running = !matches!(game, Ok(None));
    let cpu = match &game {
        Ok(Some(affinity)) => match bdo_launch::parse_mask_hex(&input.mask_hex) {
            Ok(mask) if mask == affinity.process_mask => State::On,
            Ok(_) => State::Off,
            Err(_) => State::Unknown,
        },
        Ok(None) => {
            let ready = input.launcher.clone().is_some_and(|launcher| {
                let mut opts = bdo_launch::ShortcutOptions::new(launcher, input.mask_hex.clone());
                opts.steam = input.steam;
                bdo_launch::shortcut_matches(&opts)
            });
            if ready {
                State::Ready
            } else {
                State::Off
            }
        }
        Err(_) => State::Unknown,
    };
    let root = crate::gameconfig::config_root();
    let found = root
        .as_deref()
        .map(crate::gameconfig::discover)
        .unwrap_or_default();
    let windowed = match crate::winsettings::windowed_optimizations_enabled() {
        Ok(true) => State::On,
        Ok(false) => State::Off,
        Err(_) => State::Unknown,
    };
    let mut states = vec![
        (OptId::Game, config_state(&found)),
        (OptId::Windowed, windowed),
    ];
    // No mask means this CPU needs no change, so there is nothing to switch on.
    if !input.mask_hex.trim().is_empty() {
        states.insert(0, (OptId::Cpu, cpu));
    }
    if input.nvidia {
        let wanted = crate::video::guide_settings(input.physical_cores, false);
        states.push((
            OptId::Gpu,
            match crate::nvprofile::profile_holds(&wanted) {
                Ok(true) => State::On,
                Ok(false) => State::Off,
                Err(_) => State::Unknown,
            },
        ));
    }

    let data = history_path().and_then(|p| p.parent().map(Path::to_path_buf));
    let record = |name: &str| data.as_ref().map(|d| d.join("sessions").join(name));
    let backup = found.files.first().map(|file| {
        let mut name = file.clone().into_os_string();
        name.push(crate::gameconfig::BACKUP_SUFFIX);
        PathBuf::from(name)
    });
    let applied_at = [
        (OptId::Game, backup),
        (OptId::Windowed, record("windowed-optimizations-undo.txt")),
        (OptId::Gpu, record("nvidia-applied-settings.txt")),
    ]
    .into_iter()
    .filter_map(|(id, path)| Some((id, modified(&path?)?)))
    .collect();

    Board {
        states,
        running,
        directx: root.as_deref().and_then(directx_version),
        applied_at,
    }
}

#[cfg(windows)]
fn config_state(found: &crate::gameconfig::Discovery) -> State {
    use crate::gameconfig::FileChange;
    let results: Vec<_> = crate::gameconfig::check_files(&found.files)
        .into_iter()
        .map(|outcome| outcome.result)
        .collect();
    if results
        .iter()
        .any(|r| matches!(r, Ok(FileChange::Patched(_))))
    {
        State::Off
    } else if found.unreadable.is_empty()
        && results.iter().all(Result::is_ok)
        && results
            .iter()
            .any(|r| matches!(r, Ok(FileChange::AlreadyOptimized)))
    {
        State::On
    } else {
        State::Unknown
    }
}

/// The renderer picked in the launcher: 1 is DirectX 12, 0 the DirectX 11 default.
fn directx_version(root: &Path) -> Option<u8> {
    let text = std::fs::read(root.join("GameOptionLauncher.txt")).ok()?;
    parse_directx(&String::from_utf8_lossy(&text))
}

fn parse_directx(text: &str) -> Option<u8> {
    text.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "directxVersion")
            .then(|| match value.trim() {
                "1" => Some(12),
                "0" => Some(11),
                _ => None,
            })
            .flatten()
    })
}

fn modified(path: &Path) -> Option<i64> {
    let time = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(time.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64)
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

// ---------------------------------------------------------------- History

const MAX_EVENTS: usize = 200;

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub at: i64,
    pub id: OptId,
    pub on: bool,
    /// Changed by a click in this app, as opposed to noticed by a check.
    pub by_user: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Last {
    on: bool,
    since: i64,
    seen_on: Option<i64>,
}

#[derive(Debug, Default)]
pub struct History {
    last: Vec<(OptId, Last)>,
    /// Newest last.
    pub events: Vec<Event>,
}

fn history_path() -> Option<PathBuf> {
    let store = bdo_bench::SessionStore::default_store().ok()?;
    Some(store.dir().parent()?.join("status-history.json"))
}

impl History {
    pub fn load() -> Self {
        history_path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .map(|value| Self::from_json(&value))
            .unwrap_or_default()
    }

    fn from_json(value: &Value) -> Self {
        let id_of = |key: &str| OptId::ALL.into_iter().find(|id| id.key() == key);
        let last = value["last"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(key, v)| {
                let last = Last {
                    on: v["on"].as_bool()?,
                    since: v["since"].as_i64()?,
                    seen_on: v["seen_on"].as_i64(),
                };
                Some((id_of(key)?, last))
            })
            .collect();
        let events = value["events"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| {
                Some(Event {
                    at: v["at"].as_i64()?,
                    id: id_of(v["id"].as_str()?)?,
                    on: v["on"].as_bool()?,
                    by_user: v["by_user"].as_bool().unwrap_or(false),
                })
            })
            .collect();
        Self { last, events }
    }

    fn to_json(&self) -> Value {
        let last: Map<String, Value> = self
            .last
            .iter()
            .map(|(id, l)| {
                (
                    id.key().to_string(),
                    json!({"on": l.on, "since": l.since, "seen_on": l.seen_on}),
                )
            })
            .collect();
        let events: Vec<Value> = self
            .events
            .iter()
            .map(|e| json!({"at": e.at, "id": e.id.key(), "on": e.on, "by_user": e.by_user}))
            .collect();
        json!({"last": last, "events": events})
    }

    fn save(&self) {
        // Losing the history costs a date on screen, never a setting.
        if let Some(path) = history_path() {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = crate::video::write_no_follow(&path, &self.to_json().to_string());
        }
    }

    /// Fold a probe in. Returns whether something went from on to off without a
    /// click in this app.
    fn observe(&mut self, board: &Board, now: i64, by_user: bool) -> (bool, bool) {
        let (mut dirty, mut dropped) = (false, false);
        for (id, state) in &board.states {
            let on = match state {
                State::On => true,
                // With the game closed there is no affinity to observe.
                State::Off if *id != OptId::Cpu || board.running => false,
                _ => continue,
            };
            let Some((_, last)) = self.last.iter_mut().find(|(known, _)| known == id) else {
                let applied = board
                    .applied_at
                    .iter()
                    .find_map(|(known, at)| (known == id).then_some(*at));
                let last = Last {
                    on,
                    since: if on { applied.unwrap_or(now) } else { now },
                    seen_on: if on { Some(now) } else { applied },
                };
                self.last.push((*id, last));
                dirty = true;
                continue;
            };
            // "Last on" is shown as a day, so an hourly refresh is plenty.
            if on && (!last.on || last.seen_on.is_none_or(|seen| now - seen > 3600)) {
                last.seen_on = Some(now);
                dirty = true;
            }
            if last.on != on {
                (last.on, last.since) = (on, now);
                dropped |= !on && !by_user;
                self.events.push(Event {
                    at: now,
                    id: *id,
                    on,
                    by_user,
                });
                dirty = true;
            }
        }
        let excess = self.events.len().saturating_sub(MAX_EVENTS);
        self.events.drain(..excess);
        (dirty, dropped)
    }

    /// When the setting was switched on, if it is on.
    pub fn on_since(&self, id: OptId) -> Option<i64> {
        let last = self.last.iter().find(|(known, _)| *known == id)?.1;
        last.on.then_some(last.since)
    }

    pub fn last_on(&self, id: OptId) -> Option<i64> {
        self.last.iter().find(|(known, _)| *known == id)?.1.seen_on
    }
}

/// Unix seconds from a saved run's RFC 3339 timestamp.
pub fn parse_time(text: &str) -> Option<i64> {
    use time::{format_description::well_known::Rfc3339, OffsetDateTime};
    Some(OffsetDateTime::parse(text, &Rfc3339).ok()?.unix_timestamp())
}

/// A timestamp as the day a player would call it: `Today`, `Yesterday`, `5 Aug`.
pub fn day(at: i64, now: i64) -> String {
    use time::{OffsetDateTime, UtcOffset};
    let local = |t: i64| {
        let utc = OffsetDateTime::from_unix_timestamp(t).unwrap_or(OffsetDateTime::UNIX_EPOCH);
        utc.to_offset(UtcOffset::local_offset_at(utc).unwrap_or(UtcOffset::UTC))
    };
    let (then, today) = (local(at), local(now));
    match (today.date() - then.date()).whole_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => {
            let month = then.month().to_string();
            let text = format!("{} {}", then.day(), &month[..3]);
            if then.year() == today.year() {
                text
            } else {
                format!("{text} {}", then.year())
            }
        }
    }
}

// ---------------------------------------------------------------- Monitor

/// Runs probes off the UI thread and keeps the latest answer.
pub struct Monitor {
    pub board: Option<Board>,
    pub history: History,
    pub checked_at: Option<i64>,
    rx: Option<Receiver<Board>>,
    started: Option<Instant>,
    /// The user just clicked something; changes seen until then are theirs.
    user_until: Option<Instant>,
}

impl Monitor {
    pub fn new() -> Self {
        Self {
            board: None,
            history: History::load(),
            checked_at: None,
            rx: None,
            started: None,
            user_until: None,
        }
    }

    /// A click in this app is about to change something: re-read right after.
    pub fn user_changed(&mut self) {
        self.user_until = Some(Instant::now() + Duration::from_secs(20));
        self.started = None;
    }

    pub fn recheck(&mut self) {
        self.started = None;
    }

    /// Collect a finished probe. Returns true when a setting turned itself off.
    pub fn collect(&mut self) -> bool {
        let Some(rx) = &self.rx else {
            return false;
        };
        let board = match rx.try_recv() {
            Ok(board) => board,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.rx = None;
                return false;
            }
        };
        self.rx = None;
        let by_user = self.user_until.is_some_and(|until| Instant::now() < until);
        let (dirty, dropped) = self.history.observe(&board, now(), by_user);
        if dirty {
            self.history.save();
        }
        self.board = Some(board);
        self.checked_at = Some(now());
        dropped
    }

    pub fn due(&self, every: Duration) -> bool {
        self.rx.is_none() && self.started.is_none_or(|at| at.elapsed() >= every)
    }

    #[cfg(windows)]
    pub fn start(&mut self, input: ProbeInput, ctx: egui::Context) {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(probe(&input));
            ctx.request_repaint();
        });
        self.rx = Some(rx);
        self.started = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(states: &[(OptId, State)], running: bool) -> Board {
        Board {
            states: states.to_vec(),
            running,
            directx: Some(12),
            applied_at: vec![(OptId::Game, 100)],
        }
    }

    #[test]
    fn history_tracks_on_off_and_ignores_unknown() {
        let mut h = History::default();
        // Applied long before the history existed, and already off: the undo
        // file's date is the best "last on" there is, and it is not an event.
        assert_eq!(
            h.observe(&board(&[(OptId::Game, State::Off)], false), 1000, false),
            (true, false)
        );
        assert_eq!((h.last_on(OptId::Game), h.events.len()), (Some(100), 0));
        // The user turns it on, and later something else turns it off.
        h.observe(&board(&[(OptId::Game, State::On)], false), 2000, true);
        assert_eq!(h.on_since(OptId::Game), Some(2000));
        h.observe(&board(&[(OptId::Game, State::Unknown)], false), 2500, false);
        assert_eq!(h.on_since(OptId::Game), Some(2000));
        let (_, dropped) = h.observe(&board(&[(OptId::Game, State::Off)], false), 9000, false);
        assert!(dropped);
        assert_eq!(h.last_on(OptId::Game), Some(2000));
        assert_eq!(h.events.len(), 2);
        // Round trip.
        let back = History::from_json(&h.to_json());
        assert_eq!((back.last, back.events), (h.last, h.events));
    }

    #[test]
    fn closed_game_says_nothing_about_affinity() {
        let mut h = History::default();
        h.observe(&board(&[(OptId::Cpu, State::On)], true), 10, false);
        h.observe(&board(&[(OptId::Cpu, State::Off)], false), 20, false);
        assert!(h.events.is_empty());
        let (_, dropped) = h.observe(&board(&[(OptId::Cpu, State::Off)], true), 30, false);
        assert!(dropped);
    }

    #[test]
    fn directx_value_is_read_exactly() {
        assert_eq!(parse_directx("\r\ndirectxVersion = 1\r\n"), Some(12));
        assert_eq!(parse_directx("directxVersion=0"), Some(11));
        assert_eq!(parse_directx("directxVersion = 7"), None);
        assert_eq!(parse_directx("directxFirstCheck = 0"), None);
    }

    #[test]
    fn days_read_naturally() {
        let now = 1_797_500_000;
        assert_eq!(parse_time("2026-12-17T11:33:20Z"), Some(1_797_507_200));
        assert_eq!(day(now, now), "Today");
        assert_eq!(day(now - 86_400, now), "Yesterday");
        assert!(!day(now - 40 * 86_400, now).contains("day"));
    }
}
