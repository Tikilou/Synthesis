// SPDX-License-Identifier: AGPL-3.0-only
//! Durable publication of one native result and its matching legacy entry.
//! This is the transaction layer, not the producer of native song identities.
//! A single sibling journal is shared by all three legacy score histories.
use super::*;
use crate::native_score_result::{self, StoredScore};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

const LEGACY_LIMIT: u64 = 8 * 1024 * 1024;
const XML_LIMIT: u64 = 64 * 1024 * 1024;
const MAGIC: &[u8; 8] = b"OSPAIR1\n";
const HEADER: usize = 8 + 1 + 1 + 32 + 4 + 8;
const LIMIT: u64 = XML_LIMIT + (MAX_INTENT_PAYLOAD + INTENT_HEADER + 16 + HEADER + 32) as u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Legacy {
    Melody,
    Hand,
    Rhythm,
}
impl Legacy {
    fn filename(self) -> &'static str {
        match self {
            Self::Melody => "scores.tsv",
            Self::Hand => "hand_scores.tsv",
            Self::Rhythm => "rhythm.tsv",
        }
    }
    fn byte(self) -> u8 {
        match self {
            Self::Melody => 0,
            Self::Hand => 1,
            Self::Rhythm => 2,
        }
    }
    fn decode(n: u8) -> io::Result<Self> {
        match n {
            0 => Ok(Self::Melody),
            1 => Ok(Self::Hand),
            2 => Ok(Self::Rhythm),
            _ => Err(fault("unknown target")),
        }
    }
    fn valid_line(self, line: &str) -> bool {
        let body = line.strip_suffix('\n').unwrap_or("");
        !body.contains(['\n', '\r', '\0'])
            && match self {
                Self::Melody => crate::history::ResultEntry::decode(body).is_some_and(|r| {
                    r.version == crate::history::Version::V2 && (r.good != 0 || r.errors != 0)
                }),
                Self::Hand => crate::hand_history::Entry::decode(body)
                    .is_some_and(|r| r.good != 0 || r.errors != 0),
                Self::Rhythm => {
                    crate::rhythm_history::Entry::parse(body).is_some_and(|r| r.stats.evaluated())
                }
            }
    }
    /// Only compare fields with the same producer semantics. The legacy
    /// error count includes missed expected notes; native wrong is strays.
    fn matches_score(self, line: &str, score: &StoredScore) -> bool {
        use crate::hand_history::Mode;
        let Some(body) = line.strip_suffix('\n') else {
            return false;
        };
        let (Ok(attempts), Ok(hits), Ok(wrong)) = (
            u32::try_from(score.attempts),
            u32::try_from(score.hits),
            u32::try_from(score.wrong),
        ) else {
            return false;
        };
        let Some(missed) = attempts.checked_sub(hits) else {
            return false;
        };
        let Some(errors) = wrong.checked_add(missed) else {
            return false;
        };
        let identity = |profile: &str, unix: u64| {
            profile == score.user
                && i64::try_from(unix)
                    .ok()
                    .and_then(native_score_result::format_utc)
                    .as_deref()
                    == Some(score.date_time.as_str())
        };
        match self {
            Self::Melody => crate::history::ResultEntry::decode(body).is_some_and(|r| {
                score.practice
                    && !score.recital
                    && r.hold_correct == 0
                    && r.hold_errors == 0
                    && r.good == hits
                    && r.errors == errors
                    && identity(&r.profile, r.at_unix)
            }),
            Self::Rhythm => crate::rhythm_history::Entry::parse(body).is_some_and(|r| {
                !score.practice
                    && !score.recital
                    && r.completed
                    && r.stats.hits() == hits
                    && r.stats.missed == missed
                    && r.stats.wrong == wrong
                    && r.stats.total() == attempts
                    && identity(&r.profile, r.timestamp)
            }),
            Self::Hand => crate::hand_history::Entry::decode(body).is_some_and(|r| {
                let mode = match r.mode {
                    Mode::Melody => {
                        score.practice
                            && !score.recital
                            && r.holds.is_none()
                            && hits.checked_add(errors) == Some(r.total)
                    }
                    Mode::Rhythm => {
                        !score.practice
                            && !score.recital
                            && r.completed
                            && r.holds.is_none()
                            && r.total == attempts
                    }
                    Mode::Recital => {
                        !score.practice
                            && score.recital
                            && r.completed
                            && r.holds.is_none()
                            && r.total == attempts
                    }
                };
                mode && r.good == hits && r.errors == errors && identity(&r.profile, r.at_unix)
            }),
        }
    }
}
fn fault(message: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("Transaction de score native : {message}"))
}
/// Fixed-width little-endian field at byte offset at; a short buffer is a corrupt record.
fn le_u32(bytes: &[u8], at: usize) -> io::Result<u32> {
    bytes
        .get(at..at + 4)
        .and_then(|field| field.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| fault("truncated 32-bit field"))
}
fn le_u64(bytes: &[u8], at: usize) -> io::Result<u64> {
    bytes
        .get(at..at + 8)
        .and_then(|field| field.try_into().ok())
        .map(u64::from_le_bytes)
        .ok_or_else(|| fault("truncated 64-bit field"))
}
fn hash(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}
fn xml_path(dir: &Path) -> PathBuf {
    dir.join("scores.xml")
}
fn journal_path(dir: &Path) -> PathBuf {
    dir.join("scores.xml.pair-intent")
}

