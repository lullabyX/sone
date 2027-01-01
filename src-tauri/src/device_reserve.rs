//! Sound card reservation over `org.freedesktop.ReserveDevice1`, the protocol
//! WirePlumber, PulseAudio and JACK use to hand a card to each other.
//!
//! Exclusive output opens the PCM directly. Without a reservation the sound
//! server keeps the card's sink while SONE has the device, so any app that
//! plays to it fails with EBUSY, and WirePlumber 0.5.15–0.5.18 answers that by
//! rebuilding the sink while the device is still busy — leaving the card with
//! no sink until PipeWire restarts. Holding the reservation makes WirePlumber
//! drop the card cleanly, and it rebuilds it once the name is released, which
//! the bus also does when SONE exits or crashes.
//!
//! The writer's stop flag decides release requests while the card is held: a
//! stopping writer yields to the next one (same priority), never to the sound
//! server, which instead gets the card once the name is free.
//!
//! The reservation covers the whole card, so it is taken only when the
//! device SONE opens is all the card has. On a card that also carries
//! speakers, HDMI or a microphone those would vanish for every other app.
//!
//! Best effort: with no session bus, or a sandbox that won't let us own the
//! name, `acquire` returns `None` and the device is opened as before.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use zbus::blocking::{connection, Connection};
use zbus::fdo::{RequestNameFlags, RequestNameReply};

const INTERFACE: &str = "org.freedesktop.ReserveDevice1";

/// Above PulseAudio (0) and WirePlumber (-20), below JACK (`i32::MAX`).
const PRIORITY: i32 = 10;

/// How long the current owner gets to answer `RequestRelease`. The audio
/// worker waits on it, so it is shorter than `reserve.c`'s 5 s.
const RELEASE_TIMEOUT: Duration = Duration::from_secs(2);

/// How long a writer's reservation outlives it. A track change stops the
/// writer and starts a new one moments later; handing the card back in that
/// gap makes the sound server rebuild it only to tear it down again, and the
/// next open waits out the rebuild.
const LINGER: Duration = Duration::from_secs(5);

/// How often a card waiting to be handed back checks whether its device has
/// been closed.
const BUSY_POLL: Duration = Duration::from_millis(500);

/// A writer's hold on the card. Drop it only after the PCM is closed. Once
/// marked with `linger` it is then parked for `LINGER` and released unless the
/// next writer takes it over; otherwise the card goes back at once.
pub struct CardReservation {
    held: Option<Held>,
    linger: bool,
    taken: bool,
}

struct Held {
    conn: Connection,
    name: String,
    card: i32,
    device: String,
    /// The `EPOCH` it was taken in; a hold from before a `release_parked` is
    /// not parked.
    epoch: u64,
    /// The stop flag of the writer holding the card, swapped on takeover.
    leaving: Arc<Mutex<Arc<AtomicBool>>>,
}

