//! NVIDIA driver-profile tweaks from the performance guide, applied through the
//! bundled NVIDIA Profile Inspector CLI (`-mergeImport -silentImport`).
//!
//! Scope and safety:
//!
//! * Only the game's predefined **"Black Desert"** driver profile is written.
//!   Merge-import never resets the profile and never touches settings we do not
//!   list (a user's own G-Sync entries survive), and nothing global or
//!   driver-wide is changed.
//! * The inspector binary is hash-pinned exactly like PresentMon and runs fully
//!   outside the game process — the anti-cheat story is unchanged.
//! * A silent import reports nothing (no exit code, no output), so every apply
//!   is verified afterwards with `-exportCustomized`: the exported .nip must
//!   contain the expected id/value pairs inside the Black Desert profile.
//! * Undo's pre-apply snapshot is parsed into [`ProfileSnapshot`] and rendered
//!   back out by [`profile_nip_xml`]. The saved file is user-writable and the
//!   importer holds the administrator token, so none of that file's own bytes
//!   are ever handed to it.
//!
//! Setting ids and values were verified against Profile Inspector v3.0.2.1's
//! `CustomSettingNames.xml` and cross-checked against a real machine configured
//! per the guide.

use std::path::{Path, PathBuf};

/// The bundled NVIDIA Profile Inspector executable file name.
pub const INSPECTOR_EXE: &str = "nvidiaProfileInspector.exe";

/// The `.config` the inspector ships with, reproduced verbatim.
///
/// Emitted from here rather than copied out of the app folder when the tool is
/// staged into its private run directory: it is a fixed five lines that only
/// pin the .NET runtime version, and reading it from a user-writable location
/// would hand a same-user process a way to add assembly-binding redirects to a
/// process that runs elevated.
pub const INSPECTOR_CONFIG: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n",
    "<configuration>\r\n",
    "  <startup>\r\n",
    "    <supportedRuntime version=\"v4.0\" sku=\".NETFramework,Version=v4.8\" />\r\n",
    "  </startup>\r\n",
    "</configuration>",
);

/// Exact bundled Profile Inspector v3.0.2.1 binary identity.
const INSPECTOR_SIZE: u64 = 1_043_456;
const INSPECTOR_SHA256: [u8; 32] = [
    0x1e, 0xbd, 0x81, 0x29, 0xb3, 0xc5, 0x64, 0xbf, 0x22, 0x62, 0x91, 0xfb, 0x33, 0x44, 0x81, 0x9f,
    0xd5, 0x96, 0x68, 0x06, 0x6f, 0x0c, 0x5e, 0x03, 0x33, 0x4a, 0x69, 0xa0, 0x4a, 0x62, 0x85, 0x9e,
];

/// NVIDIA's predefined driver profile for BDO (contains `blackdesert64.exe`).
pub const PROFILE_NAME: &str = "Black Desert";

// DRS setting ids (decimal, as .nip files store them).
const THREADED_OPTIMIZATION: u32 = 549_528_094; // 0x20C1221E: 0 auto, 1 on, 2 off
const ANSEL_ENABLE: u32 = 276_158_834; // 0x1075D972: 0 off, 1 on
const POWER_MANAGEMENT_MODE: u32 = 274_197_361; // 0x1057EB71: 0 adaptive, 5 optimal
const ULL_ENABLED: u32 = 277_041_152; // 0x10835000: 0 off, 1 on
const ULL_CPL_STATE: u32 = 390_467; // 0x0005F543: control-panel state, 2 = ultra
const MAX_PRERENDERED_FRAMES: u32 = 8_102_046; // 0x007BA09E: 0 app-controlled

/// The guide's profile values as `(setting id, value)` pairs.
///
/// Threaded optimization follows the guide's core-count rule: On for 6+ physical
/// cores, Off for older quad-cores. Ultra Low Latency is opt-in ("enable if your
/// CPU can handle the overhead") and expands to the trio NVCP itself writes.
pub fn guide_settings(physical_cores: usize, ull: bool) -> Vec<(u32, u32)> {
    let threaded = if physical_cores >= 6 { 1 } else { 2 };
    let mut settings = vec![
        (THREADED_OPTIMIZATION, threaded),
        (ANSEL_ENABLE, 0),
        (POWER_MANAGEMENT_MODE, 0),
    ];
    if ull {
        settings.extend([
            (ULL_ENABLED, 1),
            (ULL_CPL_STATE, 2),
            (MAX_PRERENDERED_FRAMES, 1),
        ]);
    }
    settings
}

/// Driver-default values used to migrate legacy id-only undo records.
///
/// New applies store and replace-import the complete pre-apply profile instead.
pub fn default_settings() -> Vec<(u32, u32)> {
    vec![
        (THREADED_OPTIMIZATION, 0),
        (ANSEL_ENABLE, 1),
        (POWER_MANAGEMENT_MODE, 5),
        (ULL_ENABLED, 0),
        (ULL_CPL_STATE, 0),
        (MAX_PRERENDERED_FRAMES, 0),
    ]
}

/// The original values for exactly the settings a previous apply wrote.
///
/// Restoring every setting in [`default_settings`] undoes work this app never
/// did: with Ultra Low Latency left unticked — the default — apply never touches
/// the three ULL entries, so a blanket restore wipes a Low Latency setup the
/// user configured themselves in the NVIDIA control panel.
///
/// `originals` is the id/value list recorded before the profile was written. An empty
/// list is **not** "assume the usual three": it means this app has no evidence
/// it ever changed the profile — a fresh install, or a deleted record — and the
/// only honest scope for a restore then is nothing at all. Guessing there would
/// let Restore overwrite a Black Desert profile the user built themselves,
/// which is exactly what the button promises not to do. Callers surface the
/// empty result rather than running an import that would change nothing.
pub fn restore_settings(originals: &[(u32, u32)]) -> Vec<(u32, u32)> {
    originals.to_vec()
}

fn default_value(id: u32) -> Option<u32> {
    default_settings()
        .into_iter()
        .find_map(|(candidate, value)| (candidate == id).then_some(value))
}

fn profile_setting_value(exported_xml: &str, id: u32) -> Option<u32> {
    let compact: String = exported_xml
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let profile_name: String = format!("<ProfileName>{PROFILE_NAME}</ProfileName>")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let profile = compact.find(&profile_name)?;
    let block = &compact[profile..];
    let block = &block[..block.find("</Profile>").unwrap_or(block.len())];
    let setting = block.find(&format!("<SettingID>{id}</SettingID>"))?;
    let value = &block[setting..];
    let value = &value[value.find("<SettingValue>")? + "<SettingValue>".len()..];
    value[..value.find("</SettingValue>")?].parse().ok()
}

fn original_settings(exported_xml: &str, settings: &[(u32, u32)]) -> Vec<(u32, u32)> {
    settings
        .iter()
        .filter_map(|(id, _)| {
            profile_setting_value(exported_xml, *id)
                .or_else(|| default_value(*id))
                .map(|value| (*id, value))
        })
        .collect()
}

/// A machine-wide lock over the driver profile and its applied-settings record.
///
/// The record is a read-modify-write on a shared file, and the in-process job
/// lock says nothing about a second copy of the app. Two elevated instances
/// could each read the same prior ids and overwrite the other's union — after
/// which the profile carries settings the surviving record does not list, and
/// Undo cannot reverse them. Held across reading, importing and rewriting.
#[cfg(windows)]
pub struct DriverLock(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl DriverLock {
    /// Take the lock, waiting briefly for another instance to finish.
    pub fn acquire() -> Result<Self, String> {
        use windows::Win32::Foundation::WAIT_TIMEOUT;
        use windows::Win32::System::Threading::WaitForSingleObject;

        // The driver profile is machine state, so the lock crosses logon
        // sessions too — see `privdir::cross_session_mutex`.
        let handle = crate::privdir::cross_session_mutex("bdo-optimizer-driver-profile")
            .map_err(|e| format!("could not create the driver lock: {e}"))?;
        // SAFETY: a live mutex handle from the call above.
        if unsafe { WaitForSingleObject(handle, 30_000) } == WAIT_TIMEOUT {
            // SAFETY: closing a handle we own and do not use again.
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(handle);
            }
            return Err(
                "another copy of BDO Optimizer is changing the driver profile — wait for it \
                 to finish"
                    .to_string(),
            );
        }
        Ok(Self(handle))
    }
}