fn optional_bytes(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    match read_regular_bytes_nofollow(path, limit) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
fn checked_xml(bytes: &[u8]) -> io::Result<std::collections::BTreeMap<String, Vec<StoredScore>>> {
    native_score_result::parse(std::str::from_utf8(bytes).map_err(fault)?).map_err(fault)
}
fn xml_before(current: Option<&[u8]>, present: bool, digest: &[u8]) -> bool {
    match current {
        Some(b) => present && hash(b) == digest,
        None => !present,
    }
}
struct Plan<'a> {
    target: Legacy,
    present: bool,
    before: &'a [u8],
    append: &'a [u8],
    after: &'a [u8],
}
fn decode(bytes: &[u8]) -> io::Result<Plan<'_>> {
    if bytes.len() < HEADER + INTENT_HEADER + 17 + 32
        || bytes.len() as u64 > LIMIT
        || !bytes.starts_with(MAGIC)
        || hash(&bytes[..bytes.len() - 32]) != bytes[bytes.len() - 32..]
    {
        return Err(fault("invalid or damaged pair journal"));
    }
    let target = Legacy::decode(bytes[8])?;
    let present = match bytes[9] {
        0 => false,
        1 => true,
        _ => return Err(fault("invalid XML flag")),
    };
    let n = le_u32(bytes, 42)? as usize;
    let m = usize::try_from(le_u64(bytes, 46)?).map_err(fault)?;
    if !(INTENT_HEADER + 17..=INTENT_HEADER + MAX_INTENT_PAYLOAD + 16).contains(&n)
        || m as u64 > XML_LIMIT
        || HEADER
            .checked_add(n)
            .and_then(|v| v.checked_add(m))
            .and_then(|v| v.checked_add(32))
            != Some(bytes.len())
    {
        return Err(fault("invalid journal lengths"));
    }
    let append = &bytes[HEADER..HEADER + n];
    if !append.starts_with(INTENT_MAGIC) || md5::compute(&append[..n - 16]).0 != append[n - 16..] {
        return Err(fault("invalid legacy intent"));
    }
    let payload = &append[INTENT_HEADER..n - 16];
    let text = std::str::from_utf8(payload).map_err(fault)?;
    if !target.valid_line(text.strip_prefix('\n').unwrap_or(text)) {
        return Err(fault("invalid legacy record"));
    }
    let after = &bytes[HEADER + n..HEADER + n + m];
    checked_xml(after)?;
    Ok(Plan {
        target,
        present,
        before: &bytes[10..42],
        append,
        after,
    })
}
fn encode(target: Legacy, before: Option<&[u8]>, append: &[u8], after: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(HEADER + append.len() + after.len() + 32);
    b.extend_from_slice(MAGIC);
    b.push(target.byte());
    b.push(u8::from(before.is_some()));
    b.extend_from_slice(&before.map_or([0; 32], hash));
    b.extend_from_slice(&(append.len() as u32).to_le_bytes());
    b.extend_from_slice(&(after.len() as u64).to_le_bytes());
    b.extend_from_slice(append);
    b.extend_from_slice(after);
    let digest = hash(&b);
    b.extend_from_slice(&digest);
    b
}
fn receipt(path: &Path, plan: &Plan<'_>) -> AppendReceipt {
    AppendReceipt {
        journal: intent_path(path),
        intent: plan.append.to_vec(),
    }
}
fn replace_xml(path: &Path, plan: &Plan<'_>) -> io::Result<()> {
    let current = optional_bytes(path, XML_LIMIT)?;
    if current.as_deref() == Some(plan.after) {
        File::open(path)?.sync_all()?;
        return sync_parent(path);
    }
    if !xml_before(current.as_deref(), plan.present, plan.before) {
        return Err(fault("XML changed; journal preserved"));
    }
    let dir = path.parent().unwrap_or(Path::new("."));
    let stage = PublicationStage::create(dir)?;
    let temp = stage.path.join("payload");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    file.write_all(plan.after)?;
    file.sync_all()?;
    if optional_bytes(path, XML_LIMIT)? != current {
        return Err(fault("XML changed during publication"));
    }
    if current.is_some() {
        fs::rename(&temp, path)?;
    } else {
        publish_noreplace(&temp, path, |a, b| fs::hard_link(a, b))?;
    }
    sync_parent(path)
}
/// Both histories and XML use the same pair lock, acquired before the
/// per-history lock. Ordinary legacy appends recover this journal first.
fn finish(
    dir: &Path,
    bytes: &[u8],
    mut checkpoint: impl FnMut(u8) -> io::Result<()>,
) -> io::Result<()> {
    let plan = decode(bytes)?;
    let legacy = dir.join(plan.target.filename());
    let xml = xml_path(dir);
    let _guard = lock(&legacy)?;
    let current = optional_bytes(&xml, XML_LIMIT)?;
    if current.as_deref() != Some(plan.after)
        && !xml_before(current.as_deref(), plan.present, plan.before)
    {
        return Err(fault("XML changed; journal preserved"));
    }
    recover_locked(&legacy, LEGACY_LIMIT)?;
    let mut file = open_history(&legacy, false)?;
    let (stamp, prefix) = history_bytes(&mut file, &legacy, LEGACY_LIMIT)?;
    let r = receipt(&legacy, &plan);
    if verify_receipt(stamp, &prefix, &r).is_err() {
        // The planned append has not started. No foreign suffix or replacement
        // inode may be mistaken for our transaction.
        let expected_offset = le_u64(plan.append, 24)?;
        if stamp.dev != le_u64(plan.append, 8)?
            || stamp.ino != le_u64(plan.append, 16)?
            || prefix.len() as u64 != expected_offset
            || md5::compute(&prefix).0 != plan.append[32..48]
        {
            return Err(fault("legacy prefix changed; journal preserved"));
        }
        durable_append_locked(
            &legacy,
            &mut file,
            &prefix,
            &plan.append[INTENT_HEADER..plan.append.len() - 16],
            LEGACY_LIMIT,
        )?;
    }
    let (stamp, actual) = history_bytes(&mut file, &legacy, LEGACY_LIMIT)?;
    verify_receipt(stamp, &actual, &r)?;
    file.sync_all()?;
    sync_parent(&legacy)?;
    checkpoint(1)?;
    replace_xml(&xml, &plan)?;
    checkpoint(2)?;
    let journal = journal_path(dir);
    if optional_bytes(&journal, LIMIT)?.as_deref() != Some(bytes) {
        return Err(fault("journal changed"));
    }
    fs::remove_file(&journal)?;
    // If unlink is not durable, reappearance of this journal is safe: both
    // exact outputs have already been committed, and replay is idempotent.
    sync_parent(&journal)
}
fn recover_pair_under_lock(dir: &Path) -> io::Result<()> {
    if let Some(bytes) = optional_bytes(&journal_path(dir), LIMIT)? {
        sync_parent(&journal_path(dir))?;
        finish(dir, &bytes, |_| Ok(()))?;
    }
    Ok(())
}

