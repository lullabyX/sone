//! Which audio output is SONE playing on? Keys come from the kernel's view of the hardware, so an
//! output keeps its key across restarts, sound servers and exclusive mode.
//!
//! `<card>/<pcm>`, plus `/<port>` where one device has several outputs, `bt:<address>`, or
//! `sink:<name>` for what can't be traced to a device.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use super::OutputId;
use crate::pipeline_probe::{
    find_own_sink_input, own_binary_name, parse_pactl_info, parse_pactl_objects,
    resolve_sink_route, PactlObject,
};

/// Every output, where there is no `pactl` to tell them apart.
pub const DEFAULT_OUTPUT: &str = "default";

/// What `pactl info`, `list sinks`, `list cards` and `list sink-inputs` printed with `LC_ALL=C`.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub info: String,
    pub sinks: String,
    pub cards: String,
    pub inputs: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub output: OutputId,
    /// Sink SONE feeds, or is expected to feed.
    pub sink: String,
    pub playing: bool,
    /// Where the user moved SONE, when that isn't the default sink.
    pub moved_to: Option<String>,
    /// `sink` is EasyEffects and `output` the device behind it, which is only known during a song.
    pub behind: bool,
}

/// The sound card's hardware: `usb:<vendor>:<product>[:<serial>]`, `pci:<address>`, or `id:<name>`
/// for a card on neither. `None` also for a USB card whose ids can't be read. `sys` is `/sys`.
pub fn card_identity(sys: &Path, card: u32) -> Option<String> {
    let dir = sys.join(format!("class/sound/card{card}"));
    if let (Ok(sys), Ok(device)) = (sys.canonicalize(), dir.join("device").canonicalize()) {
        for dir in device.ancestors().take_while(|d| *d != sys) {
            let read = |name| read_line(&dir.join(name));
            if let (Some(vendor), Some(product)) = (read("idVendor"), read("idProduct")) {
                let ids = format!("usb:{vendor}:{product}").to_lowercase();
                return Some(match read("serial") {
                    Some(serial) => format!("{ids}:{}", escape(&serial)),
                    None => ids,
                });
            }
            // A USB device whose files we may not read, as in the Snap. Further up is only the
            // controller, which it shares with others.
            let is_closed =
                |name| fs::read(dir.join(name)).is_err_and(|e| e.kind() != ErrorKind::NotFound);
            if is_closed("idVendor") || is_closed("idProduct") {
                return None;
            }
            let name = dir.file_name().and_then(|n| n.to_str());
            if let Some(name) = name.filter(|n| is_pci_function(n)) {
                return Some(format!("pci:{name}"));
            }
        }
    }
    Some(format!("id:{}", escape(&read_line(&dir.join("id"))?)))
}

/// None = not a change: SONE's stream is missing or not linked yet although `expect_stream`, or
/// the listings are incomplete. Without a stream it's the output SONE is expected to use:
/// `moved_to` if that sink exists, else the default. `sys` is `/sys`.
pub fn read_output(
    s: &Snapshot,
    sys: &Path,
    last: Option<&Reading>,
    moved_to: Option<&str>,
    expect_stream: bool,
) -> Option<Reading> {
    let default = parse_pactl_info(&s.info)?.default_sink_name;
    let sinks = parse_pactl_objects(&s.sinks, "Sink");
    let inputs = parse_pactl_objects(&s.inputs, "Sink Input");

    let target = |input: &PactlObject| {
        let index: u32 = input.field("Sink")?.parse().ok()?;
        sinks.iter().find(|s| s.index == index)
    };
    let linked: Vec<PactlObject> = inputs
        .iter()
        .filter(|i| target(i).is_some())
        .cloned()
        .collect();
    let own = find_own_sink_input(&linked, std::process::id(), own_binary_name().as_deref());
    let connected = match own {
        Some(stream) => target(stream)?,
        None if expect_stream => return None,
        None => {
            let named = |name: &str| sinks.iter().find(|s| s.field("Name") == Some(name));
            moved_to.and_then(named).or_else(|| named(&default))?
        }
    };
    let sink = connected.field("Name")?.to_string();
    let playing = own.is_some_and(|i| i.field("Corked") == Some("no"));

    let route = resolve_sink_route(connected.index, &sinks, &inputs, playing)?;
    let traced = match route.hardware {
        Some(device) => {
            let card = find_card(device, &s.cards);
            if card.is_none() && belongs_to_a_card(device) {
                return None;
            }
            trace(device, card.as_ref(), &sinks, &s.sinks, sys)
        }
        None => None,
    };
    // Other virtual sinks, like combined ones, have a sound of their own.
    let is_easyeffects = matches!(route.virtual_sinks[..], [only]
        if only.prop("node.link-group") == Some("ee_sink_group"));
    let behind = traced.is_some() && is_easyeffects;
    let output = traced
        .or_else(|| Some(last.filter(|l| l.sink == sink)?.output.clone()))
        .unwrap_or_else(|| OutputId {
            key: format!("sink:{sink}"),
            name: connected.field("Description").unwrap_or(&sink).to_string(),
        });
    let moved_to = match own {
        Some(_) => (sink != default).then(|| sink.clone()),
        None => moved_to.map(str::to_string),
    };
    Some(Reading {
        output,
        sink,
        playing,
        moved_to,
        behind,
    })
}

/// The output SONE has opened itself. The key has no port, which only the sound server knows, and
/// the name is ALSA's. `sys` is `/sys`, `proc` is `/proc`.
pub fn exclusive_output(sys: &Path, proc: &Path, card: u32, pcm: u32) -> OutputId {
    let name = alsa_card_name(proc, card);
    match card_identity(sys, card).or_else(|| usb_ids(proc, card)) {
        Some(identity) => OutputId {
            name: name.unwrap_or_else(|| identity.clone()),
            key: format!("{identity}/{pcm}"),
        },
        None => OutputId {
            key: DEFAULT_OUTPUT.to_string(),
            name: name.unwrap_or_default(),
        },
    }
}

/// Card and PCM an ALSA device id will probably open: `hw:4,0`, `front:4`, `hdmi:CARD=NVidia,DEV=1`.
/// `proc` is `/proc`.
pub fn guess_pcm(proc: &Path, device_id: &str) -> Option<(u32, u32)> {
    let (plugin, args) = device_id.split_once(':')?;
    let (mut card, mut dev) = (None, None);
    for (i, arg) in args.split(',').enumerate() {
        match arg.split_once('=') {
            Some(("CARD", v)) => card = Some(v),
            Some(("DEV", v)) => dev = Some(v),
            Some(_) => {}
            None if i == 0 => card = Some(arg),
            None if i == 1 => dev = Some(arg),
            None => {}
        }
    }
    let card = card_number(proc, card?)?;
    let dev: u32 = dev.map_or(Some(0), |d| d.parse().ok())?;
    let pcm = match plugin {
        "hw" | "plughw" | "dmix" | "dsnoop" => dev,
        "hdmi" => nth_pcm(proc, card, dev, &["hdmi"])?,
        "iec958" | "spdif" => nth_pcm(proc, card, dev, &["digital", "iec958", "s/pdif", "spdif"])?,
        _ => 0,
    };
    Some((card, pcm))
}