#[cfg(windows)]
impl Drop for DriverLock {
    fn drop(&mut self) {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::ReleaseMutex;
        // SAFETY: owned by this guard and released exactly once.
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// Where the list of applied setting ids is kept, beside the other undo record.
fn applied_record_path() -> Option<PathBuf> {
    bdo_bench::SessionStore::default_store()
        .ok()
        .map(|s| s.dir().join("nvidia-applied-settings.txt"))
}

fn profile_backup_path() -> Option<PathBuf> {
    bdo_bench::SessionStore::default_store()
        .ok()
        .map(|s| s.dir().join("nvidia-profile-before-apply.nip"))
}

const PROFILE_ABSENT: &str = "BDO_OPTIMIZER_PROFILE_ABSENT\n";

/// The executable NVIDIA's predefined "Black Desert" profile is bound to.
const DEFAULT_EXECUTABLE: &str = "blackdesert64.exe";

/// The only `.nip` value type this app models; see [`parse_settings`].
const VALUE_TYPE_DWORD: &str = "Dword";

/// Ceilings on a saved snapshot, in bytes and in elements.
///
/// The file sits at a predictable path under roaming AppData that any same-user
/// process can overwrite, so its size and shape are chosen by whoever wrote it
/// last, not by us. One profile is a few kilobytes; these bounds stop a planted
/// file from being read into memory whole or walked element by element for as
/// long as somebody feels like making it.
const MAX_SNAPSHOT_BYTES: u64 = 1 << 20;
const MAX_ELEMENTS: usize = 1024;
const MAX_EXECUTABLE_NAME: usize = 64;

/// A "Black Desert" profile reduced to the values this app is willing to write.
///
/// Every byte of import payload is rendered from one of these by
/// [`profile_nip_xml`] — never copied out of the document it was parsed from.
/// That is the whole point of the type. The snapshot lives at a predictable
/// path under roaming AppData, so an unprivileged same-user process can replace
/// it at will, while the importer that consumes the payload holds the
/// administrator token. No structural check on somebody else's bytes can make
/// those bytes safe to hand over; re-serialising from a validated model means
/// none of them are handed over at all.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ProfileSnapshot {
    /// Bare executable file names bound to the profile, in document order.
    ///
    /// An empty list stays empty — see [`profile_nip_xml`].
    executables: Vec<String>,
    /// `(setting id, value)` pairs, in document order.
    ///
    /// Ids are deliberately **not** filtered against [`default_settings`]. The
    /// restore is a replace-import, which resets the profile before applying
    /// this list, so an id dropped here comes back inherited: a G-Sync or
    /// texture-filtering entry the user set by hand in the NVIDIA control panel
    /// would be silently undone by a button that promises the opposite. What is
    /// checked is each pair's *shape*, not its membership of a list we happen to
    /// know — knowing the id was never what made the payload safe.
    settings: Vec<(u32, u32)>,
}

enum ProfileBackup {
    Absent,
    Snapshot(ProfileSnapshot),
}

impl ProfileBackup {
    /// The bytes saved for a later undo.
    fn stored(&self) -> String {
        match self {
            Self::Absent => PROFILE_ABSENT.to_string(),
            Self::Snapshot(profile) => profile_nip_xml(profile),
        }
    }

    /// The payload handed to the elevated importer, rendered by this app's own
    /// writer in both arms.
    fn payload(&self) -> String {
        match self {
            Self::Absent => nip_xml(&[]),
            Self::Snapshot(profile) => profile_nip_xml(profile),
        }
    }
}

/// What the saved undo record turned out to be.
enum RestoreRecord {
    /// Nothing was saved: the id list is the only evidence of an earlier apply.
    Missing,
    /// A snapshot parsed in full, which this app can therefore re-emit itself.
    Trusted(ProfileBackup),
    /// A snapshot that exists but did not survive validation, and why.
    ///
    /// Never turned into an error the caller propagates. The file sits where any
    /// same-user process can write it, and only a *successful* restore clears
    /// it, so treating it as fatal would let one planted file fail every restore
    /// and — through `has_restore_record` — block every apply after it, for
    /// good. The caller restores from the id list instead and says so.
    Untrusted(String),
}

// ---------------------------------------------------------------------------
// A small, hand-rolled markup scanner.
//
// The `.nip` documents this module reads have one fixed shape from one
// serializer, so they do not need a general XML parser — and adding a crate to
// read a file a same-user process can overwrite would only widen what runs
// behind the administrator token this step holds. What the scan does have to be
// is *structural*: the checks below used to match the literal string
// `<Profile>`, which both `<Profile >` and `<ns:Profile>` slip straight past
// while a real importer reads them as ordinary profile elements.
// ---------------------------------------------------------------------------

/// An element start tag located in a document.
struct StartTag {
    /// Byte offset of the opening `<`.
    start: usize,
    /// Byte offset just past the closing `>`.
    end: usize,
    /// `<Name … />`: no children, no end tag.
    empty: bool,
}

/// One child element of the element being walked.
struct Child<'a> {
    name: &'a str,
    /// The raw content between the tags — `""` for `<Name />`.
    text: &'a str,
}

/// The local name of `qualified`, dropping any namespace prefix.
fn local_name(qualified: &str) -> &str {
    qualified.rsplit(':').next().unwrap_or(qualified)
}

/// The offset of the `>` closing the tag that opens at `open`.
///
/// Quoted attribute values are skipped, so a `>` inside one cannot end the tag
/// early and leave the remainder of it to be read as character data.
fn tag_end(xml: &str, open: usize) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (offset, ch) in xml[open..].char_indices().skip(1) {
        match (quote, ch) {
            (Some(opened), ch) if ch == opened => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(ch),
            (None, '>') => return Some(open + offset),
            (None, _) => {}
        }
    }
    None
}

/// The element name in a tag body (the text between `<` and `>`), or `None`
/// when the body is not an element start tag.
fn start_tag_name(inner: &str) -> Option<&str> {
    // `<?…?>` declarations, `<!…>` comments/DOCTYPEs/CDATA and `</…>` end tags
    // are not start tags.
    if inner.starts_with(['?', '!', '/']) {
        return None;
    }
    let name = inner
        .split(|c: char| c.is_whitespace() || c == '/')
        .next()
        .unwrap_or("");
    (!name.is_empty()).then_some(name)
}

/// The next start tag for `name` at or after `from`, matched on local name so a
/// namespace prefix does not hide it.
fn find_start_tag(xml: &str, name: &str, from: usize) -> Option<StartTag> {
    let mut at = from;
    while at < xml.len() {
        let open = at + xml[at..].find('<')?;
        let close = tag_end(xml, open)?;
        let inner = &xml[open + 1..close];
        if start_tag_name(inner).is_some_and(|found| local_name(found) == name) {
            return Some(StartTag {
                start: open,
                end: close + 1,
                empty: inner.ends_with('/'),
            });
        }
        at = close + 1;
    }
    None
}

/// The span of the `</name>` closing an element whose content starts at `from`,
/// as `(offset of the `<`, offset just past the `>`)`.
///
/// Nested elements of the same name are matched off, so the tag returned really
/// is the one that closes this element.
fn find_end_tag(xml: &str, name: &str, from: usize) -> Option<(usize, usize)> {
    let mut depth = 0usize;
    let mut at = from;
    while at < xml.len() {
        let open = at + xml[at..].find('<')?;
        let close = tag_end(xml, open)?;
        let inner = &xml[open + 1..close];
        if let Some(closing) = inner.strip_prefix('/') {
            if local_name(closing.trim()) == name {
                if depth == 0 {
                    return Some((open, close + 1));
                }
                depth -= 1;
            }
        } else if !inner.ends_with('/')
            && start_tag_name(inner).is_some_and(|found| local_name(found) == name)
        {
            depth += 1;
        }
        at = close + 1;
    }
    None
}

/// How many profile elements the document declares, however they are written.
fn profile_element_count(xml: &str) -> usize {
    let mut count = 0;
    let mut at = 0;
    while let Some(tag) = find_start_tag(xml, "Profile", at) {
        count += 1;
        at = tag.end;
    }
    count
}

/// The text of the first `<name>` element inside `content`.
fn element_text<'a>(content: &'a str, name: &str) -> Option<&'a str> {
    let tag = find_start_tag(content, name, 0)?;
    if tag.empty {
        return Some("");
    }
    let (end_start, _) = find_end_tag(content, name, tag.end)?;
    Some(&content[tag.end..end_start])
}

/// Split an element's content into its child elements.
///
/// `None` when the content holds anything this parser will not vouch for: a
/// comment, a CDATA section, a processing instruction, a namespace-prefixed
/// name, stray character data, or a tag that never closes. Refusing to guess is
/// the point — an input that cannot be described exactly is one this module
/// declines to re-emit, not one it re-emits approximately.
fn child_elements(content: &str) -> Option<Vec<Child<'_>>> {
    let mut children = Vec::new();
    let mut at = 0;
    loop {
        let Some(open_at) = content[at..].find('<') else {
            return content[at..].trim().is_empty().then_some(children);
        };
        if !content[at..at + open_at].trim().is_empty() {
            return None;
        }
        let open = at + open_at;
        let close = tag_end(content, open)?;
        let inner = &content[open + 1..close];
        let name = start_tag_name(inner)?;
        if name.contains(':') {
            return None;
        }
        if inner.ends_with('/') {
            children.push(Child { name, text: "" });
            at = close + 1;
        } else {
            let (end_start, end) = find_end_tag(content, name, close + 1)?;
            children.push(Child {
                name,
                text: &content[close + 1..end_start],
            });
            at = end;
        }
        if children.len() > MAX_ELEMENTS {
            return None;
        }
    }
}

/// A leaf element's text, or `None` if it turned out to have children.
fn leaf_text<'a>(child: &Child<'a>) -> Option<&'a str> {
    (!child.text.contains('<')).then_some(child.text)
}

/// Parse a `.nip` numeric literal — decimal, or `0x`-prefixed hex — into the
/// `u32` the driver database stores.
///
/// Shape and range in one step: what comes back is a number this module
/// re-prints itself, so whatever notation the file used, none of its characters
/// travel any further.
fn parse_nip_u32(text: &str) -> Option<u32> {
    let text = text.trim();
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => {
            let sane =
                !hex.is_empty() && hex.len() <= 8 && hex.chars().all(|c| c.is_ascii_hexdigit());
            sane.then(|| u32::from_str_radix(hex, 16).ok())?
        }
        None => {
            let sane =
                !text.is_empty() && text.len() <= 10 && text.chars().all(|c| c.is_ascii_digit());
            sane.then(|| text.parse().ok())?
        }
    }
}

/// Is `name` a bare executable file name this app is willing to write back?
///
/// Shape only. The list comes from the driver's own predefined profile, so an
/// allow-list of names would drop bindings a real export carries — and the two
/// properties that actually matter are checkable: the name cannot escape its own
/// element (nothing in it can be read as markup) and cannot name a path.
fn is_bare_executable_name(name: &str) -> bool {
    const FORBIDDEN: [char; 11] = ['<', '>', '&', '"', '\'', '/', '\\', ':', '|', '?', '*'];
    !name.is_empty()
        && name.len() <= MAX_EXECUTABLE_NAME
        && !name.contains("..")
        && name
            .chars()
            .all(|c| (c.is_ascii_graphic() || c == ' ') && !FORBIDDEN.contains(&c))
}