static PARKED: Mutex<Option<(u64, Held)>> = Mutex::new(None);
static PARK_SEQ: AtomicU64 = AtomicU64::new(0);
/// Bumped by `release_parked` under the `PARKED` lock, so a writer that exits
/// after it hands its card straight back instead of parking it.
static EPOCH: AtomicU64 = AtomicU64::new(0);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl CardReservation {
    /// Reserves the card behind an ALSA device string, asking its current
    /// owner to let go. `leaving` is the writer's stop flag: once it is set
    /// the card goes to a requester of at least our priority, so a writer that
    /// is still shutting down never blocks the one replacing it. The sound
    /// server asks at a lower priority and waits for the name to come free,
    /// which only happens after the device is closed.
    pub fn acquire(device: &str, leaving: Arc<AtomicBool>) -> Option<Self> {
        let card = card_index(device)?;
        if let Some(held) = take_parked(card, &leaving) {
            log::debug!("[reserve] kept {} for the next writer", held.name);
            return Some(Self::new(held, false));
        }
        if !single_stream_card(card) {
            log::info!(
                "[reserve] Audio{card} has other devices besides {device}; opening it without a reservation"
            );
            return None;
        }
        match try_acquire(card, device, leaving) {
            Ok(Some(held)) => {
                log::info!("[reserve] acquired {}", held.name);
                Some(Self::new(held, true))
            }
            Ok(None) => None,
            Err(e) => {
                log::warn!("[reserve] could not reserve Audio{card} for {device}: {e}");
                None
            }
        }
    }

    fn new(held: Held, taken: bool) -> Self {
        Self {
            held: Some(held),
            linger: false,
            taken,
        }
    }

    /// Whether the card was just taken from another holder, which may still
    /// be closing the device. A kept reservation's device is already closed.
    pub fn just_taken(&self) -> bool {
        self.taken
    }

    /// Parks the card on drop rather than handing it back: for a writer that
    /// played to it, or an open that found it still busy.
    pub fn linger(mut self) -> Self {
        self.linger = true;
        self
    }
}