// Each play has a private, independently durable queue directory. The
// directory inode is locked for the lifetime of the live Publication;
// recovery never steals a live writer. A plan is durable before the
// shared journal is published, so an orphan can distinguish an unstarted
// append from a completed append without comparing score values.
const QUEUE_PREFIX: &str = ".osyn-score-pending-v1-";
const QUEUE_MAGIC: &[u8; 9] = b"OSQUEUE1\n";
const QUEUE_LIMIT: u64 = 256 * 1024;
struct Queue {
    path: PathBuf,
    _guard: HistoryLock,
}
impl Queue {
    fn acquire(path: PathBuf) -> io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let file = open_stage_directory(&path, true)?;
        let meta = file.metadata()?;
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o7777 != 0o700 {
            return Err(fault("foreign queue directory"));
        }
        if !try_stage_lock(&file) {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "score queue locked",
            ));
        }
        Ok(Self {
            path,
            _guard: HistoryLock(file),
        })
    }
    fn create(dir: &Path) -> io::Result<Self> {
        Self::acquire(create_stage_path(dir, QUEUE_PREFIX)?)
    }
    fn pinned(&self, name: &str) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self._guard.0.as_raw_fd())).join(name)
    }
    fn durable(&self, name: &str, bytes: &[u8], limit: u64) -> io::Result<()> {
        if bytes.len() as u64 > limit {
            return Err(fault("queue limit"));
        }
        let path = self.pinned(name);
        match optional_bytes(&path, limit)? {
            Some(existing) if existing == bytes => {}
            Some(_) => return Err(fault("queue record changed")),
            None => publish_intent(&path, bytes)?,
        }
        self._guard.0.sync_all()?;
        sync_parent(&self.path)
    }
    fn cleanup(&self) -> io::Result<()> {
        // Remove and sync the replay trigger BEFORE removing its plan.
        // Otherwise a crash could make a completed score look unplanned.
        let record = self.pinned("record");
        match fs::remove_file(&record) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        self._guard.0.sync_all()?;
        // The transaction is now acknowledged durably. Remaining files
        // are inert debris; do not delete unrecognized children.
        let _ = fs::remove_file(self.pinned("plan"));
        use std::os::unix::fs::MetadataExt;
        if let (Ok(actual), Ok(owned)) =
            (fs::symlink_metadata(&self.path), self._guard.0.metadata())
            && (actual.dev(), actual.ino()) == (owned.dev(), owned.ino())
        {
            let _ = fs::remove_dir(&self.path);
            let _ = sync_parent(&self.path);
        }
        Ok(())
    }
}
fn queue_record(target: Legacy, line: &str, key: &str, score: &StoredScore) -> io::Result<Vec<u8>> {
    let xml = native_score_result::append_xml(None, key, score).map_err(fault)?;
    let mut out = Vec::new();
    out.extend_from_slice(QUEUE_MAGIC);
    out.push(target.byte());
    out.extend_from_slice(&(line.len() as u32).to_le_bytes());
    out.extend_from_slice(line.as_bytes());
    out.extend_from_slice(xml.as_bytes());
    out.extend_from_slice(&hash(&out));
    Ok(out)
}
fn decode_queue(bytes: &[u8]) -> io::Result<Publication> {
    const START: usize = 14;
    if bytes.len() < START + 33
        || bytes.len() as u64 > QUEUE_LIMIT
        || !bytes.starts_with(QUEUE_MAGIC)
        || hash(&bytes[..bytes.len() - 32]) != bytes[bytes.len() - 32..]
    {
        return Err(fault("invalid queued score"));
    }
    let target = Legacy::decode(bytes[9])?;
    let end = START + le_u32(bytes, 10)? as usize;
    if end >= bytes.len() - 32 {
        return Err(fault("invalid queue lengths"));
    }
    let line = std::str::from_utf8(&bytes[START..end]).map_err(fault)?;
    let mut records = checked_xml(&bytes[end..bytes.len() - 32])?;
    if records.len() != 1 {
        return Err(fault("invalid queue key count"));
    }
    let Some((key, mut scores)) = records.pop_first() else {
        return Err(fault("invalid queue key count"));
    };
    if scores.len() != 1 {
        return Err(fault("invalid queued result count"));
    }
    let Some(score) = scores.pop() else {
        return Err(fault("invalid queued result count"));
    };
    // OSQUEUE1 predates semantic pair validation. Recover authenticated
    // existing records without imposing new producer rules retroactively.
    Publication::from_record(target, line.to_owned(), key, score)
}
// Caller holds the shared XML gate. The exact plan is already durable.
fn validate_queue_plan(publication: &Publication, bytes: &[u8]) -> io::Result<()> {
    let plan = decode(bytes)?;
    let payload = &plan.append[INTENT_HEADER..plan.append.len() - 16];
    if plan.target != publication.target
        || payload.strip_prefix(b"\n").unwrap_or(payload) != publication.line.as_bytes()
        || checked_xml(plan.after)?
            .get(&publication.key)
            .and_then(|v| v.last())
            != Some(&publication.score)
    {
        return Err(fault("queued plan does not match result"));
    }
    Ok(())
}
fn replay_plan(
    dir: &Path,
    bytes: &[u8],
    mut checkpoint: impl FnMut(u8) -> io::Result<()>,
) -> io::Result<()> {
    let xml = xml_path(dir);
    let journal = journal_path(dir);
    if optional_bytes(&journal, LIMIT)?.as_deref() == Some(bytes) {
        sync_parent(&journal)?;
        finish(dir, bytes, &mut checkpoint)?;
    } else {
        recover_pair_under_lock(dir)?;
        let plan = decode(bytes)?;
        let legacy = dir.join(plan.target.filename());
        let current = optional_bytes(&xml, XML_LIMIT)?;
        let completed = {
            let _legacy = lock(&legacy)?;
            recover_locked(&legacy, LEGACY_LIMIT)?;
            let mut file = open_history(&legacy, false)?;
            let (stamp, data) = history_bytes(&mut file, &legacy, LEGACY_LIMIT)?;
            if verify_receipt(stamp, &data, &receipt(&legacy, &plan)).is_ok() {
                let expected = checked_xml(plan.after)?;
                let actual = checked_xml(current.as_deref().ok_or_else(|| fault("XML missing"))?)?;
                if !expected
                    .iter()
                    .all(|(k, v)| actual.get(k).is_some_and(|a| a.starts_with(v)))
                {
                    return Err(fault("committed XML prefix not found"));
                }
                file.sync_all()?;
                sync_parent(&legacy)?;
                File::open(&xml)?.sync_all()?;
                sync_parent(&xml)?;
                true
            } else {
                let offset = le_u64(plan.append, 24)?;
                if stamp.dev != le_u64(plan.append, 8)?
                    || stamp.ino != le_u64(plan.append, 16)?
                    || data.len() as u64 != offset
                    || md5::compute(&data).0 != plan.append[32..48]
                    || !xml_before(current.as_deref(), plan.present, plan.before)
                {
                    return Err(fault("queued plan no longer matches pre-state"));
                }
                false
            }
        };
        if !completed {
            publish_intent(&journal, bytes)?;
            checkpoint(0)?;
            finish(dir, bytes, &mut checkpoint)?;
        }
    }
    Ok(())
}