/// Parse the `<Executeables>` content into bare file names.
fn parse_executables(content: &str) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for child in child_elements(content)? {
        if child.name != "string" {
            return None;
        }
        let name = leaf_text(&child)?.trim();
        if !is_bare_executable_name(name) {
            return None;
        }
        names.push(name.to_string());
    }
    Some(names)
}

/// Parse the `<Settings>` content into `(id, value)` pairs.
fn parse_settings(content: &str) -> Option<Vec<(u32, u32)>> {
    let mut settings: Vec<(u32, u32)> = Vec::new();
    for child in child_elements(content)? {
        if child.name != "ProfileSetting" {
            return None;
        }
        let (mut id, mut value, mut kind) = (None, None, None);
        for field in child_elements(child.text)? {
            match field.name {
                // Informational only: the importer keys off the id, so the name
                // is dropped here and re-emitted empty rather than carried
                // through as text somebody else chose.
                "SettingNameInfo" => {
                    leaf_text(&field)?;
                }
                "SettingID" if id.is_none() => id = Some(parse_nip_u32(leaf_text(&field)?)?),
                "SettingValue" if value.is_none() => {
                    value = Some(parse_nip_u32(leaf_text(&field)?)?)
                }
                "ValueType" if kind.is_none() => kind = Some(leaf_text(&field)?.trim()),
                _ => return None,
            }
        }
        // Only `Dword` settings are modelled. They are the only kind whose value
        // is an integer, and therefore the only kind this app can re-print
        // exactly; a value type it cannot re-print means the snapshot is not
        // fully described here, and a partial description must never be
        // replace-imported — the missing part would come back inherited.
        if kind != Some(VALUE_TYPE_DWORD) {
            return None;
        }
        let (id, value) = (id?, value?);
        // A repeated id has no single pre-apply value, so there is nothing
        // honest to restore it to.
        if settings.iter().any(|(seen, _)| *seen == id) {
            return None;
        }
        settings.push((id, value));
    }
    Some(settings)
}

/// Parse one `<Profile>…</Profile>` element into the model.
fn parse_profile_block(block: &str) -> Option<ProfileSnapshot> {
    let tag = find_start_tag(block, "Profile", 0)?;
    let (end_start, end) = find_end_tag(block, "Profile", tag.end)?;
    if tag.start != 0 || tag.empty || end != block.len() {
        return None;
    }
    let (mut named, mut executables, mut settings) = (false, None, None);
    for child in child_elements(&block[tag.end..end_start])? {
        match child.name {
            "ProfileName" if !named => {
                if leaf_text(&child)?.trim() != PROFILE_NAME {
                    return None;
                }
                named = true;
            }
            "Executeables" if executables.is_none() => {
                executables = Some(parse_executables(child.text)?);
            }
            "Settings" if settings.is_none() => {
                settings = Some(parse_settings(child.text)?);
            }
            // Every real export ends with this element, empty. It carries nothing
            // to lose, so only a filled one makes the profile unmodellable.
            "ExecutableFindFiles" if child.text.trim().is_empty() => {}
            // An element this parser does not know — or a second copy of one it
            // does — is not something it can promise to re-emit faithfully.
            _ => return None,
        }
    }
    named.then(|| ProfileSnapshot {
        executables: executables.unwrap_or_default(),
        settings: settings.unwrap_or_default(),
    })
}

/// The `<Profile>` element whose `<ProfileName>` names the game's profile.
fn black_desert_profile_block(xml: &str) -> Option<&str> {
    let mut at = 0;
    while let Some(tag) = find_start_tag(xml, "Profile", at) {
        at = tag.end;
        if tag.empty {
            continue;
        }
        let (end_start, end) = find_end_tag(xml, "Profile", tag.end)?;
        at = end;
        if element_text(&xml[tag.end..end_start], "ProfileName")
            .is_some_and(|name| name.trim() == PROFILE_NAME)
        {
            return Some(&xml[tag.start..end]);
        }
    }
    None
}

/// Parse a whole saved snapshot document.
fn parse_snapshot_document(text: &str) -> Option<ProfileSnapshot> {
    // Exactly one profile in the document, counted structurally. The literal
    // `text.contains("<Profile>")` this replaced saw neither `<Profile >` nor
    // `<ns:Profile>`, so a second profile written either way rode along into a
    // replace-import unnoticed.
    if profile_element_count(text) != 1 {
        return None;
    }
    parse_profile_block(black_desert_profile_block(text)?)
}

/// Build the pre-apply snapshot from a driver export.
///
/// `None` means the game's profile is there but could not be described by the
/// model — the caller saves no snapshot at all and falls back to the id-list
/// record, which is the same undo path a fresh install takes. Saving a snapshot
/// that only half describes the profile would be worse than saving none: a
/// replace-import of it resets everything it left out.
fn backup_from_export(exported_xml: &str) -> Option<ProfileBackup> {
    match black_desert_profile_block(exported_xml) {
        Some(block) => parse_profile_block(block).map(ProfileBackup::Snapshot),
        None => Some(ProfileBackup::Absent),
    }
}

/// Do two snapshots describe the same profile?
///
/// Order-insensitive, and executable names compare case-insensitively: the
/// driver re-exports what it stored, not the document it was handed, and this
/// runs *after* the import — reporting a mismatch on a reordered list would call
/// a restore that worked a failure.
fn snapshots_agree(one: &ProfileSnapshot, other: &ProfileSnapshot) -> bool {
    let key = |profile: &ProfileSnapshot| {
        let mut executables: Vec<String> = profile
            .executables
            .iter()
            .map(|name| name.to_ascii_lowercase())
            .collect();
        executables.sort();
        let mut settings = profile.settings.clone();
        settings.sort_unstable();
        (executables, settings)
    };
    key(one) == key(other)
}

fn profile_backup_matches(backup: &ProfileBackup, exported_xml: &str) -> bool {
    match backup {
        ProfileBackup::Absent => default_settings()
            .into_iter()
            .all(|(id, _)| profile_setting_value(exported_xml, id).is_none()),
        ProfileBackup::Snapshot(expected) => black_desert_profile_block(exported_xml)
            .and_then(parse_profile_block)
            .is_some_and(|actual| snapshots_agree(&actual, expected)),
    }
}

/// Read the saved snapshot, saying plainly when it cannot be trusted.
///
/// Nothing here returns `Err`: every way this can go wrong is a way a same-user
/// process can arrange on purpose, and a failure the caller propagates would
/// leave the file in place to arrange it again on the next run.
fn read_restore_record() -> RestoreRecord {
    let Some(path) = profile_backup_path() else {
        return RestoreRecord::Missing;
    };
    let untrusted = |why: String| RestoreRecord::Untrusted(format!("{}: {why}", path.display()));
    match std::fs::metadata(&path) {
        Ok(metadata) if metadata.len() > MAX_SNAPSHOT_BYTES => {
            return untrusted("larger than a profile snapshot can be".to_string())
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return RestoreRecord::Missing
        }
        Err(error) => return untrusted(error.to_string()),
    }
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return RestoreRecord::Missing
        }
        Err(error) => return untrusted(error.to_string()),
    };
    if text == PROFILE_ABSENT {
        return RestoreRecord::Trusted(ProfileBackup::Absent);
    }
    match parse_snapshot_document(&text) {
        Some(profile) => RestoreRecord::Trusted(ProfileBackup::Snapshot(profile)),
        None => untrusted("not a Black Desert profile snapshot this app can re-create".to_string()),
    }
}

/// Throw away a snapshot that did not survive validation.
///
/// It is never going to be imported, so leaving it there only keeps
/// [`has_restore_record`] true — and that blocks every future apply, whether or
/// not the restore running alongside this call succeeds. [`record_applied`]
/// writes this file itself and checks it reads back before relying on it, so the
/// only way to arrive here is a file somebody else put at the path.
fn discard_untrusted_record() {
    if let Some(path) = profile_backup_path() {
        let _ = std::fs::remove_file(path);
    }
}

pub fn has_restore_record() -> bool {
    [applied_record_path(), profile_backup_path()]
        .into_iter()
        .flatten()
        .any(|path| path.exists())
}

/// Record each setting's pre-apply value so undo restores the user's state.
///
/// An existing record is kept while the profile still carries values from that
/// apply, and set aside once it carries none — so an old snapshot never becomes
/// the undo point for a profile that has been reset since.
///
/// Returns an error the caller can report: silently failing to record makes a
/// change the UI calls reversible into one that is not.
pub fn record_applied(settings: &[(u32, u32)], exported_xml: &str) -> Result<(), String> {
    let path = applied_record_path()
        .ok_or_else(|| "the app data folder could not be located".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
    }
    if has_restore_record() {
        // Values this app wrote are still in the profile: the older record is
        // the one that says what was there before them, so it stays.
        if settings
            .iter()
            .any(|(id, value)| profile_setting_value(exported_xml, *id) == Some(*value))
        {
            return Ok(());
        }
        // Something else reset the profile since — a driver update does — so the
        // old record describes a state that is gone. Keep it aside, not in use.
        for old in [applied_record_path(), profile_backup_path()]
            .into_iter()
            .flatten()
            .filter(|old| old.exists())
        {
            let mut aside = old.clone().into_os_string();
            aside.push(".previous");
            std::fs::rename(&old, PathBuf::from(aside))
                .map_err(|e| format!("could not set {} aside: {e}", old.display()))?;
        }
    }
    let backup_path = profile_backup_path()
        .ok_or_else(|| "the app data folder could not be located".to_string())?;
    if let Some(backup) = backup_from_export(exported_xml) {
        crate::gameconfig::write_new_only(&backup_path, backup.stored().as_bytes())
            .map_err(|e| format!("could not save {}: {e}", backup_path.display()))?;
        // Read the snapshot back before relying on it — but deliberately *not*
        // as an equality gate. A snapshot that does not come back is dropped and
        // the apply carries on from the id-list record below, exactly as it does
        // on a machine that never had one. Failing the apply instead would leave
        // the file behind, and `has_restore_record` would then block every later
        // apply too: one bad snapshot would wedge the feature for good.
        if !matches!(read_restore_record(), RestoreRecord::Trusted(_)) {
            discard_untrusted_record();
        }
    }
    let mut originals = recorded_applied();
    for (id, value) in original_settings(exported_xml, settings) {
        if !originals.iter().any(|(recorded, _)| *recorded == id) {
            originals.push((id, value));
        }
    }
    let text: Vec<String> = originals
        .iter()
        .map(|(id, value)| format!("{id}={value}"))
        .collect();
    write_no_follow(&path, &text.join("\n"))
        .map_err(|e| format!("could not save {}: {e}", path.display()))
}