impl Drop for CardReservation {
    fn drop(&mut self) {
        if let Some(held) = self.held.take() {
            if self.linger {
                park(held);
            }
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // Handed back while another program (or a writer of ours that is still
        // closing) has the device open, the sound server takes the card busy,
        // and WirePlumber 0.5.15+ then leaves it with no sink.
        if device_busy(&self.device) && owns_name(self) {
            let (conn, name, device) = (self.conn.clone(), self.name.clone(), self.device.clone());
            log::info!("[reserve] {device} is open elsewhere; keeping {name} until it is closed");
            std::thread::spawn(move || {
                while device_busy(&device) && is_owner(&conn, &name) {
                    std::thread::sleep(BUSY_POLL);
                }
                release_name(&conn, &name);
            });
            return;
        }
        release_name(&self.conn, &self.name);
    }
}

fn release_name(conn: &Connection, name: &str) {
    match conn.release_name(name) {
        Ok(true) => log::info!("[reserve] released {name}"),
        Ok(false) => log::debug!("[reserve] {name} was already taken over"),
        Err(e) => log::warn!("[reserve] release {name}: {e}"),
    }
}

/// Whether the PCM is open in another process (or another writer of ours).
fn device_busy(device: &str) -> bool {
    matches!(
        alsa::PCM::new(device, alsa::Direction::Playback, true),
        Err(e) if e.errno() == libc::EBUSY
    )
}

/// Hands a parked reservation back to the sound server now. For when SONE is
/// done with exclusive output rather than between two tracks.
pub fn release_parked() {
    let parked = {
        let mut slot = lock(&PARKED);
        EPOCH.fetch_add(1, Ordering::AcqRel);
        slot.take()
    };
    drop(parked);
}

fn park(held: Held) {
    // A writer that outlived its shutdown may have been taken over by the
    // next one; parking its dead hold would push out the live one.
    if !owns_name(&held) {
        return;
    }
    let seq = PARK_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    let parked = {
        let mut slot = lock(&PARKED);
        if held.epoch == EPOCH.load(Ordering::Acquire) {
            Ok(slot.replace((seq, held)))
        } else {
            Err(held)
        }
    };
    match parked {
        Ok(previous) => drop(previous),
        // Exclusive output ended while this writer was still closing.
        Err(stale) => return drop(stale),
    }
    std::thread::spawn(move || {
        std::thread::sleep(LINGER);
        let expired = {
            let mut slot = lock(&PARKED);
            match &*slot {
                Some((parked_seq, _)) if *parked_seq == seq => slot.take(),
                _ => None,
            }
        };
        drop(expired);
    });
}

fn take_parked(card: i32, leaving: &Arc<AtomicBool>) -> Option<Held> {
    let parked = lock(&PARKED).take();
    match parked {
        Some((_, mut held)) if held.card == card && owns_name(&held) => {
            *lock(&held.leaving) = Arc::clone(leaving);
            held.epoch = EPOCH.load(Ordering::Acquire);
            Some(held)
        }
        // Another card's reservation: that card is no longer wanted.
        _ => None,
    }
}

fn try_acquire(card: i32, device: &str, leaving: Arc<AtomicBool>) -> Result<Option<Held>, String> {
    let name = format!("{INTERFACE}.Audio{card}");
    let path = format!("/org/freedesktop/ReserveDevice1/Audio{card}");
    let leaving = Arc::new(Mutex::new(leaving));

    // Registered through the builder: zbus is built with its tokio feature
    // here, and adding to `object_server()` later needs a tokio runtime this
    // thread doesn't have.
    let object = ReservedCard {
        device: device.to_string(),
        leaving: Arc::clone(&leaving),
    };
    let conn = connection::Builder::session()
        .and_then(|b| b.serve_at(path.as_str(), object))
        .and_then(|b| b.method_timeout(RELEASE_TIMEOUT).build())
        .map_err(|e| format!("session bus: {e}"))?;
    let held = |conn| Held {
        conn,
        name: name.clone(),
        card,
        device: device.to_string(),
        epoch: EPOCH.load(Ordering::Acquire),
        leaving: Arc::clone(&leaving),
    };

    // AllowReplacement lets a requester we grant the card to take the name
    // straight over, as `reserve.c` does below `i32::MAX`.
    let flags = RequestNameFlags::DoNotQueue | RequestNameFlags::AllowReplacement;
    if owned(conn.request_name_with_flags(name.as_str(), flags))? {
        return Ok(Some(held(conn)));
    }
    // WirePlumber 0.4 leaks the sink's name when it hands the card over, so
    // the sink it rebuilds is renamed (`.2`, `.3`, …) and the user's default
    // output no longer matches it. 0.4 also recovers from a busy card on its
    // own, so there it is left alone.
    if owner_is_wireplumber_0_4(&conn, &name) {
        log::info!(
            "[reserve] Audio{card} is held by WirePlumber 0.4; opening {device} without a reservation"
        );
        return Ok(None);
    }
    let released: bool = conn
        .call_method(
            Some(name.as_str()),
            path.as_str(),
            Some(INTERFACE),
            "RequestRelease",
            &(PRIORITY,),
        )
        .and_then(|reply| reply.body().deserialize())
        .map_err(|e| format!("RequestRelease: {e}"))?;
    if !released {
        return Err("the current owner refused to release it".into());
    }
    if owned(
        conn.request_name_with_flags(name.as_str(), flags | RequestNameFlags::ReplaceExisting),
    )? {
        Ok(Some(held(conn)))
    } else {
        Err("still owned by another client after it agreed to release".into())
    }
}

/// Whether the hold still owns its name: one with higher priority, or SONE's
/// next writer, may have taken it over.
fn owns_name(held: &Held) -> bool {
    is_owner(&held.conn, &held.name)
}

fn is_owner(conn: &Connection, name: &str) -> bool {
    let owner = zbus::blocking::fdo::DBusProxy::new(conn).and_then(|dbus| {
        dbus.get_name_owner(zbus::names::BusName::try_from(name)?)
            .map_err(zbus::Error::from)
    });
    match (owner, conn.unique_name()) {
        (Ok(owner), Some(me)) => owner.as_str() == me.as_str(),
        _ => false,
    }
}

fn owner_is_wireplumber_0_4(conn: &Connection, name: &str) -> bool {
    let pid = zbus::blocking::fdo::DBusProxy::new(conn).and_then(|dbus| {
        dbus.get_connection_unix_process_id(zbus::names::BusName::try_from(name)?)
            .map_err(zbus::Error::from)
    });
    match pid {
        Ok(pid) => std::fs::read_to_string(format!("/proc/{pid}/maps"))
            .map(|maps| maps.contains("libwireplumber-0.4."))
            .unwrap_or(false),
        Err(e) => {
            log::debug!("[reserve] owner of {name} unknown: {e}");
            false
        }
    }
}

/// Whether a `RequestName` made us the owner. zbus reports the bus's EXISTS
/// reply as `Error::NameTaken`.
fn owned(reply: zbus::Result<RequestNameReply>) -> Result<bool, String> {
    match reply {
        Ok(reply) => Ok(reply == RequestNameReply::PrimaryOwner),
        Err(zbus::Error::NameTaken) => Ok(false),
        Err(e) => Err(format!("RequestName: {e}")),
    }
}

struct ReservedCard {
    device: String,
    leaving: Arc<Mutex<Arc<AtomicBool>>>,
}

#[zbus::interface(name = "org.freedesktop.ReserveDevice1")]
impl ReservedCard {
    fn request_release(&self, priority: i32) -> bool {
        let granted = lock(&self.leaving).load(Ordering::Acquire) && priority >= PRIORITY;
        log::info!(
            "[reserve] release requested (priority {priority}) for {}: {}",
            self.device,
            if granted { "granted" } else { "refused" }
        );
        granted
    }