// Legacy-only results use the same locked private queue directories but
// a distinct authenticated record. The durable plan is an exact OSINTENT
// append, not an XML pair. Both kinds are recovered under the same gate.
const LEGACY_QUEUE_MAGIC: &[u8; 10] = b"OSLEGACY1\n";
const LEGACY_PLAN_LIMIT: u64 = (INTENT_HEADER + MAX_INTENT_PAYLOAD + 16) as u64;
fn legacy_record(target: Legacy, line: &str) -> io::Result<Vec<u8>> {
    if !target.valid_line(line) || line.len() > 64 * 1024 {
        return Err(fault("invalid legacy queue record"));
    }
    let mut bytes = Vec::new();
    bytes.extend_from_slice(LEGACY_QUEUE_MAGIC);
    bytes.push(target.byte());
    bytes.extend_from_slice(&(line.len() as u32).to_le_bytes());
    bytes.extend_from_slice(line.as_bytes());
    bytes.extend_from_slice(&hash(&bytes));
    Ok(bytes)
}
fn decode_legacy_record(bytes: &[u8]) -> io::Result<(Legacy, String)> {
    const START: usize = 15;
    if bytes.len() < START + 33
        || bytes.len() as u64 > QUEUE_LIMIT
        || !bytes.starts_with(LEGACY_QUEUE_MAGIC)
        || hash(&bytes[..bytes.len() - 32]) != bytes[bytes.len() - 32..]
    {
        return Err(fault("invalid legacy queue"));
    }
    let target = Legacy::decode(bytes[10])?;
    let size = le_u32(bytes, 11)? as usize;
    if size > 64 * 1024 || START + size + 32 != bytes.len() {
        return Err(fault("invalid legacy queue length"));
    }
    let line = std::str::from_utf8(&bytes[START..START + size]).map_err(fault)?;
    if !target.valid_line(line) {
        return Err(fault("invalid queued legacy line"));
    }
    Ok((target, line.to_owned()))
}
fn validate_legacy_plan(line: &str, plan: &[u8]) -> io::Result<()> {
    if plan.len() < INTENT_HEADER + 17
        || plan.len() as u64 > LEGACY_PLAN_LIMIT
        || !plan.starts_with(INTENT_MAGIC)
        || md5::compute(&plan[..plan.len() - 16]).0 != plan[plan.len() - 16..]
    {
        return Err(fault("invalid legacy append plan"));
    }
    let payload = &plan[INTENT_HEADER..plan.len() - 16];
    if payload.strip_prefix(b"\n").unwrap_or(payload) != line.as_bytes() {
        return Err(fault("legacy plan differs from record"));
    }
    Ok(())
}
/// Called only under the shared gate; all writers recover prepared plans
/// before another append. Verify exact inode/offset/prefix and payload,
/// never infer identity from equal score values.
fn replay_legacy_plan(dir: &Path, target: Legacy, line: &str, plan: &[u8]) -> io::Result<()> {
    validate_legacy_plan(line, plan)?;
    let path = dir.join(target.filename());
    let _lock = lock(&path)?;
    recover_locked(&path, LEGACY_LIMIT)?;
    let mut file = open_history(&path, false)?;
    let (stamp, prefix) = history_bytes(&mut file, &path, LEGACY_LIMIT)?;
    let receipt = AppendReceipt {
        journal: intent_path(&path),
        intent: plan.to_vec(),
    };
    if verify_receipt(stamp, &prefix, &receipt).is_err() {
        let payload = &plan[INTENT_HEADER..plan.len() - 16];
        if encode_intent(stamp, &prefix, payload)? != plan {
            return Err(fault("queued legacy prefix changed; record preserved"));
        }
        durable_append_locked(&path, &mut file, &prefix, payload, LEGACY_LIMIT)?;
    }
    let (stamp, actual) = history_bytes(&mut file, &path, LEGACY_LIMIT)?;
    verify_receipt(stamp, &actual, &receipt)?;
    file.sync_all()?;
    sync_parent(&path)
}
pub(crate) struct LegacyPublication {
    target: Legacy,
    line: String,
    queue: Option<Queue>,
    bound_directory: Option<PathBuf>,
    planned: Option<Vec<u8>>,
    done: bool,
}
impl LegacyPublication {
    pub(crate) fn new(target: Legacy, line: String) -> io::Result<Self> {
        legacy_record(target, &line)?;
        Ok(Self {
            target,
            line,
            queue: None,
            bound_directory: None,
            planned: None,
            done: false,
        })
    }
    fn prepare(&mut self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let directory = fs::canonicalize(dir)?;
        if self
            .bound_directory
            .as_ref()
            .is_some_and(|p| p != &directory)
        {
            return Err(fault("legacy receipt belongs to another directory"));
        }
        self.bound_directory = Some(directory);
        if self.done {
            return Ok(());
        }
        let queue = match &self.queue {
            Some(queue) => queue,
            None => self.queue.insert(Queue::create(dir)?),
        };
        let record = legacy_record(self.target, &self.line)?;
        queue.durable("record", &record, QUEUE_LIMIT)
    }
    fn commit_locked(
        &mut self,
        dir: &Path,
        mut checkpoint: impl FnMut(u8) -> io::Result<()>,
    ) -> io::Result<()> {
        if self.done {
            return Ok(());
        }
        let queue = self
            .queue
            .as_ref()
            .ok_or_else(|| fault("legacy queue missing"))?;
        if self.planned.is_none() {
            self.planned = optional_bytes(&queue.pinned("plan"), LEGACY_PLAN_LIMIT)?;
        }
        if self.planned.is_none() {
            let path = dir.join(self.target.filename());
            let _lock = lock(&path)?;
            recover_locked(&path, LEGACY_LIMIT)?;
            let mut file = open_history(&path, true)?;
            let (stamp, prefix) = history_bytes(&mut file, &path, LEGACY_LIMIT)?;
            let mut payload = Vec::new();
            if !prefix.is_empty() && !prefix.ends_with(b"\n") {
                payload.push(b'\n');
            }
            payload.extend_from_slice(self.line.as_bytes());
            if prefix.len() as u64 + payload.len() as u64 > LEGACY_LIMIT {
                return Err(fault("legacy history full"));
            }
            let plan = encode_intent(stamp, &prefix, &payload)?;
            file.sync_all()?;
            sync_parent(&path)?;
            queue.durable("plan", &plan, LEGACY_PLAN_LIMIT)?;
            self.planned = Some(plan);
            checkpoint(4)?;
        }
        let Some(plan) = self.planned.as_ref() else {
            return Err(fault("legacy plan missing"));
        };
        queue.durable("plan", plan, LEGACY_PLAN_LIMIT)?;
        replay_legacy_plan(dir, self.target, &self.line, plan)?;
        checkpoint(5)?;
        queue.cleanup()?;
        self.done = true;
        Ok(())
    }
    fn commit(&mut self, dir: &Path) -> io::Result<()> {
        self.prepare(dir)?;
        if self.done {
            return Ok(());
        }
        let _gate = lock(&xml_path(dir))?;
        recover_under_lock(dir)?;
        self.commit_locked(dir, |_| Ok(()))
    }
}

/// Worker ownership and exact durable queue survive errors and retries.
/// The initial bounded record is synced before GTK can return Pending.
pub(crate) struct LegacyPublicationTask {
    publication: std::sync::Arc<std::sync::Mutex<LegacyPublication>>,
    worker: Option<std::thread::JoinHandle<io::Result<Option<HistorySnapshot>>>>,
    record: Option<PathBuf>,
}
impl From<LegacyPublication> for LegacyPublicationTask {
    fn from(p: LegacyPublication) -> Self {
        Self {
            publication: std::sync::Arc::new(std::sync::Mutex::new(p)),
            worker: None,
            record: None,
        }
    }
}
impl LegacyPublicationTask {
    pub(crate) fn running(&self) -> bool {
        self.worker.is_some()
    }
    pub(crate) fn finished(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| w.is_finished())
    }
    pub(crate) fn record(&self) -> Option<&Path> {
        self.record.as_deref()
    }
    pub(crate) fn poll(
        &mut self,
        dir: &Path,
    ) -> std::task::Poll<io::Result<Option<HistorySnapshot>>> {
        use std::task::Poll;
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
        {
            return Poll::Pending;
        }
        if let Some(worker) = self.worker.take() {
            return Poll::Ready(
                worker
                    .join()
                    .unwrap_or_else(|_| Err(fault("legacy worker interrupted; receipt retained"))),
            );
        }
        {
            let mut p = self.publication.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(error) = p.prepare(dir) {
                return Poll::Ready(Err(error));
            }
            self.record = p.queue.as_ref().map(|q| q.path.join("record"));
        }
        let publication = self.publication.clone();
        let dir = dir.to_owned();
        match std::thread::Builder::new()
            .name("score-legacy".into())
            .spawn(move || {
                publication
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .commit(&dir)?;
                Ok(read_histories(&dir).ok())
            }) {
            Ok(worker) => {
                self.worker = Some(worker);
                Poll::Pending
            }
            Err(error) => Poll::Ready(Err(error)),
        }
    }
}