/// Read back original values recorded by [`record_applied`]. Legacy id-only
/// records fall back to the old documented-default behavior.
pub fn recorded_applied() -> Vec<(u32, u32)> {
    let Some(path) = applied_record_path() else {
        return Vec::new();
    };
    std::fs::read_to_string(path)
        .map(|text| parse_applied_record(&text))
        .unwrap_or_default()
}

fn parse_applied_record(text: &str) -> Vec<(u32, u32)> {
    let mut originals = Vec::new();
    for line in text.lines().map(str::trim) {
        let parsed = if let Some((id, value)) = line.split_once('=') {
            id.parse().ok().zip(value.parse().ok())
        } else {
            line.parse()
                .ok()
                .and_then(|id| default_value(id).map(|value| (id, value)))
        };
        let Some((id, value)) = parsed else {
            continue;
        };
        if default_value(id).is_some() && !originals.iter().any(|(recorded, _)| *recorded == id) {
            originals.push((id, value));
        }
    }
    originals
}

/// Write a file without following a reparse point planted at its path.
///
/// These records sit at predictable names under the per-user data directory,
/// and the NVIDIA step runs elevated. `std::fs::write` follows a link, so one
/// planted here would be followed with the administrator token and truncate
/// whatever it points at.
pub fn write_no_follow(path: &Path, text: &str) -> std::io::Result<()> {
    crate::gameconfig::write_atomic_bytes(path, text.as_bytes())
}

/// Forget the undo records once the profile has been restored.
pub fn clear_applied_record() -> Result<(), String> {
    // Remove the legacy id list first. If either deletion fails, apply remains
    // blocked by `has_restore_record`, so no stale state can seed a new cycle.
    for path in [applied_record_path(), profile_backup_path()]
        .into_iter()
        .flatten()
    {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!("could not remove {}: {error}", path.display()));
            }
        }
    }
    Ok(())
}

/// Render the `.nip` XML for the Black Desert profile with the given settings.
///
/// Mirrors the element order Profile Inspector's own exporter produces, since
/// its importer deserializes with the same fixed-order XML serializer.
pub fn nip_xml(settings: &[(u32, u32)]) -> String {
    profile_nip_xml(&ProfileSnapshot {
        executables: vec![DEFAULT_EXECUTABLE.to_string()],
        settings: settings.to_vec(),
    })
}

/// Render the `.nip` XML for a validated [`ProfileSnapshot`].
///
/// Every field is re-printed from the model: ids and values as decimal numbers,
/// executables as names that passed [`is_bare_executable_name`], the profile
/// name from a constant. There is no path by which a byte of the document a
/// snapshot was parsed from reaches the output.
fn profile_nip_xml(profile: &ProfileSnapshot) -> String {
    let mut xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-16\"?>\r\n\
         <ArrayOfProfile>\r\n\
         \x20 <Profile>\r\n\
         \x20   <ProfileName>{PROFILE_NAME}</ProfileName>\r\n"
    );
    // An empty list is written `<Executeables />` and read back as an empty
    // list, which is how the driver's own exporter writes one. Substituting a
    // default name here — the obvious-looking alternative — would make a profile
    // that binds no executable come back bound to one, so the model would stop
    // describing the file it came from and every check built on that would
    // start reporting a mismatch it cannot explain.
    if profile.executables.is_empty() {
        xml.push_str("    <Executeables />\r\n");
    } else {
        xml.push_str("    <Executeables>\r\n");
        for executable in &profile.executables {
            xml.push_str(&format!("      <string>{executable}</string>\r\n"));
        }
        xml.push_str("    </Executeables>\r\n");
    }
    xml.push_str("    <Settings>\r\n");
    for (id, value) in &profile.settings {
        xml.push_str(&format!(
            "      <ProfileSetting>\r\n\
             \x20       <SettingNameInfo />\r\n\
             \x20       <SettingID>{id}</SettingID>\r\n\
             \x20       <SettingValue>{value}</SettingValue>\r\n\
             \x20       <ValueType>{VALUE_TYPE_DWORD}</ValueType>\r\n\
             \x20     </ProfileSetting>\r\n"
        ));
    }
    xml.push_str("    </Settings>\r\n  </Profile>\r\n</ArrayOfProfile>\r\n");
    xml
}

/// Encode a string as UTF-16 LE with BOM — the encoding Profile Inspector's
/// .NET XML serializer reads and writes.
pub fn utf16le_bytes(text: &str) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFE];
    for unit in text.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

/// Decode a Profile Inspector export by sniffing the BOM.
///
/// The exporter's XML declaration always says `utf-16`, but the bytes it
/// actually writes are UTF-8 (a .NET writer quirk) — so trust the BOM/content,
/// not the declaration.
pub fn decode_export(bytes: &[u8]) -> String {
    match bytes {
        [0xFF, 0xFE, rest @ ..] => {
            let units: Vec<u16> = rest
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            String::from_utf16_lossy(&units)
        }
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// True when the exported profiles XML shows the Black Desert profile carrying
/// every expected `(id, value)` pair. Whitespace-insensitive so the exporter's
/// exact indentation cannot break verification.
pub fn export_confirms(exported_xml: &str, settings: &[(u32, u32)]) -> bool {
    fn strip(s: &str) -> String {
        s.chars().filter(|c| !c.is_whitespace()).collect()
    }
    let doc = strip(exported_xml);
    let name_tag = strip(&format!("<ProfileName>{PROFILE_NAME}</ProfileName>"));
    let Some(start) = doc.find(&name_tag) else {
        return false;
    };
    let block = &doc[start..];
    let block = &block[..block.find("</Profile>").unwrap_or(block.len())];
    settings.iter().all(|(id, value)| {
        block.contains(&format!(
            "<SettingID>{id}</SettingID><SettingValue>{value}</SettingValue>"
        ))
    })
}

/// Build the ordered candidate paths for the bundled inspector executable.
/// Same layout contract as PresentMon: exe-dir copy first, then the workspace
/// vendor copy in debug builds. Pure, for unit tests.
pub fn candidate_paths(exe_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = exe_dir {
        out.push(dir.join(INSPECTOR_EXE));
    }
    #[cfg(debug_assertions)]
    out.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../vendor/nvidiaProfileInspector")
            .join(INSPECTOR_EXE),
    );
    out
}

/// Open the inspector for hashing in a way that blocks tampering while the
/// handle lives.
///
/// On Windows the share mode is `FILE_SHARE_READ` only: other processes may
/// read the file but cannot write to, rename, or delete it. Holding this handle
/// across both the hash check *and* the spawn is what makes the pin meaningful
/// — otherwise a same-user process could swap the executable in between and get
/// its replacement launched with the administrator token we run under.
fn open_locked(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x0000_0001;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)
    }
    #[cfg(not(windows))]
    std::fs::File::open(path)
}

/// Hash an already-open handle against the pinned build identity.
fn handle_is_trusted(file: &mut std::fs::File) -> bool {
    use sha2::Digest;
    let Ok(metadata) = file.metadata() else {
        return false;
    };
    if !metadata.is_file() || metadata.len() != INSPECTOR_SIZE {
        return false;
    }
    let mut hash = sha2::Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        match std::io::Read::read(file, &mut buffer) {
            Ok(0) => break,
            Ok(read) => hash.update(&buffer[..read]),
            Err(_) => return false,
        }
    }
    <[u8; 32]>::from(hash.finalize()) == INSPECTOR_SHA256
}

/// Verify that `path` is the exact bundled Profile Inspector build.
///
/// Suitable for *discovery* only. Anything that goes on to execute the file
/// must instead hold the handle from [`open_locked`] across the spawn; see
/// [`worker::run`].
pub fn is_trusted_inspector(path: &Path) -> bool {
    match open_locked(path) {
        Ok(mut file) => handle_is_trusted(&mut file),
        Err(_) => false,
    }
}

/// Resolve the bundled inspector executable, or `None` if it cannot be found.
pub fn resolve() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    let exe_dir = exe.as_deref().and_then(Path::parent);
    candidate_paths(exe_dir)
        .iter()
        .find(|p| is_trusted_inspector(p))
        .and_then(|path| path.canonicalize().ok())
}

/// The human-readable locations shown when resolution fails.
pub fn expected_locations() -> [String; 2] {
    [
        format!("next to the app executable ({INSPECTOR_EXE})"),
        format!("vendor/nvidiaProfileInspector/{INSPECTOR_EXE} under the project root"),
    ]
}