    #[zbus(property)]
    fn priority(&self) -> i32 {
        PRIORITY
    }

    #[zbus(property)]
    fn application_name(&self) -> String {
        "SONE".to_string()
    }

    #[zbus(property)]
    fn application_device_name(&self) -> String {
        self.device.clone()
    }
}

/// Whether the card has exactly one PCM stream, playback or capture.
fn single_stream_card(card: i32) -> bool {
    let Ok(ctl) = alsa::Ctl::new(&format!("hw:{card}"), false) else {
        return false;
    };
    let streams: usize = alsa::ctl::DeviceIter::new(&ctl)
        .map(|dev| {
            [alsa::Direction::Playback, alsa::Direction::Capture]
                .into_iter()
                .filter(|&dir| ctl.pcm_info(dev as u32, 0, dir).is_ok())
                .count()
        })
        .sum();
    streams == 1
}

/// Card index behind `<plugin>:<card>[,<dev>]` or `<plugin>:CARD=<id>[,…]`.
pub(crate) fn card_index(device: &str) -> Option<i32> {
    let spec = card_spec(device)?;
    if let Ok(index) = spec.parse() {
        return Some(index);
    }
    let name = std::ffi::CString::new(spec).ok()?;
    alsa::card::Card::from_str(&name)
        .map(|c| c.get_index())
        .map_err(|e| log::debug!("[reserve] no ALSA card for {device}: {e}"))
        .ok()
}

fn card_spec(device: &str) -> Option<&str> {
    let body = device.split_once(':')?.1;
    let body = body.strip_prefix("CARD=").unwrap_or(body);
    let spec = body.split(',').next()?;
    (!spec.is_empty()).then_some(spec)
}

#[cfg(test)]
mod tests {
    use super::{card_index, card_spec};

    #[test]
    fn the_card_is_read_from_every_device_form_sone_lists() {
        assert_eq!(card_spec("front:4"), Some("4"));
        assert_eq!(card_spec("hdmi:0,1"), Some("0"));
        assert_eq!(card_spec("hw:2,0"), Some("2"));
        assert_eq!(card_spec("hw:CARD=Audio,DEV=0"), Some("Audio"));
        assert_eq!(card_spec("front:CARD=Audio"), Some("Audio"));
    }

    #[test]
    fn a_device_without_a_card_reserves_nothing() {
        assert_eq!(card_spec("default"), None);
        assert_eq!(card_spec("hw:"), None);
        assert_eq!(card_spec("hw:CARD=,DEV=0"), None);
        assert_eq!(card_index("hw:CARD=NoSuchSoneTestCard,DEV=0"), None);
        assert_eq!(card_index("front:3"), Some(3));
    }
}