fn recover_under_lock(dir: &Path) -> io::Result<()> {
    recover_pair_under_lock(dir)?;
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(suffix) = name.to_str().and_then(|s| s.strip_prefix(QUEUE_PREFIX)) else {
            continue;
        };
        let Some((pid, serial)) = suffix.split_once('-') else {
            continue;
        };
        if pid.parse::<u32>().is_err() || serial.parse::<u64>().is_err() {
            continue;
        }
        if !entry.file_type()?.is_dir() {
            return Err(fault("invalid queue path"));
        }
        // An empty staging directory cannot trigger a replay.
        match fs::symlink_metadata(entry.path().join("record")) {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return Err(fault("invalid queue record path")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        }
        if paths.len() >= 256 {
            return Err(fault("too many queued scores; recovery required"));
        }
        paths.push(entry.path());
    }
    paths.sort();
    let mut unplanned = Vec::new();
    // A prepared plan must be completed before ANY unrelated append, even
    // if its live owner still holds the private queue lock. Under this gate
    // a live owner cannot create/change a plan or clean up its record.
    for path in paths {
        use std::os::unix::fs::MetadataExt;
        let file = match open_stage_directory(&path, true) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        let meta = file.metadata()?;
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o7777 != 0o700 {
            return Err(fault("foreign queue directory"));
        }
        let pinned = PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
        let Some(record) = optional_bytes(&pinned.join("record"), QUEUE_LIMIT)? else {
            continue;
        };
        let plan = optional_bytes(&pinned.join("plan"), LIMIT)?;
        let owned = try_stage_lock(&file);
        if let Some(bytes) = plan {
            file.sync_all()?;
            sync_parent(&path)?;
            if record.starts_with(LEGACY_QUEUE_MAGIC) {
                let (target, line) = decode_legacy_record(&record)?;
                replay_legacy_plan(dir, target, &line, &bytes)?;
            } else {
                let publication = decode_queue(&record)?;
                validate_queue_plan(&publication, &bytes)?;
                replay_plan(dir, &bytes, |_| Ok(()))?;
            }
            if owned {
                Queue {
                    path,
                    _guard: HistoryLock(file),
                }
                .cleanup()?;
            }
        } else if owned {
            unplanned.push((
                record,
                Queue {
                    path,
                    _guard: HistoryLock(file),
                },
            ));
        }
    }
    for (record, queue) in unplanned {
        queue.durable("record", &record, QUEUE_LIMIT)?;
        if record.starts_with(LEGACY_QUEUE_MAGIC) {
            let (target, line) = decode_legacy_record(&record)?;
            let mut publication = LegacyPublication::new(target, line)?;
            publication.queue = Some(queue);
            publication.commit_locked(dir, |_| Ok(()))?;
        } else {
            let mut publication = decode_queue(&record)?;
            publication.queue = Some(queue);
            publication.commit_locked(dir, |_| Ok(()))?;
        }
    }
    Ok(())
}
/// Acquire the shared gate for a legacy writer; the caller then takes its
/// own file lock. Non-score histories do not participate.
pub(super) fn legacy_gate(path: &Path) -> io::Result<Option<HistoryLock>> {
    if !matches!(
        path.file_name().and_then(|n| n.to_str()),
        Some("scores.tsv" | "hand_scores.tsv" | "rhythm.tsv")
    ) {
        return Ok(None);
    }
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let guard = lock(&xml_path(dir))?;
    recover_under_lock(dir).map_err(fault)?;
    Ok(Some(guard))
}
/// An unlocked reader may see the legacy append before XML publication.
/// Expose only the verified pre-transaction prefix while a journal exists.
/// If the journal disappears after reading the bytes, both outputs have
/// already been published by the cooperating writer.
pub(super) fn visible_legacy_len(path: &Path, stamp: FileStamp, bytes: &[u8]) -> io::Result<usize> {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return Ok(bytes.len());
    };
    if !matches!(name, "scores.tsv" | "hand_scores.tsv" | "rhythm.tsv") {
        return Ok(bytes.len());
    }
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let Some(raw) = optional_bytes(&journal_path(dir), LIMIT)? else {
        return Ok(bytes.len());
    };
    let plan = decode(&raw)?;
    if plan.target.filename() != name {
        return Ok(bytes.len());
    }
    if stamp.dev != le_u64(plan.append, 8)? || stamp.ino != le_u64(plan.append, 16)? {
        return Err(fault("reader inode differs from pair journal"));
    }
    let offset = usize::try_from(le_u64(plan.append, 24)?).map_err(fault)?;
    if bytes.len() < offset {
        // An older complete snapshot cannot contain the transaction.
        return Ok(bytes.len());
    }
    if md5::compute(&bytes[..offset]).0 != plan.append[32..48] {
        return Err(fault("reader prefix differs from pair journal"));
    }
    Ok(offset)
}

/// Recover at startup or before opening the native XML. Does not create
/// an empty XML, and preserves unrecognized/corrupt files.
#[cfg(test)]
fn recover(dir: &Path) -> io::Result<()> {
    let _guard = lock(&xml_path(dir))?;
    recover_under_lock(dir)
}

/// Read all three legacy views under one shared gate. Unlike a best-effort
/// UI read, contention must be reported so the caller can retry without
/// silently accepting a stale prefix as the latest epoch.
pub(crate) struct HistorySnapshot {
    pub(crate) melody: Vec<crate::history::ResultEntry>,
    pub(crate) rhythm: Vec<crate::rhythm_history::Entry>,
    pub(crate) hand: Vec<crate::hand_history::Entry>,
}
pub(crate) fn read_histories(dir: &Path) -> io::Result<HistorySnapshot> {
    let _guard = lock(&xml_path(dir))?;
    recover_under_lock(dir)?;
    Ok(HistorySnapshot {
        melody: read_history_under_gate(
            &dir.join(Legacy::Melody.filename()),
            LEGACY_LIMIT,
            crate::history::ResultEntry::decode,
        )?,
        rhythm: read_history_under_gate(
            &dir.join(Legacy::Rhythm.filename()),
            LEGACY_LIMIT,
            crate::rhythm_history::Entry::parse,
        )?,
        hand: read_history_under_gate(
            &dir.join(Legacy::Hand.filename()),
            LEGACY_LIMIT,
            crate::hand_history::Entry::decode,
        )?,
    })
}

/// At most one in-flight commit per receipt. The shared owner survives
/// a spawn error or a panicking worker; retry never constructs a fresh receipt.
/// Polling a busy task does not acquire its mutex or wait for disk I/O.
pub(crate) struct PublicationTask {
    publication: std::sync::Arc<std::sync::Mutex<Publication>>,
    worker: Option<std::thread::JoinHandle<io::Result<Option<HistorySnapshot>>>>,
}
impl From<Publication> for PublicationTask {
    fn from(publication: Publication) -> Self {
        Self {
            publication: std::sync::Arc::new(std::sync::Mutex::new(publication)),
            worker: None,
        }
    }
}
impl PublicationTask {
    pub(crate) fn running(&self) -> bool {
        self.worker.is_some()
    }
    pub(crate) fn finished(&self) -> bool {
        self.worker.as_ref().is_some_and(|job| job.is_finished())
    }
    pub(crate) fn poll(
        &mut self,
        dir: &Path,
    ) -> std::task::Poll<io::Result<Option<HistorySnapshot>>> {
        use std::task::Poll;
        if self.worker.as_ref().is_some_and(|job| !job.is_finished()) {
            return Poll::Pending;
        }
        if let Some(job) = self.worker.take() {
            return Poll::Ready(
                job.join()
                    .unwrap_or_else(|_| Err(fault("score worker interrupted; receipt retained"))),
            );
        }
        // Before returning Pending, the small record is durable. This is
        // intentionally synchronous: a process death before worker scheduling
        // must not discard a completed score. The plan/history scans are not.
        let result = self
            .publication
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .prepare(dir);
        if let Err(error) = result {
            return Poll::Ready(Err(error));
        }
        let publication = self.publication.clone();
        let dir = dir.to_owned();
        match std::thread::Builder::new()
            .name("score-publication".into())
            .spawn(move || {
                publication
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .commit(&dir)?;
                // A read error must not turn a committed write into a failed
                // write. The shared history refresh will retry independently.
                Ok(read_histories(&dir).ok())
            }) {
            Ok(worker) => {
                self.worker = Some(worker);
                Poll::Pending
            }
            Err(error) => Poll::Ready(Err(error)),
        }
    }
}