/// Windows-only spawn/verify pipeline. Non-Windows builds keep only the pure
/// helpers above (unit-testable everywhere).
#[cfg(windows)]
pub mod worker {
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{channel, Receiver};
    use std::sync::{Mutex, MutexGuard, OnceLock};
    use std::time::{Duration, Instant};

    /// How long one inspector invocation may take before it is killed.
    const INSPECTOR_TIMEOUT: Duration = Duration::from_secs(90);

    /// Reported when the saved snapshot did not survive validation.
    const UNTRUSTED_RECORD: &str = "The saved undo snapshot could not be trusted, so it was not \
                                    imported; the settings this app recorded were restored \
                                    instead.";

    /// Serializes driver jobs so two of our own jobs cannot mistake each other's
    /// `CustomProfiles_*.nip` export for their own.
    ///
    /// ponytail: in-process lock only. A second *copy* of the app (or a manual
    /// Profile Inspector export) still races; that is why the export step below
    /// also picks the newest created file and deletes only the file it claimed.
    /// A named Windows mutex would close the cross-process case if it ever bites.
    fn job_lock() -> MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        let mutex = LOCK.get_or_init(|| Mutex::new(()));
        mutex
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A one-shot background driver-profile job. Poll `rx` from the UI loop.
    pub struct DriverWorker {
        pub rx: Receiver<DriverOutcome>,
        /// "apply" or "restore" — for the in-progress label.
        pub label: &'static str,
        /// Set to ask an in-flight job to stop at its next check, and to kill
        /// the inspector if one is already running. See [`DriverWorker::stop`].
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    /// What a finished driver job reports.
    pub struct DriverOutcome {
        pub result: Result<String, String>,
    }

    impl DriverWorker {
        /// Stop an in-flight job and wait briefly for it to unwind.
        ///
        /// Called when the app is closing. The job can be parked for up to
        /// `INSPECTOR_TIMEOUT` waiting on a child process; letting the process
        /// exit underneath it would leave Profile Inspector running elevated,
        /// still writing the driver profile, with nothing left to verify the
        /// result or clean the staging directory.
        pub fn stop(&mut self) {
            self.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            let Some(thread) = self.thread.take() else {
                return;
            };
            let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let flag = done.clone();
            std::thread::spawn(move || {
                let _ = thread.join();
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            });
            let deadline = Instant::now() + Duration::from_secs(10);
            while !done.load(std::sync::atomic::Ordering::SeqCst) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }

    /// Start applying (or restoring) `settings` via the inspector at `exe`.
    pub fn start(exe: PathBuf, settings: Vec<(u32, u32)>, label: &'static str) -> DriverWorker {
        let (tx, rx) = channel();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = cancel.clone();
        let thread = std::thread::spawn(move || {
            let _ = tx.send(run(&exe, &settings, label, &flag));
        });
        DriverWorker {
            rx,
            label,
            cancel,
            thread: Some(thread),
        }
    }

    fn run(
        exe: &Path,
        settings: &[(u32, u32)],
        label: &'static str,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> DriverOutcome {
        let result = run_job(exe, settings, label, cancel);
        DriverOutcome { result }
    }

    fn run_job(
        exe: &Path,
        settings: &[(u32, u32)],
        label: &'static str,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<String, String> {
        // In-process serialisation only. The *machine-wide* `DriverLock` is
        // held by the caller for the whole transaction — from before the
        // applied-settings record is read until the completion bookkeeping is
        // done — so taking it again here would block against our own UI thread
        // (a Windows mutex is owned by a thread, not a process).
        let _serialized = job_lock();
        if cancelled(cancel) {
            return Err("cancelled".to_string());
        }

        // Hold this handle for the whole job. It denies other processes write /
        // rename / delete access to the executable, so the binary we hashed is
        // provably the binary every spawn below runs — no swap window.
        let mut locked = super::open_locked(exe)
            .map_err(|e| format!("could not open {}: {e}", exe.display()))?;
        if !super::handle_is_trusted(&mut locked) {
            return Err(format!(
                "{} does not match the bundled Profile Inspector build",
                exe.display()
            ));
        }
        // Run the inspector from a directory that holds *only* files we
        // wrote. Pinning the executable proves the EXE is ours, but Windows
        // searches the executable's own folder before System32 for ordinary
        // (non-KnownDLL) imports, and this one resolves `nvapi64.dll` by name.
        // Left in the portable app folder, a same-user process could drop an
        // `nvapi64.dll` beside the pinned EXE and have it loaded into a child
        // that inherits our administrator token — no tampering with the EXE
        // required. A fresh, exclusively-created directory has nothing to find.
        //
        // Exports land here too, which is why this file no longer needs to
        // stash and restore the user's own `CustomProfiles_*.nip` files: the
        // directory starts empty and belongs to this run alone.
        let run_dir = crate::privdir::create("bdo-optimizer-nvidia-run")?;
        // `staged_pin` is held for the whole run, not just the verification:
        // dropping it would leave the copy replaceable in the moment before
        // each spawn, which is the same check-then-use gap the pin exists to
        // close. The integrity label on `run_dir` blocks a lower-integrity
        // writer, the pin blocks an equal-integrity one.
        let (exe, staged_pin) = match stage_inspector(&mut locked, &run_dir) {
            Ok(staged) => staged,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&run_dir);
                return Err(e);
            }
        };
        let outcome = if label == "apply" {
            export_profile(&exe, &run_dir, cancel)
                .and_then(|exported| {
                    super::record_applied(settings, &super::decode_export(&exported))
                })
                .and_then(|()| run_in(&exe, &run_dir, settings, cancel))
        } else {
            match super::read_restore_record() {
                super::RestoreRecord::Trusted(backup) => {
                    run_restore_in(&exe, &run_dir, &backup, cancel)
                }
                super::RestoreRecord::Missing => run_in(&exe, &run_dir, settings, cancel),
                // The snapshot is not imported, but the restore still runs from
                // the ids this app recorded — so a planted file costs one honest
                // warning rather than a feature that can never be used again.
                // The file goes first and unconditionally: only a *verified*
                // restore clears the records, and this one must not be able to
                // fail in a way that leaves the block in place.
                super::RestoreRecord::Untrusted(why) => {
                    super::discard_untrusted_record();
                    let note = format!("{UNTRUSTED_RECORD} ({why})");
                    match run_in(&exe, &run_dir, settings, cancel) {
                        Ok(report) => Ok(format!("{report} {note}")),
                        Err(error) => Err(format!("{error} {note}")),
                    }
                }
            }
        };
        // Release the pin *before* clearing up. It is opened `FILE_SHARE_READ`
        // only, which denies delete — so leaving it open made `remove_dir_all`
        // fail silently and every apply or restore left a copy of the inspector,
        // its config and an exported profile behind in the temp folder.
        drop(staged_pin);
        let _ = std::fs::remove_dir_all(&run_dir);
        outcome
    }

    /// Copy the verified inspector out of `locked` into `dir`, alongside the
    /// `.config` the .NET launcher needs, and hand back the new path.
    ///
    /// The copy is written from the *pinned handle*, so it is byte-for-byte the
    /// build that was hashed. The `.config` is emitted from a constant rather
    /// than copied out of the app folder: it is five fixed lines that only pin
    /// the runtime version, and reading it from a user-writable location would
    /// reintroduce exactly the tampering this staging removes.
    fn stage_inspector(
        locked: &mut std::fs::File,
        dir: &Path,
    ) -> Result<(PathBuf, std::fs::File), String> {
        use std::io::{Read, Seek, SeekFrom, Write};
        use std::os::windows::fs::OpenOptionsExt;

        let dest = dir.join(super::INSPECTOR_EXE);
        locked
            .seek(SeekFrom::Start(0))
            .map_err(|e| format!("could not rewind the inspector: {e}"))?;
        let mut bytes = Vec::new();
        locked
            .read_to_end(&mut bytes)
            .map_err(|e| format!("could not read the inspector: {e}"))?;
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&dest)
            .map_err(|e| format!("could not create {}: {e}", dest.display()))?;
        out.write_all(&bytes)
            .and_then(|()| out.sync_all())
            .map_err(|e| format!("could not write {}: {e}", dest.display()))?;
        drop(out);

        let config = dir.join(format!("{}.config", super::INSPECTOR_EXE));
        super::write_no_follow(&config, super::INSPECTOR_CONFIG)
            .map_err(|e| format!("could not write {}: {e}", config.display()))?;