/// The key without its port. Two keys with the same device part are the same card and PCM, whether
/// or not they have a port.
pub fn device_part(key: &str) -> &str {
    split_port(key).0
}

/// The saved output `key` belongs to: the same one, else the same port under the name it had before
/// a sound server upgrade.
pub fn saved_key<'a>(key: &str, saved: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let (device, port) = split_port(key);
    let mut renamed = Vec::new();
    for old in saved {
        if old == key {
            return Some(old);
        }
        if let ((old_device, Some(old_port)), Some(port)) = (split_port(old), port) {
            if old_device == device && is_renamed(old_port, port) {
                renamed.push(old);
            }
        }
    }
    match renamed[..] {
        [only] => Some(only),
        _ => None,
    }
}

fn split_port(key: &str) -> (&str, Option<&str>) {
    if ["usb:", "pci:", "id:"].iter().any(|p| key.starts_with(p)) {
        if let Some((at, _)) = key.match_indices('/').nth(1) {
            return (&key[..at], Some(&key[at + 1..]));
        }
    }
    (key, None)
}

/// Same type of port and same jack. Newer ALSA drops the number of a first jack without a second:
/// `[Out] Headphones` is `[Out] Headphones1`. Two `analog-output…` names are always two ports.
fn is_renamed(a: &str, b: &str) -> bool {
    let mixer_path = |port: &str| port.starts_with("analog-output");
    let jack = port_jack(a);
    jack.is_some() && jack == port_jack(b) && !(mixer_path(a) && mixer_path(b))
}

/// Type and number of a port, from its name.
fn port_jack(port: &str) -> Option<(&'static str, u32)> {
    let port = port.to_lowercase();
    let kind = ["headphone", "headset", "speaker", "line"]
        .into_iter()
        .find(|kind| port.contains(kind))?;
    let number = port
        .rsplit(|c: char| !c.is_ascii_digit())
        .find_map(|digits| digits.parse().ok());
    // The ASUS Xonar U7 has both `Speaker` and `Speaker1`.
    let unnumbered = if kind == "speaker" { 0 } else { 1 };
    Some((kind, number.unwrap_or(unnumbered)))
}

fn read_line(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// `/` separates the parts of a key, and a serial number can hold anything.
fn escape(part: &str) -> String {
    part.replace('%', "%25").replace('/', "%2F")
}

/// `0000:c5:00.6`
fn is_pci_function(name: &str) -> bool {
    let hex = |s: &str, min| s.len() >= min && s.chars().all(|c| c.is_ascii_hexdigit());
    let parts: Vec<&str> = name.split([':', '.']).collect();
    matches!(parts[..], [domain, bus, slot, function]
        if hex(domain, 4) && hex(bus, 2) && hex(slot, 2) && hex(function, 1))
}

fn number(obj: &PactlObject, props: &[&str]) -> Option<u32> {
    props.iter().find_map(|p| obj.prop(p)?.parse().ok())
}

fn alsa_card(obj: &PactlObject) -> Option<u32> {
    number(obj, &["alsa.card", "api.alsa.pcm.card", "api.alsa.card"])
}

fn alsa_pcm(obj: &PactlObject) -> Option<u32> {
    number(obj, &["alsa.device", "api.alsa.pcm.device"])
}

struct Card {
    description: Option<String>,
    ports: Vec<Port>,
}

fn find_card(sink: &PactlObject, listing: &str) -> Option<Card> {
    let number = alsa_card(sink)?;
    let card = parse_pactl_objects(listing, "Card")
        .into_iter()
        .find(|c| alsa_card(c) == Some(number))?;
    Some(Card {
        description: card.prop("device.description").map(str::to_string),
        ports: parse_ports(listing, "Card")
            .remove(&card.index)
            .unwrap_or_default(),
    })
}

/// Sinks of PulseAudio's `module-alsa-sink` have no card.
fn belongs_to_a_card(sink: &PactlObject) -> bool {
    alsa_card(sink).is_some()
        && (sink.prop("device.id").is_some()
            || sink
                .field("Driver")
                .is_some_and(|d| d.starts_with("module-alsa-card")))
}

/// Address of a Bluetooth sink's device; it stays the same during a call.
fn bluetooth_address(sink: &PactlObject) -> Option<String> {
    if !sink.prop("device.api")?.starts_with("bluez") {
        return None;
    }
    let is_address = |s: &str| {
        s.split(':').count() == 6
            && s.split(':')
                .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()))
    };
    let from_name = || {
        let name = sink.field("Name")?.split_once('.')?.1;
        Some(name.get(..17)?.replace('_', ":"))
    };
    ["api.bluez5.address", "device.string"]
        .iter()
        .find_map(|p| sink.prop(p).filter(|a| is_address(a)))
        .map(str::to_string)
        .or_else(|| from_name().filter(|a| is_address(a)))
        .map(|a| a.to_uppercase())
}

fn trace(
    sink: &PactlObject,
    card: Option<&Card>,
    sinks: &[PactlObject],
    sinks_listing: &str,
    sys: &Path,
) -> Option<OutputId> {
    let device = card
        .and_then(|c| c.description.as_deref())
        .or_else(|| sink.prop("device.description"))
        .or_else(|| sink.field("Description"))
        .or_else(|| sink.field("Name"))?;
    if let Some(address) = bluetooth_address(sink) {
        return Some(OutputId {
            key: format!("bt:{address}"),
            name: device.to_string(),
        });
    }

    let (number, pcm) = (alsa_card(sink)?, alsa_pcm(sink)?);
    let identity = card_identity(sys, number)?;
    let key = format!("{identity}/{pcm}");
    let mut sink_ports = parse_ports(sinks_listing, "Sink");
    let live: Vec<Port> = sinks
        .iter()
        .filter(|s| alsa_card(s) == Some(number) && alsa_pcm(s) == Some(pcm))
        .flat_map(|s| sink_ports.remove(&s.index).unwrap_or_default())
        .collect();
    // A USB DAC's port can have another name in each profile, so only what's live counts.
    let ports = match card {
        Some(card) if !identity.starts_with("usb:") => &card.ports,
        _ => &live,
    };

    let active = sink.field("Active Port");
    let listed = live.iter().find(|p| Some(p.name.as_str()) == active);
    let counted =
        |port: &&str| !listed.map_or_else(|| is_uncounted(port, None), Port::is_uncounted);
    let Some(port) = active
        .filter(counted)
        .filter(|_| has_several_outputs(ports))
    else {
        let monitor = card.and_then(|c| c.ports.iter().find(|p| Some(p.name.as_str()) == active));
        return Some(OutputId {
            key,
            name: monitor
                .and_then(|p| p.product.as_deref())
                .unwrap_or(device)
                .to_string(),
        });
    };
    let base = without_amplifier(port);
    let mut label = listed.map_or(base, |p| p.label.as_str());
    if base != port {
        label = label.rsplit_once(" / ").map_or(label, |(l, _)| l);
    }
    Some(OutputId {
        key: format!("{key}/{base}"),
        name: format!("{device}, {label}"),
    })
}