/// One publication object per play, retained across I/O errors. The caller
/// must not create a new object to retry a potentially committed transaction.
pub struct Publication {
    target: Legacy,
    line: String,
    key: String,
    score: StoredScore,
    planned: Option<Vec<u8>>,
    queue: Option<Queue>,
    bound_directory: Option<PathBuf>,
    done: bool,
}
impl Publication {
    pub fn new(target: Legacy, line: String, key: String, score: StoredScore) -> io::Result<Self> {
        if line.len() > 64 * 1024 || !target.matches_score(&line, &score) {
            return Err(fault("inconsistent XML/TSV result"));
        }
        Self::from_record(target, line, key, score)
    }
    fn from_record(
        target: Legacy,
        line: String,
        key: String,
        score: StoredScore,
    ) -> io::Result<Self> {
        if !target.valid_line(&line) || line.len() > 64 * 1024 {
            return Err(fault("invalid legacy record"));
        }
        native_score_result::append_xml(None, &key, &score).map_err(fault)?;
        Ok(Self {
            target,
            line,
            key,
            score,
            planned: None,
            queue: None,
            bound_directory: None,
            done: false,
        })
    }
    pub fn commit(&mut self, dir: &Path) -> io::Result<()> {
        self.commit_with(dir, |_| Ok(()))
    }
    /// Durable queue created by prepare.
    fn queue(&self) -> io::Result<&Queue> {
        self.queue
            .as_ref()
            .ok_or_else(|| fault("score queue missing"))
    }
    /// Persist only the bounded queue record before handing ownership to a
    /// background writer. No shared gate, history or XML scan on this path.
    fn prepare(&mut self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let directory = fs::canonicalize(dir)?;
        if self
            .bound_directory
            .as_ref()
            .is_some_and(|previous| previous != &directory)
        {
            return Err(fault("receipt belongs to another directory"));
        }
        self.bound_directory = Some(directory);
        if self.done {
            return Ok(());
        }
        let queue = match &self.queue {
            Some(queue) => queue,
            None => self.queue.insert(Queue::create(dir)?),
        };
        let record = queue_record(self.target, &self.line, &self.key, &self.score)?;
        queue.durable("record", &record, QUEUE_LIMIT)?;
        Ok(())
    }
    fn commit_with(
        &mut self,
        dir: &Path,
        mut checkpoint: impl FnMut(u8) -> io::Result<()>,
    ) -> io::Result<()> {
        self.prepare(dir)?;
        if self.done {
            return Ok(());
        }
        if self.planned.is_none() {
            self.planned = optional_bytes(&self.queue()?.pinned("plan"), LIMIT)?;
        }
        checkpoint(3)?; // durable before contending for the shared gate
        let _guard = lock(&xml_path(dir))?;
        recover_under_lock(dir)?;
        self.commit_locked(dir, checkpoint)
    }
    fn commit_locked(
        &mut self,
        dir: &Path,
        mut checkpoint: impl FnMut(u8) -> io::Result<()>,
    ) -> io::Result<()> {
        let xml = xml_path(dir);
        let journal = journal_path(dir);
        if let Some(bytes) = &self.planned {
            validate_queue_plan(self, bytes)?;
            self.queue()?.durable("plan", bytes, LIMIT)?;
            replay_plan(dir, bytes, &mut checkpoint)?;
            checkpoint(5)?; // both histories committed, queue still durable
            self.queue()?.cleanup()?;
            self.done = true;
            return Ok(());
        }
        recover_pair_under_lock(dir)?;
        let legacy = dir.join(self.target.filename());
        let bytes = {
            let _legacy = lock(&legacy)?;
            recover_locked(&legacy, LEGACY_LIMIT)?;
            let mut file = open_history(&legacy, true)?;
            let (stamp, prefix) = history_bytes(&mut file, &legacy, LEGACY_LIMIT)?;
            let mut payload = Vec::new();
            if !prefix.is_empty() && !prefix.ends_with(b"\n") {
                payload.push(b'\n');
            }
            payload.extend_from_slice(self.line.as_bytes());
            if (prefix.len() + payload.len()) as u64 > LEGACY_LIMIT {
                return Err(fault("legacy history full"));
            }
            let old = optional_bytes(&xml, XML_LIMIT)?;
            let text = old
                .as_deref()
                .map(std::str::from_utf8)
                .transpose()
                .map_err(fault)?;
            let new =
                native_score_result::append_xml(text, &self.key, &self.score).map_err(fault)?;
            let intent = encode_intent(stamp, &prefix, &payload)?;
            file.sync_all()?;
            sync_parent(&legacy)?;
            let bytes = encode(self.target, old.as_deref(), &intent, new.as_bytes());
            decode(&bytes)?;
            self.queue()?.durable("plan", &bytes, LIMIT)?;
            self.planned = Some(bytes.clone());
            checkpoint(4)?; // plan durable, shared journal not yet present
            publish_intent(&journal, &bytes)?;
            bytes
        };
        let planned = self.planned.insert(bytes);
        checkpoint(0)?;
        finish(dir, planned, &mut checkpoint)?;
        checkpoint(5)?;
        self.queue()?.cleanup()?;
        self.done = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            loop {
                let p = std::env::temp_dir().join(format!(
                    "osyn-score-pair-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&p) {
                    Ok(()) => return Self(p),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("{e}"),
                }
            }
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn score() -> StoredScore {
        StoredScore {
            attempts: 2,
            hits: 2,
            wrong: 0,
            events: 2,
            best: 2,
            speed_integral: 200,
            score: 10000,
            credited: 800000,
            expected_union: 400000,
            expected_total: 800000,
            overage: 0,
            practice: true,
            recital: false,
            user: "Élodie & <A>".into(),
            date_time: native_score_result::format_utc(123).unwrap(),
        }
    }
    const KEY: &str = "0123456789abcdef0123456789abcdef";
    const LINE: &str = "OSCORE2\tc3896c6f6469652026203c413e\t62\t0\t2\t0\t1\t1\t1\t123\t0\t0\n";
    fn new() -> Publication {
        Publication::new(Legacy::Melody, LINE.into(), KEY.into(), score()).unwrap()
    }
    fn await_task(task: &mut PublicationTask, dir: &Path) -> io::Result<Option<HistorySnapshot>> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if let std::task::Poll::Ready(result) = task.poll(dir) {
                return result;
            }
            assert!(std::time::Instant::now() < deadline, "worker timeout");
            std::thread::yield_now();
        }
    }

    #[test]
    fn async_pair_poll_does_not_wait_for_worker_receipt_lock() {
        let d = Temp::new();
        let mut task = PublicationTask::from(new());
        task.publication.lock().unwrap().prepare(&d.0).unwrap();
        let publication = task.publication.clone();
        let dir = d.0.clone();
        let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel(0);
        let (resume_tx, resume_rx) = std::sync::mpsc::sync_channel(0);
        task.worker = Some(std::thread::spawn(move || {
            publication.lock().unwrap().commit_with(&dir, |phase| {
                if phase == 4 {
                    entered_tx.send(()).unwrap();
                    resume_rx
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .unwrap();
                }
                Ok(())
            })?;
            Ok(Some(read_histories(&dir)?))
        }));
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(task.running());
        assert!(!task.finished());
        assert!(task.poll(&d.0).is_pending());
        assert!(
            read_histories(&d.0)
                .err()
                .is_some_and(|e| e.kind() == io::ErrorKind::WouldBlock)
        );
        resume_tx.send(()).unwrap();
        let snapshot = await_task(&mut task, &d.0).unwrap().unwrap();
        assert_eq!(snapshot.melody.len(), 1);
        assert!(snapshot.rhythm.is_empty() && snapshot.hand.is_empty());
        assert_eq!(fs::read_to_string(d.0.join("scores.tsv")).unwrap(), LINE);
        assert_eq!(
            checked_xml(&fs::read(xml_path(&d.0)).unwrap()).unwrap()[KEY],
            vec![score()]
        );
    }

    #[test]
    fn async_pair_admission_durable_before_retry_and_orphan_recovery() {
        for retry in [false, true] {
            let d = Temp::new();
            let gate = lock(&xml_path(&d.0)).unwrap();
            let mut task = PublicationTask::from(new());
            assert!(task.poll(&d.0).is_pending());
            assert_eq!(
                await_task(&mut task, &d.0).err().unwrap().kind(),
                io::ErrorKind::WouldBlock
            );
            assert!(
                task.publication
                    .lock()
                    .unwrap()
                    .queue
                    .as_ref()
                    .unwrap()
                    .pinned("record")
                    .exists()
            );
            drop(gate);
            if retry {
                assert!(task.poll(&d.0).is_pending());
                assert_eq!(
                    await_task(&mut task, &d.0).unwrap().unwrap().melody.len(),
                    1
                );
                // Same task can never duplicate a committed receipt.
                assert!(task.poll(&d.0).is_pending());
                assert_eq!(
                    await_task(&mut task, &d.0).unwrap().unwrap().melody.len(),
                    1
                );
            }
            drop(task);
            recover(&d.0).unwrap();
            recover(&d.0).unwrap();
            assert_eq!(fs::read_to_string(d.0.join("scores.tsv")).unwrap(), LINE);
            assert_eq!(
                checked_xml(&fs::read(xml_path(&d.0)).unwrap()).unwrap()[KEY],
                vec![score()]
            );
        }
    }