        // The staged copy is what actually runs, so it is what must be pinned
        // and re-verified — trusting the source handle alone would leave the
        // copy itself unchecked.
        let mut staged = super::open_locked(&dest)
            .map_err(|e| format!("could not lock {}: {e}", dest.display()))?;
        if !super::handle_is_trusted(&mut staged) {
            return Err("the staged Profile Inspector copy did not verify".to_string());
        }
        Ok((dest, staged))
    }

    /// The import-and-verify sequence, with `exe` already staged in `exe_dir`.
    fn run_in(
        exe: &Path,
        exe_dir: &Path,
        settings: &[(u32, u32)],
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<String, String> {
        import_xml(exe, &super::nip_xml(settings), "-mergeImport", cancel)?;
        // Past this point the driver profile has been written. A later failure
        // is a *verification* failure, not proof that nothing changed.
        if cancelled(cancel) {
            return Err("cancelled after the profile was written".to_string());
        }

        // 2. The silent import reports nothing, so verify through an export.
        //
        // The export lands beside the executable under a timestamped name we do
        // not choose. That used to mean guessing which file was ours among the
        // user's own exports in the app folder — and an elaborate stash-and-
        // restore dance to avoid consuming one of theirs. Running from a
        // private directory removes the problem instead of managing it: this
        // folder was created empty moments ago and nothing else can see it, so
        // whatever is here now came from the call above.
        let bytes = export_profile(exe, exe_dir, cancel)?;

        if super::export_confirms(&super::decode_export(&bytes), settings) {
            Ok(format!(
                "Verified: the driver's \"{}\" profile now carries all {} settings.",
                super::PROFILE_NAME,
                settings.len()
            ))
        } else {
            // Keep the evidence: without it a verification failure cannot be
            // debugged, because the export is deleted above. Only claim it was
            // kept if writing it actually worked.
            let kept = std::env::temp_dir().join("bdo-optimizer-verify-failed.nip");
            let where_kept = match std::fs::write(&kept, &bytes) {
                Ok(()) => format!(" (Export kept at {})", kept.display()),
                Err(e) => format!(" (The export could not be saved for inspection: {e})"),
            };
            Err(format!(
                "Import ran but the driver database does not show the expected \
                 values on the \"{}\" profile. Open NVIDIA Profile Inspector \
                 manually to check for a renamed profile.{where_kept}",
                super::PROFILE_NAME
            ))
        }
    }

    fn run_restore_in(
        exe: &Path,
        exe_dir: &Path,
        backup: &super::ProfileBackup,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<String, String> {
        // Replace-import resets only the Black Desert profile, then imports its
        // complete pre-apply snapshot. Unlike a merge, that restores settings
        // which were absent and inherited globally instead of pinning defaults.
        //
        // The payload is rendered by this app's own writer from the parsed
        // snapshot — never copied out of the file the snapshot was read from.
        // That file is user-writable and this importer runs with the
        // administrator token, so the only bytes it is ever shown are ours.
        import_xml(exe, &backup.payload(), "-replaceImport", cancel)?;
        if cancelled(cancel) {
            return Err("cancelled after the profile was restored".to_string());
        }
        let bytes = export_profile(exe, exe_dir, cancel)?;
        if super::profile_backup_matches(backup, &super::decode_export(&bytes)) {
            Ok("Verified: the complete pre-apply Black Desert profile was restored.".to_string())
        } else {
            Err("Restore ran but the exported Black Desert profile does not match the saved pre-apply state.".to_string())
        }
    }

    fn import_xml(
        exe: &Path,
        xml: &str,
        mode: &str,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<(), String> {
        // `create_dir` fails if the name already exists, so no shared,
        // predictable payload is handed to the elevated child.
        let job_dir = crate::privdir::create("bdo-optimizer-nvidia-job")?;
        let nip = job_dir.join("profile.nip");
        let import = write_payload(&nip, xml).and_then(|payload| {
            let nip_arg = nip.to_string_lossy().into_owned();
            let result = run_inspector_cancellable(exe, &[mode, "-silentImport", &nip_arg], cancel);
            drop(payload);
            result
        });
        let _ = std::fs::remove_dir_all(&job_dir);
        import
    }

    fn export_profile(
        exe: &Path,
        exe_dir: &Path,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Vec<u8>, String> {
        run_inspector_cancellable(exe, &["-exportCustomized"], cancel)?;
        let created = export_files(exe_dir);
        let export = match created.as_slice() {
            [only] => only,
            [] => return Err("Profile Inspector export produced no file".to_string()),
            many => {
                return Err(format!(
                    "Profile Inspector wrote {} exports into its private folder, so this \
                     run's export could not be identified.",
                    many.len()
                ))
            }
        };
        let bytes = std::fs::read(export)
            .map_err(|e| format!("could not read {}: {e}", export.display()))?;
        std::fs::remove_file(export)
            .map_err(|e| format!("could not remove {}: {e}", export.display()))?;
        Ok(bytes)
    }

    /// Create the import payload and return a **read** handle to hold while the
    /// child runs.
    ///
    /// The handle must be read-only. Windows grants a second open only if each
    /// side's access is permitted by the other's share mode, so retaining a
    /// *write* handle — even one sharing reads — makes the inspector's ordinary
    /// read open fail with a sharing violation. A read handle shared for reading
    /// lets the child read while still blocking any writer.
    ///
    /// Writing happens first through a `create_new` handle that shares nothing,
    /// so a pre-positioned file at this name is never followed. The reopened
    /// bytes are compared against what was written, which closes the brief
    /// close-then-reopen window: a swap in between fails the comparison instead
    /// of being imported.
    fn write_payload(nip: &Path, xml: &str) -> Result<std::fs::File, String> {
        use std::io::{Read, Write};
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x0000_0001;

        let expected = super::utf16le_bytes(xml);
        {
            let mut writer = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .share_mode(0) // exclusive while the bytes are being written
                .open(nip)
                .map_err(|e| format!("could not create {}: {e}", nip.display()))?;
            writer
                .write_all(&expected)
                .and_then(|()| writer.sync_all())
                .map_err(|e| format!("could not write {}: {e}", nip.display()))?;
        }

        let mut reader = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(nip)
            .map_err(|e| format!("could not reopen {}: {e}", nip.display()))?;
        let mut actual = Vec::with_capacity(expected.len());
        reader
            .read_to_end(&mut actual)
            .map_err(|e| format!("could not verify {}: {e}", nip.display()))?;
        if actual != expected {
            return Err(format!(
                "{} changed after it was written — refusing to import it",
                nip.display()
            ));
        }
        Ok(reader)
    }

    /// Every `CustomProfiles_*.nip` currently next to the inspector executable.
    fn export_files(dir: &Path) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("CustomProfiles_") && n.ends_with(".nip"))
            })
            .collect()
    }

    fn cancelled(flag: &std::sync::atomic::AtomicBool) -> bool {
        flag.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Does `name` name a variable the CLR reads at startup to load code chosen
    /// by whoever set it?
    ///
    /// Prefix match, ASCII-case-insensitive because Windows environment
    /// variable names are. The families, and exactly what each one covers:
    ///
    /// * `COR_` — the .NET Framework profiler triple: `COR_ENABLE_PROFILING`,
    ///   `COR_PROFILER`, `COR_PROFILER_PATH`.
    /// * `CORECLR_` — CoreCLR's separate profiler triple. `COR_` does *not*
    ///   match these: it requires an underscore in the fourth position, and
    ///   `CORECLR_PROFILER` has `E` there. The vendored inspector pins
    ///   `.NETFramework,Version=v4.8` in its `.exe.config`, so this family is
    ///   inert today; it costs nothing and survives a future re-vendoring.
    /// * `COMPlus_` and `DOTNET_` — the runtime's general configuration knobs,
    ///   including the startup hooks.
    /// * `APPDOMAIN_MANAGER_` — covers both `_ASM` and `_TYPE`, which name a
    ///   managed `AppDomainManager` subclass the runtime instantiates before
    ///   `Main` runs. Same primitive as `COR_PROFILER`, and it matches none of
    ///   the other prefixes.
    fn is_clr_loader_var(name: &str) -> bool {
        const PREFIXES: [&str; 5] = [
            "COR_",
            "CORECLR_",
            "COMPlus_",
            "DOTNET_",
            "APPDOMAIN_MANAGER_",
        ];
        PREFIXES.iter().any(|prefix| {
            name.as_bytes()
                .get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
        })
    }

    /// Spawn the inspector without a console window and wait for it to exit,
    /// killing it if `cancel` is raised.
    fn run_inspector_cancellable(
        exe: &Path,
        args: &[&str],
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<(), String> {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let mut command = std::process::Command::new(exe);
        command.args(args).creation_flags(CREATE_NO_WINDOW);
        // This step only ever runs elevated, and the environment we hand down is
        // one a medium-integrity same-user process can set — the app relies on
        // exactly that inheritance for `BDO_OPTIMIZER_ELEVATION_ORIGIN`. The
        // inspector is a .NET host, and the CLR loads the assembly these
        // variables name into its own process at startup, unregistered and
        // unsigned. Left in place they are a same-user process's route to
        // running its own code under our administrator token.
        //
        // Removing the names rather than calling `env_clear` leaves the child
        // `SystemRoot` and the rest of a working environment.
        //
        // Known cost: a machine-wide APM or EDR agent that attaches through
        // `COR_PROFILER` will not attach to this one child. An
        // administrator-set variable and an attacker-set one are
        // indistinguishable to us here, so that is inseparable from the fix.
        for (name, _) in std::env::vars_os() {
            // A name that is not valid UTF-8 cannot be one of these: every knob
            // the CLR reads is ASCII.
            if name.to_str().is_some_and(is_clr_loader_var) {
                command.env_remove(&name);
            }
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("could not start {}: {e}", exe.display()))?;

        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                // A non-zero exit means the import/export did not do what we
                // asked. Reporting it as success would let a failed run wear a
                // green check whenever the profile already matched.
                Ok(Some(status)) => {
                    return Err(format!(
                        "Profile Inspector exited with {status} (it may have been closed or \
                         refused by the driver)"
                    ))
                }
                Ok(None) if started.elapsed() > INSPECTOR_TIMEOUT => {
                    // Kill *and reap*: without the wait the child stays a zombie
                    // handle and can still be mid-write while we report failure.
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "Profile Inspector did not finish within {}s",
                        INSPECTOR_TIMEOUT.as_secs()
                    ));
                }
                Ok(None) if cancelled(cancel) => {
                    // The app is closing. Killing the child here is the whole
                    // point: leaving it running would let an elevated Profile
                    // Inspector keep writing the driver profile after the UI
                    // is gone, with nothing left to verify or clean up.
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("cancelled while Profile Inspector was running".to_string());
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("failed waiting for Profile Inspector: {e}"));
                }
            }
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;

        /// The payload handle is held across the child run, so a reader must
        /// still be able to open the file. A retained *write* handle makes the
        /// inspector's ordinary read open fail with a sharing violation and
        /// breaks the whole feature — this reproduces that without needing the
        /// driver, elevation, or a UAC prompt.
        #[test]
        fn a_reader_can_open_the_payload_while_it_is_held() {
            use std::io::Read;
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_SHARE_READ: u32 = 0x0000_0001;

            let dir = crate::privdir::create("bdo-nvidia-test").expect("private dir");
            let nip = dir.join("profile.nip");
            let settings = super::super::guide_settings(8, true);
            let held = write_payload(&nip, &super::super::nip_xml(&settings)).expect("payload");

            // Mirrors how a .NET reader opens a file: read access, shared for
            // reading only.
            let mut reader = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(&nip)
                .expect("a reader must be able to open the held payload");
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes).expect("read payload");
            assert_eq!(
                bytes,
                super::super::utf16le_bytes(&super::super::nip_xml(&settings))
            );

            // And a writer must still be locked out while we hold it.
            let writer = std::fs::OpenOptions::new().write(true).open(&nip);
            assert!(writer.is_err(), "payload must not be writable while held");

            drop(held);
            let _ = std::fs::remove_dir_all(dir);
        }

        /// Every variable that can make the elevated child load someone else's
        /// code must be recognised, and ordinary ones must survive. Pure: it
        /// reads no environment and spawns nothing.
        ///
        /// `APPDOMAIN_MANAGER_ASM` / `_TYPE` are the reason this is not just the
        /// profiler triple — they run managed code at CLR startup and match
        /// neither `COR_` nor `COMPlus_` nor `DOTNET_`.
        #[test]
        fn clr_loader_vars_are_recognised() {
            for name in [
                "COR_ENABLE_PROFILING",
                "COR_PROFILER",
                "COR_PROFILER_PATH",
                "cor_profiler_path_64",
                "CORECLR_ENABLE_PROFILING",
                "CORECLR_PROFILER",
                "coreclr_profiler_path",
                "COMPlus_ETWEnabled",
                "complus_gcserver",
                "DOTNET_STARTUP_HOOKS",
                "dotnet_startup_hooks",
                "APPDOMAIN_MANAGER_ASM",
                "APPDOMAIN_MANAGER_TYPE",
                "appdomain_manager_type",
            ] {
                assert!(is_clr_loader_var(name), "must not reach the child: {name}");
            }

            // What the child still needs, plus near-misses that must not be
            // swept up with it.
            for name in [
                "SystemRoot",
                "PATH",
                "TEMP",
                "BDO_OPTIMIZER_ELEVATION_ORIGIN",
                "CORPORATE_PROXY",
                "COR",
                "COMPlus",
                "APPDOMAIN_MANAGER",
                "DOTNETVERSION",
            ] {
                assert!(!is_clr_loader_var(name), "must be kept: {name}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_settings_follow_core_count_rule() {
        let six = guide_settings(6, false);
        assert!(six.contains(&(THREADED_OPTIMIZATION, 1)));
        let four = guide_settings(4, false);
        assert!(four.contains(&(THREADED_OPTIMIZATION, 2)));
        assert!(six.contains(&(ANSEL_ENABLE, 0)));
        assert!(six.contains(&(POWER_MANAGEMENT_MODE, 0)));
        assert_eq!(six.len(), 3);
    }

    #[test]
    fn ull_expands_to_the_nvcp_trio() {
        let with_ull = guide_settings(8, true);
        assert!(with_ull.contains(&(ULL_ENABLED, 1)));
        assert!(with_ull.contains(&(ULL_CPL_STATE, 2)));
        assert!(with_ull.contains(&(MAX_PRERENDERED_FRAMES, 1)));
        assert_eq!(with_ull.len(), 6);
    }

    /// Undo must not reset settings the app never wrote. With ULL left off —
    /// the default — a blanket restore wiped a Low Latency configuration the
    /// user had set up themselves.
    #[test]
    fn restore_covers_only_what_was_applied() {
        let applied = original_settings(&nip_xml(&default_settings()), &guide_settings(8, false));
        let restore = restore_settings(&applied);
        assert_eq!(restore.len(), 3, "{restore:?}");
        for id in [ULL_ENABLED, ULL_CPL_STATE, MAX_PRERENDERED_FRAMES] {
            assert!(
                !restore.iter().any(|(r, _)| *r == id),
                "an untouched ULL setting must not be reset: {id}"
            );
        }

        // With ULL on, all six were written, so all six come back.
        let with_ull = original_settings(&nip_xml(&default_settings()), &guide_settings(8, true));
        assert_eq!(restore_settings(&with_ull).len(), 6);
    }

    #[test]
    fn restore_preserves_custom_values_from_the_pre_apply_export() {
        let settings = guide_settings(8, false);
        let export = nip_xml(&[
            (THREADED_OPTIMIZATION, 2),
            (ANSEL_ENABLE, 1),
            (POWER_MANAGEMENT_MODE, 3),
        ]);

        assert_eq!(
            original_settings(&export, &settings),
            vec![
                (THREADED_OPTIMIZATION, 2),
                (ANSEL_ENABLE, 1),
                (POWER_MANAGEMENT_MODE, 3),
            ]
        );
    }

    #[test]
    fn full_profile_backup_preserves_presence_and_absence() {
        let export = nip_xml(&[(POWER_MANAGEMENT_MODE, 3)]);
        let present = backup_from_export(&export).expect("the export must be modelled");
        assert!(profile_backup_matches(&present, &export));
        assert!(!profile_backup_matches(
            &present,
            &nip_xml(&[(POWER_MANAGEMENT_MODE, 5)])
        ));

        let absent = backup_from_export("<ArrayOfProfile />").expect("no profile is still a state");
        assert!(profile_backup_matches(&absent, "<ArrayOfProfile />"));
        assert!(!profile_backup_matches(&absent, &export));
    }

    /// A snapshot must survive the trip through disk unchanged, including the
    /// setting ids this app has never heard of.
    ///
    /// Filtering the snapshot down to [`default_settings`] was the tempting fix
    /// and is a regression: the restore is a *replace*-import, so an id dropped
    /// here comes back inherited, silently undoing something the user set by
    /// hand in the NVIDIA control panel.
    #[test]
    fn unknown_setting_ids_round_trip_through_a_snapshot() {
        let unknown = 123_456_789;
        assert!(
            default_value(unknown).is_none(),
            "pick an id we do not know"
        );
        let export = nip_xml(&[(POWER_MANAGEMENT_MODE, 3), (unknown, 7)]);

        let backup = backup_from_export(&export).expect("the export must be modelled");
        let ProfileBackup::Snapshot(saved) = &backup else {
            panic!("a profile was exported, so a snapshot must have been taken");
        };
        assert!(saved.settings.contains(&(unknown, 7)));

        // Through `stored()` — the bytes that hit disk — and back again.
        let reread = parse_snapshot_document(&backup.stored()).expect("the snapshot must reread");
        assert_eq!(&reread, saved);
        assert!(backup
            .payload()
            .contains("<SettingID>123456789</SettingID>"));
        assert!(profile_backup_matches(&backup, &export));
    }

    /// A driver export that binds no executable must round-trip as binding no
    /// executable — and must not stop the next apply.
    ///
    /// Substituting a default name when the list is empty made the writer and
    /// the parser disagree, so a real export failed the check that follows the
    /// save, aborted the apply, and left the file behind — after which
    /// `has_restore_record` blocked every apply that came later too.
    #[test]
    fn an_empty_executable_list_round_trips_and_does_not_wedge() {
        for empty in ["<Executeables />", "<Executeables></Executeables>"] {
            let export = nip_xml(&[(ANSEL_ENABLE, 1)]).replace(
                "<Executeables>\r\n      <string>blackdesert64.exe</string>\r\n    </Executeables>",
                empty,
            );
            let backup = backup_from_export(&export).expect("an empty list is still a list");
            let ProfileBackup::Snapshot(saved) = &backup else {
                panic!("a profile was exported, so a snapshot must have been taken");
            };
            assert!(saved.executables.is_empty(), "{empty}: {saved:?}");

            // This is the check `record_applied` runs after saving. It must pass
            // on the app's own output, or the apply is refused for good.
            let reread = parse_snapshot_document(&backup.stored())
                .unwrap_or_else(|| panic!("{empty}: the saved snapshot must reread"));
            assert_eq!(&reread, saved);
            assert!(backup.payload().contains("<Executeables />"));
            assert!(profile_backup_matches(&backup, &export));
        }
    }

    /// `<Profile >` and `<ns:Profile>` are ordinary XML that any real importer
    /// reads as a profile, and the literal `find("<Profile>")` this replaced saw
    /// neither — so a second profile written either way rode into the elevated
    /// replace-import beside the one that had been checked.
    #[test]
    fn a_profile_start_tag_with_a_space_is_seen() {
        let ours = nip_xml(&[(ANSEL_ENABLE, 1)]);
        assert_eq!(profile_element_count(&ours), 1);
        assert!(parse_snapshot_document(&ours).is_some());

        for smuggled in [
            "  <Profile >\r\n    <ProfileName>Elsewhere</ProfileName>\r\n  </Profile>\r\n",
            "  <ns:Profile>\r\n    <ProfileName>Elsewhere</ProfileName>\r\n  </ns:Profile>\r\n",
            "  <Profile/>\r\n",
        ] {
            let two = ours.replace("</ArrayOfProfile>", &format!("{smuggled}</ArrayOfProfile>"));
            assert_eq!(profile_element_count(&two), 2, "{smuggled}");
            assert!(
                parse_snapshot_document(&two).is_none(),
                "a second profile must not be imported: {smuggled}"
            );
        }
    }

    /// Nothing an attacker puts in the file may reach the importer. Each case
    /// below is rejected outright; the ones that are merely *odd* rather than
    /// hostile are re-printed from the model, so their bytes do not survive
    /// either.
    #[test]
    fn a_tampered_snapshot_never_reaches_the_importer() {
        let good = nip_xml(&[(ANSEL_ENABLE, 1)]);
        for tampered in [
            // A value that is not a number at all.
            good.replace("<SettingValue>1</SettingValue>", "<SettingValue>x</SettingValue>"),
            // A value that does not fit the dword the driver stores.
            good.replace(
                "<SettingValue>1</SettingValue>",
                "<SettingValue>99999999999</SettingValue>",
            ),
            // A type this app cannot re-print, so cannot vouch for.
            good.replace("<ValueType>Dword</ValueType>", "<ValueType>Binary</ValueType>"),
            // An executable naming a path rather than a bare file name.
            good.replace("blackdesert64.exe", "..\\..\\Windows\\System32\\cmd.exe"),
            // An element the parser does not know, smuggled into the profile.
            good.replace("<Settings>", "<Unknown>x</Unknown>\r\n    <Settings>"),
            // Markup hidden where a parser that only string-matches will not
            // look at it.
            good.replace(
                "<SettingNameInfo />",
                "<SettingNameInfo><evil>x</evil></SettingNameInfo>",
            ),
            // A profile that is not the game's.
            good.replace(PROFILE_NAME, "Some Other Game"),
            // Two entries for one id: there is no single value to restore to.
            good.replace(
                "    </Settings>",
                "      <ProfileSetting>\r\n        <SettingNameInfo />\r\n        \
                 <SettingID>276158834</SettingID>\r\n        <SettingValue>0</SettingValue>\r\n     \
                    <ValueType>Dword</ValueType>\r\n      </ProfileSetting>\r\n    </Settings>",
            ),
        ] {
            assert!(
                parse_snapshot_document(&tampered).is_none(),
                "must not be imported: {tampered}"
            );
        }

        // A hex literal is well-formed, so it is accepted — and re-printed as
        // the decimal the writer emits, which is the point: the file's own
        // characters do not travel.
        let hex = good.replace(
            "<SettingValue>1</SettingValue>",
            "<SettingValue>0x0A</SettingValue>",
        );
        let parsed = parse_snapshot_document(&hex).expect("a hex literal is well-formed");
        assert_eq!(parsed.settings, vec![(ANSEL_ENABLE, 10)]);
        assert!(profile_nip_xml(&parsed).contains("<SettingValue>10</SettingValue>"));

        // Anything parked *outside* the profile needs no rejecting: the payload
        // is rendered from the model, so a prolog, a DOCTYPE with an entity, or
        // a comment carrying a second profile has nothing to attach itself to
        // and simply is not carried. Rejecting it instead would only hand a
        // planted file one more way to fail a restore the user asked for.
        let noisy = good.replace(
            "<ArrayOfProfile>",
            "<!DOCTYPE ArrayOfProfile [<!ENTITY x \"y\">]>\r\n\
             <ArrayOfProfile>\r\n  <!-- <Profile> --><![CDATA[x]]>",
        );
        let payload = profile_nip_xml(
            &parse_snapshot_document(&noisy).expect("junk outside the profile is discarded"),
        );
        assert!(!payload.contains("DOCTYPE"), "{payload}");
        assert!(!payload.contains("ENTITY"), "{payload}");
        assert!(!payload.contains("<!--"), "{payload}");
        assert!(!payload.contains("CDATA"), "{payload}");
    }

    /// The shape Profile Inspector really writes, down to the trailing empty
    /// element that used to make every customized profile unmodellable.
    #[test]
    fn a_real_export_is_saved_as_a_snapshot() {
        let export = nip_xml(&[(ANSEL_ENABLE, 1)]).replace(
            "    </Settings>",
            "    </Settings>\r\n    <ExecutableFindFiles />",
        );
        assert!(matches!(
            backup_from_export(&export),
            Some(ProfileBackup::Snapshot(_))
        ));
        let filled = export.replace(
            "<ExecutableFindFiles />",
            "<ExecutableFindFiles><string>x.dll</string></ExecutableFindFiles>",
        );
        assert!(backup_from_export(&filled).is_none());
    }

    /// A file that cannot be modelled is *not* a saved undo record, and must not
    /// be reported as one — the caller falls back to the recorded ids rather
    /// than importing what it could not check.
    #[test]
    fn an_unmodellable_export_saves_no_snapshot() {
        let export = nip_xml(&[(ANSEL_ENABLE, 1)]).replace(
            "<ValueType>Dword</ValueType>",
            "<ValueType>Binary</ValueType>",
        );
        assert!(black_desert_profile_block(&export).is_some());
        assert!(backup_from_export(&export).is_none());
    }

    /// The writer's output is the parser's input on every apply, so the two have
    /// to agree in both directions for every shape the model can hold.
    #[test]
    fn every_snapshot_shape_survives_the_writer_and_the_parser() {
        for profile in [
            ProfileSnapshot {
                executables: Vec::new(),
                settings: Vec::new(),
            },
            ProfileSnapshot {
                executables: vec![DEFAULT_EXECUTABLE.to_string()],
                settings: Vec::new(),
            },
            ProfileSnapshot {
                executables: vec![
                    "blackdesert64.exe".to_string(),
                    "BlackDesert32.exe".to_string(),
                ],
                settings: vec![(ANSEL_ENABLE, 1), (4_294_967_295, 4_294_967_295)],
            },
        ] {
            let parsed = parse_snapshot_document(&profile_nip_xml(&profile))
                .unwrap_or_else(|| panic!("must reread: {profile:?}"));
            assert_eq!(parsed, profile);
            assert!(snapshots_agree(&parsed, &profile));
        }
    }

    #[test]
    fn applied_record_rejects_unknown_and_duplicate_ids() {
        let known = THREADED_OPTIMIZATION;
        assert_eq!(
            parse_applied_record(&format!("999=1\n{known}=2\n{known}=9\nbad")),
            vec![(known, 2)]
        );
    }

    /// No record means no evidence this app ever wrote the profile. Assuming
    /// the usual three would let Restore reset a Black Desert profile the user
    /// configured entirely themselves.
    #[test]
    fn restore_without_a_record_touches_nothing() {
        assert!(restore_settings(&[]).is_empty());
    }

    #[test]
    fn restore_covers_every_touchable_setting() {
        let touchable: Vec<u32> = guide_settings(8, true).iter().map(|s| s.0).collect();
        let defaults = default_settings();
        for id in touchable {
            assert!(
                defaults.iter().any(|d| d.0 == id),
                "missing default for {id}"
            );
        }
    }

    #[test]
    fn nip_xml_lists_profile_exe_and_settings() {
        let settings = guide_settings(8, true);
        let xml = nip_xml(&settings);
        assert!(xml.contains("<ProfileName>Black Desert</ProfileName>"));
        assert!(xml.contains("<string>blackdesert64.exe</string>"));
        for (id, value) in &settings {
            assert!(xml.contains(&format!("<SettingID>{id}</SettingID>")));
            assert!(xml.contains(&format!("<SettingValue>{value}</SettingValue>")));
        }
    }

    #[test]
    fn utf16_round_trip_keeps_content_and_bom() {
        let xml = nip_xml(&guide_settings(8, false));
        let bytes = utf16le_bytes(&xml);
        assert_eq!(&bytes[..2], &[0xFF, 0xFE]);
        assert_eq!(decode_export(&bytes), xml);
    }

    #[test]
    fn decode_export_handles_utf8_despite_utf16_declaration() {
        // The real exporter writes UTF-8 bytes under a `utf-16` declaration.
        let xml = nip_xml(&guide_settings(8, false));
        assert_eq!(decode_export(xml.as_bytes()), xml);
        // And BOM-prefixed UTF-8 too.
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice(xml.as_bytes());
        assert_eq!(decode_export(&bom), xml);
    }

    #[test]
    fn export_confirms_accepts_matching_and_rejects_wrong_values() {
        let settings = guide_settings(8, true);
        // Our own .nip has the same XML shape an export does.
        let export = nip_xml(&settings);
        assert!(export_confirms(&export, &settings));

        // A single changed value must fail verification.
        let mut wrong = settings.clone();
        wrong[0].1 = 99;
        assert!(!export_confirms(&export, &wrong));

        // A different profile entirely must fail too.
        assert!(!export_confirms(
            "<ArrayOfProfile></ArrayOfProfile>",
            &settings
        ));
    }

    #[test]
    fn exe_dir_copy_is_first_candidate() {
        let cands = candidate_paths(Some(Path::new("/opt/bdo")));
        assert_eq!(cands[0], PathBuf::from("/opt/bdo").join(INSPECTOR_EXE));
    }

    /// Full pipeline against the real driver database: restore a legacy default set, verify,
    /// then re-apply the guide profile (with ULL) and verify again. Both legs
    /// really change driver values, so this proves imports write — and it ends
    /// on the guide configuration. Requires an NVIDIA GPU and elevation:
    /// `cargo test -p bdo-optimizer e2e_roundtrip -- --ignored --nocapture`
    #[cfg(windows)]
    #[test]
    #[ignore = "writes the real NVIDIA driver profile"]
    fn e2e_roundtrip_restore_then_apply() {
        let exe = resolve().expect("bundled inspector not found");
        for (settings, label) in [
            (default_settings(), "restore"),
            (guide_settings(8, true), "apply"),
        ] {
            let job = worker::start(exe.clone(), settings, label);
            let result = job
                .rx
                .recv_timeout(std::time::Duration::from_secs(240))
                .expect("worker did not finish");
            assert!(result.result.is_ok(), "{label}: {:?}", result.result);
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn bundled_inspector_hash_matches_pin() {
        let bundled = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../vendor/nvidiaProfileInspector")
            .join(INSPECTOR_EXE);
        assert!(is_trusted_inspector(&bundled));
    }
}