fn has_several_outputs(ports: &[Port]) -> bool {
    let outputs: BTreeSet<&str> = ports
        .iter()
        .filter(|p| p.name.starts_with("[Out]") || p.name.contains("output"))
        .filter(|p| !p.is_uncounted())
        .map(|p| without_amplifier(&p.name))
        .collect();
    outputs.len() > 1
}

/// HDMI, S/PDIF and the catch-all multichannel port aren't something to choose between.
fn is_uncounted(name: &str, kind: Option<&str>) -> bool {
    let name = name.to_lowercase();
    let name = name.trim_start_matches("[out]").trim_start();
    matches!(kind, Some("HDMI" | "SPDIF"))
        || [
            "hdmi",
            "displayport",
            "dp",
            "iec958",
            "spdif",
            "s/pdif",
            "multichannel-output",
        ]
        .iter()
        .any(|p| name.starts_with(p))
}

/// `analog-output;output-amplifier-on` and `…-off` are one port, as are the bass boost ones.
fn without_amplifier(port: &str) -> &str {
    match port.split_once(';') {
        Some((base, options))
            if options.split('+').all(|o| {
                o.starts_with("output-amplifier-") || o.starts_with("output-bass-boost-")
            }) =>
        {
            base
        }
        _ => port,
    }
}

#[derive(Debug)]
struct Port {
    name: String,
    label: String,
    kind: Option<String>,
    product: Option<String>,
}

impl Port {
    /// `[Out] Speaker: Speaker (type: Speaker, priority: 100, availability unknown)`
    fn parse(line: &str) -> Option<Self> {
        let (name, rest) = line.split_once(": ")?;
        let details = rest
            .rfind(" (type: ")
            .or_else(|| rest.rfind(" (priority: "))?;
        let kind = rest[details..]
            .strip_prefix(" (type: ")
            .and_then(|k| k.split([',', ')']).next());
        Some(Self {
            name: name.to_string(),
            label: rest[..details].to_string(),
            kind: kind.map(str::to_string),
            product: None,
        })
    }

    fn is_uncounted(&self) -> bool {
        is_uncounted(&self.name, self.kind.as_deref())
    }
}