    #[test]
    fn pair_checks_new_xml_tsv_semantics_without_breaking_old_queue() {
        let mut record = score();
        for change in [0, 1, 2, 3] {
            let mut bad = record.clone();
            match change {
                0 => bad.user = "other".into(),
                1 => bad.date_time = native_score_result::format_utc(124).unwrap(),
                2 => bad.practice = false,
                _ => bad.hits = 1,
            }
            assert!(Publication::new(Legacy::Melody, LINE.into(), KEY.into(), bad).is_err());
        }
        record.practice = false;
        record.attempts = 4;
        record.hits = 2;
        record.wrong = 1;
        let rhythm = "ORHYTHM1\tc3896c6f6469652026203c413e\t62\t0\t1\t1\t0\t2\t1\t1\t123\n";
        assert!(
            Publication::new(Legacy::Rhythm, rhythm.into(), KEY.into(), record.clone()).is_ok()
        );
        let hand = "OHAND1\tc3896c6f6469652026203c413e\t62\t0\tL\tR\t2\t3\t4\t1\t123\n";
        assert!(Publication::new(Legacy::Hand, hand.into(), KEY.into(), record.clone()).is_ok());
        record.recital = true;
        assert!(Publication::new(Legacy::Hand, hand.into(), KEY.into(), record.clone()).is_err());
        let recital = hand.replace("\tR\t", "\tC\t");
        assert!(Publication::new(Legacy::Hand, recital, KEY.into(), record).is_ok());
        let mut old = score();
        old.user = "legacy mismatch".into();
        let raw = queue_record(Legacy::Melody, LINE, KEY, &old).unwrap();
        assert_eq!(decode_queue(&raw).unwrap().score, old);
    }
    #[test]
    fn pair_recovery_at_all_boundaries_and_identical_attempts() {
        for cut in 0..=2 {
            let d = Temp::new();
            let mut p = new();
            assert!(
                p.commit_with(&d.0, |at| if at == cut {
                    Err(fault("interrupted"))
                } else {
                    Ok(())
                })
                .is_err()
            );
            assert!(journal_path(&d.0).exists());
            // Ordinary legacy writer must recover the pair before appending.
            append_line(&d.0.join("scores.tsv"), LINE, LEGACY_LIMIT).unwrap();
            assert!(!journal_path(&d.0).exists());
            let mut next = new();
            next.commit(&d.0).unwrap();
            // A late retry of the first operation must not duplicate it.
            p.commit(&d.0).unwrap();
            p.commit(&d.0).unwrap();
            assert_eq!(
                fs::read_to_string(d.0.join("scores.tsv")).unwrap(),
                LINE.repeat(3)
            );
            let xml = fs::read(xml_path(&d.0)).unwrap();
            assert_eq!(checked_xml(&xml).unwrap()[KEY], vec![score(), score()]);
        }
    }
    #[test]
    fn pair_reader_does_not_expose_unpublished_legacy_suffix() {
        let d = Temp::new();
        let path = d.0.join("scores.tsv");
        append_line(&path, LINE, LEGACY_LIMIT).unwrap();
        let mut p = new();
        assert!(
            p.commit_with(&d.0, |at| if at == 1 {
                // While the pair gate is held and the TSV is already appended,
                // readers must see only the pre-transaction legacy prefix.
                assert_eq!(fs::read_to_string(&path).unwrap(), LINE.repeat(2));
                assert_eq!(
                    read_history(&path, LEGACY_LIMIT, crate::history::ResultEntry::decode).len(),
                    1
                );
                Err(fault("interrupted before XML"))
            } else {
                Ok(())
            })
            .is_err()
        );
        assert!(journal_path(&d.0).exists());
        let entries = read_history(&path, LEGACY_LIMIT, crate::history::ResultEntry::decode);
        assert_eq!(entries.len(), 2); // recovery completed before publication
        assert!(!journal_path(&d.0).exists());
        assert_eq!(
            checked_xml(&fs::read(xml_path(&d.0)).unwrap()).unwrap()[KEY],
            vec![score()]
        );
    }

    #[test]
    fn pair_refuses_foreign_xml_and_preserves_journal() {
        let d = Temp::new();
        let mut p = new();
        assert!(
            p.commit_with(&d.0, |at| if at == 0 {
                Err(fault("interrupted"))
            } else {
                Ok(())
            })
            .is_err()
        );
        fs::write(xml_path(&d.0), b"<Foreign/>").unwrap();
        assert!(recover(&d.0).is_err());
        assert!(append_line(&d.0.join("scores.tsv"), LINE, LEGACY_LIMIT).is_err());
        assert_eq!(fs::read(xml_path(&d.0)).unwrap(), b"<Foreign/>");
        assert!(fs::read(d.0.join("scores.tsv")).unwrap().is_empty());
        assert!(journal_path(&d.0).exists());
    }
    #[test]
    fn pair_recovers_partial_legacy_append() {
        let d = Temp::new();
        let mut p = new();
        interrupt_next_append();
        assert!(p.commit(&d.0).is_err());
        assert!(journal_path(&d.0).exists());
        assert!(has_append_intent(&d.0.join("scores.tsv")));
        p.commit(&d.0).unwrap();
        assert_eq!(fs::read_to_string(d.0.join("scores.tsv")).unwrap(), LINE);
        assert_eq!(
            checked_xml(&fs::read(xml_path(&d.0)).unwrap()).unwrap()[KEY],
            vec![score()]
        );
    }
    fn legacy_fixture(target: Legacy) -> String {
        match target {
            Legacy::Melody => LINE.into(),
            Legacy::Rhythm => "ORHYTHM1\t41\t42\t0\t1\t0\t0\t0\t0\t1\t123\n".into(),
            Legacy::Hand => "OHAND1\t41\t42\t0\tL\tC\t1\t0\t1\t1\t123\n".into(),
        }
    }
    #[test]
    #[ignore = "dedicated child of legacy SIGKILL recovery"]
    fn legacy_crash_child() {
        let dir = PathBuf::from(std::env::var_os("OSYN_LEGACY_CRASH_DIR").unwrap());
        let phase = std::env::var("OSYN_LEGACY_CRASH_PHASE").unwrap();
        let target = Legacy::decode(
            std::env::var("OSYN_LEGACY_CRASH_TARGET")
                .unwrap()
                .parse()
                .unwrap(),
        )
        .unwrap();
        let mut p = LegacyPublication::new(target, legacy_fixture(target)).unwrap();
        p.prepare(&dir).unwrap();
        if phase == "3" {
            unsafe {
                libc::raise(libc::SIGKILL);
            }
        }
        if phase == "partial" {
            interrupt_next_append();
            assert!(p.commit(&dir).is_err());
            unsafe {
                libc::raise(libc::SIGKILL);
            }
        } else {
            let cut = phase.parse::<u8>().unwrap();
            let _gate = lock(&xml_path(&dir)).unwrap();
            p.commit_locked(&dir, |at| {
                if at == cut {
                    unsafe {
                        libc::raise(libc::SIGKILL);
                    }
                }
                Ok(())
            })
            .unwrap();
        }
        panic!("expected interruption");
    }
    #[test]
    fn legacy_queue_recovers_all_targets_after_real_process_death() {
        use std::os::unix::process::ExitStatusExt;
        for target in [Legacy::Melody, Legacy::Rhythm, Legacy::Hand] {
            let line = legacy_fixture(target);
            assert!(target.valid_line(&line), "{line:?}");
            for phase in ["3", "4", "partial", "5"] {
                let d = Temp::new();
                let status = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "persistence::score_transaction::tests::legacy_crash_child",
                        "--ignored",
                    ])
                    .env("OSYN_LEGACY_CRASH_DIR", &d.0)
                    .env("OSYN_LEGACY_CRASH_PHASE", phase)
                    .env("OSYN_LEGACY_CRASH_TARGET", target.byte().to_string())
                    .stdout(std::process::Stdio::null())
                    .status()
                    .unwrap();
                assert_eq!(status.signal(), Some(libc::SIGKILL), "{target:?}/{phase}");
                recover(&d.0).unwrap();
                let path = d.0.join(target.filename());
                assert_eq!(fs::read_to_string(&path).unwrap(), line);
                assert!(!xml_path(&d.0).exists());
                assert!(!has_append_intent(&path));
                recover(&d.0).unwrap();
                assert_eq!(fs::read_to_string(&path).unwrap(), line);
                LegacyPublication::new(target, line.clone())
                    .unwrap()
                    .commit(&d.0)
                    .unwrap();
                assert_eq!(fs::read_to_string(&path).unwrap(), line.repeat(2));
            }
        }
    }
    #[test]
    fn legacy_live_plan_precedes_native_pair_and_retries_exactly_once() {
        let d = Temp::new();
        let mut p = LegacyPublication::new(Legacy::Melody, LINE.into()).unwrap();
        p.prepare(&d.0).unwrap();
        {
            let _gate = lock(&xml_path(&d.0)).unwrap();
            assert!(
                p.commit_locked(&d.0, |phase| if phase == 4 {
                    Err(fault("before append"))
                } else {
                    Ok(())
                })
                .is_err()
            );
        }
        let mut pair = new();
        pair.commit(&d.0).unwrap();
        assert_eq!(
            fs::read_to_string(d.0.join("scores.tsv")).unwrap(),
            LINE.repeat(2)
        );
        p.commit(&d.0).unwrap();
        assert_eq!(
            fs::read_to_string(d.0.join("scores.tsv")).unwrap(),
            LINE.repeat(2)
        );
        assert_eq!(
            checked_xml(&fs::read(xml_path(&d.0)).unwrap()).unwrap()[KEY],
            vec![score()]
        );
    }

    #[test]
    #[ignore = "dedicated child of pair SIGKILL recovery"]
    fn pair_crash_child() {
        let dir = PathBuf::from(std::env::var_os("OSYN_PAIR_CRASH_DIR").expect("child directory"));
        let phase = std::env::var("OSYN_PAIR_CRASH_PHASE").unwrap();
        let mut p = new();
        if phase == "partial" {
            interrupt_next_append();
            assert!(p.commit(&dir).is_err());
            unsafe {
                libc::raise(libc::SIGKILL);
            }
        } else {
            let cut = phase.parse::<u8>().unwrap();
            p.commit_with(&dir, |at| {
                if at == cut {
                    // SAFETY: terminate only this dedicated child process.
                    unsafe {
                        libc::raise(libc::SIGKILL);
                    }
                    panic!("SIGKILL returned");
                }
                Ok(())
            })
            .unwrap();
        }
        panic!("expected interruption");
    }
    #[test]
    fn pair_recovers_after_real_process_death() {
        use std::os::unix::process::ExitStatusExt;
        for phase in ["3", "4", "0", "partial", "1", "2", "5"] {
            let d = Temp::new();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "persistence::score_transaction::tests::pair_crash_child",
                    "--ignored",
                ])
                .env("OSYN_PAIR_CRASH_DIR", &d.0)
                .env("OSYN_PAIR_CRASH_PHASE", phase)
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert_eq!(status.signal(), Some(libc::SIGKILL), "{phase}");
            assert_eq!(
                journal_path(&d.0).exists(),
                matches!(phase, "0" | "partial" | "1" | "2")
            );
            let h = crate::history::History::open(d.0.join("scores.tsv"));
            assert_eq!(h.entries().len(), 1, "{phase}");
            assert_eq!(fs::read_to_string(d.0.join("scores.tsv")).unwrap(), LINE);
            assert_eq!(
                checked_xml(&fs::read(xml_path(&d.0)).unwrap()).unwrap()[KEY],
                vec![score()]
            );
            assert!(!journal_path(&d.0).exists());
            assert!(!has_append_intent(&d.0.join("scores.tsv")));
            new().commit(&d.0).unwrap();
            assert_eq!(
                checked_xml(&fs::read(xml_path(&d.0)).unwrap()).unwrap()[KEY].len(),
                2
            );
        }
    }
    #[test]
    fn live_prepared_queue_is_completed_before_other_writers() {
        let d = Temp::new();
        let mut p = new();
        assert!(
            p.commit_with(&d.0, |phase| if phase == 4 {
                Err(fault("before shared journal"))
            } else {
                Ok(())
            })
            .is_err()
        );
        assert!(!journal_path(&d.0).exists());
        assert!(p.queue.as_ref().unwrap().pinned("plan").exists());
        append_line(&d.0.join("scores.tsv"), LINE, LEGACY_LIMIT).unwrap();
        assert_eq!(
            fs::read_to_string(d.0.join("scores.tsv")).unwrap(),
            LINE.repeat(2)
        );
        p.commit(&d.0).unwrap();
        assert_eq!(
            checked_xml(&fs::read(xml_path(&d.0)).unwrap()).unwrap()[KEY],
            vec![score()]
        );
        assert_eq!(
            fs::read_to_string(d.0.join("scores.tsv")).unwrap(),
            LINE.repeat(2)
        );
    }
    #[test]
    fn queued_score_survives_gate_contention_and_live_owner_is_not_stolen() {
        let d = Temp::new();
        let mut p = new();
        let gate = lock(&xml_path(&d.0)).unwrap();
        assert_eq!(
            p.commit(&d.0).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert!(p.queue.as_ref().unwrap().pinned("record").exists());
        drop(gate);
        recover(&d.0).unwrap();
        assert!(!xml_path(&d.0).exists());
        drop(p);
        recover(&d.0).unwrap();
        recover(&d.0).unwrap();
        assert_eq!(
            checked_xml(&fs::read(xml_path(&d.0)).unwrap()).unwrap()[KEY],
            vec![score()]
        );
        assert_eq!(fs::read_to_string(d.0.join("scores.tsv")).unwrap(), LINE);
    }
    #[test]
    fn hand_and_melody_share_one_journal() {
        let d = Temp::new();
        let mut p = new();
        assert!(
            p.commit_with(&d.0, |at| if at == 1 {
                Err(fault("interrupted"))
            } else {
                Ok(())
            })
            .is_err()
        );
        let line = "OHAND1\tc3896c6f6469652026203c413e\t62\t0\tL\tM\t2\t0\t2\t1\t123\n";
        let mut q = Publication::new(Legacy::Hand, line.into(), KEY.into(), score()).unwrap();
        q.commit(&d.0).unwrap();
        p.commit(&d.0).unwrap();
        assert_eq!(fs::read_to_string(d.0.join("scores.tsv")).unwrap(), LINE);
        assert_eq!(
            fs::read_to_string(d.0.join("hand_scores.tsv")).unwrap(),
            line
        );
        assert_eq!(
            checked_xml(&fs::read(xml_path(&d.0)).unwrap()).unwrap()[KEY].len(),
            2
        );
    }
}