/// The `Ports:` of every block, by the block's index.
fn parse_ports(listing: &str, header: &str) -> HashMap<u32, Vec<Port>> {
    let mut all: HashMap<u32, Vec<Port>> = HashMap::new();
    let (mut block, mut in_ports) = (None, false);
    for line in listing.lines() {
        if !line.starts_with('\t') {
            if let Some(rest) = line.strip_prefix(header).and_then(|r| r.strip_prefix(" #")) {
                block = rest.trim().parse().ok();
            } else if !line.is_empty() {
                block = None;
            }
            in_ports = false;
            continue;
        }
        let Some(index) = block else { continue };
        let text = line.trim_start_matches('\t');
        match line.len() - text.len() {
            1 => in_ports = text.trim_end() == "Ports:",
            2 if in_ports => all.entry(index).or_default().extend(Port::parse(text)),
            4 if in_ports => {
                if let Some(product) = text.strip_prefix("device.product.name = ") {
                    if let Some(port) = all.get_mut(&index).and_then(|p| p.last_mut()) {
                        let product = product.trim().trim_matches('"');
                        port.product = (!product.is_empty()).then(|| product.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    all
}

/// From `/proc/asound/card4/usbid`: `20b1:3008`. Only USB cards have it.
fn usb_ids(proc: &Path, card: u32) -> Option<String> {
    let ids = read_line(&proc.join(format!("asound/card{card}/usbid")))?;
    let (vendor, product) = ids.split_once(':')?;
    let is_id = |s: &str| s.len() == 4 && s.chars().all(|c| c.is_ascii_hexdigit());
    (is_id(vendor) && is_id(product)).then(|| format!("usb:{ids}").to_lowercase())
}

/// From `/proc/asound/cards`: ` 4 [Audio          ]: USB-Audio - iFi (by AMR) HD USB Audio`.
fn alsa_card_name(proc: &Path, card: u32) -> Option<String> {
    let cards = fs::read(proc.join("asound/cards")).ok()?;
    String::from_utf8_lossy(&cards).lines().find_map(|line| {
        let (number, rest) = line.trim_start().split_once(" [")?;
        if number.parse() != Ok(card) {
            return None;
        }
        let name = rest.split_once("]: ")?.1.split_once(" - ")?.1.trim();
        (!name.is_empty()).then(|| name.to_string())
    })
}

fn card_number(proc: &Path, card: &str) -> Option<u32> {
    if let Ok(number) = card.parse() {
        return Some(number);
    }
    fs::read_dir(proc.join("asound"))
        .ok()?
        .flatten()
        .find_map(|entry| {
            let number = entry
                .file_name()
                .to_str()?
                .strip_prefix("card")?
                .parse()
                .ok()?;
            (read_line(&entry.path().join("id"))? == card).then_some(number)
        })
}

/// ALSA numbers a card's HDMI (or S/PDIF) outputs from 0. PCM 0 on cards that don't label them.
fn nth_pcm(proc: &Path, card: u32, n: u32, labels: &[&str]) -> Option<u32> {
    let dir = fs::read_dir(proc.join(format!("asound/card{card}")));
    let mut pcms: Vec<u32> = dir
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let pcm = name.to_str()?.strip_prefix("pcm")?.strip_suffix('p')?;
            let info = fs::read(entry.path().join("info")).ok()?;
            let info = String::from_utf8_lossy(&info).to_lowercase();
            let labelled = info
                .lines()
                .filter(|l| l.starts_with("id:") || l.starts_with("name:"))
                .any(|l| labels.iter().any(|label| l.contains(label)));
            labelled.then(|| pcm.parse().ok())?
        })
        .collect();
    if pcms.is_empty() && n == 0 {
        return Some(0);
    }
    pcms.sort_unstable();
    pcms.get(n as usize).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use tempfile::TempDir;

    // Real `pactl` listings, cut down to the cards and sinks a test needs. Changes a test makes to
    // them are made in the test.
    const AMD: &str = include_str!("fixtures/pactl/amd_laptop.txt");
    const INTEL_SPEAKERS: &str = include_str!("fixtures/pactl/intel_laptop_speakers.txt");
    const INTEL_HEADPHONES: &str = include_str!("fixtures/pactl/intel_laptop_headphones.txt");
    const SPLIT_SPEAKERS: &str = include_str!("fixtures/pactl/intel_split_speakers.txt");
    const SPLIT_HEADPHONES: &str = include_str!("fixtures/pactl/intel_split_headphones.txt");
    const SCARLETT: &str = include_str!("fixtures/pactl/scarlett_and_bluetooth.txt");
    const BT_MUSIC: &str = include_str!("fixtures/pactl/bluetooth_a2dp.txt");
    const BT_CALL: &str = include_str!("fixtures/pactl/bluetooth_call.txt");
    const BT_CALL_PIPEWIRE: &str = include_str!("fixtures/pactl/bluetooth_call_pipewire.txt");
    const AMPLIFIER: &str = include_str!("fixtures/pactl/amplifier.txt");
    const MULTICHANNEL: &str = include_str!("fixtures/pactl/multichannel.txt");
    const SPDIF: &str = include_str!("fixtures/pactl/spdif.txt");
    const EASYEFFECTS: &str = include_str!("fixtures/pactl/easyeffects.txt");
    const USB_TWO_PORTS: &str = include_str!("fixtures/pactl/usb_two_ports.txt");
    const DESKTOP: &str = include_str!("fixtures/pactl/ifi_and_hdmi.txt");

    const IFI: u32 = 52;
    const HDMI: u32 = 1831;
    const IFI_SINK: &str =
        "alsa_output.usb-iFi__by_AMR__iFi__by_AMR__HD_USB_Audio_SERIAL1-00.analog-stereo";
    const HDMI_SINK: &str = "alsa_output.pci-0000_01_00.1.hdmi-stereo";
    const IFI_KEY: &str = "usb:20b1:3008:SERIAL1/0";
    const HDMI_KEY: &str = "pci:0000:01:00.1/3";
    const UNLINKED: u32 = u32::MAX;

    fn listing(text: &str) -> Snapshot {
        let mut s = Snapshot::default();
        let mut part = 0;
        for line in text.lines() {
            if line.starts_with("Sink #") {
                part = 1;
            } else if line.starts_with("Card #") {
                part = 2;
            }
            let to = [&mut s.info, &mut s.sinks, &mut s.cards];
            let to = to.into_iter().nth(part).unwrap();
            to.push_str(line);
            to.push('\n');
        }
        s
    }

    fn block<'a>(text: &'a str, header: &str) -> &'a str {
        let start = text.find(&format!("{header}\n")).expect(header);
        let rest = &text[start..];
        &rest[..rest.find("\n\n").unwrap_or(rest.len())]
    }

    fn change(text: &mut String, header: &str, from: &str, to: &str) {
        let old = block(text, header).to_string();
        assert!(old.contains(from), "{from} is not in {header}");
        *text = text.replace(&old, &old.replace(from, to));
    }

    /// Replaces the ports a sink lists, and its active one.
    fn set_ports(s: &mut Snapshot, sink: u32, ports: &[&str], active: Option<&str>) {
        let header = format!("Sink #{sink}");
        let old = block(&s.sinks, &header).to_string();
        let mut new = old[..old.find("\tPorts:\n").unwrap()].to_string();
        if !ports.is_empty() {
            new += "\tPorts:\n";
            for port in ports {
                new += &format!("\t\t{port}\n");
            }
        }
        if let Some(active) = active {
            new += &format!("\tActive Port: {active}\n");
        }
        new += &old[old.find("\tFormats:").unwrap()..];
        s.sinks = s.sinks.replace(&old, &new);
    }

    fn stream(index: u32, sink: u32, corked: &str) -> String {
        format!(
            "Sink Input #{index}\n\tDriver: PipeWire\n\tSink: {sink}\n\tCorked: {corked}\n\
             \tProperties:\n\t\tapplication.name = \"sone\"\n\
             \t\tapplication.process.id = \"{}\"\n\t\tmedia.name = \"Playback Stream\"\n\n",
            std::process::id()
        )
    }

    fn write(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// A made-up `/sys` and `/proc`.
    struct Machine(TempDir);

    impl Machine {
        fn new() -> Self {
            let m = Self(tempfile::tempdir().unwrap());
            fs::create_dir_all(m.sys().join("class/sound")).unwrap();
            fs::create_dir_all(m.proc().join("asound")).unwrap();
            m
        }

        /// With every sound card of the listing plugged in.
        fn with_cards(s: &Snapshot) -> Self {
            let m = Self::new();
            for card in parse_pactl_objects(&s.cards, "Card") {
                let Some(path) = card.prop("sysfs.path") else {
                    continue;
                };
                let number = card.prop("alsa.card").unwrap().parse().unwrap();
                m.plug(number, path, card.prop("alsa.id").unwrap_or("Generic"));
                if card.prop("device.bus") == Some("usb") {
                    let id = |name| card.prop(name).unwrap().trim_start_matches("0x");
                    let interface = Path::new(path).ancestors().nth(2).unwrap();
                    m.usb(
                        interface.parent().unwrap().to_str().unwrap(),
                        id("device.vendor.id"),
                        id("device.product.id"),
                        Some("SERIAL1"),
                    );
                }
            }
            m
        }

        fn sys(&self) -> PathBuf {
            self.0.path().join("sys")
        }

        fn proc(&self) -> PathBuf {
            self.0.path().join("proc")
        }

        /// `path` ends in `/sound/cardN`, as in `/sys/devices/…`.
        fn plug(&self, card: u32, path: &str, id: &str) {
            let dir = self.sys().join(path.trim_start_matches('/'));
            fs::create_dir_all(&dir).unwrap();
            symlink("../..", dir.join("device")).unwrap();
            symlink(&dir, self.sys().join(format!("class/sound/card{card}"))).unwrap();
            write(dir.join("id"), &format!("{id}\n"));
            write(
                self.proc().join(format!("asound/card{card}/id")),
                &format!("{id}\n"),
            );
        }

        fn usb(&self, path: &str, vendor: &str, product: &str, serial: Option<&str>) {
            let dir = self.sys().join(path.trim_start_matches('/'));
            write(dir.join("idVendor"), &format!("{vendor}\n"));
            write(dir.join("idProduct"), &format!("{product}\n"));
            if let Some(serial) = serial {
                write(dir.join("serial"), &format!("{serial}\n"));
            }
        }

        fn pcm(&self, card: u32, pcm: u32, name: &str) {
            write(
                self.proc()
                    .join(format!("asound/card{card}/pcm{pcm}p/info")),
                &format!("card: {card}\ndevice: {pcm}\nid: {name}\nname: {name}\n"),
            );
        }

        fn read(&self, s: &Snapshot) -> Option<Reading> {
            read_output(s, &self.sys(), None, None, false)
        }
    }

    /// The output of SONE playing on `sink`.
    fn playing_on(s: &Snapshot, sink: u32) -> OutputId {
        let mut s = s.clone();
        s.inputs = stream(900, sink, "no");
        let m = Machine::with_cards(&s);
        let r = read_output(&s, &m.sys(), None, None, true).unwrap();
        assert!(r.playing);
        r.output
    }

    fn key(text: &str, sink: u32) -> String {
        playing_on(&listing(text), sink).key
    }

    fn name(text: &str, sink: u32) -> String {
        playing_on(&listing(text), sink).name
    }

    const USB_CARD: &str = "/devices/pci0000:00/0000:0e:00.0/usb1/1-5/1-5.2/1-5.2:1.0/sound";

    fn usb_dac(card: u32, port: &str, serial: Option<&str>) -> Machine {
        let m = Machine::new();
        let path = USB_CARD.replace("1-5.2", port);
        m.plug(card, &format!("{path}/card{card}"), "Audio");
        let device = path.trim_end_matches(&format!("/{port}:1.0/sound"));
        m.usb(device, "20B1", "3008", serial);
        m.usb(
            "/devices/pci0000:00/0000:0e:00.0/usb1",
            "1d6b",
            "0002",
            Some("0000:0e:00.0"),
        );
        m
    }

    #[test]
    fn usb_identity_climbs_to_the_device() {
        let m = usb_dac(4, "1-5.2", Some("SERIAL1"));
        assert_eq!(card_identity(&m.sys(), 4).unwrap(), "usb:20b1:3008:SERIAL1");
        let m = usb_dac(4, "1-5.2", None);
        assert_eq!(card_identity(&m.sys(), 4).unwrap(), "usb:20b1:3008");
    }

    #[test]
    fn a_serial_cannot_break_the_key() {
        let m = usb_dac(4, "1-5.2", Some("A/1%"));
        let out = exclusive_output(&m.sys(), &m.proc(), 4, 0);
        assert_eq!(out.key, "usb:20b1:3008:A%2F1%25/0");
        assert_eq!(device_part(&out.key), out.key);
    }

    #[test]
    fn pci_identity() {
        let m = Machine::new();
        m.plug(
            1,
            "/devices/pci0000:00/0000:00:08.1/0000:c5:00.6/sound/card1",
            "Generic_1",
        );
        assert_eq!(card_identity(&m.sys(), 1).unwrap(), "pci:0000:c5:00.6");
        m.plug(
            2,
            "/devices/pci0000:00/0000:00:1f.3/skl_hda_dsp_generic/sound/card2",
            "sof",
        );
        assert_eq!(card_identity(&m.sys(), 2).unwrap(), "pci:0000:00:1f.3");
    }

    #[test]
    fn identity_without_a_bus() {
        let m = Machine::new();
        m.plug(
            0,
            "/devices/platform/soc/fe00b840.mailbox/bcm2835_audio/sound/card0",
            "Headphones",
        );
        assert_eq!(card_identity(&m.sys(), 0).unwrap(), "id:Headphones");
        assert_eq!(card_identity(&m.sys(), 7), None);
        assert_eq!(card_identity(Path::new("/nowhere"), 0), None);
    }

    #[test]
    fn replugged_usb_keeps_its_key() {
        let before = usb_dac(1, "1-5.2", Some("SERIAL1"));
        let after = usb_dac(4, "3-1", Some("SERIAL1"));
        assert_eq!(
            exclusive_output(&before.sys(), &before.proc(), 1, 0).key,
            exclusive_output(&after.sys(), &after.proc(), 4, 0).key
        );
    }

    /// As in the Snap: the files are there, but reading them fails.
    #[test]
    fn usb_dacs_whose_ids_cannot_be_read_are_told_apart() {
        const HUB: &str = "/devices/pci0000:00/0000:0e:00.0";
        let m = Machine::new();
        for (card, port) in [(4, "1-5"), (5, "1-6")] {
            let device = format!("{HUB}/usb1/{port}");
            m.plug(
                card,
                &format!("{device}/{port}:1.0/sound/card{card}"),
                "Audio",
            );
            for file in ["idVendor", "idProduct", "serial"] {
                // Reading a folder fails for root too.
                fs::create_dir(m.sys().join(&device[1..]).join(file)).unwrap();
            }
        }
        m.plug(1, &format!("{HUB}/sound/card1"), "PCH");
        let key = |card| exclusive_output(&m.sys(), &m.proc(), card, 0).key;
        assert_eq!([key(4), key(5)], [DEFAULT_OUTPUT; 2]);

        let usbid = |card, ids| write(m.proc().join(format!("asound/card{card}/usbid")), ids);
        usbid(4, "20B1:3008\n");
        usbid(5, "1235:8210\n");
        assert_eq!([key(4), key(5)], ["usb:20b1:3008/0", "usb:1235:8210/0"]);
        assert_eq!(key(1), "pci:0000:0e:00.0/0");
        usbid(4, "garbage\n");
        assert_eq!(key(4), DEFAULT_OUTPUT);
    }

    /// The headphone state of the AMD laptop, which nobody has posted: same card, other profile.
    fn amd_headphones() -> Snapshot {
        let mut s = listing(AMD);
        for text in [&mut s.info, &mut s.sinks] {
            *text = text.replace("HiFi__Speaker__sink", "HiFi__Headphones__sink");
        }
        set_ports(
            &mut s,
            60,
            &["[Out] Headphones: Headphones (type: Headphones, priority: 200, availability group: Headphone, available)"],
            Some("[Out] Headphones"),
        );
        s
    }

    #[test]
    fn laptop_speakers_and_headphones_differ() {
        // One profile each.
        assert_eq!(key(AMD, 60), "pci:0000:04:00.6/0/[Out] Speaker");
        assert_eq!(
            playing_on(&amd_headphones(), 60).key,
            "pci:0000:04:00.6/0/[Out] Headphones"
        );
        assert_eq!(key(SPLIT_SPEAKERS, 193), "pci:0000:00:1f.3/0/[Out] Speaker");
        assert_eq!(
            key(SPLIT_HEADPHONES, 938),
            "pci:0000:00:1f.3/0/[Out] Headphones"
        );
        // Two ports in one profile, on the same sink.
        assert_eq!(key(INTEL_SPEAKERS, 4), "pci:0000:00:1f.3/0/[Out] Speaker");
        assert_eq!(
            key(INTEL_HEADPHONES, 4),
            "pci:0000:00:1f.3/0/[Out] Headphones1"
        );
    }

    #[test]
    fn usb_dac_has_no_port() {
        let desktop = listing(DESKTOP);
        let m = Machine::with_cards(&desktop);
        assert_eq!(exclusive_output(&m.sys(), &m.proc(), 4, 0).key, IFI_KEY);
        assert_eq!(playing_on(&desktop, IFI).key, IFI_KEY);
        let mut digital = desktop.clone();
        set_ports(
            &mut digital,
            IFI,
            &["iec958-stereo-output: Digital Output (S/PDIF) (type: SPDIF, priority: 0, availability unknown)"],
            Some("iec958-stereo-output"),
        );
        assert_eq!(playing_on(&digital, IFI).key, IFI_KEY);
        let mut pro = desktop;
        set_ports(&mut pro, IFI, &[], None);
        assert_eq!(playing_on(&pro, IFI).key, IFI_KEY);

        let hifi = listing(SCARLETT);
        let m = Machine::with_cards(&hifi);
        let scarlett = exclusive_output(&m.sys(), &m.proc(), 3, 0).key;
        assert_eq!(scarlett, "usb:1235:8202:SERIAL1/0");
        assert_eq!(playing_on(&hifi, 58).key, scarlett);
        let mut direct = hifi.clone();
        set_ports(
            &mut direct,
            58,
            &["[Out] Direct: Direct Scarlett 2i2 USB (type: Unknown, priority: 1000, availability unknown)"],
            Some("[Out] Direct"),
        );
        assert_eq!(playing_on(&direct, 58).key, scarlett);
        let mut pro = hifi;
        set_ports(&mut pro, 58, &[], None);
        assert_eq!(playing_on(&pro, 58).key, scarlett);
    }

    #[test]
    fn usb_with_two_live_ports_on_one_pcm_gets_a_port() {
        let speakers = USB_TWO_PORTS.replace(
            "Active Port: analog-output-headphones",
            "Active Port: analog-output-speaker",
        );
        assert_eq!(
            key(USB_TWO_PORTS, 1),
            "usb:0db0:a073:SERIAL1/0/analog-output-headphones"
        );
        assert_eq!(
            key(&speakers, 1),
            "usb:0db0:a073:SERIAL1/0/analog-output-speaker"
        );
    }

    #[test]
    fn usb_ports_are_counted_across_sinks_of_the_same_pcm() {
        let mut s = listing(SCARLETT);
        let second = block(&s.sinks, "Sink #58")
            .replace("Sink #58", "Sink #59")
            .replace("Line1", "Line2");
        let other_pcm = second.replace("alsa.device = \"0\"", "alsa.device = \"1\"");
        let alone = s.sinks.clone();
        s.sinks = format!("{alone}\n{second}\n");
        assert_eq!(
            playing_on(&s, 58).key,
            "usb:1235:8202:SERIAL1/0/[Out] Line1"
        );
        s.sinks = format!("{alone}\n{other_pcm}\n");
        assert_eq!(playing_on(&s, 58).key, "usb:1235:8202:SERIAL1/0");
        assert_eq!(playing_on(&s, 59).key, "usb:1235:8202:SERIAL1/1");
    }

    #[test]
    fn bluetooth_keeps_its_key_during_a_call() {
        assert_eq!(key(BT_MUSIC, 9), "bt:AA:BB:CC:00:00:02");
        assert_eq!(key(BT_CALL, 13), key(BT_MUSIC, 9));
        assert_eq!(key(SCARLETT, 279), "bt:AA:BB:CC:00:00:01");
        assert_eq!(key(BT_CALL_PIPEWIRE, 130), "bt:AA:BB:CC:00:00:03");
        assert_eq!(device_part("bt:AA:BB:CC:00:00:03"), "bt:AA:BB:CC:00:00:03");
    }

    #[test]
    fn digital_ports_add_nothing() {
        assert_eq!(key(DESKTOP, HDMI), HDMI_KEY);
        // This card also has speakers and headphones.
        assert_eq!(key(INTEL_SPEAKERS, 3), "pci:0000:00:1f.3/3");
        assert_eq!(key(SPDIF, 49), "pci:0000:08:00.3/1");
        assert_eq!(key(MULTICHANNEL, 3), "pci:0000:05:01.0/0");
        assert_eq!(key(AMPLIFIER, 2), "pci:0000:07:00.0/0");
        let boost = AMPLIFIER.replace("output-amplifier-o", "output-bass-boost-o");
        assert_eq!(key(&boost, 2), "pci:0000:07:00.0/0");
        let mut pro = listing(AMD);
        set_ports(&mut pro, 60, &[], None);
        assert_eq!(playing_on(&pro, 60).key, "pci:0000:04:00.6/0");
    }

    #[test]
    fn switching_the_amplifier_keeps_the_port() {
        let with_headphones = AMPLIFIER.replace(
            "\t\tiec958-stereo-output: ",
            "\t\tanalog-output-headphones: Headphones (priority: 9000)\n\t\tiec958-stereo-output: ",
        );
        let off = with_headphones.replace(
            "Active Port: analog-output;output-amplifier-on",
            "Active Port: analog-output;output-amplifier-off",
        );
        let on = playing_on(&listing(&with_headphones), 2);
        assert_eq!(on.key, "pci:0000:07:00.0/0/analog-output");
        assert_eq!(on.name, "[SB Live! Value] EMU10k1X, Analog Output");
        assert_eq!(playing_on(&listing(&off), 2), on);
    }

    #[test]
    fn a_renamed_port_finds_its_old_profile() {
        let old = [
            "pci:0000:00:1f.3/0/analog-output-speaker",
            "pci:0000:00:1f.3/0/analog-output-headphones",
            "pci:0000:00:1f.3/2/[Out] Speaker",
            "pci:0000:04:00.6/0/[Out] Speaker",
            "pci:0000:00:1f.3/0",
        ];
        let find = |key: &str| saved_key(key, old);
        assert_eq!(find("pci:0000:00:1f.3/0/[Out] Speaker"), Some(old[0]));
        assert_eq!(find("pci:0000:00:1f.3/0/[Out] Headphones1"), Some(old[1]));
        assert_eq!(find(old[4]), Some(old[4]));
        assert_eq!(find("pci:0000:00:1f.3/0/[Out] Line1"), None);
        assert_eq!(find("pci:0000:00:1f.3/3/[Out] Speaker"), None);
        assert_eq!(find("usb:1:2/0"), None);
        let intel = "pci:0000:00:1f.3/0/[Out] Headphones1";
        assert_eq!(
            saved_key("pci:0000:00:1f.3/0/[Out] Headphones", [intel]),
            Some(intel)
        );
    }

    /// Is a device saved as `old` found when its port is called `now`?
    fn finds(now: &str, old: &str) -> bool {
        let old = format!("pci:0000:00:1b.0/0/{old}");
        saved_key(&format!("pci:0000:00:1b.0/0/{now}"), [old.as_str()]).is_some()
    }

    #[test]
    fn a_second_jack_is_not_a_renamed_one() {
        let wrong: Vec<_> = [
            ("[Out] Headphones2", "[Out] Headphones"),
            ("[Out] Speaker2", "[Out] Speaker"),
            ("[Out] Headphones2", "analog-output-headphones"),
            ("[Out] Headphones1", "analog-output-headphones-2"),
            ("[Out] Line2", "analog-output-lineout"),
            ("[Out] Headphones2", "[Out] Headphones1"),
            ("analog-output-headphones-2", "analog-output-headphones"),
            // Side by side in ALSA's profiles for the ASUS Xonar U7 and the Digidesign Mbox 3.
            ("[Out] Speaker1", "[Out] Speaker"),
            ("[Out] line2SPDIF", "[Out] Line1"),
        ]
        .into_iter()
        .filter(|(a, b)| finds(a, b) || finds(b, a))
        .collect();
        assert!(wrong.is_empty(), "matched: {wrong:#?}");
    }

    #[test]
    fn the_first_jack_may_have_a_number_or_not() {
        for (a, b) in [
            ("[Out] Headphones", "[Out] Headphones1"),
            ("[Out] Headphones1", "analog-output-headphones"),
            ("[Out] Headphones2", "analog-output-headphones-2"),
            ("[Out] Line1", "analog-output-lineout"),
            ("[Out] Speaker", "analog-output-speaker"),
        ] {
            assert!(finds(a, b) && finds(b, a), "{a} and {b}");
        }
        let both = [
            "pci:0000:00:1b.0/0/[Out] Headphones1",
            "pci:0000:00:1b.0/0/[Out] Headphones2",
        ];
        assert_eq!(
            saved_key("pci:0000:00:1b.0/0/analog-output-headphones", both),
            Some(both[0])
        );
    }

    #[test]
    fn keys_of_one_device_share_their_first_part() {
        assert_eq!(
            device_part("pci:0000:00:1f.3/0/[Out] Speaker"),
            "pci:0000:00:1f.3/0"
        );
        assert_eq!(device_part("pci:0000:00:1f.3/0"), "pci:0000:00:1f.3/0");
        assert_eq!(device_part("sink:a/b/c"), "sink:a/b/c");
        assert_eq!(device_part(DEFAULT_OUTPUT), DEFAULT_OUTPUT);
    }

    #[test]
    fn untraceable_uses_the_sink() {
        let s = listing(EASYEFFECTS);
        assert_eq!(
            playing_on(&s, 78),
            OutputId {
                key: "sink:easyeffects_sink".into(),
                name: "Easy Effects Sink".into()
            }
        );
        // A hardware sink whose card is gone from /sys.
        let r = Machine::new().read(&listing(DESKTOP)).unwrap();
        assert_eq!(r.output.key, format!("sink:{HDMI_SINK}"));
    }

    #[test]
    fn a_route_lost_on_the_same_sink_keeps_the_last_output() {
        let mut s = listing(EASYEFFECTS);
        change(
            &mut s.sinks,
            "Sink #78",
            "node.virtual = \"true\"",
            "node.link-group = \"ee_sink_group\"",
        );
        change(
            &mut s.sinks,
            "Sink #54",
            "State: SUSPENDED",
            "State: RUNNING",
        );
        let m = Machine::with_cards(&s);
        s.inputs = stream(900, 78, "no");
        let playing = read_output(&s, &m.sys(), None, None, true).unwrap();
        assert_eq!(playing.output.key, "pci:0000:04:00.6/0/[Out] Speaker");
        assert_eq!(playing.sink, "easyeffects_sink");
        assert!(playing.behind);

        s.inputs = stream(900, 78, "yes");
        let paused = read_output(&s, &m.sys(), Some(&playing), None, true).unwrap();
        assert_eq!(paused.output, playing.output);
        assert!(!paused.playing && !paused.behind);

        // Something else in front of it, which can lead elsewhere tomorrow.
        let mut chain = s.clone();
        chain.sinks += "\nSink #90\n\tName: front\n\tProperties:\n\
                        \t\tdevice.master_device = \"easyeffects_sink\"\n";
        chain.inputs = stream(900, 90, "no");
        let r = read_output(&chain, &m.sys(), None, None, true).unwrap();
        assert_eq!((r.output == playing.output, r.behind), (true, false));
        s.inputs.clear();
        let idle = read_output(&s, &m.sys(), Some(&paused), Some("easyeffects_sink"), false);
        assert_eq!(idle.unwrap().output, playing.output);

        let elsewhere = Reading {
            sink: "another_sink".into(),
            ..playing
        };
        s.inputs = stream(900, 78, "yes");
        let r = read_output(&s, &m.sys(), Some(&elsewhere), None, true).unwrap();
        assert_eq!(r.output.key, "sink:easyeffects_sink");
    }

    #[test]
    fn expected_output() {
        let s = listing(DESKTOP);
        let m = Machine::with_cards(&s);
        let expect = |s: &Snapshot, moved_to| read_output(s, &m.sys(), None, moved_to, false);
        let r = expect(&s, None).unwrap();
        assert_eq!(
            (r.output.key.as_str(), r.sink.as_str()),
            (HDMI_KEY, HDMI_SINK)
        );
        assert_eq!((r.playing, r.moved_to), (false, None));

        let r = expect(&s, Some(IFI_SINK)).unwrap();
        assert_eq!(
            (r.output.key.as_str(), r.sink.as_str()),
            (IFI_KEY, IFI_SINK)
        );
        assert_eq!(r.moved_to.as_deref(), Some(IFI_SINK));

        // Unplugged: the default for now, but the move is remembered.
        let r = expect(&s, Some("alsa_output.gone")).unwrap();
        assert_eq!(r.output.key, HDMI_KEY);
        assert_eq!(r.moved_to.as_deref(), Some("alsa_output.gone"));

        let laptop = listing(INTEL_SPEAKERS);
        let m = Machine::with_cards(&laptop);
        let speakers = m.read(&laptop).unwrap();
        assert_eq!(speakers.output.key, "pci:0000:00:1f.3/0/[Out] Speaker");
        let plugged = listing(INTEL_HEADPHONES);
        let r = read_output(&plugged, &m.sys(), Some(&speakers), None, false).unwrap();
        assert_eq!(r.sink, speakers.sink);
        assert_eq!(r.output.key, "pci:0000:00:1f.3/0/[Out] Headphones1");
    }

    #[test]
    fn moved_to_is_learned() {
        let mut s = listing(DESKTOP);
        let m = Machine::with_cards(&s);
        s.inputs = stream(900, IFI, "no");
        let r = read_output(&s, &m.sys(), None, None, true).unwrap();
        assert_eq!(r.output.key, IFI_KEY);
        assert_eq!(r.moved_to.as_deref(), Some(IFI_SINK));
        s.inputs = stream(900, HDMI, "no");
        let r = read_output(&s, &m.sys(), Some(&r), Some(IFI_SINK), true).unwrap();
        assert_eq!(r.output.key, HDMI_KEY);
        assert_eq!(r.moved_to, None);
    }

    #[test]
    fn a_missing_or_unlinked_stream_is_not_a_change() {
        let mut s = listing(DESKTOP);
        let m = Machine::with_cards(&s);
        let read = |s: &Snapshot| read_output(s, &m.sys(), None, None, true);
        assert_eq!(read(&s), None);
        s.inputs = stream(900, UNLINKED, "no");
        assert_eq!(read(&s), None);
        s.inputs = stream(900, IFI, "no").replace("\tSink: 52\n", "");
        assert_eq!(read(&s), None);
    }

    #[test]
    fn the_probe_stream_is_ignored() {
        let mut s = listing(DESKTOP);
        let m = Machine::with_cards(&s);
        let media = stream(901, HDMI, "no").replace("Playback Stream", "pulsesink probe");
        let app = stream(902, HDMI, "no").replace("\"sone\"", "\"pulsesink probe\"");
        s.inputs = format!("{media}{app}");
        assert_eq!(read_output(&s, &m.sys(), None, None, true), None);
        s.inputs = format!("{}{media}{app}", stream(900, IFI, "no"));
        let r = read_output(&s, &m.sys(), None, None, true).unwrap();
        assert_eq!(r.output.key, IFI_KEY);
    }

    #[test]
    fn two_streams_for_a_moment() {
        let mut s = listing(DESKTOP);
        let m = Machine::with_cards(&s);
        // On a skip the new stream is there before it's linked.
        s.inputs = stream(900, IFI, "yes") + &stream(901, UNLINKED, "no");
        let r = read_output(&s, &m.sys(), None, None, true).unwrap();
        assert_eq!(r.output.key, IFI_KEY);
    }

    #[test]
    fn bad_listings_are_not_a_change() {
        let good = listing(DESKTOP);
        let m = Machine::with_cards(&good);
        assert_eq!(m.read(&Snapshot::default()), None);
        for broken in [
            Snapshot {
                info: String::new(),
                ..good.clone()
            },
            Snapshot {
                sinks: String::new(),
                ..good.clone()
            },
            // PipeWire says which card the sink belongs to, so that card should be listed.
            Snapshot {
                cards: String::new(),
                ..good.clone()
            },
        ] {
            assert_eq!(m.read(&broken), None);
        }
        for text in [AMD, INTEL_HEADPHONES, DESKTOP, BT_CALL, EASYEFFECTS] {
            let whole = listing(text);
            let m = Machine::with_cards(&whole);
            for part in 0..3 {
                for cut in 0..60 {
                    let mut s = whole.clone();
                    let field = [&mut s.info, &mut s.sinks, &mut s.cards]
                        .into_iter()
                        .nth(part)
                        .unwrap();
                    let mut end = field.len() * cut / 60;
                    while !field.is_char_boundary(end) {
                        end -= 1;
                    }
                    field.truncate(end);
                    m.read(&s);
                }
            }
        }
    }

    #[test]
    fn a_sink_without_a_card_counts_its_own_ports() {
        // PulseAudio's module-alsa-sink makes a sink but no card.
        let mut s = listing(INTEL_HEADPHONES);
        s.cards.clear();
        s.sinks = s.sinks.replace("module-alsa-card.c", "module-alsa-sink.c");
        s.inputs = stream(900, 4, "no");
        let m = Machine::with_cards(&listing(INTEL_HEADPHONES));
        let r = read_output(&s, &m.sys(), None, None, true).unwrap();
        assert_eq!(r.output.key, "pci:0000:00:1f.3/0/[Out] Headphones1");
    }

    #[test]
    fn names() {
        assert_eq!(name(AMD, 60), "Ryzen HD Audio Controller, Speaker");
        assert_eq!(
            name(EASYEFFECTS, 54),
            "Family 17h/19h HD Audio Controller, Speaker"
        );
        assert_eq!(name(INTEL_HEADPHONES, 4), "sof-hda-dsp, Headphones");
        assert_eq!(name(USB_TWO_PORTS, 1), "USB Audio, Headphones");
        assert_eq!(name(DESKTOP, IFI), "iFi (by AMR) HD USB Audio");
        assert_eq!(name(DESKTOP, HDMI), "Monitor One");
        assert_eq!(name(BT_MUSIC, 9), "JBL Clip 3");
        assert_eq!(name(BT_CALL_PIPEWIRE, 130), "JBL Tune 520BT");
        let no_monitor = DESKTOP.replace("device.product.name = \"Monitor One\"", "x = \"\"");
        assert_eq!(
            name(&no_monitor, HDMI),
            "AD102 High Definition Audio Controller"
        );
    }

    #[test]
    fn exclusive_mode_uses_alsas_card_name() {
        let m = Machine::with_cards(&listing(DESKTOP));
        write(
            m.proc().join("asound/cards"),
            " 0 [NVidia         ]: HDA-Intel - HDA NVidia\n                      HDA NVidia at 0xf6080000 irq 140\n \
             4 [Audio          ]: USB-Audio - iFi (by AMR) HD USB Audio\n                      iFi (by AMR) at usb-0000:0e:00.0-5.2, high speed\n",
        );
        let out = exclusive_output(&m.sys(), &m.proc(), 4, 0);
        assert_eq!(
            (out.key.as_str(), out.name.as_str()),
            (IFI_KEY, "iFi (by AMR) HD USB Audio")
        );
        let out = exclusive_output(&m.sys(), &m.proc(), 0, 7);
        assert_eq!(
            (out.key.as_str(), out.name.as_str()),
            ("pci:0000:01:00.1/7", "HDA NVidia")
        );
        assert_eq!(
            exclusive_output(&m.sys(), &m.proc(), 9, 0).key,
            DEFAULT_OUTPUT
        );
    }

    #[test]
    fn guess_pcm_reads_every_form() {
        let m = Machine::new();
        m.plug(0, "/devices/pci0000:00/0000:01:00.1/sound/card0", "NVidia");
        m.plug(4, &format!("{USB_CARD}/card4"), "S2");
        for (pcm, name) in [
            (10, "HDMI 4"),
            (3, "HDMI 0"),
            (7, "HDMI 1"),
            (0, "ALC897 Analog"),
        ] {
            m.pcm(0, pcm, name);
        }
        m.pcm(0, 1, "ALC897 Digital");
        let guess = |id| guess_pcm(&m.proc(), id);
        assert_eq!(guess("hw:4,0"), Some((4, 0)));
        assert_eq!(guess("hw:4"), Some((4, 0)));
        assert_eq!(guess("hw:CARD=S2,DEV=1"), Some((4, 1)));
        assert_eq!(guess("plughw:S2,1"), Some((4, 1)));
        assert_eq!(guess("front:4"), Some((4, 0)));
        assert_eq!(guess("front:CARD=S2,DEV=0"), Some((4, 0)));
        assert_eq!(guess("hdmi:0"), Some((0, 3)));
        assert_eq!(guess("hdmi:CARD=NVidia,DEV=2"), Some((0, 10)));
        assert_eq!(guess("hdmi:CARD=NVidia,DEV=3"), None);
        assert_eq!(guess("iec958:0"), Some((0, 1)));
        // The Raspberry Pi and USB DACs don't name their PCMs like that.
        assert_eq!(guess("hdmi:4"), Some((4, 0)));
        assert_eq!(guess("iec958:4"), Some((4, 0)));
        for odd in [
            "",
            "default",
            "hw:",
            "hw:CARD=gone",
            "hw:4,x",
            "hw:4294967296",
            "hdmi:0,99",
        ] {
            assert_eq!(guess(odd), None, "{odd}");
        }
    }
}
